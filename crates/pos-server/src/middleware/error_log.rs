use axum::body::Body;
use axum::extract::State;
use axum::http::Request;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;

use crate::state::AppState;

/// Records real server-side API 4xx/5xx responses into the bounded in-memory `LogStore`
/// so administrators can inspect live errors and events inside the Settings Error Log viewer.
pub async fn error_log_middleware(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let response = next.run(req).await;
    let status = response.status();

    if path.starts_with("/api/") {
        if status.is_server_error() {
            state.log_store.push(
                "server",
                "error",
                &format!("خطأ خادم ({}) في {} {}", status.as_u16(), method, path),
                json!({
                    "status": status.as_u16(),
                    "method": method,
                    "path": path,
                }),
            );
        } else if status.is_client_error() {
            let is_routine_auth_probe = status.as_u16() == 401 && path.ends_with("/user");
            let is_log_endpoint = path.ends_with("/client-log");
            if !is_routine_auth_probe && !is_log_endpoint {
                state.log_store.push(
                    "server",
                    "warning",
                    &format!(
                        "تعذر تنفيذ الطلب ({}) في {} {}",
                        status.as_u16(),
                        method,
                        path
                    ),
                    json!({
                        "status": status.as_u16(),
                        "method": method,
                        "path": path,
                    }),
                );
            }
        }
    }

    response
}
