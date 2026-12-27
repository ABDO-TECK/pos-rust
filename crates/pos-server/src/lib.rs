use std::net::SocketAddr;

use axum::extract::{Request, State};
use axum::http::header::{HeaderName, HeaderValue};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use pos_core::{detect_channel, ApiResponse, APP_VERSION};
use pos_db::PgPool;
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

const API_VERSION_HEADER: HeaderName = HeaderName::from_static("x-api-version");
const API_VERSION_VALUE: HeaderValue = HeaderValue::from_static("v1");

/// Shared server state injected into Axum route handlers.
#[derive(Clone, Default)]
pub struct AppState {
    pub db: Option<PgPool>,
}

impl AppState {
    pub fn new(db: Option<PgPool>) -> Self {
        Self { db }
    }
}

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

async fn api_version_middleware(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(API_VERSION_HEADER, API_VERSION_VALUE);
    response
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
        phase: 1,
        version: APP_VERSION,
        channel: detect_channel(APP_VERSION).as_str(),
    };

    Json(ApiResponse::success("system info", data))
}

/// Builds the Axum router with health, metadata, CORS, gzip, and API version headers.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health_handler))
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/system/info", get(system_info_handler))
        .layer(middleware::from_fn(api_version_middleware))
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
        assert_eq!(payload["data"]["phase"], 1);
    }
}
