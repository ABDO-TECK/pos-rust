use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{
    PERM_PRODUCTS_CREATE, PERM_PRODUCTS_DELETE, PERM_PRODUCTS_UPDATE, PERM_PRODUCTS_VIEW,
};
use pos_core::{ApiResponse, AppError};
use pos_db::{generate_random_hex, log_audit_in_tx, PgPool};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::{parse_opt_i32, parse_opt_i64};
use crate::state::AppState;

const MAX_ADDITIONAL_BARCODES: usize = 20;

#[derive(Debug, Clone, FromRow)]
pub struct ProductRow {
    pub id: i64,
    pub name: String,
    pub barcode: String,
    pub box_barcode: Option<String>,
    pub price: Decimal,
    pub cost: Decimal,
    pub quantity: Decimal,
    pub is_weighable: bool,
    pub sell_by_weight: bool,
    pub unit_type: String,
    pub low_stock_threshold: i32,
    pub units_per_box: i32,
    pub category_id: Option<i64>,
    pub category_name: Option<String>,
    pub parent_product_id: Option<i64>,
    pub size_name: Option<String>,
    pub branch_id: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProductRecord {
    pub id: i64,
    pub name: String,
    pub barcode: String,
    pub box_barcode: Option<String>,
    pub price: f64,
    pub cost: f64,
    pub quantity: f64,
    pub is_weighable: bool,
    pub sell_by_weight: bool,
    pub unit_type: String,
    pub low_stock_threshold: i32,
    pub units_per_box: i32,
    pub category_id: Option<i64>,
    pub category_name: Option<String>,
    pub parent_product_id: Option<i64>,
    pub size_name: Option<String>,
    pub branch_id: i64,
    pub additional_barcodes: Vec<String>,
    pub sizes: Vec<ProductRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scanned_as_box: Option<bool>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

impl ProductRecord {
    pub fn from_row(row: ProductRow, additional_barcodes: Vec<String>) -> Self {
        Self {
            id: row.id,
            name: row.name,
            barcode: row.barcode,
            box_barcode: row.box_barcode,
            price: row.price.to_f64().unwrap_or(0.0),
            cost: row.cost.to_f64().unwrap_or(0.0),
            quantity: row.quantity.to_f64().unwrap_or(0.0),
            is_weighable: row.is_weighable,
            sell_by_weight: row.sell_by_weight,
            unit_type: row.unit_type,
            low_stock_threshold: row.low_stock_threshold,
            units_per_box: row.units_per_box,
            category_id: row.category_id,
            category_name: row.category_name,
            parent_product_id: row.parent_product_id,
            size_name: row.size_name,
            branch_id: row.branch_id,
            additional_barcodes,
            sizes: Vec::new(),
            scanned_as_box: None,
            created_at: row.created_at,
            updated_at: row.updated_at,
            deleted_at: row.deleted_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct PriceHistoryRecord {
    pub id: i64,
    pub product_id: i64,
    pub old_price: f64,
    pub new_price: f64,
    pub old_cost: f64,
    pub new_cost: f64,
    pub changed_by: Option<i64>,
    pub changed_by_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ListProductsQuery {
    pub search: Option<String>,
    pub category_id: Option<i64>,
    pub low_stock: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct BarcodeQuery {
    pub barcode: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SizePayload {
    pub id: Option<Value>,
    pub size_name: Option<String>,
    pub barcode: Option<String>,
    pub price: Option<Value>,
    pub cost: Option<Value>,
    pub quantity: Option<Value>,
    pub low_stock_threshold: Option<Value>,
}

fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
pub struct ProductPayload {
    pub name: Option<String>,
    pub barcode: Option<String>,
    pub box_barcode: Option<String>,
    pub additional_barcodes: Option<Vec<String>>,
    pub price: Option<Value>,
    pub cost: Option<Value>,
    pub quantity: Option<Value>,
    pub unit_type: Option<String>,
    pub sell_by_weight: Option<Value>,
    pub low_stock_threshold: Option<Value>,
    pub units_per_box: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub category_id: Option<Value>,
    pub sizes: Option<Vec<SizePayload>>,
}

fn parse_decimal(value: Option<&Value>, default: Decimal) -> Result<Decimal, String> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(n)) => {
            Decimal::from_str(&n.to_string()).map_err(|_| "Invalid numeric value".to_string())
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(default)
            } else {
                Decimal::from_str(trimmed).map_err(|_| "Invalid numeric value".to_string())
            }
        }
        Some(_) => Err("Invalid numeric value".to_string()),
    }
}

fn parse_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
        _ => false,
    }
}

fn normalize_unit_type(
    unit_type: Option<&str>,
    sell_by_weight: Option<&Value>,
) -> Result<String, String> {
    if let Some(raw) = unit_type.map(str::trim).filter(|s| !s.is_empty()) {
        return match raw.to_ascii_lowercase().as_str() {
            "piece" | "weight" | "liter" => Ok(raw.to_ascii_lowercase()),
            _ => Err("unit_type must be piece, weight, or liter".to_string()),
        };
    }
    if parse_bool(sell_by_weight) {
        Ok("weight".to_string())
    } else {
        Ok("piece".to_string())
    }
}

fn normalize_additional_barcodes(
    main_barcode: &str,
    box_barcode: Option<&str>,
    raw: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(main_barcode.to_string());
    if let Some(bb) = box_barcode {
        seen.insert(bb.to_string());
    }
    let mut out = Vec::new();
    for item in list {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > 100 {
            return Err("Barcode exceeds 100 characters".to_string());
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    if out.len() > MAX_ADDITIONAL_BARCODES {
        return Err(format!(
            "Maximum {MAX_ADDITIONAL_BARCODES} additional barcodes allowed"
        ));
    }
    Ok(out)
}

async fn assert_barcodes_available(
    tx: &mut Transaction<'_, Postgres>,
    exclude_product_id: Option<i64>,
    barcodes: &[String],
) -> Result<(), ApiError> {
    if barcodes.is_empty() {
        return Ok(());
    }
    let exclude = exclude_product_id.unwrap_or(-1);

    let conflict_main: Option<String> = sqlx::query_scalar(
        "SELECT barcode FROM products
         WHERE (barcode = ANY($1) OR box_barcode = ANY($1))
           AND id <> $2
         LIMIT 1",
    )
    .bind(barcodes)
    .bind(exclude)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if let Some(code) = conflict_main {
        return Err(ApiError::validation(
            format!("الباركود '{code}' مستخدم بالفعل لمنتج آخر"),
            json!({ "barcode": [format!("Barcode '{code}' already exists")] }),
        ));
    }

    let conflict_extra: Option<String> = sqlx::query_scalar(
        "SELECT barcode FROM product_barcodes
         WHERE barcode = ANY($1)
           AND product_id <> $2
         LIMIT 1",
    )
    .bind(barcodes)
    .bind(exclude)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if let Some(code) = conflict_extra {
        return Err(ApiError::validation(
            format!("الباركود الإضافي '{code}' مستخدم بالفعل لمنتج آخر"),
            json!({ "additional_barcodes": [format!("Barcode '{code}' already exists")] }),
        ));
    }

    Ok(())
}

async fn sync_additional_barcodes(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
    barcodes: &[String],
) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM product_barcodes WHERE product_id = $1")
        .bind(product_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    for code in barcodes {
        sqlx::query("INSERT INTO product_barcodes (product_id, barcode) VALUES ($1, $2)")
            .bind(product_id)
            .bind(code)
            .execute(&mut **tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }
    Ok(())
}

async fn assign_auto_barcode(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
    prefix: &str,
) -> Result<String, ApiError> {
    let candidate = product_id.to_string();
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM products WHERE (barcode = $1 OR box_barcode = $1) AND id <> $2
         ) OR EXISTS(
            SELECT 1 FROM product_barcodes WHERE barcode = $1 AND product_id <> $2
         )",
    )
    .bind(&candidate)
    .bind(product_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let final_code = if taken {
        format!("{prefix}-{product_id}-{}", Utc::now().timestamp())
    } else {
        candidate
    };

    sqlx::query("UPDATE products SET barcode = $1 WHERE id = $2")
        .bind(&final_code)
        .bind(product_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(final_code)
}

/// Batch-loads additional barcodes for a set of product IDs (prevents N+1).
pub(crate) async fn load_additional_barcodes(
    pool: &PgPool,
    product_ids: &[i64],
) -> Result<HashMap<i64, Vec<String>>, ApiError> {
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    if product_ids.is_empty() {
        return Ok(map);
    }

    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT product_id, barcode
         FROM product_barcodes
         WHERE product_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(product_ids)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    for (pid, code) in rows {
        map.entry(pid).or_default().push(code);
    }
    Ok(map)
}

/// Batch-enriches parent product rows with `additional_barcodes` and nested `sizes[]`.
pub(crate) async fn enrich_products(
    pool: &PgPool,
    rows: Vec<ProductRow>,
    branch_id: i64,
) -> Result<Vec<ProductRecord>, ApiError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let parent_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let child_rows: Vec<ProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                p.units_per_box, p.category_id, c.name AS category_name,
                p.parent_product_id, p.size_name, p.branch_id,
                p.created_at, p.updated_at, p.deleted_at
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.parent_product_id = ANY($1)
           AND p.branch_id = $2
           AND p.deleted_at IS NULL
         ORDER BY p.id ASC",
    )
    .bind(&parent_ids)
    .bind(branch_id)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut all_ids = parent_ids.clone();
    all_ids.extend(child_rows.iter().map(|c| c.id));
    let mut barcodes_map = load_additional_barcodes(pool, &all_ids).await?;

    let mut children_by_parent: HashMap<i64, Vec<ProductRecord>> = HashMap::new();
    for child in child_rows {
        let Some(pid) = child.parent_product_id else {
            continue;
        };
        let extra = barcodes_map.remove(&child.id).unwrap_or_default();
        children_by_parent
            .entry(pid)
            .or_default()
            .push(ProductRecord::from_row(child, extra));
    }

    let records = rows
        .into_iter()
        .map(|row| {
            let extra = barcodes_map.remove(&row.id).unwrap_or_default();
            let mut rec = ProductRecord::from_row(row, extra);
            rec.sizes = children_by_parent.remove(&rec.id).unwrap_or_default();
            rec
        })
        .collect();

    Ok(records)
}

pub(crate) async fn fetch_enriched_product(
    pool: &PgPool,
    product_id: i64,
    branch_id: i64,
) -> Result<Option<ProductRecord>, ApiError> {
    let row: Option<ProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                p.units_per_box, p.category_id, c.name AS category_name,
                p.parent_product_id, p.size_name, p.branch_id,
                p.created_at, p.updated_at, p.deleted_at
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.id = $1 AND p.branch_id = $2 AND p.deleted_at IS NULL
         LIMIT 1",
    )
    .bind(product_id)
    .bind(branch_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    match row {
        Some(r) => {
            let mut enriched = enrich_products(pool, vec![r], branch_id).await?;
            Ok(enriched.pop())
        }
        None => Ok(None),
    }
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListProductsQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let pool = require_pool(&state)?;

    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let per_page = query.limit.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let search = query
        .search
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let search_like = search.as_ref().map(|s| format!("%{s}%"));
    let low_stock_only = matches!(
        query
            .low_stock
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("1") | Some("true")
    );

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM products p
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND p.parent_product_id IS NULL
           AND ($2::bigint IS NULL OR p.category_id = $2)
           AND (NOT $3::bool OR p.quantity <= p.low_stock_threshold)
           AND (
               $4::text IS NULL
               OR p.name ILIKE $5
               OR p.barcode ILIKE $5
               OR p.box_barcode = $4
               OR EXISTS (
                   SELECT 1 FROM product_barcodes pb
                   WHERE pb.product_id = p.id AND pb.barcode = $4
               )
               OR EXISTS (
                   SELECT 1 FROM products ch
                   WHERE ch.parent_product_id = p.id
                     AND ch.deleted_at IS NULL
                     AND (ch.name ILIKE $5 OR ch.barcode = $4)
               )
           )",
    )
    .bind(auth.user.branch_id)
    .bind(query.category_id)
    .bind(low_stock_only)
    .bind(&search)
    .bind(&search_like)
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
           AND p.parent_product_id IS NULL
           AND ($2::bigint IS NULL OR p.category_id = $2)
           AND (NOT $3::bool OR p.quantity <= p.low_stock_threshold)
           AND (
               $4::text IS NULL
               OR p.name ILIKE $5
               OR p.barcode ILIKE $5
               OR p.box_barcode = $4
               OR EXISTS (
                   SELECT 1 FROM product_barcodes pb
                   WHERE pb.product_id = p.id AND pb.barcode = $4
               )
               OR EXISTS (
                   SELECT 1 FROM products ch
                   WHERE ch.parent_product_id = p.id
                     AND ch.deleted_at IS NULL
                     AND (ch.name ILIKE $5 OR ch.barcode = $4)
               )
           )
         ORDER BY p.id DESC
         LIMIT $6 OFFSET $7",
    )
    .bind(auth.user.branch_id)
    .bind(query.category_id)
    .bind(low_stock_only)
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

pub async fn find_by_barcode(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<BarcodeQuery>,
) -> Result<Json<ApiResponse<ProductRecord>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let code = query.barcode.unwrap_or_default().trim().to_string();
    if code.is_empty() {
        return Err(ApiError::validation(
            "الباركود مطلوب",
            json!({ "barcode": ["Barcode is required"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let row: Option<ProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                p.units_per_box, p.category_id, c.name AS category_name,
                p.parent_product_id, p.size_name, p.branch_id,
                p.created_at, p.updated_at, p.deleted_at
         FROM products p
         LEFT JOIN categories c ON c.id = p.category_id
         WHERE p.branch_id = $1
           AND p.deleted_at IS NULL
           AND (
               p.barcode = $2
               OR p.box_barcode = $2
               OR EXISTS (
                   SELECT 1 FROM product_barcodes pb
                   WHERE pb.product_id = p.id AND pb.barcode = $2
               )
           )
         LIMIT 1",
    )
    .bind(auth.user.branch_id)
    .bind(&code)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(row) = row else {
        return Err(ApiError::not_found("المنتج غير موجود"));
    };

    let matched_box = row.box_barcode.as_deref() == Some(code.as_str());
    let mut enriched = enrich_products(pool, vec![row], auth.user.branch_id).await?;
    let mut product = enriched
        .pop()
        .ok_or_else(|| ApiError::not_found("المنتج غير موجود"))?;
    if matched_box {
        product.scanned_as_box = Some(true);
    }

    Ok(Json(ApiResponse::success("success", product)))
}

pub async fn show(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<ProductRecord>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let product = fetch_enriched_product(pool, id, auth.user.branch_id)
        .await?
        .ok_or_else(|| ApiError::not_found("المنتج غير موجود"))?;
    Ok(Json(ApiResponse::success("success", product)))
}

pub async fn price_history(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Vec<PriceHistoryRecord>>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let pool = require_pool(&state)?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM products WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if !exists {
        return Err(ApiError::not_found("المنتج غير موجود"));
    }

    #[derive(sqlx::FromRow)]
    struct PriceHistoryRow {
        id: i64,
        product_id: i64,
        old_price: Decimal,
        new_price: Decimal,
        old_cost: Decimal,
        new_cost: Decimal,
        changed_by: Option<i64>,
        changed_by_name: Option<String>,
        created_at: DateTime<Utc>,
    }

    let rows: Vec<PriceHistoryRow> = sqlx::query_as(
        "SELECT ph.id, ph.product_id, ph.old_price, ph.new_price, ph.old_cost, ph.new_cost,
                ph.changed_by, u.name AS changed_by_name, ph.created_at
         FROM price_history ph
         LEFT JOIN users u ON u.id = ph.changed_by
         WHERE ph.product_id = $1
         ORDER BY ph.created_at DESC, ph.id DESC",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let history = rows
        .into_iter()
        .map(|row| PriceHistoryRecord {
            id: row.id,
            product_id: row.product_id,
            old_price: row.old_price.to_f64().unwrap_or(0.0),
            new_price: row.new_price.to_f64().unwrap_or(0.0),
            old_cost: row.old_cost.to_f64().unwrap_or(0.0),
            new_cost: row.new_cost.to_f64().unwrap_or(0.0),
            changed_by: row.changed_by,
            changed_by_name: row.changed_by_name,
            created_at: row.created_at,
        })
        .collect();

    Ok(Json(ApiResponse::success("success", history)))
}

pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<ProductPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_CREATE)
        .await?;

    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::validation(
            "اسم المنتج مطلوب.",
            json!({ "name": ["Product name must be 1..=200 characters"] }),
        ));
    }

    let price = parse_decimal(payload.price.as_ref(), Decimal::ZERO)
        .map_err(|e| ApiError::validation("سعر البيع غير صالح", json!({ "price": [e] })))?;
    let cost = parse_decimal(payload.cost.as_ref(), Decimal::ZERO)
        .map_err(|e| ApiError::validation("التكلفة غير صالحة", json!({ "cost": [e] })))?;
    let quantity = parse_decimal(payload.quantity.as_ref(), Decimal::ZERO)
        .map_err(|e| ApiError::validation("الكمية غير صالحة", json!({ "quantity": [e] })))?;
    if price < Decimal::ZERO || cost < Decimal::ZERO || quantity < Decimal::ZERO {
        return Err(ApiError::validation(
            "القيم الرقمية لا يمكن أن تكون سالبة",
            json!({ "numeric": ["price, cost, and quantity must be >= 0"] }),
        ));
    }

    let unit_type = normalize_unit_type(
        payload.unit_type.as_deref(),
        payload.sell_by_weight.as_ref(),
    )
    .map_err(|e| ApiError::validation("نوع الوحدة غير صالح", json!({ "unit_type": [e] })))?;
    let is_weight = unit_type == "weight";
    let units_per_box = parse_opt_i32(payload.units_per_box.as_ref(), "units_per_box")?
        .unwrap_or(1)
        .max(1);
    let low_stock_threshold =
        parse_opt_i32(payload.low_stock_threshold.as_ref(), "low_stock_threshold")?
            .unwrap_or(5)
            .max(0);
    let category_id = parse_opt_i64(payload.category_id.as_ref(), "category_id")?;

    let raw_main = payload.barcode.unwrap_or_default().trim().to_string();
    let is_auto_barcode = raw_main.is_empty();
    let main_barcode = if is_auto_barcode {
        format!("TEMP-{}", generate_random_hex(8))
    } else {
        raw_main
    };
    let box_barcode = payload
        .box_barcode
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let extra_barcodes = normalize_additional_barcodes(
        &main_barcode,
        box_barcode.as_deref(),
        payload.additional_barcodes.as_deref(),
    )
    .map_err(|e| {
        ApiError::validation(
            "الباركودات الإضافية غير صالحة",
            json!({ "additional_barcodes": [e] }),
        )
    })?;

    let mut check_barcodes = vec![main_barcode.clone()];
    if let Some(ref bb) = box_barcode {
        check_barcodes.push(bb.clone());
    }
    check_barcodes.extend(extra_barcodes.iter().cloned());

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    assert_barcodes_available(&mut tx, None, &check_barcodes).await?;

    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (
            name, barcode, box_barcode, price, cost, quantity,
            is_weighable, sell_by_weight, unit_type, low_stock_threshold,
            units_per_box, category_id, branch_id
        ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        RETURNING id",
    )
    .bind(&name)
    .bind(&main_barcode)
    .bind(&box_barcode)
    .bind(price)
    .bind(cost)
    .bind(quantity)
    .bind(is_weight)
    .bind(is_weight)
    .bind(&unit_type)
    .bind(low_stock_threshold)
    .bind(units_per_box)
    .bind(category_id)
    .bind(auth.user.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if is_auto_barcode {
        assign_auto_barcode(&mut tx, product_id, "PRD").await?;
    }

    sync_additional_barcodes(&mut tx, product_id, &extra_barcodes).await?;

    if let Some(sizes) = payload.sizes {
        for size in sizes {
            let size_name = size.size_name.unwrap_or_default().trim().to_string();
            if size_name.is_empty() {
                return Err(ApiError::validation(
                    "اسم المقاس مطلوب",
                    json!({ "sizes": ["size_name is required"] }),
                ));
            }
            let s_price = parse_decimal(size.price.as_ref(), price).map_err(|e| {
                ApiError::validation("سعر المقاس غير صالح", json!({ "sizes": [e] }))
            })?;
            let s_cost = parse_decimal(size.cost.as_ref(), Decimal::ZERO).map_err(|e| {
                ApiError::validation("تكلفة المقاس غير صالحة", json!({ "sizes": [e] }))
            })?;
            let s_qty = parse_decimal(size.quantity.as_ref(), Decimal::ZERO).map_err(|e| {
                ApiError::validation("كمية المقاس غير صالحة", json!({ "sizes": [e] }))
            })?;
            let s_low = parse_opt_i32(
                size.low_stock_threshold.as_ref(),
                "sizes.low_stock_threshold",
            )?
            .unwrap_or(low_stock_threshold)
            .max(0);
            let raw_sb = size.barcode.unwrap_or_default().trim().to_string();
            let auto_sb = raw_sb.is_empty();
            let s_barcode = if auto_sb {
                format!("TEMP-SZ-{}", generate_random_hex(8))
            } else {
                raw_sb
            };

            assert_barcodes_available(&mut tx, None, std::slice::from_ref(&s_barcode)).await?;

            let size_id: i64 = sqlx::query_scalar(
                "INSERT INTO products (
                    name, barcode, price, cost, quantity, is_weighable, sell_by_weight,
                    unit_type, low_stock_threshold, units_per_box, category_id,
                    parent_product_id, size_name, branch_id
                ) VALUES ($1, $2, $3, $4, $5, FALSE, FALSE, $6, $7, 1, $8, $9, $10, $11)
                RETURNING id",
            )
            .bind(format!("{name} - {size_name}"))
            .bind(&s_barcode)
            .bind(s_price)
            .bind(s_cost)
            .bind(s_qty)
            .bind(&unit_type)
            .bind(s_low)
            .bind(category_id)
            .bind(product_id)
            .bind(&size_name)
            .bind(auth.user.branch_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

            if auto_sb {
                assign_auto_barcode(&mut tx, size_id, "SZ").await?;
            }
        }
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_product",
        "product",
        Some(product_id),
        None,
        Some(json!({ "name": name, "category_id": category_id })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let created = fetch_enriched_product(pool, product_id, auth.user.branch_id)
        .await?
        .ok_or_else(|| ApiError::internal("Failed to reload created product"))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Product created", created)),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<ProductPayload>,
) -> Result<Json<ApiResponse<ProductRecord>>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_UPDATE)
        .await?;

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    #[allow(clippy::type_complexity)]
    let existing: Option<(
        String,
        String,
        Option<String>,
        Decimal,
        Decimal,
        Decimal,
        String,
        i32,
        i32,
        Option<i64>,
    )> = sqlx::query_as(
        "SELECT name, barcode, box_barcode, price, cost, quantity, unit_type,
                low_stock_threshold, units_per_box, category_id
         FROM products
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some((
        old_name,
        old_barcode,
        old_box,
        old_price,
        old_cost,
        old_qty,
        old_unit,
        old_low,
        old_upb,
        old_cat,
    )) = existing
    else {
        return Err(ApiError::not_found("المنتج غير موجود"));
    };

    let name = payload
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(old_name);
    let main_barcode = payload
        .barcode
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(old_barcode);
    let box_barcode = match payload.box_barcode {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        None => old_box,
    };
    let price = parse_decimal(payload.price.as_ref(), old_price)
        .map_err(|e| ApiError::validation("سعر البيع غير صالح", json!({ "price": [e] })))?;
    let cost = parse_decimal(payload.cost.as_ref(), old_cost)
        .map_err(|e| ApiError::validation("التكلفة غير صالحة", json!({ "cost": [e] })))?;
    let quantity = parse_decimal(payload.quantity.as_ref(), old_qty)
        .map_err(|e| ApiError::validation("الكمية غير صالحة", json!({ "quantity": [e] })))?;
    if price < Decimal::ZERO || cost < Decimal::ZERO || quantity < Decimal::ZERO {
        return Err(ApiError::validation(
            "القيم الرقمية لا يمكن أن تكون سالبة",
            json!({ "numeric": ["price, cost, and quantity must be >= 0"] }),
        ));
    }

    let unit_type = if payload.unit_type.is_some() || payload.sell_by_weight.is_some() {
        normalize_unit_type(
            payload.unit_type.as_deref(),
            payload.sell_by_weight.as_ref(),
        )
        .map_err(|e| ApiError::validation("نوع الوحدة غير صالح", json!({ "unit_type": [e] })))?
    } else {
        old_unit
    };
    let is_weight = unit_type == "weight";
    let low_stock_threshold =
        parse_opt_i32(payload.low_stock_threshold.as_ref(), "low_stock_threshold")?
            .unwrap_or(old_low)
            .max(0);
    let units_per_box = parse_opt_i32(payload.units_per_box.as_ref(), "units_per_box")?
        .unwrap_or(old_upb)
        .max(1);
    let category_id = if payload.category_id.is_some() {
        parse_opt_i64(payload.category_id.as_ref(), "category_id")?
    } else {
        old_cat
    };

    let extra_opt = match payload.additional_barcodes.as_deref() {
        Some(list) => Some(
            normalize_additional_barcodes(&main_barcode, box_barcode.as_deref(), Some(list))
                .map_err(|e| {
                    ApiError::validation(
                        "الباركودات الإضافية غير صالحة",
                        json!({ "additional_barcodes": [e] }),
                    )
                })?,
        ),
        None => None,
    };

    let mut check_barcodes = vec![main_barcode.clone()];
    if let Some(ref bb) = box_barcode {
        check_barcodes.push(bb.clone());
    }
    if let Some(ref extras) = extra_opt {
        check_barcodes.extend(extras.iter().cloned());
    }
    assert_barcodes_available(&mut tx, Some(id), &check_barcodes).await?;

    sqlx::query(
        "UPDATE products
         SET name = $1, barcode = $2, box_barcode = $3, price = $4, cost = $5,
             quantity = $6, is_weighable = $7, sell_by_weight = $8, unit_type = $9,
             low_stock_threshold = $10, units_per_box = $11, category_id = $12
         WHERE id = $13 AND branch_id = $14",
    )
    .bind(&name)
    .bind(&main_barcode)
    .bind(&box_barcode)
    .bind(price)
    .bind(cost)
    .bind(quantity)
    .bind(is_weight)
    .bind(is_weight)
    .bind(&unit_type)
    .bind(low_stock_threshold)
    .bind(units_per_box)
    .bind(category_id)
    .bind(id)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    // Record price/cost history when changed by >= 0.001
    let threshold = Decimal::from_str("0.001").expect("valid threshold");
    if (price - old_price).abs() >= threshold || (cost - old_cost).abs() >= threshold {
        sqlx::query(
            "INSERT INTO price_history (product_id, old_price, new_price, old_cost, new_cost, changed_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(old_price)
        .bind(price)
        .bind(old_cost)
        .bind(cost)
        .bind(auth.user.id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    if let Some(ref extras) = extra_opt {
        sync_additional_barcodes(&mut tx, id, extras).await?;
    }

    // Only sync sizes if explicitly provided; partial updates preserve existing children
    if let Some(sizes) = payload.sizes {
        let mut kept_ids = HashSet::new();
        for size in sizes {
            let size_name = size.size_name.unwrap_or_default().trim().to_string();
            if size_name.is_empty() {
                continue;
            }
            let s_price = parse_decimal(size.price.as_ref(), price).map_err(|e| {
                ApiError::validation("سعر المقاس غير صالح", json!({ "sizes": [e] }))
            })?;
            let s_cost = parse_decimal(size.cost.as_ref(), Decimal::ZERO).map_err(|e| {
                ApiError::validation("تكلفة المقاس غير صالحة", json!({ "sizes": [e] }))
            })?;
            let s_qty = parse_decimal(size.quantity.as_ref(), Decimal::ZERO).map_err(|e| {
                ApiError::validation("كمية المقاس غير صالحة", json!({ "sizes": [e] }))
            })?;
            let s_low = parse_opt_i32(
                size.low_stock_threshold.as_ref(),
                "sizes.low_stock_threshold",
            )?
            .unwrap_or(low_stock_threshold)
            .max(0);

            if let Some(size_id) = parse_opt_i64(size.id.as_ref(), "sizes.id")? {
                let raw_sb = size.barcode.unwrap_or_default().trim().to_string();
                if !raw_sb.is_empty() {
                    assert_barcodes_available(
                        &mut tx,
                        Some(size_id),
                        std::slice::from_ref(&raw_sb),
                    )
                    .await?;
                    sqlx::query(
                        "UPDATE products
                         SET name = $1, size_name = $2, barcode = $3, price = $4,
                             cost = $5, quantity = $6, low_stock_threshold = $7, category_id = $8
                         WHERE id = $9 AND parent_product_id = $10 AND branch_id = $11",
                    )
                    .bind(format!("{name} - {size_name}"))
                    .bind(&size_name)
                    .bind(&raw_sb)
                    .bind(s_price)
                    .bind(s_cost)
                    .bind(s_qty)
                    .bind(s_low)
                    .bind(category_id)
                    .bind(size_id)
                    .bind(id)
                    .bind(auth.user.branch_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
                } else {
                    sqlx::query(
                        "UPDATE products
                         SET name = $1, size_name = $2, price = $3, cost = $4,
                             quantity = $5, low_stock_threshold = $6, category_id = $7
                         WHERE id = $8 AND parent_product_id = $9 AND branch_id = $10",
                    )
                    .bind(format!("{name} - {size_name}"))
                    .bind(&size_name)
                    .bind(s_price)
                    .bind(s_cost)
                    .bind(s_qty)
                    .bind(s_low)
                    .bind(category_id)
                    .bind(size_id)
                    .bind(id)
                    .bind(auth.user.branch_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
                }
                kept_ids.insert(size_id);
            } else {
                let raw_sb = size.barcode.unwrap_or_default().trim().to_string();
                let auto_sb = raw_sb.is_empty();
                let s_barcode = if auto_sb {
                    format!("TEMP-SZ-{}", generate_random_hex(8))
                } else {
                    raw_sb
                };
                assert_barcodes_available(&mut tx, None, std::slice::from_ref(&s_barcode)).await?;
                let new_id: i64 = sqlx::query_scalar(
                    "INSERT INTO products (
                        name, barcode, price, cost, quantity, is_weighable, sell_by_weight,
                        unit_type, low_stock_threshold, units_per_box, category_id,
                        parent_product_id, size_name, branch_id
                    ) VALUES ($1, $2, $3, $4, $5, FALSE, FALSE, $6, $7, 1, $8, $9, $10, $11)
                    RETURNING id",
                )
                .bind(format!("{name} - {size_name}"))
                .bind(&s_barcode)
                .bind(s_price)
                .bind(s_cost)
                .bind(s_qty)
                .bind(&unit_type)
                .bind(s_low)
                .bind(category_id)
                .bind(id)
                .bind(&size_name)
                .bind(auth.user.branch_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

                if auto_sb {
                    assign_auto_barcode(&mut tx, new_id, "SZ").await?;
                }
                kept_ids.insert(new_id);
            }
        }

        let existing_children: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM products
             WHERE parent_product_id = $1 AND branch_id = $2 AND deleted_at IS NULL",
        )
        .bind(id)
        .bind(auth.user.branch_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        for child_id in existing_children {
            if !kept_ids.contains(&child_id) {
                soft_delete_product_row(&mut tx, child_id).await?;
            }
        }
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_product",
        "product",
        Some(id),
        Some(json!({ "price": old_price.to_f64(), "cost": old_cost.to_f64() })),
        Some(json!({ "name": name, "price": price.to_f64(), "cost": cost.to_f64() })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let updated = fetch_enriched_product(pool, id, auth.user.branch_id)
        .await?
        .ok_or_else(|| ApiError::internal("Failed to reload updated product"))?;

    Ok(Json(ApiResponse::success("Product updated", updated)))
}

async fn soft_delete_product_row(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
) -> Result<(), ApiError> {
    let ts = Utc::now().timestamp();
    let mangled = format!("__deleted_{product_id}_{ts}");

    sqlx::query("DELETE FROM product_barcodes WHERE product_id = $1")
        .bind(product_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    sqlx::query(
        "UPDATE products
         SET deleted_at = NOW(), barcode = $1, box_barcode = NULL
         WHERE id = $2",
    )
    .bind(mangled)
    .bind(product_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(())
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

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM products WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if !exists {
        return Err(ApiError::not_found("المنتج غير موجود"));
    }

    let mut family_ids = vec![id];
    let child_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM products
         WHERE parent_product_id = $1 AND branch_id = $2 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    family_ids.extend(child_ids);

    let in_use: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM invoice_items WHERE product_id = ANY($1))
             OR EXISTS(SELECT 1 FROM purchases WHERE product_id = ANY($1))",
    )
    .bind(&family_ids)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if in_use {
        return Err(ApiError::conflict(
            "لا يمكن حذف المنتج لارتباطه بفواتير مبيعات أو مشتريات",
        ));
    }

    for pid in family_ids {
        soft_delete_product_row(&mut tx, pid).await?;
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_product",
        "product",
        Some(id),
        None,
        None,
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("Product deleted", json!(null))))
}
