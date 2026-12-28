use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::PERM_USERS_MANAGE;
use pos_core::{hash_password, validate_strong_password, verify_password, ApiResponse};
use pos_db::{log_audit_in_tx, revoke_all_user_sessions_in_tx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::auth::append_clear_auth_cookies;
use crate::routes::parse_opt_bool;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct UserRecord {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: String,
    pub is_active: bool,
    pub force_password_change: bool,
    pub branch_id: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct UserWithPasswordRow {
    name: String,
    email: String,
    password: String,
    role: String,
    is_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct ListUsersQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserPayload {
    pub name: Option<String>,
    pub email: Option<String>,
    pub password: Option<String>,
    pub role: Option<String>,
    pub is_active: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserPayload {
    pub name: Option<String>,
    pub email: Option<String>,
    pub password: Option<String>,
    pub current_password: Option<String>,
    pub role: Option<String>,
    pub is_active: Option<Value>,
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_USERS_MANAGE).await?;
    let pool = require_pool(&state)?;

    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let per_page = query.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE branch_id = $1")
        .bind(auth.user.branch_id)
        .fetch_one(pool)
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let users: Vec<UserRecord> = sqlx::query_as(
        "SELECT id, name, email, role, is_active, force_password_change, branch_id, created_at
         FROM users
         WHERE branch_id = $1
         ORDER BY id DESC
         LIMIT $2 OFFSET $3",
    )
    .bind(auth.user.branch_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let last_page = if total == 0 {
        1
    } else {
        (total + per_page - 1) / per_page
    };

    Ok(Json(json!({
        "status": "success",
        "message": "ok",
        "data": users,
        "pagination": {
            "page": page,
            "per_page": per_page,
            "limit": per_page,
            "total": total,
            "last_page": last_page,
            "pages": last_page,
        }
    })))
}

pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<CreateUserPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_USERS_MANAGE).await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    let email = payload
        .email
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let password = payload.password.unwrap_or_default();
    let role = payload
        .role
        .unwrap_or_else(|| "cashier".to_string())
        .trim()
        .to_ascii_lowercase();

    if name.is_empty() || name.len() > 150 {
        return Err(ApiError::validation(
            "الاسم مطلوب",
            json!({ "name": ["Name must be 1..=150 characters"] }),
        ));
    }
    if email.is_empty() || email.len() > 150 || !email.contains('@') {
        return Err(ApiError::validation(
            "البريد الإلكتروني غير صالح",
            json!({ "email": ["Invalid email address"] }),
        ));
    }
    if !matches!(role.as_str(), "admin" | "cashier") {
        return Err(ApiError::validation(
            "الدور غير صالح",
            json!({ "role": ["Role must be admin or cashier"] }),
        ));
    }
    if let Err(msg) = validate_strong_password(&password) {
        return Err(ApiError::validation(
            "كلمة المرور ضعيفة",
            json!({ "password": [msg] }),
        ));
    }

    let pool = require_pool(&state)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(email) = $1)")
            .bind(&email)
            .fetch_one(pool)
            .await
            .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    if exists {
        return Err(ApiError::validation(
            "البريد الإلكتروني مستخدم بالفعل",
            json!({ "email": ["Email already exists"] }),
        ));
    }

    let is_active = parse_opt_bool(payload.is_active.as_ref(), "is_active")?.unwrap_or(true);
    let password_hash = hash_password(&password)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let created: UserRecord = sqlx::query_as(
        "INSERT INTO users (name, email, password, role, is_active, force_password_change, branch_id)
         VALUES ($1, $2, $3, $4, $5, TRUE, $6)
         RETURNING id, name, email, role, is_active, force_password_change, branch_id, created_at",
    )
    .bind(&name)
    .bind(&email)
    .bind(password_hash)
    .bind(&role)
    .bind(is_active)
    .bind(auth.user.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_user",
        "user",
        Some(created.id),
        None,
        Some(json!({ "name": created.name, "email": created.email, "role": created.role })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("تم إنشاء المستخدم بنجاح", created)),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateUserPayload>,
) -> Result<Response, ApiError> {
    let is_self = id == auth.user.id;
    let is_admin = auth.user.role == "admin";
    if !is_admin && !is_self {
        tracing::warn!(
            actor_id = auth.user.id,
            target_id = id,
            "Unauthorized user update attempt"
        );
        return Err(ApiError::forbidden("غير مصرح بتعديل هذا المستخدم"));
    }

    let pool = require_pool(&state)?;
    let target: Option<UserWithPasswordRow> = sqlx::query_as(
        "SELECT name, email, password, role, is_active
         FROM users
         WHERE id = $1 AND branch_id = $2
         LIMIT 1",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let Some(target) = target else {
        return Err(ApiError::not_found("المستخدم غير موجود"));
    };

    let new_password = payload.password.filter(|p| !p.is_empty());
    let password_changed = new_password.is_some();

    if let Some(ref pw) = new_password {
        if is_self {
            let current = payload.current_password.unwrap_or_default();
            if current.is_empty() {
                return Err(ApiError::validation(
                    "كلمة المرور الحالية مطلوبة",
                    json!({ "current_password": ["Current password is required"] }),
                ));
            }
            if !verify_password(&current, &target.password) {
                return Err(ApiError::validation(
                    "كلمة المرور الحالية غير صحيحة",
                    json!({ "current_password": ["Current password is incorrect"] }),
                ));
            }
        }
        if let Err(msg) = validate_strong_password(pw) {
            return Err(ApiError::validation(
                "كلمة المرور ضعيفة",
                json!({ "password": [msg] }),
            ));
        }
    }

    let next_name = payload
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(target.name);
    let next_email = if is_admin {
        payload
            .email
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or(target.email)
    } else {
        target.email
    };
    let next_role = if is_admin {
        let candidate = payload
            .role
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or(target.role);
        if !matches!(candidate.as_str(), "admin" | "cashier") {
            return Err(ApiError::validation(
                "الدور غير صالح",
                json!({ "role": ["Role must be admin or cashier"] }),
            ));
        }
        candidate
    } else {
        target.role
    };
    let next_active = if is_admin {
        parse_opt_bool(payload.is_active.as_ref(), "is_active")?.unwrap_or(target.is_active)
    } else {
        target.is_active
    };

    let next_hash = match new_password {
        Some(pw) => Some(hash_password(&pw)?),
        None => None,
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let updated: UserRecord = if let Some(hash) = next_hash {
        sqlx::query_as(
            "UPDATE users
             SET name = $1, email = $2, role = $3, is_active = $4,
                 password = $5, force_password_change = FALSE
             WHERE id = $6 AND branch_id = $7
             RETURNING id, name, email, role, is_active, force_password_change,
                       branch_id, created_at",
        )
        .bind(&next_name)
        .bind(&next_email)
        .bind(&next_role)
        .bind(next_active)
        .bind(hash)
        .bind(id)
        .bind(auth.user.branch_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?
    } else {
        sqlx::query_as(
            "UPDATE users
             SET name = $1, email = $2, role = $3, is_active = $4
             WHERE id = $5 AND branch_id = $6
             RETURNING id, name, email, role, is_active, force_password_change,
                       branch_id, created_at",
        )
        .bind(&next_name)
        .bind(&next_email)
        .bind(&next_role)
        .bind(next_active)
        .bind(id)
        .bind(auth.user.branch_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?
    };

    if password_changed || !next_active {
        revoke_all_user_sessions_in_tx(&mut tx, id).await?;
    }

    let action = if is_self {
        "update_own_profile"
    } else {
        "update_user"
    };
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        action,
        "user",
        Some(id),
        None,
        Some(json!({
            "name": updated.name,
            "email": updated.email,
            "role": updated.role,
            "is_active": updated.is_active,
        })),
        Some(auth.client_ip()),
    )
    .await?;

    if password_changed {
        let pw_action = if is_self {
            "password_changed_sessions_revoked"
        } else {
            "admin_password_reset_sessions_revoked"
        };
        log_audit_in_tx(
            &mut tx,
            Some(auth.user.id),
            pw_action,
            "user",
            Some(id),
            None,
            Some(json!({ "sessions_revoked": true })),
            Some(auth.client_ip()),
        )
        .await?;
    }

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    state.perm_cache.clear();

    let mut body = json!({
        "status": "success",
        "message": "تم تحديث المستخدم بنجاح",
        "data": updated,
    });
    if password_changed {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("sessions_revoked".to_string(), json!(true));
            obj.insert("requires_reauthentication".to_string(), json!(is_self));
        }
    }

    let mut response = (StatusCode::OK, Json(body)).into_response();
    if password_changed && is_self {
        append_clear_auth_cookies(response.headers_mut(), state.config.secure_cookies);
    }
    Ok(response)
}

pub async fn destroy(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_USERS_MANAGE).await?;
    if id == auth.user.id {
        return Err(ApiError::bad_request("لا يمكنك حذف حسابك الحالي"));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let updated =
        sqlx::query("UPDATE users SET is_active = FALSE WHERE id = $1 AND branch_id = $2")
            .bind(id)
            .bind(auth.user.branch_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("المستخدم غير موجود"));
    }

    revoke_all_user_sessions_in_tx(&mut tx, id).await?;
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "deactivate_user",
        "user",
        Some(id),
        None,
        None,
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    state.perm_cache.clear();
    Ok(Json(ApiResponse::success(
        "تم تعطيل المستخدم بنجاح",
        json!(null),
    )))
}
