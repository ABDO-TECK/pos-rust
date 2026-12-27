pub mod error;
pub mod middleware;
pub mod routes;
pub mod state;

use std::net::SocketAddr;

use axum::extract::State;
use axum::middleware as axum_middleware;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use pos_core::{detect_channel, ApiResponse, APP_VERSION};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

pub use error::ApiError;
pub use state::{AppState, PermissionCache, ServerConfig};

#[derive(Debug, Clone, Serialize)]
pub struct HealthData {
    pub status: &'static str,
    pub critical_failed: bool,
    pub version: &'static str,
    pub channel: &'static str,
    pub database: &'static str,
    pub db_connected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemInfoData {
    pub engine: &'static str,
    pub database: &'static str,
    pub phase: u8,
    pub version: &'static str,
    pub channel: &'static str,
}

async fn health_handler(State(state): State<AppState>) -> Json<ApiResponse<HealthData>> {
    let db_connected = match &state.db {
        Some(pool) => pos_db::check_health(pool).await.is_ok(),
        None => false,
    };

    let data = HealthData {
        status: "ok",
        critical_failed: false,
        version: APP_VERSION,
        channel: detect_channel(APP_VERSION).as_str(),
        database: "postgresql",
        db_connected,
    };

    Json(ApiResponse::success("ok", data))
}

async fn system_info_handler() -> Json<ApiResponse<SystemInfoData>> {
    let data = SystemInfoData {
        engine: "rust-axum",
        database: "postgresql",
        phase: 5,
        version: APP_VERSION,
        channel: detect_channel(APP_VERSION).as_str(),
    };

    Json(ApiResponse::success("system info", data))
}

/// Builds the Axum router with security middleware and Phases 1-5 routes.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        // Health & metadata
        .route("/api/health", get(health_handler))
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/system/info", get(system_info_handler))
        // Auth (v1 + legacy aliases)
        .route("/api/csrf-cookie", get(routes::auth::csrf_cookie))
        .route("/api/v1/csrf-cookie", get(routes::auth::csrf_cookie))
        .route("/api/login", post(routes::auth::login))
        .route("/api/v1/login", post(routes::auth::login))
        .route("/api/logout", post(routes::auth::logout))
        .route("/api/v1/logout", post(routes::auth::logout))
        .route("/api/user", get(routes::auth::me))
        .route("/api/v1/user", get(routes::auth::me))
        .route("/api/refresh", post(routes::auth::refresh))
        .route("/api/v1/refresh", post(routes::auth::refresh))
        // Users
        .route(
            "/api/v1/users",
            get(routes::users::index).post(routes::users::store),
        )
        .route(
            "/api/v1/users/{id}",
            put(routes::users::update).delete(routes::users::destroy),
        )
        .route(
            "/api/users/{id}",
            put(routes::users::update).delete(routes::users::destroy),
        )
        // Branches
        .route(
            "/api/v1/branches",
            get(routes::branches::index).post(routes::branches::store),
        )
        .route("/api/v1/branches/{id}", put(routes::branches::update))
        // Settings
        .route(
            "/api/v1/settings",
            get(routes::settings::index).post(routes::settings::update),
        )
        // Audit Logs
        .route("/api/v1/admin/audit-logs", get(routes::audit_logs::index))
        // Categories
        .route(
            "/api/v1/categories",
            get(routes::categories::index).post(routes::categories::store),
        )
        .route(
            "/api/v1/categories/{id}",
            put(routes::categories::update).delete(routes::categories::destroy),
        )
        // Products & Catalog Sync
        .route(
            "/api/v1/products",
            get(routes::products::index).post(routes::products::store),
        )
        .route(
            "/api/v1/products/sync",
            get(routes::catalog_sync::sync_catalog),
        )
        .route(
            "/api/v1/products/barcode",
            get(routes::products::find_by_barcode),
        )
        .route(
            "/api/v1/products/{id}",
            get(routes::products::show)
                .put(routes::products::update)
                .delete(routes::products::destroy),
        )
        .route(
            "/api/v1/products/{id}/price-history",
            get(routes::products::price_history),
        )
        // Inventory & Real-time SSE
        .route("/api/v1/inventory", get(routes::inventory::index))
        .route(
            "/api/v1/inventory/low-stock",
            get(routes::inventory::low_stock),
        )
        .route("/api/v1/inventory/{id}", put(routes::inventory::adjust))
        .route("/api/sse/inventory", get(routes::sse::inventory))
        .route("/api/v1/sse/inventory", get(routes::sse::inventory))
        // Sales & Invoices
        .route(
            "/api/v1/sales",
            get(routes::sales::index).post(routes::sales::store),
        )
        .route(
            "/api/v1/sales/{id}",
            get(routes::sales::show)
                .put(routes::sales::update_reserved)
                .delete(routes::sales::destroy),
        )
        .route(
            "/api/v1/sales/{id}/status",
            put(routes::sales::update_status),
        )
        // Loyalty
        .route("/api/v1/loyalty/status", get(routes::loyalty::status))
        .route(
            "/api/v1/loyalty/{customer_id}/history",
            get(routes::loyalty::history),
        )
        .route(
            "/api/v1/loyalty/{customer_id}/redeem",
            post(routes::loyalty::redeem),
        )
        .layer(axum_middleware::from_fn_with_state(
            state.clone(),
            middleware::csrf::csrf_middleware,
        ))
        .layer(axum_middleware::from_fn(
            middleware::headers::headers_middleware,
        ))
        .layer(CompressionLayer::new())
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Binds a TCP listener and runs the Axum server in a background Tokio task.
pub async fn start_server(
    addr: SocketAddr,
    state: AppState,
) -> std::io::Result<(SocketAddr, JoinHandle<()>)> {
    let listener = TcpListener::bind(addr).await?;
    let local_addr = listener.local_addr()?;
    let router = build_router(state);

    let handle = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, router).await {
            tracing::error!("pos-server exited with error: {err}");
        }
    });

    Ok((local_addr, handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_endpoint_returns_expected_envelope_and_header() {
        let app = build_router(AppState::default());

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router response");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("x-api-version")
                .and_then(|v| v.to_str().ok()),
            Some("v1")
        );

        let bytes = to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("read body");
        let payload: serde_json::Value = serde_json::from_slice(&bytes).expect("valid json");

        assert_eq!(payload["status"], "success");
        assert_eq!(payload["data"]["status"], "ok");
        assert_eq!(payload["data"]["critical_failed"], false);
        assert_eq!(payload["data"]["database"], "postgresql");
        assert_eq!(payload["data"]["version"], APP_VERSION);
        assert_eq!(payload["data"]["channel"], "alpha");
        assert_eq!(payload["data"]["db_connected"], false);
    }

    #[tokio::test]
    async fn system_info_endpoint_returns_rust_axum_metadata() {
        let app = build_router(AppState::default());

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/system/info")
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router response");

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("read body");
        let payload: serde_json::Value = serde_json::from_slice(&bytes).expect("valid json");

        assert_eq!(payload["data"]["engine"], "rust-axum");
        assert_eq!(payload["data"]["phase"], 5);
    }
}
