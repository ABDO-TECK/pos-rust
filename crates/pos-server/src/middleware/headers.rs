use std::time::Instant;

use axum::extract::Request;
use axum::http::header::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use uuid::Uuid;

const API_VERSION_HEADER: HeaderName = HeaderName::from_static("x-api-version");
const API_VERSION_VALUE: HeaderValue = HeaderValue::from_static("v1");
const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");
const SERVER_TIMING_HEADER: HeaderName = HeaderName::from_static("server-timing");
const NOSNIFF_HEADER: HeaderName = HeaderName::from_static("x-content-type-options");
const NOSNIFF_VALUE: HeaderValue = HeaderValue::from_static("nosniff");
const FRAME_OPTIONS_HEADER: HeaderName = HeaderName::from_static("x-frame-options");
const FRAME_OPTIONS_VALUE: HeaderValue = HeaderValue::from_static("DENY");
const REFERRER_HEADER: HeaderName = HeaderName::from_static("referrer-policy");
const REFERRER_VALUE: HeaderValue = HeaderValue::from_static("strict-origin-when-cross-origin");

/// Emits API version, request correlation ID, server timing, and security headers.
pub async fn headers_middleware(request: Request, next: Next) -> Response {
    let start = Instant::now();
    let incoming_id = request
        .headers()
        .get(&REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_string);
    let request_id = incoming_id.unwrap_or_else(|| Uuid::new_v4().to_string());

    let mut response = next.run(request).await;
    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
    let headers = response.headers_mut();

    headers.insert(API_VERSION_HEADER, API_VERSION_VALUE);
    headers.insert(NOSNIFF_HEADER, NOSNIFF_VALUE);
    headers.insert(FRAME_OPTIONS_HEADER, FRAME_OPTIONS_VALUE);
    headers.insert(REFERRER_HEADER, REFERRER_VALUE);

    if let Ok(val) = HeaderValue::from_str(&request_id) {
        headers.insert(REQUEST_ID_HEADER, val);
    }
    if let Ok(val) = HeaderValue::from_str(&format!("app;dur={duration_ms:.2}")) {
        headers.insert(SERVER_TIMING_HEADER, val);
    }

    response
}
