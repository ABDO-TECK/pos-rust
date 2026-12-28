use std::sync::OnceLock;

use axum::extract::State;
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use cookie::time::Duration as CookieDuration;
use cookie::{Cookie, SameSite};
use pos_core::{hash_password, is_legacy_bcrypt_hash, verify_password, ApiResponse};
use pos_db::{
    create_access_token, create_refresh_token, delete_access_token, find_user_by_id,
    find_user_for_login, generate_random_hex, revoke_refresh_token, rotate_refresh_token,
    AuthenticatedUser, RefreshRotation,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::ApiError;
use crate::middleware::auth::{extract_client_ip, extract_cookie, require_pool, AuthContext};
use crate::middleware::csrf::{is_trusted_tauri_desktop_origin, sign_csrf_nonce};
use crate::state::AppState;

/// Authenticated user JSON contract matching the React frontend (`auth.d.ts`).
#[derive(Debug, Clone, Serialize)]
pub struct ApiUser {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: String,
    pub branch_id: i64,
    pub force_password_change: u8,
}

impl From<AuthenticatedUser> for ApiUser {
    fn from(u: AuthenticatedUser) -> Self {
        Self {
            id: u.id,
            name: u.name,
            email: u.email,
            role: u.role,
            branch_id: u.branch_id,
            force_password_change: u8::from(u.force_password_change),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct LoginPayload {
    pub email: Option<String>,
    pub password: Option<String>,
}

fn dummy_password_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        hash_password("dummy-timing-guard-password-000").expect("dummy argon2 hash")
    })
}

fn build_cookie(
    name: &'static str,
    value: String,
    path: &'static str,
    http_only: bool,
    secure: bool,
    max_age_secs: i64,
) -> Cookie<'static> {
    Cookie::build((name, value))
        .path(path)
        .http_only(http_only)
        .secure(secure)
        .same_site(SameSite::Lax)
        .max_age(CookieDuration::seconds(max_age_secs))
        .build()
}

fn append_cookie(headers: &mut HeaderMap, cookie: Cookie<'static>) {
    if let Ok(value) = HeaderValue::from_str(&cookie.to_string()) {
        headers.append(SET_COOKIE, value);
    }
}

pub fn append_clear_auth_cookies(headers: &mut HeaderMap, secure: bool) {
    append_cookie(
        headers,
        build_cookie("pos_token", String::new(), "/", true, secure, 0),
    );
    append_cookie(
        headers,
        build_cookie(
            "pos_refresh_token",
            String::new(),
            "/api/v1/refresh",
            true,
            secure,
            0,
        ),
    );
}

pub async fn csrf_cookie(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if state.config.rate_limit_enabled {
        let ip = extract_client_ip(&headers);
        if let Err(retry) = state.rate_limiter.check("csrf_cookie", &ip, 60, 60) {
            return ApiError::rate_limited(retry).into_response();
        }
    }

    let nonce = generate_random_hex(32);
    let signature = sign_csrf_nonce(&state.config.csrf_secret, &nonce);
    let mut data = json!({ "csrf_token": signature });
    if is_trusted_tauri_desktop_origin(&headers) {
        if let Some(obj) = data.as_object_mut() {
            obj.insert("csrf_nonce".to_string(), json!(nonce));
        }
    }
    let mut response = (
        StatusCode::OK,
        Json(ApiResponse::success("CSRF cookie set", data)),
    )
        .into_response();

    append_cookie(
        response.headers_mut(),
        build_cookie(
            "XSRF-TOKEN",
            nonce,
            "/",
            false,
            state.config.secure_cookies,
            state.config.token_lifetime_secs,
        ),
    );
    response
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginPayload>,
) -> Result<Response, ApiError> {
    if state.config.rate_limit_enabled {
        let ip = extract_client_ip(&headers);
        if let Err(retry) = state.rate_limiter.check("login", &ip, 5, 60) {
            return Err(ApiError::rate_limited(retry));
        }
    }

    let email = payload.email.unwrap_or_default().trim().to_string();
    let password = payload.password.unwrap_or_default();
    if email.is_empty() || password.is_empty() {
        return Err(ApiError::validation(
            "البريد الإلكتروني وكلمة المرور مطلوبان",
            json!({ "email": ["Required"], "password": ["Required"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let found = find_user_for_login(pool, &email).await?;
    let (user_opt, hash_ref) = match &found {
        Some((user, hash)) => (Some(user), hash.as_str()),
        None => (None, dummy_password_hash()),
    };

    let password_valid = verify_password(&password, hash_ref);
    let Some(user) = user_opt else {
        return Err(ApiError::unauthorized(
            "البريد الإلكتروني أو كلمة المرور غير صحيحة",
        ));
    };
    if !password_valid {
        return Err(ApiError::unauthorized(
            "البريد الإلكتروني أو كلمة المرور غير صحيحة",
        ));
    }

    // Transparently upgrade restored legacy PHP bcrypt ($2y$) hashes to Argon2id on login.
    if is_legacy_bcrypt_hash(hash_ref) {
        if let Ok(upgraded_hash) = hash_password(&password) {
            if let Err(err) = sqlx::query("UPDATE users SET password = $1 WHERE id = $2")
                .bind(upgraded_hash)
                .bind(user.id)
                .execute(pool)
                .await
            {
                tracing::warn!(user_id = user.id, "Failed to upgrade bcrypt hash: {err}");
            }
        }
    }

    let access_token = create_access_token(pool, user.id, state.config.token_lifetime_secs).await?;
    let refresh_token =
        create_refresh_token(pool, user.id, state.config.refresh_token_lifetime_secs).await?;

    let api_user = ApiUser::from(user.clone());
    let mut data = json!({ "user": api_user });
    if is_trusted_tauri_desktop_origin(&headers) {
        if let Some(obj) = data.as_object_mut() {
            obj.insert("access_token".to_string(), json!(access_token));
            obj.insert("refresh_token".to_string(), json!(refresh_token));
        }
    }
    let mut response = (
        StatusCode::OK,
        Json(ApiResponse::success("Login successful", data)),
    )
        .into_response();

    append_cookie(
        response.headers_mut(),
        build_cookie(
            "pos_token",
            access_token,
            "/",
            true,
            state.config.secure_cookies,
            state.config.token_lifetime_secs,
        ),
    );
    append_cookie(
        response.headers_mut(),
        build_cookie(
            "pos_refresh_token",
            refresh_token,
            "/api/v1/refresh",
            true,
            state.config.secure_cookies,
            state.config.refresh_token_lifetime_secs,
        ),
    );
    Ok(response)
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    let pool = require_pool(&state)?;
    delete_access_token(pool, &auth.access_token).await?;
    let refresh_token = extract_cookie(&headers, "pos_refresh_token").or_else(|| {
        if is_trusted_tauri_desktop_origin(&headers) {
            headers
                .get("x-pos-refresh-token")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        }
    });
    if let Some(token) = refresh_token {
        revoke_refresh_token(pool, &token).await?;
    }

    let mut response = (
        StatusCode::OK,
        Json(ApiResponse::success("Logged out successfully", json!(null))),
    )
        .into_response();
    append_clear_auth_cookies(response.headers_mut(), state.config.secure_cookies);
    Ok(response)
}

pub async fn me(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<ApiUser>>, ApiError> {
    let pool = require_pool(&state)?;
    let user = find_user_by_id(pool, auth.user.id)
        .await?
        .ok_or_else(|| ApiError::unauthorized("المستخدم غير موجود أو معطّل"))?;
    Ok(Json(ApiResponse::success("ok", ApiUser::from(user))))
}

pub async fn refresh(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if state.config.rate_limit_enabled {
        let ip = extract_client_ip(&headers);
        if let Err(retry) = state.rate_limiter.check("refresh", &ip, 10, 60) {
            return ApiError::rate_limited(retry).into_response();
        }
    }

    let pool = match require_pool(&state) {
        Ok(p) => p,
        Err(err) => return err.into_response(),
    };
    let Some(refresh_token) = extract_cookie(&headers, "pos_refresh_token").or_else(|| {
        if is_trusted_tauri_desktop_origin(&headers) {
            headers
                .get("x-pos-refresh-token")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        }
    }) else {
        return ApiError::unauthorized("No refresh token").into_response();
    };

    let rotation = match rotate_refresh_token(
        pool,
        &refresh_token,
        state.config.token_lifetime_secs,
        state.config.refresh_token_lifetime_secs,
    )
    .await
    {
        Ok(r) => r,
        Err(err) => return ApiError::from(err).into_response(),
    };

    match rotation {
        RefreshRotation::Ok {
            user,
            access_token,
            refresh_token,
        } => {
            let mut data = json!({ "user": ApiUser::from(user) });
            if is_trusted_tauri_desktop_origin(&headers) {
                if let Some(obj) = data.as_object_mut() {
                    obj.insert("access_token".to_string(), json!(access_token));
                    obj.insert("refresh_token".to_string(), json!(refresh_token));
                }
            }
            let mut response = (
                StatusCode::OK,
                Json(ApiResponse::success("Token refreshed", data)),
            )
                .into_response();
            append_cookie(
                response.headers_mut(),
                build_cookie(
                    "pos_token",
                    access_token,
                    "/",
                    true,
                    state.config.secure_cookies,
                    state.config.token_lifetime_secs,
                ),
            );
            append_cookie(
                response.headers_mut(),
                build_cookie(
                    "pos_refresh_token",
                    refresh_token,
                    "/api/v1/refresh",
                    true,
                    state.config.secure_cookies,
                    state.config.refresh_token_lifetime_secs,
                ),
            );
            response
        }
        RefreshRotation::Reused { user_id } => {
            tracing::warn!(
                user_id,
                "Refresh token reuse detected; token family and sessions revoked"
            );
            let mut response = ApiError::unauthorized("Invalid refresh token").into_response();
            append_clear_auth_cookies(response.headers_mut(), state.config.secure_cookies);
            response
        }
        RefreshRotation::Invalid => {
            let mut response = ApiError::unauthorized("Invalid refresh token").into_response();
            append_clear_auth_cookies(response.headers_mut(), state.config.secure_cookies);
            response
        }
    }
}
