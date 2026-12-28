use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{PERM_BRANCHES_CREATE, PERM_BRANCHES_UPDATE, PERM_BRANCHES_VIEW};
use pos_core::ApiResponse;
use pos_db::log_audit_in_tx;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::parse_opt_bool;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BranchRecord {
    pub id: i64,
    pub name: String,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct BranchPayload {
    pub name: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub is_active: Option<Value>,
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Vec<BranchRecord>>>, ApiError> {
    auth.require_permission(&state, PERM_BRANCHES_VIEW).await?;
    let pool = require_pool(&state)?;

    let branches: Vec<BranchRecord> = sqlx::query_as(
        "SELECT id, name, address, phone, is_active, created_at
         FROM branches
         ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("ok", branches)))
}

pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<BranchPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_BRANCHES_CREATE)
        .await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::validation(
            "اسم الفرع مطلوب",
            json!({ "name": ["Branch name must be 1..=100 characters"] }),
        ));
    }

    let is_active = parse_opt_bool(payload.is_active.as_ref(), "is_active")?.unwrap_or(true);
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO branches (name, address, phone, is_active)
         VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(&name)
    .bind(payload.address.as_deref())
    .bind(payload.phone.as_deref())
    .bind(is_active)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_branch",
        "branch",
        Some(id),
        None,
        Some(json!({ "name": name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Branch created", json!({ "id": id }))),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<BranchPayload>,
) -> Result<Json<ApiResponse<serde_json::Value>>, ApiError> {
    auth.require_permission(&state, PERM_BRANCHES_UPDATE)
        .await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::validation(
            "اسم الفرع مطلوب",
            json!({ "name": ["Branch name must be 1..=100 characters"] }),
        ));
    }

    let is_active = parse_opt_bool(payload.is_active.as_ref(), "is_active")?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let result = sqlx::query(
        "UPDATE branches
         SET name = $1,
             address = $2,
             phone = $3,
             is_active = COALESCE($4, is_active)
         WHERE id = $5",
    )
    .bind(&name)
    .bind(payload.address.as_deref())
    .bind(payload.phone.as_deref())
    .bind(is_active)
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    if result.rows_affected() == 0 {
        return Err(ApiError::not_found("الفرع غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_branch",
        "branch",
        Some(id),
        None,
        Some(json!({ "name": name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("Branch updated", json!(null))))
}
