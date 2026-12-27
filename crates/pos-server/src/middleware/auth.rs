use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method};
use pos_db::{authenticate_access_token, role_has_permission, AuthenticatedUser, PgPool};
use serde_json::json;

use crate::error::ApiError;
use crate::state::AppState;

/// Extracts a named cookie value from the HTTP `Cookie` header.
pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for raw in headers.get_all(COOKIE) {
        let Ok(header_str) = raw.to_str() else {
            continue;
        };
        for part in header_str.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == name {
                    let value = v.trim();
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Extracts the opaque access token from `pos_token` cookie or `Authorization: Bearer`.
pub fn extract_access_token(headers: &HeaderMap) -> Option<String> {
    if let Some(cookie_token) = extract_cookie(headers, "pos_token") {
        return Some(cookie_token);
    }
    let auth_header = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let bearer = auth_header.strip_prefix("Bearer ")?.trim();
    if bearer.is_empty() {
        None
    } else {
        Some(bearer.to_string())
    }
}

/// Extracts a client identifier for rate limiting (falls back to `local`).
pub fn extract_client_ip(headers: &HeaderMap) -> String {
    if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = forwarded.split(',').next() {
            let trimmed = first.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if let Some(real_ip) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        let trimmed = real_ip.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "local".to_string()
}

fn is_allowed_during_forced_password_change(method: &Method, path: &str, user_id: i64) -> bool {
    if *method == Method::POST && matches!(path, "/api/logout" | "/api/v1/logout") {
        return true;
    }
    if *method == Method::PUT {
        let self_v1 = format!("/api/v1/users/{user_id}");
        let self_plain = format!("/api/users/{user_id}");
        return path == self_v1 || path == self_plain;
    }
    false
}

/// Verified authenticated request context extracted from access token.
#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user: AuthenticatedUser,
    pub access_token: String,
    pub client_ip: String,
}

impl AuthContext {
    pub fn client_ip(&self) -> &str {
        &self.client_ip
    }

    pub async fn has_permission(
        &self,
        state: &AppState,
        permission: &str,
    ) -> Result<bool, ApiError> {
        if self.user.role == "admin" {
            return Ok(true);
        }
        if let Some(allowed) = state.perm_cache.get(&self.user.role, permission) {
            return Ok(allowed);
        }

        let pool = require_pool(state)?;
        let allowed = role_has_permission(pool, &self.user.role, permission).await?;
        state.perm_cache.set(&self.user.role, permission, allowed);
        Ok(allowed)
    }

    pub async fn require_permission(
        &self,
        state: &AppState,
        permission: &str,
    ) -> Result<(), ApiError> {
        if self.has_permission(state, permission).await? {
            Ok(())
        } else {
            Err(ApiError::forbidden("ليست لديك صلاحية لتنفيذ هذا الإجراء"))
        }
    }
}

pub fn require_pool(state: &AppState) -> Result<&PgPool, ApiError> {
    state
        .db
        .as_ref()
        .ok_or_else(|| ApiError::service_unavailable("قاعدة البيانات غير متاحة"))
}

impl FromRequestParts<AppState> for AuthContext {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let pool = require_pool(state)?;
        let token = extract_access_token(&parts.headers)
            .ok_or_else(|| ApiError::unauthorized("يرجى تسجيل الدخول"))?;

        let user = authenticate_access_token(pool, &token)
            .await?
            .ok_or_else(|| ApiError::unauthorized("انتهت الجلسة أو التوكن غير صالح"))?;

        let path = parts.uri.path();
        if user.force_password_change
            && !is_allowed_during_forced_password_change(&parts.method, path, user.id)
        {
            return Err(
                ApiError::forbidden("يجب تغيير كلمة المرور قبل المتابعة").with_errors(json!({
                    "force_password_change": true
                })),
            );
        }

        let client_ip = extract_client_ip(&parts.headers);
        Ok(Self {
            user,
            access_token: token,
            client_ip,
        })
    }
}
