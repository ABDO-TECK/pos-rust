use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use pos_core::permissions::{PERM_PURCHASES_CREATE, PERM_PURCHASES_DELETE, PERM_PURCHASES_VIEW};
use pos_core::{ApiResponse, AppError};
use pos_db::log_audit_in_tx;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::{parse_opt_bool, parse_opt_i64};
use crate::state::AppState;

fn max_money() -> Decimal {
    Decimal::new(9_999_999_999, 2)
}

fn max_qty() -> Decimal {
    Decimal::new(9_999_999_999, 3)
}

#[derive(Debug, Deserialize)]
pub struct SinglePurchasePayload {
    pub supplier_id: Option<Value>,
    pub product_id: Option<Value>,
    pub quantity: Option<Value>,
    pub cost: Option<Value>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BulkPurchaseItemPayload {
    pub product_id: Option<Value>,
    pub quantity: Option<Value>,
    pub cost: Option<Value>,
    pub update_cost: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct BulkPurchasePayload {
    pub supplier_id: Option<Value>,
    pub items: Option<Vec<BulkPurchaseItemPayload>>,
    pub discount: Option<Value>,
    pub shipping_cost: Option<Value>,
    pub payment_type: Option<String>,
    pub deposit: Option<Value>,
    pub replace_invoice_id: Option<Value>,
    pub notes: Option<String>,
    pub driver_name: Option<String>,
    pub vehicle_number: Option<String>,
    pub delivery_date: Option<String>,
    pub delivery_notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListPurchasesQuery {
    pub supplier_id: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ListPurchaseInvoicesQuery {
    pub supplier_id: Option<i64>,
    pub date: Option<String>,
    pub month: Option<u32>,
    pub year: Option<i32>,
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PurchaseItemRecord {
    pub id: i64,
    pub purchase_invoice_id: Option<i64>,
    pub supplier_id: i64,
    pub product_id: i64,
    pub product_name: String,
    pub barcode: Option<String>,
    pub quantity: f64,
    pub cost: f64,
    pub total: f64,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PurchaseInvoiceRecord {
    pub id: i64,
    pub branch_id: i64,
    pub supplier_id: i64,
    pub supplier_name: String,
    pub total: f64,
    pub discount: f64,
    pub shipping_cost: f64,
    pub items_count: i32,
    pub notes: Option<String>,
    pub driver_name: Option<String>,
    pub vehicle_number: Option<String>,
    pub delivery_date: Option<NaiveDate>,
    pub delivery_notes: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<PurchaseItemRecord>>,
}

#[derive(Debug, sqlx::FromRow)]
struct PurchaseItemRow {
    id: i64,
    purchase_invoice_id: Option<i64>,
    supplier_id: i64,
    product_id: i64,
    product_name: String,
    barcode: Option<String>,
    quantity: Decimal,
    cost: Decimal,
    total: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PurchaseInvoiceRow {
    id: i64,
    branch_id: i64,
    supplier_id: i64,
    supplier_name: String,
    total: Decimal,
    discount: Decimal,
    shipping_cost: Decimal,
    items_count: i32,
    notes: Option<String>,
    driver_name: Option<String>,
    vehicle_number: Option<String>,
    delivery_date: Option<NaiveDate>,
    delivery_notes: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct LockedProductRow {
    id: i64,
    price: Decimal,
    cost: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct OldPurchaseItemRow {
    product_id: i64,
    quantity: Decimal,
}

impl From<PurchaseItemRow> for PurchaseItemRecord {
    fn from(r: PurchaseItemRow) -> Self {
        Self {
            id: r.id,
            purchase_invoice_id: r.purchase_invoice_id,
            supplier_id: r.supplier_id,
            product_id: r.product_id,
            product_name: r.product_name,
            barcode: r.barcode,
            quantity: r.quantity.to_f64().unwrap_or(0.0),
            cost: r.cost.to_f64().unwrap_or(0.0),
            total: r.total.to_f64().unwrap_or(0.0),
            notes: r.notes,
            created_at: r.created_at,
        }
    }
}

impl PurchaseInvoiceRow {
    fn into_record(self, items: Option<Vec<PurchaseItemRecord>>) -> PurchaseInvoiceRecord {
        PurchaseInvoiceRecord {
            id: self.id,
            branch_id: self.branch_id,
            supplier_id: self.supplier_id,
            supplier_name: self.supplier_name,
            total: self.total.to_f64().unwrap_or(0.0),
            discount: self.discount.to_f64().unwrap_or(0.0),
            shipping_cost: self.shipping_cost.to_f64().unwrap_or(0.0),
            items_count: self.items_count,
            notes: self.notes,
            driver_name: self.driver_name,
            vehicle_number: self.vehicle_number,
            delivery_date: self.delivery_date,
            delivery_notes: self.delivery_notes,
            created_at: self.created_at,
            items,
        }
    }
}

fn parse_dec(
    val: Option<&Value>,
    field: &str,
    default: Option<Decimal>,
    min: Decimal,
    max: Decimal,
) -> Result<Decimal, ApiError> {
    let raw = match val {
        None | Some(Value::Null) => {
            return default.ok_or_else(|| {
                ApiError::validation("قيمة رقمية مطلوبة", json!({ field: ["Required"] }))
            });
        }
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return default.ok_or_else(|| {
                    ApiError::validation("قيمة رقمية مطلوبة", json!({ field: ["Required"] }))
                });
            }
            t.to_string()
        }
        _ => {
            return Err(ApiError::validation(
                "قيمة رقمية غير صالحة",
                json!({ field: ["Invalid number"] }),
            ));
        }
    };
    let parsed = Decimal::from_str(&raw).map_err(|_| {
        ApiError::validation(
            "قيمة رقمية غير صالحة",
            json!({ field: ["Invalid decimal"] }),
        )
    })?;
    if parsed < min || parsed > max {
        return Err(ApiError::validation(
            "القيمة خارج النطاق المسموح به",
            json!({ field: [format!("Must be between {min} and {max}")] }),
        ));
    }
    Ok(parsed)
}

fn trim_opt(val: Option<String>, max_len: usize) -> Option<String> {
    val.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_len).collect())
}

async fn reverse_purchase_invoice_stock_tx(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    branch_id: i64,
) -> Result<(), ApiError> {
    let old_items: Vec<OldPurchaseItemRow> = sqlx::query_as(
        "SELECT product_id, quantity
         FROM purchases
         WHERE purchase_invoice_id = $1
         ORDER BY product_id ASC",
    )
    .bind(invoice_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut aggregated: BTreeMap<i64, Decimal> = BTreeMap::new();
    for row in old_items {
        *aggregated.entry(row.product_id).or_insert(Decimal::ZERO) += row.quantity;
    }

    for (product_id, qty) in aggregated {
        let updated_qty: Option<Decimal> = sqlx::query_scalar(
            "UPDATE products
             SET quantity = quantity - $1
             WHERE id = $2
               AND branch_id = $3
               AND deleted_at IS NULL
               AND quantity >= $1
             RETURNING quantity",
        )
        .bind(qty)
        .bind(product_id)
        .bind(branch_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let Some(new_qty) = updated_qty else {
            return Err(ApiError::insufficient_stock(
                "المخزون غير كافٍ لعكس فاتورة الشراء",
            ));
        };

        sqlx::query(
            "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
             VALUES ($1, 'delete', $2, $3, $4)",
        )
        .bind(product_id)
        .bind(new_qty)
        .bind(-qty)
        .bind(branch_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    Ok(())
}

struct SupplierPurchaseLedgerParams<'a> {
    branch_id: i64,
    supplier_id: i64,
    invoice_id: i64,
    grand_total: Decimal,
    deposit: Decimal,
    payment_type: &'a str,
    actor_id: i64,
}

async fn record_supplier_ledger_tx(
    tx: &mut Transaction<'_, Postgres>,
    params: SupplierPurchaseLedgerParams<'_>,
) -> Result<(), ApiError> {
    let debit_desc = if params.payment_type == "cash" {
        format!("فاتورة شراء #{} (نقدي)", params.invoice_id)
    } else if params.deposit > Decimal::ZERO {
        format!(
            "فاتورة شراء #{} (عربون {})",
            params.invoice_id,
            params.deposit.round_dp(2)
        )
    } else {
        format!("فاتورة شراء #{}", params.invoice_id)
    };

    sqlx::query(
        "INSERT INTO supplier_ledger
            (branch_id, supplier_id, type, amount, description, purchase_invoice_id, created_by)
         VALUES ($1, $2, 'debit', $3, $4, $5, $6)",
    )
    .bind(params.branch_id)
    .bind(params.supplier_id)
    .bind(params.grand_total)
    .bind(&debit_desc)
    .bind(params.invoice_id)
    .bind(params.actor_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let credit_amount = if params.payment_type == "cash" {
        params.grand_total
    } else {
        params.deposit
    };
    if credit_amount > Decimal::ZERO {
        let credit_desc = if params.payment_type == "cash" {
            format!("سداد نقدي لفاتورة شراء #{}", params.invoice_id)
        } else {
            format!("عربون فاتورة شراء #{}", params.invoice_id)
        };
        sqlx::query(
            "INSERT INTO supplier_ledger
                (branch_id, supplier_id, type, amount, description, purchase_invoice_id, created_by)
             VALUES ($1, $2, 'credit', $3, $4, $5, $6)",
        )
        .bind(params.branch_id)
        .bind(params.supplier_id)
        .bind(credit_amount)
        .bind(&credit_desc)
        .bind(params.invoice_id)
        .bind(params.actor_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    Ok(())
}

/// `POST /api/v1/purchases` — records a single-item purchase and increments stock.
pub async fn create_single(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<SinglePurchasePayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_CREATE)
        .await?;
    let supplier_id = parse_opt_i64(payload.supplier_id.as_ref(), "supplier_id")?
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            ApiError::validation("المورد مطلوب", json!({ "supplier_id": ["Required"] }))
        })?;
    let product_id = parse_opt_i64(payload.product_id.as_ref(), "product_id")?
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            ApiError::validation("المنتج مطلوب", json!({ "product_id": ["Required"] }))
        })?;
    let quantity = parse_dec(
        payload.quantity.as_ref(),
        "quantity",
        None,
        Decimal::ZERO,
        max_qty(),
    )?;
    if quantity <= Decimal::ZERO {
        return Err(ApiError::validation(
            "الكمية يجب أن تكون أكبر من صفر",
            json!({ "quantity": ["Must be > 0"] }),
        ));
    }
    let cost = parse_dec(
        payload.cost.as_ref(),
        "cost",
        None,
        Decimal::ZERO,
        max_money(),
    )?;
    let total = (quantity * cost).round_dp(2);
    if total > max_money() {
        return Err(ApiError::validation(
            "الإجمالي كبير جداً",
            json!({ "cost": ["Line total exceeds max"] }),
        ));
    }
    let notes = trim_opt(payload.notes, 1000);

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let sup_ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM suppliers
            WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(supplier_id)
    .bind(auth.user.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if !sup_ok {
        return Err(ApiError::not_found("المورد غير موجود"));
    }

    let new_qty: Option<Decimal> = sqlx::query_scalar(
        "UPDATE products
         SET quantity = quantity + $1
         WHERE id = $2 AND branch_id = $3 AND deleted_at IS NULL
         RETURNING quantity",
    )
    .bind(quantity)
    .bind(product_id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(updated_qty) = new_qty else {
        return Err(ApiError::not_found("المنتج غير موجود"));
    };

    let purchase_id: i64 = sqlx::query_scalar(
        "INSERT INTO purchases (supplier_id, product_id, quantity, cost, total, notes)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id",
    )
    .bind(supplier_id)
    .bind(product_id)
    .bind(quantity)
    .bind(cost)
    .bind(total)
    .bind(&notes)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    sqlx::query(
        "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
         VALUES ($1, 'purchase', $2, $3, $4)",
    )
    .bind(product_id)
    .bind(updated_qty)
    .bind(quantity)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_purchase",
        "purchase",
        Some(purchase_id),
        None,
        Some(json!({
            "supplier_id": supplier_id,
            "product_id": product_id,
            "quantity": quantity.to_f64().unwrap_or(0.0),
            "cost": cost.to_f64().unwrap_or(0.0),
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success(
            "Purchase recorded and stock updated",
            json!({
                "id": purchase_id,
                "product_id": product_id,
                "quantity": updated_qty.to_f64().unwrap_or(0.0),
            }),
        )),
    )
        .into_response())
}

/// `GET /api/v1/purchases` — flat branch-scoped purchase lines.
pub async fn list_purchases(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListPurchasesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;

    let date_from = match query.date_from.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => {
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                ApiError::validation("تاريخ غير صالح", json!({ "date_from": ["YYYY-MM-DD"] }))
            })?;
            Some(DateTime::<Utc>::from_naive_utc_and_offset(
                d.and_hms_opt(0, 0, 0).expect("midnight"),
                Utc,
            ))
        }
        _ => None,
    };
    let date_to = match query.date_to.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => {
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                ApiError::validation("تاريخ غير صالح", json!({ "date_to": ["YYYY-MM-DD"] }))
            })?;
            Some(DateTime::<Utc>::from_naive_utc_and_offset(
                d.and_hms_opt(23, 59, 59).expect("eod"),
                Utc,
            ))
        }
        _ => None,
    };

    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let offset = (page - 1) * limit;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM purchases pr
         JOIN suppliers s ON s.id = pr.supplier_id
         WHERE s.branch_id = $1
           AND ($2::bigint IS NULL OR pr.supplier_id = $2)
           AND ($3::timestamptz IS NULL OR pr.created_at >= $3)
           AND ($4::timestamptz IS NULL OR pr.created_at <= $4)",
    )
    .bind(branch_id)
    .bind(query.supplier_id)
    .bind(date_from)
    .bind(date_to)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<PurchaseItemRow> = sqlx::query_as(
        "SELECT pr.id, pr.purchase_invoice_id, pr.supplier_id, pr.product_id,
                p.name AS product_name, p.barcode, pr.quantity, pr.cost,
                pr.total, pr.notes, pr.created_at
         FROM purchases pr
         JOIN suppliers s ON s.id = pr.supplier_id
         JOIN products p ON p.id = pr.product_id
         WHERE s.branch_id = $1
           AND ($2::bigint IS NULL OR pr.supplier_id = $2)
           AND ($3::timestamptz IS NULL OR pr.created_at >= $3)
           AND ($4::timestamptz IS NULL OR pr.created_at <= $4)
         ORDER BY pr.created_at DESC, pr.id DESC
         LIMIT $5 OFFSET $6",
    )
    .bind(branch_id)
    .bind(query.supplier_id)
    .bind(date_from)
    .bind(date_to)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data: Vec<PurchaseItemRecord> = rows.into_iter().map(PurchaseItemRecord::from).collect();
    let pages = if total == 0 {
        0
    } else {
        (total + limit - 1) / limit
    };

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
        "pagination": {
            "page": page,
            "per_page": limit,
            "limit": limit,
            "total": total,
            "last_page": pages,
            "pages": pages,
        }
    })))
}

/// `POST /api/v1/purchases/bulk` — creates or replaces a bulk purchase invoice atomically.
pub async fn create_bulk(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<BulkPurchasePayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_CREATE)
        .await?;
    let supplier_id = parse_opt_i64(payload.supplier_id.as_ref(), "supplier_id")?
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            ApiError::validation("المورد مطلوب", json!({ "supplier_id": ["Required"] }))
        })?;

    let raw_items = payload.items.unwrap_or_default();
    if raw_items.is_empty() || raw_items.len() > 500 {
        return Err(ApiError::validation(
            "بنود فاتورة الشراء غير صالحة",
            json!({ "items": ["Must contain between 1 and 500 items"] }),
        ));
    }

    let mut seen = HashSet::with_capacity(raw_items.len());
    let mut validated_items = Vec::with_capacity(raw_items.len());
    let mut subtotal = Decimal::ZERO;
    for (idx, item) in raw_items.into_iter().enumerate() {
        let Some(pid) =
            parse_opt_i64(item.product_id.as_ref(), &format!("items.{idx}.product_id"))?
                .filter(|&id| id > 0)
        else {
            return Err(ApiError::validation(
                "معرّف المنتج غير صالح",
                json!({ format!("items.{idx}.product_id"): ["Must be > 0"] }),
            ));
        };
        if !seen.insert(pid) {
            return Err(ApiError::validation(
                "لا يُسمح بتكرار نفس المنتج",
                json!({ format!("items.{idx}.product_id"): ["Duplicate product"] }),
            ));
        }
        let qty = parse_dec(
            item.quantity.as_ref(),
            &format!("items.{idx}.quantity"),
            None,
            Decimal::ZERO,
            max_qty(),
        )?;
        if qty <= Decimal::ZERO {
            return Err(ApiError::validation(
                "الكمية يجب أن تكون أكبر من صفر",
                json!({ format!("items.{idx}.quantity"): ["Must be > 0"] }),
            ));
        }
        let cost = parse_dec(
            item.cost.as_ref(),
            &format!("items.{idx}.cost"),
            None,
            Decimal::ZERO,
            max_money(),
        )?;
        let line_total = (qty * cost).round_dp(2);
        if line_total > max_money() {
            return Err(ApiError::validation(
                "إجمالي البند كبير جداً",
                json!({ format!("items.{idx}.cost"): ["Exceeds max"] }),
            ));
        }
        let update_cost = parse_opt_bool(
            item.update_cost.as_ref(),
            &format!("items.{idx}.update_cost"),
        )?
        .unwrap_or(false);
        subtotal += line_total;
        validated_items.push((pid, qty, cost, line_total, update_cost));
    }

    let discount = parse_dec(
        payload.discount.as_ref(),
        "discount",
        Some(Decimal::ZERO),
        Decimal::ZERO,
        max_money(),
    )?
    .round_dp(2);
    if discount > subtotal.round_dp(2) {
        return Err(ApiError::validation(
            "الخصم لا يمكن أن يتجاوز المجموع الفرعي",
            json!({ "discount": ["Exceeds subtotal"] }),
        ));
    }
    let shipping_cost = parse_dec(
        payload.shipping_cost.as_ref(),
        "shipping_cost",
        Some(Decimal::ZERO),
        Decimal::ZERO,
        max_money(),
    )?
    .round_dp(2);
    let grand_total = ((subtotal - discount).max(Decimal::ZERO) + shipping_cost).round_dp(2);
    if grand_total > max_money() {
        return Err(ApiError::validation(
            "إجمالي الفاتورة كبير جداً",
            json!({ "total": ["Exceeds max"] }),
        ));
    }

    let payment_type = payload
        .payment_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cash")
        .to_ascii_lowercase();
    if !matches!(payment_type.as_str(), "cash" | "credit") {
        return Err(ApiError::validation(
            "نوع الدفع غير صالح",
            json!({ "payment_type": ["Must be cash or credit"] }),
        ));
    }
    let deposit = parse_dec(
        payload.deposit.as_ref(),
        "deposit",
        Some(Decimal::ZERO),
        Decimal::ZERO,
        max_money(),
    )?
    .round_dp(2);
    if deposit > grand_total {
        return Err(ApiError::validation(
            "العربون لا يمكن أن يتجاوز إجمالي الفاتورة",
            json!({ "deposit": ["Exceeds grand total"] }),
        ));
    }

    let delivery_date = match trim_opt(payload.delivery_date, 20) {
        Some(raw) => Some(NaiveDate::parse_from_str(&raw, "%Y-%m-%d").map_err(|_| {
            ApiError::validation("تاريخ غير صالح", json!({ "delivery_date": ["YYYY-MM-DD"] }))
        })?),
        None => None,
    };
    let notes = trim_opt(payload.notes, 1000);
    let driver_name = trim_opt(payload.driver_name, 100);
    let vehicle_number = trim_opt(payload.vehicle_number, 50);
    let delivery_notes = trim_opt(payload.delivery_notes, 1000);
    let replace_id = parse_opt_i64(payload.replace_invoice_id.as_ref(), "replace_invoice_id")?
        .filter(|&id| id > 0);
    let branch_id = auth.user.branch_id;

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let sup_ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM suppliers
            WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(supplier_id)
    .bind(branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if !sup_ok {
        return Err(ApiError::not_found("المورد غير موجود"));
    }

    let mut sorted_ids: Vec<i64> = validated_items.iter().map(|i| i.0).collect();
    sorted_ids.sort_unstable();
    let locked_products: Vec<LockedProductRow> = sqlx::query_as(
        "SELECT id, price, cost
         FROM products
         WHERE id = ANY($1) AND branch_id = $2 AND deleted_at IS NULL
         ORDER BY id ASC
         FOR UPDATE",
    )
    .bind(&sorted_ids)
    .bind(branch_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let prod_map: HashMap<i64, LockedProductRow> =
        locked_products.into_iter().map(|p| (p.id, p)).collect();
    for pid in &sorted_ids {
        if !prod_map.contains_key(pid) {
            return Err(ApiError::not_found(format!("Product ID {pid} not found")));
        }
    }

    let invoice_id: i64 = if let Some(rep_id) = replace_id {
        let orig_supplier: Option<i64> = sqlx::query_scalar(
            "SELECT supplier_id
             FROM purchase_invoices
             WHERE id = $1 AND branch_id = $2
             FOR UPDATE",
        )
        .bind(rep_id)
        .bind(branch_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let Some(orig_sup) = orig_supplier else {
            return Err(ApiError::not_found("فاتورة الشراء غير موجودة"));
        };
        if orig_sup != supplier_id {
            return Err(ApiError::conflict(
                "Replacement supplier does not match original invoice",
            ));
        }

        reverse_purchase_invoice_stock_tx(&mut tx, rep_id, branch_id).await?;
        sqlx::query("DELETE FROM purchases WHERE purchase_invoice_id = $1")
            .bind(rep_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        sqlx::query(
            "DELETE FROM supplier_ledger WHERE purchase_invoice_id = $1 AND branch_id = $2",
        )
        .bind(rep_id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        sqlx::query(
            "UPDATE purchase_invoices
             SET total = $1, discount = $2, shipping_cost = $3, items_count = $4,
                 notes = $5, driver_name = $6, vehicle_number = $7,
                 delivery_date = $8, delivery_notes = $9
             WHERE id = $10 AND branch_id = $11",
        )
        .bind(grand_total)
        .bind(discount)
        .bind(shipping_cost)
        .bind(validated_items.len() as i32)
        .bind(&notes)
        .bind(&driver_name)
        .bind(&vehicle_number)
        .bind(delivery_date)
        .bind(&delivery_notes)
        .bind(rep_id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        rep_id
    } else {
        sqlx::query_scalar(
            "INSERT INTO purchase_invoices (
                branch_id, supplier_id, total, discount, shipping_cost, items_count,
                notes, driver_name, vehicle_number, delivery_date, delivery_notes
             )
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             RETURNING id",
        )
        .bind(branch_id)
        .bind(supplier_id)
        .bind(grand_total)
        .bind(discount)
        .bind(shipping_cost)
        .bind(validated_items.len() as i32)
        .bind(&notes)
        .bind(&driver_name)
        .bind(&vehicle_number)
        .bind(delivery_date)
        .bind(&delivery_notes)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
    };

    let items_processed = validated_items.len();
    for (pid, qty, cost, line_total, update_cost) in validated_items {
        sqlx::query(
            "INSERT INTO purchases
                (purchase_invoice_id, supplier_id, product_id, quantity, cost, total)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(invoice_id)
        .bind(supplier_id)
        .bind(pid)
        .bind(qty)
        .bind(cost)
        .bind(line_total)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let new_qty: Decimal = if update_cost {
            let old = prod_map.get(&pid).expect("locked");
            if old.cost != cost {
                sqlx::query(
                    "INSERT INTO price_history
                        (product_id, old_price, new_price, old_cost, new_cost, changed_by)
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(pid)
                .bind(old.price)
                .bind(old.price)
                .bind(old.cost)
                .bind(cost)
                .bind(auth.user.id)
                .execute(&mut *tx)
                .await
                .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
            }
            sqlx::query_scalar(
                "UPDATE products
                 SET quantity = quantity + $1, cost = $2
                 WHERE id = $3 AND branch_id = $4
                 RETURNING quantity",
            )
            .bind(qty)
            .bind(cost)
            .bind(pid)
            .bind(branch_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
        } else {
            sqlx::query_scalar(
                "UPDATE products
                 SET quantity = quantity + $1
                 WHERE id = $2 AND branch_id = $3
                 RETURNING quantity",
            )
            .bind(qty)
            .bind(pid)
            .bind(branch_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
        };

        sqlx::query(
            "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
             VALUES ($1, 'purchase', $2, $3, $4)",
        )
        .bind(pid)
        .bind(new_qty)
        .bind(qty)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    record_supplier_ledger_tx(
        &mut tx,
        SupplierPurchaseLedgerParams {
            branch_id,
            supplier_id,
            invoice_id,
            grand_total,
            deposit,
            payment_type: &payment_type,
            actor_id: auth.user.id,
        },
    )
    .await?;

    let is_update = replace_id.is_some();
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        if is_update {
            "replace_purchase_invoice"
        } else {
            "create_purchase_invoice"
        },
        "purchase_invoice",
        Some(invoice_id),
        None,
        Some(json!({
            "supplier_id": supplier_id,
            "total": grand_total.to_f64().unwrap_or(0.0),
            "items_count": items_processed,
            "payment_type": payment_type,
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let (status, msg) = if is_update {
        (StatusCode::OK, "Purchase invoice updated")
    } else {
        (StatusCode::CREATED, "Bulk purchase recorded")
    };
    Ok((
        status,
        Json(ApiResponse::success(
            msg,
            json!({
                "invoice_id": invoice_id,
                "items_processed": items_processed,
            }),
        )),
    )
        .into_response())
}

/// `GET /api/v1/purchase-invoices` — paginated list of purchase invoices.
pub async fn list_invoices(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListPurchaseInvoicesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;

    let mut date_start: Option<DateTime<Utc>> = None;
    let mut date_end: Option<DateTime<Utc>> = None;
    if let Some(raw_date) = query
        .date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = NaiveDate::parse_from_str(raw_date, "%Y-%m-%d").map_err(|_| {
            ApiError::validation("تاريخ غير صالح", json!({ "date": ["YYYY-MM-DD"] }))
        })?;
        let start_naive: NaiveDateTime = parsed.and_hms_opt(0, 0, 0).expect("midnight");
        date_start = Some(DateTime::from_naive_utc_and_offset(start_naive, Utc));
        date_end = Some(DateTime::from_naive_utc_and_offset(
            start_naive + chrono::Duration::days(1),
            Utc,
        ));
    } else if let (Some(month), Some(year)) = (query.month, query.year) {
        if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
            return Err(ApiError::validation(
                "الشهر أو السنة غير صالحة",
                json!({ "month": ["Invalid range"] }),
            ));
        }
        let s = NaiveDate::from_ymd_opt(year, month, 1).expect("start");
        let (ny, nm) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let e = NaiveDate::from_ymd_opt(ny, nm, 1).expect("end");
        date_start = Some(DateTime::from_naive_utc_and_offset(
            s.and_hms_opt(0, 0, 0).expect("midnight"),
            Utc,
        ));
        date_end = Some(DateTime::from_naive_utc_and_offset(
            e.and_hms_opt(0, 0, 0).expect("midnight"),
            Utc,
        ));
    }

    let search_raw = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let search_id: Option<i64> = search_raw
        .as_deref()
        .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse::<i64>().ok());
    let search_like: Option<String> = if search_id.is_none() {
        search_raw.as_ref().map(|s| format!("%{s}%"))
    } else {
        None
    };

    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let offset = (page - 1) * limit;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM purchase_invoices pi
         JOIN suppliers s ON s.id = pi.supplier_id
         WHERE pi.branch_id = $1
           AND ($2::bigint IS NULL OR pi.supplier_id = $2)
           AND ($3::timestamptz IS NULL OR pi.created_at >= $3)
           AND ($4::timestamptz IS NULL OR pi.created_at < $4)
           AND ($5::bigint IS NULL OR pi.id = $5)
           AND ($6::text IS NULL OR s.name ILIKE $6)",
    )
    .bind(branch_id)
    .bind(query.supplier_id)
    .bind(date_start)
    .bind(date_end)
    .bind(search_id)
    .bind(&search_like)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<PurchaseInvoiceRow> = sqlx::query_as(
        "SELECT pi.id, pi.branch_id, pi.supplier_id, s.name AS supplier_name,
                pi.total, pi.discount, pi.shipping_cost, pi.items_count,
                pi.notes, pi.driver_name, pi.vehicle_number,
                pi.delivery_date, pi.delivery_notes, pi.created_at
         FROM purchase_invoices pi
         JOIN suppliers s ON s.id = pi.supplier_id
         WHERE pi.branch_id = $1
           AND ($2::bigint IS NULL OR pi.supplier_id = $2)
           AND ($3::timestamptz IS NULL OR pi.created_at >= $3)
           AND ($4::timestamptz IS NULL OR pi.created_at < $4)
           AND ($5::bigint IS NULL OR pi.id = $5)
           AND ($6::text IS NULL OR s.name ILIKE $6)
         ORDER BY pi.created_at DESC, pi.id DESC
         LIMIT $7 OFFSET $8",
    )
    .bind(branch_id)
    .bind(query.supplier_id)
    .bind(date_start)
    .bind(date_end)
    .bind(search_id)
    .bind(&search_like)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data: Vec<PurchaseInvoiceRecord> = rows.into_iter().map(|r| r.into_record(None)).collect();
    let pages = if total == 0 {
        0
    } else {
        (total + limit - 1) / limit
    };

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
        "pagination": {
            "page": page,
            "per_page": limit,
            "limit": limit,
            "total": total,
            "last_page": pages,
            "pages": pages,
        }
    })))
}

/// `GET /api/v1/purchase-invoices/{id}` — purchase invoice header + line items.
pub async fn show_invoice(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<PurchaseInvoiceRecord>>, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_VIEW).await?;
    let pool = require_pool(&state)?;
    let header: Option<PurchaseInvoiceRow> = sqlx::query_as(
        "SELECT pi.id, pi.branch_id, pi.supplier_id, s.name AS supplier_name,
                pi.total, pi.discount, pi.shipping_cost, pi.items_count,
                pi.notes, pi.driver_name, pi.vehicle_number,
                pi.delivery_date, pi.delivery_notes, pi.created_at
         FROM purchase_invoices pi
         JOIN suppliers s ON s.id = pi.supplier_id
         WHERE pi.id = $1 AND pi.branch_id = $2",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(row) = header else {
        return Err(ApiError::not_found("فاتورة الشراء غير موجودة"));
    };

    let item_rows: Vec<PurchaseItemRow> = sqlx::query_as(
        "SELECT pr.id, pr.purchase_invoice_id, pr.supplier_id, pr.product_id,
                p.name AS product_name, p.barcode, pr.quantity, pr.cost,
                pr.total, pr.notes, pr.created_at
         FROM purchases pr
         JOIN products p ON p.id = pr.product_id
         WHERE pr.purchase_invoice_id = $1
         ORDER BY pr.id ASC",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let items: Vec<PurchaseItemRecord> = item_rows
        .into_iter()
        .map(PurchaseItemRecord::from)
        .collect();
    Ok(Json(ApiResponse::success(
        "success",
        row.into_record(Some(items)),
    )))
}

/// `DELETE /api/v1/purchase-invoices/{id}` — reverses stock and removes invoice & ledger entries.
pub async fn destroy_invoice(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_PURCHASES_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM purchase_invoices WHERE id = $1 AND branch_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if exists.is_none() {
        return Err(ApiError::not_found("فاتورة الشراء غير موجودة"));
    }

    reverse_purchase_invoice_stock_tx(&mut tx, id, branch_id).await?;

    sqlx::query("DELETE FROM purchases WHERE purchase_invoice_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    sqlx::query("DELETE FROM supplier_ledger WHERE purchase_invoice_id = $1 AND branch_id = $2")
        .bind(id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let deleted = sqlx::query("DELETE FROM purchase_invoices WHERE id = $1 AND branch_id = $2")
        .bind(id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() != 1 {
        return Err(ApiError::conflict("Purchase invoice changed concurrently"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_purchase_invoice",
        "purchase_invoice",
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
        "Purchase invoice deleted and stock restored",
        json!(null),
    )))
}
