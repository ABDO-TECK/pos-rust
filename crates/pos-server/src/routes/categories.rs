use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{
    PERM_PRODUCTS_CREATE, PERM_PRODUCTS_DELETE, PERM_PRODUCTS_UPDATE, PERM_PRODUCTS_VIEW,
};
use pos_core::{ApiResponse, AppError};
use pos_db::log_audit_in_tx;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct CategoryRecord {
    pub id: i64,
    pub name: String,
    pub products_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ListCategoriesQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CategoryPayload {
    pub name: Option<String>,
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListCategoriesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let pool = require_pool(&state)?;

    if query.page.is_some() || query.limit.is_some() {
        let page = query.page.unwrap_or(1).clamp(1, 1000);
        let per_page = query.limit.unwrap_or(50).clamp(1, 100);
        let offset = (page - 1) * per_page;

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
            .fetch_one(pool)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let rows: Vec<CategoryRecord> = sqlx::query_as(
            "SELECT c.id, c.name, c.created_at,
                    COUNT(p.id) AS products_count
             FROM categories c
             LEFT JOIN products p
               ON p.category_id = c.id
              AND p.branch_id = $1
              AND p.deleted_at IS NULL
              AND p.parent_product_id IS NULL
             GROUP BY c.id
             ORDER BY c.name ASC, c.id ASC
             LIMIT $2 OFFSET $3",
        )
        .bind(auth.user.branch_id)
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let last_page = if total == 0 {
            1
        } else {
            (total + per_page - 1) / per_page
        };

        return Ok(Json(json!({
            "status": "success",
            "message": "ok",
            "data": rows,
            "pagination": {
                "page": page,
                "per_page": per_page,
                "limit": per_page,
                "total": total,
                "last_page": last_page,
                "pages": last_page,
            }
        })));
    }

    let rows: Vec<CategoryRecord> = sqlx::query_as(
        "SELECT c.id, c.name, c.created_at,
                COUNT(p.id) AS products_count
         FROM categories c
         LEFT JOIN products p
           ON p.category_id = c.id
          AND p.branch_id = $1
          AND p.deleted_at IS NULL
          AND p.parent_product_id IS NULL
         GROUP BY c.id
         ORDER BY c.name ASC, c.id ASC",
    )
    .bind(auth.user.branch_id)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(json!({
        "status": "success",
        "message": "ok",
        "data": rows,
    })))
}

pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<CategoryPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_CREATE)
        .await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::validation(
            "اسم القسم مطلوب (1 إلى 100 حرف)",
            json!({ "name": ["Category name must be 1..=100 characters"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let created: CategoryRecord = sqlx::query_as(
        "INSERT INTO categories (name)
         VALUES ($1)
         RETURNING id, name, 0::bigint AS products_count, created_at",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_category",
        "category",
        Some(created.id),
        None,
        Some(json!({ "name": created.name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("تم إضافة القسم بنجاح", created)),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<CategoryPayload>,
) -> Result<Json<ApiResponse<CategoryRecord>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_UPDATE)
        .await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::validation(
            "اسم القسم مطلوب (1 إلى 100 حرف)",
            json!({ "name": ["Category name must be 1..=100 characters"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let updated: Option<CategoryRecord> = sqlx::query_as(
        "UPDATE categories
         SET name = $1
         WHERE id = $2
         RETURNING id, name,
             (SELECT COUNT(*) FROM products p
              WHERE p.category_id = categories.id
                AND p.branch_id = $3
                AND p.deleted_at IS NULL
                AND p.parent_product_id IS NULL) AS products_count,
             created_at",
    )
    .bind(&name)
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(updated) = updated else {
        return Err(ApiError::not_found("القسم غير موجود"));
    };

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_category",
        "category",
        Some(id),
        None,
        Some(json!({ "name": updated.name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("تم تحديث القسم بنجاح", updated)))
}

pub async fn destroy(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_DELETE)
        .await?;

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let deleted = sqlx::query("DELETE FROM categories WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::not_found("القسم غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_category",
        "category",
        Some(id),
        None,
        None,
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "تم حذف القسم بنجاح",
        json!(null),
    )))
}
