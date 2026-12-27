use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::error::ApiError;
use crate::middleware::auth::extract_cookie;
use crate::state::AppState;

type HmacSha256 = Hmac<Sha256>;

const EXEMPT_PATHS: &[&str] = &[
    "/api/login",
    "/api/v1/login",
    "/api/csrf-cookie",
    "/api/v1/csrf-cookie",
];

/// Computes the HMAC-SHA256 hex signature of a CSRF cookie nonce.
pub fn sign_csrf_nonce(secret: &str, nonce: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(nonce.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Validates double-submit HMAC CSRF tokens on all state-mutating requests.
pub async fn csrf_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method();
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }

    let path = request.uri().path();
    if EXEMPT_PATHS.contains(&path) {
        return next.run(request).await;
    }

    let cookie_nonce = extract_cookie(request.headers(), "XSRF-TOKEN");
    let header_sig = request
        .headers()
        .get("x-xsrf-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (Some(nonce), Some(provided_sig)) = (cookie_nonce, header_sig) else {
        return ApiError::forbidden("رمز الحماية CSRF مفقود").into_response();
    };

    let expected_sig = sign_csrf_nonce(&state.config.csrf_secret, &nonce);
    let matches: bool = expected_sig
        .as_bytes()
        .ct_eq(provided_sig.to_ascii_lowercase().as_bytes())
        .into();

    if !matches {
        return ApiError::forbidden("رمز الحماية CSRF غير صالح").into_response();
    }

    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_csrf_nonce_deterministically() {
        let a = sign_csrf_nonce("secret-key", "nonce-123");
        let b = sign_csrf_nonce("secret-key", "nonce-123");
        let c = sign_csrf_nonce("other-key", "nonce-123");
        assert_eq!(a.len(), 64);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }
}
