use axum::extract::{Request, State};
use axum::http::header::ORIGIN;
use axum::http::{HeaderMap, Method};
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

/// Returns `true` ONLY for exact trusted Tauri desktop webview origins.
/// Browser and LAN origins MUST remain strictly cookie-based.
pub fn is_trusted_tauri_desktop_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    matches!(
        origin.trim().to_ascii_lowercase().as_str(),
        "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost"
    )
}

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

    let cookie_nonce = extract_cookie(request.headers(), "XSRF-TOKEN").or_else(|| {
        if is_trusted_tauri_desktop_origin(request.headers()) {
            request
                .headers()
                .get("x-xsrf-nonce")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        }
    });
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

    #[test]
    fn trusts_only_exact_tauri_desktop_origins() {
        for allowed in [
            "http://tauri.localhost",
            "https://tauri.localhost",
            "tauri://localhost",
            "HTTP://TAURI.LOCALHOST",
        ] {
            let mut h = HeaderMap::new();
            h.insert(ORIGIN, allowed.parse().expect("header"));
            assert!(
                is_trusted_tauri_desktop_origin(&h),
                "should trust {allowed}"
            );
        }

        let empty = HeaderMap::new();
        assert!(!is_trusted_tauri_desktop_origin(&empty));

        for denied in [
            "http://tauri.localhost.evil.com",
            "https://evil.example",
            "http://localhost:5173",
            "http://127.0.0.1:8000",
        ] {
            let mut h = HeaderMap::new();
            h.insert(ORIGIN, denied.parse().expect("header"));
            assert!(!is_trusted_tauri_desktop_origin(&h), "must deny {denied}");
        }
    }
}
