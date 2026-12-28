pub mod error;
pub mod lan_server;
pub mod middleware;
pub mod pdf;
pub mod routes;
pub mod state;

use std::net::SocketAddr;
use std::path::PathBuf;

use axum::extract::State;
use axum::http::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderName, Method};
use axum::middleware as axum_middleware;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use pos_core::{detect_channel, ApiResponse, APP_VERSION};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

pub use error::ApiError;
pub use lan_server::{LanAccessStatus, LanHttpsServer};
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
        phase: 9,
        version: APP_VERSION,
        channel: detect_channel(APP_VERSION).as_str(),
    };

    Json(ApiResponse::success("system info", data))
}

/// Builds the Axum router with security middleware and all Phases 1-8 routes.
pub fn build_router(state: AppState) -> Router {
    build_router_with_spa(state, None)
}

/// Builds the Axum router and optionally serves a built React SPA directory.
pub fn build_router_with_spa(state: AppState, static_dir: Option<PathBuf>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            CONTENT_TYPE,
            AUTHORIZATION,
            ACCEPT,
            CACHE_CONTROL,
            HeaderName::from_static("x-xsrf-token"),
            HeaderName::from_static("x-xsrf-nonce"),
            HeaderName::from_static("x-pos-refresh-token"),
            HeaderName::from_static("x-pos-delta-handoff"),
        ])
        .allow_credentials(true);

    let mut router = Router::new()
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
        // Customers & Ledgers & PDF
        .route(
            "/api/v1/customers",
            get(routes::customers::index).post(routes::customers::store),
        )
        .route(
            "/api/v1/customers/{id}",
            get(routes::customers::show)
                .put(routes::customers::update)
                .delete(routes::customers::destroy),
        )
        .route(
            "/api/v1/customers/{id}/payment",
            post(routes::customers::add_payment),
        )
        .route(
            "/api/v1/customers/ledger/{entry_id}",
            put(routes::customers::update_ledger_entry)
                .delete(routes::customers::delete_ledger_entry),
        )
        .route(
            "/api/v1/customers/{id}/pdf",
            get(routes::customers::ledger_pdf),
        )
        // Suppliers & Ledgers & PDF
        .route(
            "/api/v1/suppliers",
            get(routes::suppliers::index).post(routes::suppliers::store),
        )
        .route(
            "/api/v1/suppliers/{id}",
            get(routes::suppliers::show)
                .put(routes::suppliers::update)
                .delete(routes::suppliers::destroy),
        )
        .route(
            "/api/v1/suppliers/{id}/payment",
            post(routes::suppliers::add_payment),
        )
        .route(
            "/api/v1/suppliers/ledger/{entry_id}",
            put(routes::suppliers::update_ledger_entry)
                .delete(routes::suppliers::delete_ledger_entry),
        )
        .route(
            "/api/v1/suppliers/{id}/pdf",
            get(routes::suppliers::ledger_pdf),
        )
        // Purchases & Purchase Invoices
        .route(
            "/api/v1/purchases",
            get(routes::purchases::list_purchases).post(routes::purchases::create_single),
        )
        .route(
            "/api/v1/purchases/bulk",
            post(routes::purchases::create_bulk),
        )
        .route(
            "/api/v1/purchase-invoices",
            get(routes::purchases::list_invoices),
        )
        .route(
            "/api/v1/purchase-invoices/{id}",
            get(routes::purchases::show_invoice).delete(routes::purchases::destroy_invoice),
        )
        // Expenses & Categories
        .route(
            "/api/v1/expense-categories",
            get(routes::expenses::list_categories).post(routes::expenses::create_category),
        )
        .route(
            "/api/v1/expense-categories/{id}",
            put(routes::expenses::update_category).delete(routes::expenses::delete_category),
        )
        .route(
            "/api/v1/expenses",
            get(routes::expenses::list_expenses).post(routes::expenses::create_expense),
        )
        .route(
            "/api/v1/expenses/{id}",
            put(routes::expenses::update_expense).delete(routes::expenses::delete_expense),
        )
        // Reports
        .route("/api/v1/reports/daily", get(routes::reports::daily))
        .route("/api/v1/reports/monthly", get(routes::reports::monthly))
        .route(
            "/api/v1/reports/products",
            get(routes::reports::top_products),
        )
        .route("/api/v1/reports/summary", get(routes::reports::summary))
        .route("/api/v1/reports/profit", get(routes::reports::profit))
        // Diagnostics, Metrics, Network & Logs
        .route(
            "/api/v1/health/diagnostics",
            get(routes::diagnostics::diagnostics),
        )
        .route("/api/v1/health/metrics", get(routes::diagnostics::metrics))
        .route(
            "/api/v1/admin/health/slow-queries",
            get(routes::diagnostics::slow_queries),
        )
        .route(
            "/api/v1/system/network-info",
            get(routes::diagnostics::network_info),
        )
        .route(
            "/api/v1/client-log",
            post(routes::diagnostics::store_client_log),
        )
        .route(
            "/api/v1/admin/client-logs",
            get(routes::diagnostics::list_client_logs),
        )
        .route(
            "/api/v1/admin/error-logs",
            get(routes::diagnostics::list_error_logs),
        )
        // Phase 8: Backup, QZ Signing, Updates, Telemetry & Fleet
        .route("/api/v1/backup", get(routes::backup::download_backup))
        .route("/api/v1/qz/cert", get(routes::backup::qz_cert))
        .route("/api/v1/qz/sign", post(routes::backup::qz_sign))
        // Built-in native POS Print Engine (Desktop + LAN clients)
        .route("/api/v1/printers", get(routes::printers::list))
        .route(
            "/api/v1/printers/print-bitmap",
            post(routes::printers::print_bitmap_route),
        )
        .route(
            "/api/v1/printers/print-pdf",
            post(routes::printers::print_pdf_route),
        )
        .route(
            "/api/v1/printers/cash-drawer",
            post(routes::printers::cash_drawer_route),
        )
        .route(
            "/api/v1/printers/test",
            post(routes::printers::test_page_route),
        )
        .route("/api/v1/updates/status", get(routes::updates::status))
        .route("/api/v1/updates/check", get(routes::updates::check))
        .route("/api/v1/updates/apply", post(routes::updates::apply_update))
        .route(
            "/api/v1/updates/rollback",
            post(routes::updates::rollback_update),
        )
        .route("/api/v1/updates/history", get(routes::updates::history))
        .route("/api/v1/updates/snapshots", get(routes::updates::snapshots))
        .route(
            "/api/v1/updates/channel",
            get(routes::updates::get_channel).post(routes::updates::set_channel),
        )
        .route(
            "/api/v1/updates/transition/preview",
            post(routes::updates::transition_preview),
        )
        .route(
            "/api/v1/updates/transition/apply",
            post(routes::updates::transition_apply),
        )
        .route(
            "/api/v1/updates/customer-status",
            get(routes::updates::customer_status),
        )
        .route(
            "/api/v1/updates/customer-result",
            post(routes::updates::customer_result),
        )
        .route(
            "/api/v1/telemetry/updates",
            post(routes::updates::store_telemetry),
        )
        .route(
            "/api/v1/admin/fleet/stats",
            get(routes::updates::fleet_stats),
        )
        .route(
            "/api/v1/admin/fleet/devices",
            get(routes::updates::fleet_devices),
        )
        .route(
            "/api/v1/admin/fleet/purge",
            post(routes::updates::fleet_purge),
        )
        .route(
            "/api/v1/admin/updates/recovery/diagnose",
            get(routes::updates::recovery_diagnose),
        )
        .route(
            "/api/v1/admin/updates/recovery/health-check",
            post(routes::updates::recovery_health_check),
        )
        .route(
            "/api/v1/admin/updates/recovery/execute",
            post(routes::updates::recovery_execute),
        )
        .route(
            "/api/v1/admin/updates/recovery/audit",
            get(routes::updates::recovery_audit),
        );

    if let Some(dir) = static_dir.filter(|p| p.exists()) {
        let index_file = dir.join("index.html");
        let serve = ServeDir::new(&dir).not_found_service(ServeFile::new(index_file));
        router = router.fallback_service(serve);
    }

    router
        .layer(axum_middleware::from_fn_with_state(
            state.clone(),
            middleware::csrf::csrf_middleware,
        ))
        .layer(axum_middleware::from_fn_with_state(
            state.clone(),
            middleware::error_log::error_log_middleware,
        ))
        .layer(axum_middleware::from_fn(
            middleware::headers::headers_middleware,
        ))
        .layer(CompressionLayer::new())
        .layer(cors)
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

/// Serves an existing Axum router on a bound TCP listener until the server exits.
pub async fn serve_router(listener: TcpListener, router: Router) -> std::io::Result<()> {
    axum::serve(listener, router).await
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
        assert_eq!(
            payload["data"]["channel"],
            detect_channel(APP_VERSION).as_str()
        );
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
        assert_eq!(payload["data"]["phase"], 9);
    }

    #[tokio::test]
    async fn cors_mirrors_origin_with_credentials() {
        let app = build_router(AppState::default());

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .header(axum::http::header::ORIGIN, "http://tauri.localhost")
                    .body(Body::empty())
                    .expect("build request"),
            )
            .await
            .expect("router response");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://tauri.localhost")
        );
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
                .and_then(|v| v.to_str().ok()),
            Some("true")
        );
    }
}
