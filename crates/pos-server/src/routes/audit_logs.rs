use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::PERM_AUDIT_VIEW;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct AuditLogQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub action: Option<String>,
    pub entity_type: Option<String>,
    pub user_id: Option<i64>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AuditLogRecord {
    pub id: i64,
    pub user_id: Option<i64>,
    pub user_name: Option<String>,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<i64>,
    pub old_value: Option<Value>,
    pub new_value: Option<Value>,
    pub ip_address: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<AuditLogQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_AUDIT_VIEW).await?;
    let pool = require_pool(&state)?;

    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(50).clamp(10, 100);
    let offset = (page - 1) * per_page;

    let action = query.action.filter(|s| !s.trim().is_empty());
    let entity_type = query.entity_type.filter(|s| !s.trim().is_empty());
    let from_ts = query
        .from
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("{} 00:00:00+00", s.trim()));
    let to_ts = query
        .to
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("{} 23:59:59+00", s.trim()));

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM audit_logs al
         WHERE ($1::text IS NULL OR al.action = $1)
           AND ($2::text IS NULL OR al.entity_type = $2)
           AND ($3::bigint IS NULL OR al.user_id = $3)
           AND ($4::text IS NULL OR al.created_at >= $4::timestamptz)
           AND ($5::text IS NULL OR al.created_at <= $5::timestamptz)",
    )
    .bind(&action)
    .bind(&entity_type)
    .bind(query.user_id)
    .bind(&from_ts)
    .bind(&to_ts)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let rows: Vec<AuditLogRecord> = sqlx::query_as(
        "SELECT al.id, al.user_id, u.name AS user_name, al.action, al.entity_type,
                al.entity_id, al.old_value, al.new_value, al.ip_address, al.created_at
         FROM audit_logs al
         LEFT JOIN users u ON u.id = al.user_id
         WHERE ($1::text IS NULL OR al.action = $1)
           AND ($2::text IS NULL OR al.entity_type = $2)
           AND ($3::bigint IS NULL OR al.user_id = $3)
           AND ($4::text IS NULL OR al.created_at >= $4::timestamptz)
           AND ($5::text IS NULL OR al.created_at <= $5::timestamptz)
         ORDER BY al.created_at DESC, al.id DESC
         LIMIT $6 OFFSET $7",
    )
    .bind(&action)
    .bind(&entity_type)
    .bind(query.user_id)
    .bind(&from_ts)
    .bind(&to_ts)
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
        "message": "success",
        "data": rows,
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
