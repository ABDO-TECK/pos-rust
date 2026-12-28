use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::Json;
use pos_core::permissions::{PERM_INVENTORY_ADJUST, PERM_INVENTORY_VIEW};
use pos_core::{ApiResponse, AppError};
use pos_db::log_audit_in_tx;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::products::{enrich_products, fetch_enriched_product, ProductRecord, ProductRow};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct InventoryQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
    pub search: Option<String>,
    pub category_id: Option<i64>,
    /// Optional stock status filter: `all`, `low`, `low_only`, `out`, `healthy`.
    pub stock_status: Option<String>,
    /// Optional sort key: `id_desc` (default), `qty_asc`, `qty_desc`, `name_asc`.
    pub sort: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LowStockQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AdjustInventoryPayload {
    #[serde(rename = "type")]
    pub adjust_type: Option<String>,
    pub quantity: Option<Value>,
}

#[derive(Debug, sqlx::FromRow)]
struct InventorySummaryRow {
    total_products: i64,
    low_stock_count: i64,
    out_of_stock_count: i64,
    negative_stock_count: i64,
    total_units: Decimal,
    inventory_value: Decimal,
}

fn parse_quantity(val: Option<&Value>) -> Result<Decimal, ApiError> {
    let raw = match val {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.trim().to_string(),
        _ => {
            return Err(ApiError::validation(
                "الكمية مطلوبة",
                json!({ "quantity": ["Quantity is required"] }),
            ))
        }
    };
    let parsed = Decimal::from_str(&raw).map_err(|_| {
        ApiError::validation(
            "الكمية غير صالحة",
            json!({ "quantity": ["Invalid numeric quantity"] }),
        )
    })?;
    if parsed < Decimal::ZERO {
        return Err(ApiError::bad_request("الكمية لا يمكن أن تكون سالبة"));
    }
    Ok(parsed)
}

fn normalize_stock_status(raw: Option<&str>) -> &'static str {
    match raw
        .map(str::trim)
        .unwrap_or("all")
        .to_ascii_lowercase()
        .as_str()
    {
        "low" => "low",
        "low_only" => "low_only",
        "out" => "out",
        "healthy" => "healthy",
        _ => "all",
    }
}

fn stock_order_clause(sort: Option<&str>) -> &'static str {
    match sort
        .map(str::trim)
        .unwrap_or("id_desc")
        .to_ascii_lowercase()
        .as_str()
    {
        "qty_asc" => "ORDER BY p.quantity ASC, p.id ASC",
        "qty_desc" => "ORDER BY p.quantity DESC, p.id DESC",
        "name_asc" => "ORDER BY p.name ASC, p.id ASC",
        _ => "ORDER BY p.id DESC",
    }
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<InventoryQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_INVENTORY_VIEW).await?;
    let pool = require_pool(&state)?;

    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let per_page = query.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * per_page;
    let search = query
        .search
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let search_like = search.as_ref().map(|s| format!("%{s}%"));
    let stock_status = normalize_stock_status(query.stock_status.as_deref());
    let order_by = stock_order_clause(query.sort.as_deref());

    let summary: InventorySummaryRow = sqlx::query_as(
        "SELECT
            COUNT(*)::bigint AS total_products,
            COUNT(*) FILTER (WHERE p.quantity <= p.low_stock_threshold)::bigint AS low_stock_count,
            COUNT(*) FILTER (WHERE p.quantity <= 0)::bigint AS out_of_stock_count,
            COUNT(*) FILTER (WHERE p.quantity < 0)::bigint AS negative_stock_count,
            COALESCE(SUM(p.quantity), 0) AS total_units,
            COALESCE(SUM(p.quantity * p.cost), 0) AS inventory_value
         FROM products p
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND p.parent_product_id IS NULL",
    )
    .bind(auth.user.branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let status_sql = match stock_status {
        "low" => "AND p.quantity <= p.low_stock_threshold",
        "low_only" => "AND p.quantity > 0 AND p.quantity <= p.low_stock_threshold",
        "out" => "AND p.quantity <= 0",
        "healthy" => "AND p.quantity > p.low_stock_threshold",
        _ => "",
    };

    let count_sql = format!(
        "SELECT COUNT(*)
         FROM products p
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND p.parent_product_id IS NULL
           AND ($2::bigint IS NULL OR p.category_id = $2)
           AND ($3::text IS NULL OR p.name ILIKE $4 OR p.barcode ILIKE $4)
           {status_sql}"
    );
    let total: i64 = sqlx::query_scalar(&count_sql)
        .bind(auth.user.branch_id)
        .bind(query.category_id)
        .bind(&search)
        .bind(&search_like)
        .fetch_one(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let select_sql = format!(
        "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                p.units_per_box, p.category_id, c.name AS category_name,
                p.parent_product_id, p.size_name, p.branch_id,
                p.created_at, p.updated_at, p.deleted_at
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND p.parent_product_id IS NULL
           AND ($2::bigint IS NULL OR p.category_id = $2)
           AND ($3::text IS NULL OR p.name ILIKE $4 OR p.barcode ILIKE $4)
           {status_sql}
         {order_by}
         LIMIT $5 OFFSET $6"
    );
    let rows: Vec<ProductRow> = sqlx::query_as(&select_sql)
        .bind(auth.user.branch_id)
        .bind(query.category_id)
        .bind(&search)
        .bind(&search_like)
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data = enrich_products(pool, rows, auth.user.branch_id).await?;
    let last_page = if total == 0 {
        1
    } else {
        (total + per_page - 1) / per_page
    };

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
        "summary": {
            "total_products": summary.total_products,
            "low_stock_count": summary.low_stock_count,
            "out_of_stock_count": summary.out_of_stock_count,
            "negative_stock_count": summary.negative_stock_count,
            "total_units": summary.total_units.to_f64().unwrap_or(0.0),
            "inventory_value": summary.inventory_value.to_f64().unwrap_or(0.0),
        },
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

pub async fn low_stock(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<LowStockQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_INVENTORY_VIEW).await?;
    let pool = require_pool(&state)?;

    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let per_page = query.limit.unwrap_or(50).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM products
         WHERE branch_id = $1
           AND deleted_at IS NULL
           AND quantity <= low_stock_threshold",
    )
    .bind(auth.user.branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<ProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                p.units_per_box, p.category_id, c.name AS category_name,
                p.parent_product_id, p.size_name, p.branch_id,
                p.created_at, p.updated_at, p.deleted_at
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND p.quantity <= p.low_stock_threshold
         ORDER BY p.quantity ASC, p.id ASC
         LIMIT $2 OFFSET $3",
    )
    .bind(auth.user.branch_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data = enrich_products(pool, rows, auth.user.branch_id).await?;
    let last_page = if total == 0 {
        1
    } else {
        (total + per_page - 1) / per_page
    };

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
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

pub async fn adjust(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<AdjustInventoryPayload>,
) -> Result<Json<ApiResponse<ProductRecord>>, ApiError> {
    auth.require_permission(&state, PERM_INVENTORY_ADJUST)
        .await?;
    let amount = parse_quantity(payload.quantity.as_ref())?;
    let adjust_type = payload
        .adjust_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("set")
        .to_ascii_lowercase();
    if !matches!(adjust_type.as_str(), "set" | "add" | "subtract") {
        return Err(ApiError::validation(
            "نوع التعديل غير صالح (set, add, subtract)",
            json!({ "type": ["Expected set, add, or subtract"] }),
        ));
    }
    let pool = require_pool(&state)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let locked: Option<(Decimal, String)> = sqlx::query_as(
        "SELECT quantity, name
         FROM products
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some((old_qty, product_name)) = locked else {
        return Err(ApiError::not_found("المنتج غير موجود"));
    };

    let new_qty = match adjust_type.as_str() {
        "add" => old_qty + amount,
        "subtract" => {
            let next = old_qty - amount;
            if next < Decimal::ZERO {
                return Err(ApiError::bad_request("الكمية الناتجة لا يمكن أن تكون سالبة"));
            }
            next
        }
        _ => amount,
    };
    let delta = new_qty - old_qty;

    sqlx::query("UPDATE products SET quantity = $1 WHERE id = $2 AND branch_id = $3")
        .bind(new_qty)
        .bind(id)
        .bind(auth.user.branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    // Triggers PostgreSQL pg_notify('pos_inventory_events', ...) for live SSE clients
    sqlx::query(
        "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
         VALUES ($1, 'adjust', $2, $3, $4)",
    )
    .bind(id)
    .bind(new_qty)
    .bind(delta)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "adjust_inventory",
        "product",
        Some(id),
        Some(json!({ "name": product_name, "quantity": old_qty.to_f64() })),
        Some(json!({ "quantity": new_qty.to_f64(), "delta": delta.to_f64() })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let updated = fetch_enriched_product(pool, id, auth.user.branch_id)
        .await?
        .ok_or_else(|| ApiError::internal("Failed to reload product"))?;

    Ok(Json(ApiResponse::success("Inventory adjusted", updated)))
}
