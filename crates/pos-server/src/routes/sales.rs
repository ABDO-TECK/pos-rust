use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use pos_core::permissions::{
    PERM_INVOICES_CREATE, PERM_INVOICES_DELETE, PERM_INVOICES_UPDATE_RESERVED,
    PERM_INVOICES_UPDATE_STATUS, PERM_INVOICES_VIEW, PERM_SALES_DISCOUNT,
    PERM_SALES_OVERRIDE_PRICE,
};
use pos_core::{ApiResponse, AppError};
use pos_db::{dispatch_job, log_audit_in_tx, PgPool};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::parse_opt_i64;
use crate::state::AppState;

const ALLOWED_PAYMENT_METHODS: &[&str] = &[
    "cash",
    "card",
    "vodafone_cash",
    "instapay",
    "other_wallet",
    "credit",
];

fn max_money() -> Decimal {
    Decimal::new(9_999_999_999, 2) // 99,999,999.99
}

fn max_quantity() -> Decimal {
    Decimal::new(9_999_999_999, 3) // 9,999,999.999
}

#[derive(Debug, Deserialize)]
pub struct ListSalesQuery {
    pub date: Option<String>,
    pub month: Option<u32>,
    pub year: Option<i32>,
    pub status: Option<String>,
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct NewCustomerPayload {
    pub name: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaleItemPayload {
    pub product_id: Option<Value>,
    pub quantity: Option<Value>,
    pub price: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct SalePayload {
    pub idempotency_key: Option<String>,
    pub items: Option<Vec<SaleItemPayload>>,
    pub payment_method: Option<String>,
    pub discount: Option<Value>,
    pub amount_paid: Option<Value>,
    pub customer_id: Option<Value>,
    pub new_customer: Option<NewCustomerPayload>,
    pub invoice_id: Option<Value>,
    pub status: Option<String>,
    pub driver_name: Option<String>,
    pub vehicle_number: Option<String>,
    pub shipping_cost: Option<Value>,
    pub delivery_date: Option<String>,
    pub delivery_notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSaleStatusPayload {
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvoiceItemRecord {
    pub id: i64,
    pub invoice_id: i64,
    pub product_id: i64,
    pub product_name: String,
    pub barcode: Option<String>,
    pub unit_type: String,
    pub size_name: Option<String>,
    pub sell_by_weight: bool,
    pub quantity: f64,
    pub price: f64,
    pub unit_cost: f64,
    pub subtotal: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvoiceRecord {
    pub id: i64,
    pub branch_id: i64,
    pub user_id: i64,
    pub cashier_name: String,
    pub customer_id: Option<i64>,
    pub customer_name: Option<String>,
    pub subtotal: f64,
    pub discount: f64,
    pub tax: f64,
    pub shipping_cost: f64,
    pub total: f64,
    pub payment_method: String,
    pub amount_paid: f64,
    pub change_due: f64,
    pub amount_due: f64,
    pub status: String,
    pub driver_name: Option<String>,
    pub vehicle_number: Option<String>,
    pub delivery_date: Option<NaiveDate>,
    pub delivery_notes: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<InvoiceItemRecord>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LowStockAlertRecord {
    pub id: i64,
    pub name: String,
    pub quantity: f64,
    pub low_stock_threshold: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct InvoiceRow {
    id: i64,
    branch_id: i64,
    user_id: i64,
    cashier_name: String,
    customer_id: Option<i64>,
    customer_name: Option<String>,
    subtotal: Decimal,
    discount: Decimal,
    tax: Decimal,
    shipping_cost: Decimal,
    total: Decimal,
    payment_method: String,
    amount_paid: Decimal,
    change_due: Decimal,
    amount_due: Decimal,
    status: String,
    driver_name: Option<String>,
    vehicle_number: Option<String>,
    delivery_date: Option<NaiveDate>,
    delivery_notes: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct InvoiceItemRow {
    id: i64,
    invoice_id: i64,
    product_id: i64,
    product_name: String,
    barcode: Option<String>,
    unit_type: String,
    size_name: Option<String>,
    sell_by_weight: bool,
    quantity: Decimal,
    price: Decimal,
    unit_cost: Decimal,
    subtotal: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct LockedProductRow {
    id: i64,
    name: String,
    price: Decimal,
    cost: Decimal,
    quantity: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct LowStockAlertRow {
    id: i64,
    name: String,
    quantity: Decimal,
    low_stock_threshold: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct IdempotencyRow {
    request_hash: String,
    response_code: Option<i16>,
    response_message: Option<String>,
    response_json: Option<Value>,
    completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct OldInvoiceItemRow {
    product_id: i64,
    quantity: Decimal,
}

#[derive(Debug)]
struct ValidatedItem {
    product_id: i64,
    quantity: Decimal,
    price: Option<Decimal>,
}

#[derive(Debug)]
struct EnrichedItem {
    product_id: i64,
    quantity: Decimal,
    price: Decimal,
    unit_cost: Decimal,
    subtotal: Decimal,
}

#[derive(Debug)]
struct ValidatedNewCustomer {
    name: String,
    phone: Option<String>,
    address: Option<String>,
}

#[derive(Debug)]
struct ValidatedSaleInput {
    idempotency_key: String,
    request_hash: String,
    items: Vec<ValidatedItem>,
    payment_method: String,
    discount: Decimal,
    amount_paid: Option<Decimal>,
    customer_id: Option<i64>,
    new_customer: Option<ValidatedNewCustomer>,
    replace_invoice_id: Option<i64>,
    status: String,
    driver_name: Option<String>,
    vehicle_number: Option<String>,
    shipping_cost: Decimal,
    delivery_date: Option<NaiveDate>,
    delivery_notes: Option<String>,
}

#[derive(Debug)]
struct SaleTotals {
    subtotal: Decimal,
    discount: Decimal,
    tax: Decimal,
    shipping_cost: Decimal,
    total: Decimal,
    amount_paid: Decimal,
    change_due: Decimal,
    amount_due: Decimal,
}

#[derive(Debug)]
struct SaleSettings {
    tax_enabled: bool,
    tax_rate: Decimal,
    prevent_negative_stock: bool,
}

enum IdempotencyResolution {
    Missing,
    Replay {
        code: u16,
        message: String,
        data: Value,
    },
    Conflict(String),
    Pending(String),
}

impl InvoiceRow {
    fn into_record(self, items: Option<Vec<InvoiceItemRecord>>) -> InvoiceRecord {
        InvoiceRecord {
            id: self.id,
            branch_id: self.branch_id,
            user_id: self.user_id,
            cashier_name: self.cashier_name,
            customer_id: self.customer_id,
            customer_name: self.customer_name,
            subtotal: self.subtotal.to_f64().unwrap_or(0.0),
            discount: self.discount.to_f64().unwrap_or(0.0),
            tax: self.tax.to_f64().unwrap_or(0.0),
            shipping_cost: self.shipping_cost.to_f64().unwrap_or(0.0),
            total: self.total.to_f64().unwrap_or(0.0),
            payment_method: self.payment_method,
            amount_paid: self.amount_paid.to_f64().unwrap_or(0.0),
            change_due: self.change_due.to_f64().unwrap_or(0.0),
            amount_due: self.amount_due.to_f64().unwrap_or(0.0),
            status: self.status,
            driver_name: self.driver_name,
            vehicle_number: self.vehicle_number,
            delivery_date: self.delivery_date,
            delivery_notes: self.delivery_notes,
            created_at: self.created_at,
            items,
        }
    }
}

impl From<InvoiceItemRow> for InvoiceItemRecord {
    fn from(row: InvoiceItemRow) -> Self {
        Self {
            id: row.id,
            invoice_id: row.invoice_id,
            product_id: row.product_id,
            product_name: row.product_name,
            barcode: row.barcode,
            unit_type: row.unit_type,
            size_name: row.size_name,
            sell_by_weight: row.sell_by_weight,
            quantity: row.quantity.to_f64().unwrap_or(0.0),
            price: row.price.to_f64().unwrap_or(0.0),
            unit_cost: row.unit_cost.to_f64().unwrap_or(0.0),
            subtotal: row.subtotal.to_f64().unwrap_or(0.0),
        }
    }
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), canonicalize_json(v));
            }
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

fn hash_sale_request(payload: &Value) -> String {
    let canonical = canonicalize_json(payload);
    let serialized = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(serialized.as_bytes());
    hex::encode(digest)
}

fn parse_decimal_opt(
    val: Option<&Value>,
    field: &str,
    min: Decimal,
    max: Decimal,
) -> Result<Option<Decimal>, ApiError> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let raw = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed.to_string()
        }
        _ => {
            return Err(ApiError::validation(
                "قيمة رقمية غير صالحة",
                json!({ field: ["Must be a valid number"] }),
            ));
        }
    };
    let parsed = Decimal::from_str(&raw).map_err(|_| {
        ApiError::validation(
            "قيمة رقمية غير صالحة",
            json!({ field: ["Invalid decimal value"] }),
        )
    })?;
    if parsed < min || parsed > max {
        return Err(ApiError::validation(
            "القيمة خارج النطاق المسموح به",
            json!({ field: [format!("Must be between {min} and {max}")] }),
        ));
    }
    Ok(Some(parsed))
}

fn trim_opt_max(
    val: Option<String>,
    field: &str,
    max_len: usize,
) -> Result<Option<String>, ApiError> {
    let Some(raw) = val else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_len {
        return Err(ApiError::validation(
            "النص يتجاوز الحد الأقصى المسموح به",
            json!({ field: [format!("Maximum length is {max_len} characters")] }),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_sale_payload(
    payload: SalePayload,
    path_invoice_id: Option<i64>,
) -> Result<ValidatedSaleInput, ApiError> {
    let raw_key = payload.idempotency_key.unwrap_or_default();
    let trimmed_key = raw_key.trim();
    let parsed_uuid = Uuid::parse_str(trimmed_key).map_err(|_| {
        ApiError::validation(
            "مفتاح منع التكرار غير صالح",
            json!({ "idempotency_key": ["Must be a valid UUID v4"] }),
        )
    })?;
    if parsed_uuid.get_version_num() != 4 {
        return Err(ApiError::validation(
            "مفتاح منع التكرار يجب أن يكون UUID v4",
            json!({ "idempotency_key": ["Must be UUID v4"] }),
        ));
    }
    let idempotency_key = parsed_uuid.hyphenated().to_string();

    let payment_method = payload
        .payment_method
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !ALLOWED_PAYMENT_METHODS.contains(&payment_method.as_str()) {
        return Err(ApiError::validation(
            "طريقة الدفع غير صالحة",
            json!({ "payment_method": ["Unsupported payment method"] }),
        ));
    }

    let status = payload
        .status
        .unwrap_or_else(|| "completed".to_string())
        .trim()
        .to_ascii_lowercase();
    if !matches!(status.as_str(), "completed" | "reserved") {
        return Err(ApiError::validation(
            "حالة الفاتورة غير صالحة",
            json!({ "status": ["Status must be completed or reserved"] }),
        ));
    }

    let raw_items = payload.items.unwrap_or_default();
    if raw_items.is_empty() {
        return Err(ApiError::bad_request("السلة فارغة"));
    }
    if raw_items.len() > 500 {
        return Err(ApiError::bad_request(
            "لا يمكن أن تحتوي الفاتورة على أكثر من 500 منتج",
        ));
    }

    let mut seen_ids = HashSet::with_capacity(raw_items.len());
    let mut items = Vec::with_capacity(raw_items.len());
    let mut canonical_items = Vec::with_capacity(raw_items.len());
    for (idx, item) in raw_items.into_iter().enumerate() {
        let Some(product_id) =
            parse_opt_i64(item.product_id.as_ref(), &format!("items.{idx}.product_id"))?
                .filter(|&id| id > 0)
        else {
            return Err(ApiError::validation(
                "بيانات المنتج غير صالحة",
                json!({ format!("items.{idx}.product_id"): ["Must be a positive integer"] }),
            ));
        };
        if !seen_ids.insert(product_id) {
            return Err(ApiError::validation(
                "لا يُسمح بتكرار نفس المنتج داخل الفاتورة",
                json!({
                    format!("items.{idx}.product_id"): ["Duplicate products are not allowed"]
                }),
            ));
        }

        let qty = parse_decimal_opt(
            item.quantity.as_ref(),
            &format!("items.{idx}.quantity"),
            Decimal::ZERO,
            max_quantity(),
        )?
        .ok_or_else(|| {
            ApiError::validation(
                "الكمية مطلوبة",
                json!({ format!("items.{idx}.quantity"): ["Quantity is required"] }),
            )
        })?;
        if qty <= Decimal::ZERO {
            return Err(ApiError::validation(
                "الكمية يجب أن تكون أكبر من الصفر",
                json!({ format!("items.{idx}.quantity"): ["Quantity must be greater than zero"] }),
            ));
        }

        let price = parse_decimal_opt(
            item.price.as_ref(),
            &format!("items.{idx}.price"),
            Decimal::ZERO,
            max_money(),
        )?;

        let mut c_item = json!({
            "product_id": product_id,
            "quantity": qty.normalize().to_string(),
        });
        if let Some(p) = price {
            c_item["price"] = Value::String(p.normalize().to_string());
        }
        canonical_items.push(c_item);
        items.push(ValidatedItem {
            product_id,
            quantity: qty,
            price,
        });
    }

    let discount = parse_decimal_opt(
        payload.discount.as_ref(),
        "discount",
        Decimal::ZERO,
        max_money(),
    )?
    .unwrap_or(Decimal::ZERO);
    let shipping_cost = parse_decimal_opt(
        payload.shipping_cost.as_ref(),
        "shipping_cost",
        Decimal::ZERO,
        max_money(),
    )?
    .unwrap_or(Decimal::ZERO);
    let amount_paid = parse_decimal_opt(
        payload.amount_paid.as_ref(),
        "amount_paid",
        Decimal::ZERO,
        max_money(),
    )?;

    let customer_id =
        parse_opt_i64(payload.customer_id.as_ref(), "customer_id")?.filter(|&id| id > 0);
    let new_customer = match payload.new_customer {
        Some(nc) => {
            if customer_id.is_some() {
                return Err(ApiError::validation(
                    "اختر عميلاً موجوداً أو أضف عميلاً جديداً فقط",
                    json!({ "customer": ["Choose either customer_id or new_customer"] }),
                ));
            }
            let name = trim_opt_max(nc.name, "new_customer.name", 200)?.ok_or_else(|| {
                ApiError::validation(
                    "اسم العميل مطلوب",
                    json!({ "new_customer.name": ["Customer name is required"] }),
                )
            })?;
            Some(ValidatedNewCustomer {
                name,
                phone: trim_opt_max(nc.phone, "new_customer.phone", 30)?,
                address: trim_opt_max(nc.address, "new_customer.address", 1000)?,
            })
        }
        None => None,
    };

    let payload_invoice_id =
        parse_opt_i64(payload.invoice_id.as_ref(), "invoice_id")?.filter(|&id| id > 0);
    let replace_invoice_id = match (path_invoice_id, payload_invoice_id) {
        (Some(p_id), Some(b_id)) if p_id != b_id => {
            return Err(ApiError::validation(
                "معرّف الفاتورة غير متطابق",
                json!({ "invoice_id": ["Must match path parameter"] }),
            ));
        }
        (Some(p_id), _) => Some(p_id),
        (None, Some(b_id)) => Some(b_id),
        (None, None) => None,
    };

    let delivery_date = match trim_opt_max(payload.delivery_date, "delivery_date", 20)? {
        Some(raw) => Some(NaiveDate::parse_from_str(&raw, "%Y-%m-%d").map_err(|_| {
            ApiError::validation(
                "تاريخ التسليم غير صالح",
                json!({ "delivery_date": ["Expected YYYY-MM-DD"] }),
            )
        })?),
        None => None,
    };
    let driver_name = trim_opt_max(payload.driver_name, "driver_name", 100)?;
    let vehicle_number = trim_opt_max(payload.vehicle_number, "vehicle_number", 50)?;
    let delivery_notes = trim_opt_max(payload.delivery_notes, "delivery_notes", 1000)?;

    let hash_payload = json!({
        "items": canonical_items,
        "payment_method": payment_method,
        "discount": discount.normalize().to_string(),
        "amount_paid": amount_paid.map(|d| d.normalize().to_string()),
        "customer_id": customer_id,
        "new_customer": new_customer.as_ref().map(|c| json!({
            "name": c.name,
            "phone": c.phone,
            "address": c.address,
        })),
        "invoice_id": replace_invoice_id,
        "status": status,
        "driver_name": driver_name,
        "vehicle_number": vehicle_number,
        "shipping_cost": shipping_cost.normalize().to_string(),
        "delivery_date": delivery_date.map(|d| d.to_string()),
        "delivery_notes": delivery_notes,
    });
    let request_hash = hash_sale_request(&hash_payload);

    Ok(ValidatedSaleInput {
        idempotency_key,
        request_hash,
        items,
        payment_method,
        discount,
        amount_paid,
        customer_id,
        new_customer,
        replace_invoice_id,
        status,
        driver_name,
        vehicle_number,
        shipping_cost,
        delivery_date,
        delivery_notes,
    })
}

async fn resolve_idempotency(
    pool: &PgPool,
    branch_id: i64,
    key: &str,
    request_hash: &str,
) -> Result<IdempotencyResolution, ApiError> {
    let record: Option<IdempotencyRow> = sqlx::query_as(
        "SELECT request_hash, response_code, response_message, response_json, completed_at
         FROM sale_idempotency_keys
         WHERE branch_id = $1 AND idempotency_key = $2
         LIMIT 1",
    )
    .bind(branch_id)
    .bind(key)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(row) = record else {
        return Ok(IdempotencyResolution::Missing);
    };

    let same_hash: bool = row
        .request_hash
        .trim()
        .as_bytes()
        .ct_eq(request_hash.as_bytes())
        .into();
    if !same_hash {
        return Ok(IdempotencyResolution::Conflict(
            "Idempotency key was already used with a different sale payload".to_string(),
        ));
    }

    if row.completed_at.is_none() || row.response_json.is_none() {
        return Ok(IdempotencyResolution::Pending(
            "A sale with this idempotency key is still being processed".to_string(),
        ));
    }

    let code = u16::try_from(row.response_code.unwrap_or(200)).unwrap_or(200);
    let message = row
        .response_message
        .unwrap_or_else(|| "Sale completed".to_string());
    let data = row.response_json.unwrap_or_else(|| json!({}));

    Ok(IdempotencyResolution::Replay {
        code,
        message,
        data,
    })
}

fn idempotency_response(
    key: &str,
    resolution: IdempotencyResolution,
) -> Result<Response, ApiError> {
    match resolution {
        IdempotencyResolution::Replay {
            code,
            message,
            mut data,
        } => {
            if let Some(obj) = data.as_object_mut() {
                obj.insert(
                    "idempotency".to_string(),
                    json!({ "key": key, "replayed": true }),
                );
            }
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
            Ok((status, Json(ApiResponse::success(message, data))).into_response())
        }
        IdempotencyResolution::Conflict(msg) | IdempotencyResolution::Pending(msg) => Err(
            ApiError::idempotency_conflict(msg.clone(), Some(json!({ "idempotency_key": [msg] }))),
        ),
        IdempotencyResolution::Missing => Err(ApiError::internal("Idempotency state missing")),
    }
}

async fn load_sale_settings(tx: &mut Transaction<'_, Postgres>) -> Result<SaleSettings, ApiError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value
         FROM settings
         WHERE key IN ('tax_enabled', 'tax_rate', 'prevent_negative_stock')",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut tax_enabled = false;
    let mut tax_rate = Decimal::from(15);
    let mut prevent_negative_stock = true;

    for (k, v) in rows {
        let trimmed = v.trim();
        match k.as_str() {
            "tax_enabled" => {
                tax_enabled = matches!(trimmed, "1" | "true" | "TRUE" | "yes" | "on");
            }
            "tax_rate" => {
                if let Ok(parsed) = Decimal::from_str(trimmed) {
                    if parsed >= Decimal::ZERO && parsed <= Decimal::from(100) {
                        tax_rate = parsed;
                    }
                }
            }
            "prevent_negative_stock" => {
                prevent_negative_stock = !matches!(trimmed, "0" | "false" | "FALSE" | "no" | "off");
            }
            _ => {}
        }
    }

    Ok(SaleSettings {
        tax_enabled,
        tax_rate,
        prevent_negative_stock,
    })
}

async fn fetch_invoice_items_tx(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    branch_id: i64,
) -> Result<Vec<InvoiceItemRecord>, ApiError> {
    let rows: Vec<InvoiceItemRow> = sqlx::query_as(
        "SELECT ii.id, ii.invoice_id, ii.product_id, p.name AS product_name,
                p.barcode, p.unit_type, p.size_name, p.sell_by_weight,
                ii.quantity, ii.price, ii.unit_cost, ii.subtotal
         FROM invoice_items ii
         JOIN products p ON p.id = ii.product_id
         JOIN invoices i ON i.id = ii.invoice_id
         WHERE ii.invoice_id = $1 AND i.branch_id = $2
         ORDER BY ii.id ASC",
    )
    .bind(invoice_id)
    .bind(branch_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(rows.into_iter().map(InvoiceItemRecord::from).collect())
}

async fn fetch_invoice_by_id_tx(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    branch_id: i64,
) -> Result<Option<InvoiceRecord>, ApiError> {
    let row: Option<InvoiceRow> = sqlx::query_as(
        "SELECT i.id, i.branch_id, i.user_id, u.name AS cashier_name,
                i.customer_id, c.name AS customer_name,
                i.subtotal, i.discount, i.tax, i.shipping_cost, i.total,
                i.payment_method, i.amount_paid, i.change_due, i.amount_due,
                i.status, i.driver_name, i.vehicle_number, i.delivery_date,
                i.delivery_notes, i.created_at
         FROM invoices i
         JOIN users u ON u.id = i.user_id
         LEFT JOIN customers c ON c.id = i.customer_id AND c.branch_id = i.branch_id
         WHERE i.id = $1 AND i.branch_id = $2 AND i.deleted_at IS NULL",
    )
    .bind(invoice_id)
    .bind(branch_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(header) = row else {
        return Ok(None);
    };
    let items = fetch_invoice_items_tx(tx, invoice_id, branch_id).await?;
    Ok(Some(header.into_record(Some(items))))
}

fn calculate_totals(
    items: &[EnrichedItem],
    input: &ValidatedSaleInput,
    settings: &SaleSettings,
) -> Result<SaleTotals, ApiError> {
    let subtotal: Decimal = items.iter().map(|i| i.subtotal).sum();
    if subtotal > max_money() {
        return Err(ApiError::validation(
            "إجمالي الفاتورة كبير جداً",
            json!({ "items": ["Sale subtotal exceeds maximum allowed value"] }),
        ));
    }
    if input.discount > subtotal {
        return Err(ApiError::validation(
            "الخصم يجب أن يكون بين الصفر والمجموع الفرعي",
            json!({ "discount": ["Discount must be between zero and the subtotal"] }),
        ));
    }

    let taxable = subtotal - input.discount;
    let tax = if settings.tax_enabled {
        (taxable * settings.tax_rate / Decimal::from(100)).round_dp(2)
    } else {
        Decimal::ZERO
    };
    let total = (taxable + tax + input.shipping_cost).round_dp(2);
    if total > max_money() {
        return Err(ApiError::validation(
            "الإجمالي النهائي كبير جداً",
            json!({ "total": ["Sale total exceeds maximum allowed value"] }),
        ));
    }

    let mut amount_paid = input.amount_paid.unwrap_or(total);
    if input.replace_invoice_id.is_some() && input.payment_method != "credit" && amount_paid > total
    {
        amount_paid = total;
    }

    let change_due = (amount_paid - total).max(Decimal::ZERO).round_dp(2);
    let amount_due = (total - amount_paid).max(Decimal::ZERO).round_dp(2);

    Ok(SaleTotals {
        subtotal: subtotal.round_dp(2),
        discount: input.discount.round_dp(2),
        tax,
        shipping_cost: input.shipping_cost.round_dp(2),
        total,
        amount_paid: amount_paid.round_dp(2),
        change_due,
        amount_due,
    })
}

struct CustomerLedgerParams<'a> {
    branch_id: i64,
    customer_id: i64,
    invoice_id: i64,
    totals: &'a SaleTotals,
    actor_id: i64,
    status: &'a str,
    payment_method: &'a str,
}

async fn record_customer_ledger_tx(
    tx: &mut Transaction<'_, Postgres>,
    params: CustomerLedgerParams<'_>,
) -> Result<(), ApiError> {
    let effective_payment = (params.totals.total - params.totals.amount_due).max(Decimal::ZERO);
    let payment_desc = if params.payment_method == "credit" && effective_payment > Decimal::ZERO {
        format!(" (عربون {})", effective_payment.round_dp(2))
    } else {
        String::new()
    };
    let status_marker = if params.status == "reserved" {
        " 🕒 (محجوزة - لم تُسلم)"
    } else {
        ""
    };
    let debit_desc = format!(
        "فاتورة بيع #{}{payment_desc}{status_marker}",
        params.invoice_id
    );

    sqlx::query(
        "INSERT INTO customer_ledger
            (branch_id, customer_id, type, amount, description, invoice_id, created_by)
         VALUES ($1, $2, 'debit', $3, $4, $5, $6)",
    )
    .bind(params.branch_id)
    .bind(params.customer_id)
    .bind(params.totals.total)
    .bind(&debit_desc)
    .bind(params.invoice_id)
    .bind(params.actor_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if effective_payment > Decimal::ZERO {
        let credit_desc = if params.payment_method == "credit" {
            format!("عربون فاتورة #{}", params.invoice_id)
        } else {
            format!("سداد لفاتورة #{}", params.invoice_id)
        };
        sqlx::query(
            "INSERT INTO customer_ledger
                (branch_id, customer_id, type, amount, description, invoice_id, created_by)
             VALUES ($1, $2, 'credit', $3, $4, $5, $6)",
        )
        .bind(params.branch_id)
        .bind(params.customer_id)
        .bind(effective_payment)
        .bind(&credit_desc)
        .bind(params.invoice_id)
        .bind(params.actor_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    Ok(())
}

async fn restore_invoice_items_stock_tx(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    branch_id: i64,
) -> Result<(), ApiError> {
    let old_items: Vec<OldInvoiceItemRow> = sqlx::query_as(
        "SELECT product_id, quantity
         FROM invoice_items
         WHERE invoice_id = $1
         ORDER BY product_id ASC",
    )
    .bind(invoice_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut aggregated: BTreeMap<i64, Decimal> = BTreeMap::new();
    for item in old_items {
        *aggregated.entry(item.product_id).or_insert(Decimal::ZERO) += item.quantity;
    }

    for (product_id, qty) in aggregated {
        let updated_qty: Option<Decimal> = sqlx::query_scalar(
            "UPDATE products
             SET quantity = quantity + $1
             WHERE id = $2 AND branch_id = $3
             RETURNING quantity",
        )
        .bind(qty)
        .bind(product_id)
        .bind(branch_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let new_qty = updated_qty.unwrap_or(qty);
        sqlx::query(
            "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
             VALUES ($1, 'delete', $2, $3, $4)",
        )
        .bind(product_id)
        .bind(new_qty)
        .bind(qty)
        .bind(branch_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    Ok(())
}

/// `GET /api/v1/sales` — lists branch-scoped sales with filters & optional pagination.
pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListSalesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_VIEW).await?;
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
            ApiError::validation(
                "تاريخ الفلترة غير صالح",
                json!({ "date": ["Expected YYYY-MM-DD"] }),
            )
        })?;
        let start_naive: NaiveDateTime = parsed.and_hms_opt(0, 0, 0).expect("valid midnight");
        date_start = Some(DateTime::from_naive_utc_and_offset(start_naive, Utc));
        date_end = Some(DateTime::from_naive_utc_and_offset(
            start_naive + chrono::Duration::days(1),
            Utc,
        ));
    } else if let (Some(month), Some(year)) = (query.month, query.year) {
        if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
            return Err(ApiError::validation(
                "الشهر أو السنة غير صالحة",
                json!({ "month": ["Invalid month/year range"] }),
            ));
        }
        let start_date =
            NaiveDate::from_ymd_opt(year, month, 1).expect("validated month/year start");
        let (next_year, next_month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let end_date =
            NaiveDate::from_ymd_opt(next_year, next_month, 1).expect("validated month/year end");
        date_start = Some(DateTime::from_naive_utc_and_offset(
            start_date.and_hms_opt(0, 0, 0).expect("midnight"),
            Utc,
        ));
        date_end = Some(DateTime::from_naive_utc_and_offset(
            end_date.and_hms_opt(0, 0, 0).expect("midnight"),
            Utc,
        ));
    }

    let status_filter: Option<String> = match query.status.as_deref().map(str::trim) {
        Some("all") => None,
        Some(s) if !s.is_empty() => Some(s.to_string()),
        _ => Some("completed".to_string()),
    };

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

    let paginated = query.page.is_some() && query.limit.is_some();
    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * limit;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM invoices i
         WHERE i.branch_id = $1
           AND i.deleted_at IS NULL
           AND ($2::timestamptz IS NULL OR i.created_at >= $2)
           AND ($3::timestamptz IS NULL OR i.created_at < $3)
           AND ($4::text IS NULL OR i.status = $4)
           AND ($5::bigint IS NULL OR i.id = $5)
           AND (
               $6::text IS NULL
               OR EXISTS (
                   SELECT 1
                   FROM invoice_items ii
                   JOIN products p ON p.id = ii.product_id
                   WHERE ii.invoice_id = i.id AND p.name ILIKE $6
               )
           )",
    )
    .bind(branch_id)
    .bind(date_start)
    .bind(date_end)
    .bind(&status_filter)
    .bind(search_id)
    .bind(&search_like)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<InvoiceRow> = sqlx::query_as(
        "SELECT i.id, i.branch_id, i.user_id, u.name AS cashier_name,
                i.customer_id, c.name AS customer_name,
                i.subtotal, i.discount, i.tax, i.shipping_cost, i.total,
                i.payment_method, i.amount_paid, i.change_due, i.amount_due,
                i.status, i.driver_name, i.vehicle_number, i.delivery_date,
                i.delivery_notes, i.created_at
         FROM invoices i
         JOIN users u ON u.id = i.user_id
         LEFT JOIN customers c ON c.id = i.customer_id AND c.branch_id = i.branch_id
         WHERE i.branch_id = $1
           AND i.deleted_at IS NULL
           AND ($2::timestamptz IS NULL OR i.created_at >= $2)
           AND ($3::timestamptz IS NULL OR i.created_at < $3)
           AND ($4::text IS NULL OR i.status = $4)
           AND ($5::bigint IS NULL OR i.id = $5)
           AND (
               $6::text IS NULL
               OR EXISTS (
                   SELECT 1
                   FROM invoice_items ii
                   JOIN products p ON p.id = ii.product_id
                   WHERE ii.invoice_id = i.id AND p.name ILIKE $6
               )
           )
         ORDER BY i.created_at DESC, i.id DESC
         LIMIT $7 OFFSET $8",
    )
    .bind(branch_id)
    .bind(date_start)
    .bind(date_end)
    .bind(&status_filter)
    .bind(search_id)
    .bind(&search_like)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data: Vec<InvoiceRecord> = rows.into_iter().map(|r| r.into_record(None)).collect();
    if paginated {
        let pages = if total == 0 {
            0
        } else {
            (total + limit - 1) / limit
        };
        let truncated = total > data.len() as i64;
        return Ok(Json(json!({
            "status": "success",
            "message": "success",
            "data": data,
            "pagination": {
                "type": "page",
                "page": page,
                "per_page": limit,
                "limit": limit,
                "total": total,
                "last_page": pages,
                "pages": pages,
                "has_more": page < pages,
                "truncated": truncated,
            }
        })));
    }

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
    })))
}

/// `GET /api/v1/sales/{id}` — loads one branch-scoped invoice including line items.
pub async fn show(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<InvoiceRecord>>, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_VIEW).await?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let invoice = fetch_invoice_by_id_tx(&mut tx, id, auth.user.branch_id).await?;
    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(record) = invoice else {
        return Err(ApiError::not_found("الفاتورة غير موجودة"));
    };
    Ok(Json(ApiResponse::success("success", record)))
}

/// `POST /api/v1/sales` — creates a sale or replaces a reserved invoice atomically.
pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<SalePayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_CREATE)
        .await?;
    execute_sale(state, auth, payload, None).await
}

/// `PUT /api/v1/sales/{id}` — replaces a reserved invoice atomically.
pub async fn update_reserved(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<SalePayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_UPDATE_RESERVED)
        .await?;
    execute_sale(state, auth, payload, Some(id)).await
}

async fn execute_sale(
    state: AppState,
    auth: AuthContext,
    payload: SalePayload,
    path_invoice_id: Option<i64>,
) -> Result<Response, ApiError> {
    if state.config.rate_limit_enabled {
        let key = format!("user_{}", auth.user.id);
        if let Err(retry) = state.rate_limiter.check("sales_create", &key, 200, 60) {
            return Err(ApiError::rate_limited(retry));
        }
    }

    let input = validate_sale_payload(payload, path_invoice_id)?;
    let branch_id = auth.user.branch_id;

    if input.replace_invoice_id.is_some() {
        auth.require_permission(&state, PERM_INVOICES_UPDATE_RESERVED)
            .await?;
    }
    if input.discount > Decimal::ZERO {
        auth.require_permission(&state, PERM_SALES_DISCOUNT).await?;
    }
    let can_override_price = auth
        .has_permission(&state, PERM_SALES_OVERRIDE_PRICE)
        .await?;

    let pool = require_pool(&state)?;

    // Fast pre-check for committed idempotency key before starting a write tx
    let precheck =
        resolve_idempotency(pool, branch_id, &input.idempotency_key, &input.request_hash).await?;
    if !matches!(precheck, IdempotencyResolution::Missing) {
        return idempotency_response(&input.idempotency_key, precheck);
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let claimed: Option<i64> = sqlx::query_scalar(
        "INSERT INTO sale_idempotency_keys (branch_id, idempotency_key, request_hash)
         VALUES ($1, $2, $3)
         ON CONFLICT (branch_id, idempotency_key) DO NOTHING
         RETURNING id",
    )
    .bind(branch_id)
    .bind(&input.idempotency_key)
    .bind(&input.request_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if claimed.is_none() {
        let _ = tx.rollback().await;
        let resolved =
            resolve_idempotency(pool, branch_id, &input.idempotency_key, &input.request_hash)
                .await?;
        return idempotency_response(&input.idempotency_key, resolved);
    }

    let settings = load_sale_settings(&mut tx).await?;

    if let Some(replace_id) = input.replace_invoice_id {
        let locked_status: Option<String> = sqlx::query_scalar(
            "SELECT status
             FROM invoices
             WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
             FOR UPDATE",
        )
        .bind(replace_id)
        .bind(branch_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let Some(existing_status) = locked_status else {
            return Err(ApiError::not_found("الفاتورة غير موجودة"));
        };
        if existing_status != "reserved" {
            return Err(ApiError::conflict("يمكن تعديل الفواتير المحجوزة فقط"));
        }

        restore_invoice_items_stock_tx(&mut tx, replace_id, branch_id).await?;
        sqlx::query("DELETE FROM customer_ledger WHERE invoice_id = $1 AND branch_id = $2")
            .bind(replace_id)
            .bind(branch_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        sqlx::query("DELETE FROM invoice_items WHERE invoice_id = $1")
            .bind(replace_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    let customer_id: Option<i64> = if let Some(ref nc) = input.new_customer {
        let created_cid: i64 = sqlx::query_scalar(
            "INSERT INTO customers (branch_id, name, phone, address, initial_balance)
             VALUES ($1, $2, $3, $4, 0)
             RETURNING id",
        )
        .bind(branch_id)
        .bind(&nc.name)
        .bind(&nc.phone)
        .bind(&nc.address)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        Some(created_cid)
    } else if let Some(cid) = input.customer_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM customers
                WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
            )",
        )
        .bind(cid)
        .bind(branch_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        if !exists {
            return Err(ApiError::not_found("العميل غير موجود"));
        }
        Some(cid)
    } else {
        None
    };

    // Lock all involved products in sorted ID order to prevent deadlocks
    let mut sorted_ids: Vec<i64> = input.items.iter().map(|i| i.product_id).collect();
    sorted_ids.sort_unstable();
    sorted_ids.dedup();

    let locked_products: Vec<LockedProductRow> = sqlx::query_as(
        "SELECT id, name, price, cost, quantity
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

    let product_map: HashMap<i64, LockedProductRow> =
        locked_products.into_iter().map(|p| (p.id, p)).collect();

    let price_diff_threshold = Decimal::new(5, 3); // 0.005
    let mut enriched_items = Vec::with_capacity(input.items.len());
    for item in &input.items {
        let Some(product) = product_map.get(&item.product_id) else {
            let diag: Option<(i64, Option<DateTime<Utc>>)> =
                sqlx::query_as("SELECT branch_id, deleted_at FROM products WHERE id = $1 LIMIT 1")
                    .bind(item.product_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .ok()
                    .flatten();
            let (reason, found_branch_id, soft_deleted) = match diag {
                None => ("missing", None, false),
                Some((found_bid, deleted_at)) if deleted_at.is_some() => {
                    ("soft_deleted", Some(found_bid), true)
                }
                Some((found_bid, _)) if found_bid != branch_id => {
                    ("wrong_branch", Some(found_bid), false)
                }
                Some((found_bid, _)) => ("unavailable", Some(found_bid), false),
            };
            state.log_store.push(
                "server",
                "warning",
                &format!(
                    "تعذر العثور على المنتج #{} أثناء البيع ({reason})",
                    item.product_id
                ),
                json!({
                    "product_id": item.product_id,
                    "user_branch_id": branch_id,
                    "found_branch_id": found_branch_id,
                    "soft_deleted": soft_deleted,
                    "reason": reason,
                }),
            );
            return Err(ApiError::bad_request(format!(
                "المنتج رقم {} غير موجود في الفرع الحالي أو تم حذفه — يرجى تحديث قائمة المنتجات",
                item.product_id
            ))
            .with_errors(json!({ "missing_product_id": item.product_id })));
        };
        if settings.prevent_negative_stock && item.quantity > product.quantity {
            return Err(ApiError::insufficient_stock(format!(
                "المخزون غير كافٍ للمنتج: {}",
                product.name
            )));
        }
        let catalog_price = product.price;
        let requested_price = item.price.unwrap_or(catalog_price);
        if !can_override_price && (requested_price - catalog_price).abs() >= price_diff_threshold {
            return Err(ApiError::forbidden("صلاحية تعديل السعر مطلوبة"));
        }
        let effective_price = if can_override_price {
            requested_price
        } else {
            catalog_price
        };
        let subtotal = (effective_price * item.quantity).round_dp(2);
        enriched_items.push(EnrichedItem {
            product_id: product.id,
            quantity: item.quantity,
            price: effective_price,
            unit_cost: product.cost,
            subtotal,
        });
    }

    let totals = calculate_totals(&enriched_items, &input, &settings)?;

    // Atomic stock decrement in sorted product_id order
    let mut decrements: Vec<(i64, Decimal)> = enriched_items
        .iter()
        .map(|i| (i.product_id, i.quantity))
        .collect();
    decrements.sort_by_key(|(pid, _)| *pid);

    let mut post_quantities: HashMap<i64, Decimal> = HashMap::with_capacity(decrements.len());
    for (pid, qty) in decrements {
        let new_qty: Option<Decimal> = if settings.prevent_negative_stock {
            sqlx::query_scalar(
                "UPDATE products
                 SET quantity = quantity - $1
                 WHERE id = $2
                   AND branch_id = $3
                   AND deleted_at IS NULL
                   AND quantity >= $1
                 RETURNING quantity",
            )
            .bind(qty)
            .bind(pid)
            .bind(branch_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
        } else {
            sqlx::query_scalar(
                "UPDATE products
                 SET quantity = quantity - $1
                 WHERE id = $2 AND branch_id = $3 AND deleted_at IS NULL
                 RETURNING quantity",
            )
            .bind(qty)
            .bind(pid)
            .bind(branch_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
        };
        let Some(updated) = new_qty else {
            return Err(ApiError::insufficient_stock("المخزون غير كافٍ"));
        };
        post_quantities.insert(pid, updated);
    }

    let invoice_id: i64 = if let Some(replace_id) = input.replace_invoice_id {
        sqlx::query(
            "UPDATE invoices
             SET customer_id = $1, subtotal = $2, discount = $3, tax = $4,
                 shipping_cost = $5, total = $6, payment_method = $7,
                 amount_paid = $8, change_due = $9, amount_due = $10,
                 status = $11, driver_name = $12, vehicle_number = $13,
                 delivery_date = $14, delivery_notes = $15
             WHERE id = $16 AND branch_id = $17 AND deleted_at IS NULL",
        )
        .bind(customer_id)
        .bind(totals.subtotal)
        .bind(totals.discount)
        .bind(totals.tax)
        .bind(totals.shipping_cost)
        .bind(totals.total)
        .bind(&input.payment_method)
        .bind(totals.amount_paid)
        .bind(totals.change_due)
        .bind(totals.amount_due)
        .bind(&input.status)
        .bind(&input.driver_name)
        .bind(&input.vehicle_number)
        .bind(input.delivery_date)
        .bind(&input.delivery_notes)
        .bind(replace_id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        replace_id
    } else {
        sqlx::query_scalar(
            "INSERT INTO invoices (
                branch_id, user_id, customer_id, subtotal, discount, tax,
                shipping_cost, total, payment_method, amount_paid, change_due,
                amount_due, status, driver_name, vehicle_number,
                delivery_date, delivery_notes
             )
             VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10, $11,
                $12, $13, $14, $15,
                $16, $17
             )
             RETURNING id",
        )
        .bind(branch_id)
        .bind(auth.user.id)
        .bind(customer_id)
        .bind(totals.subtotal)
        .bind(totals.discount)
        .bind(totals.tax)
        .bind(totals.shipping_cost)
        .bind(totals.total)
        .bind(&input.payment_method)
        .bind(totals.amount_paid)
        .bind(totals.change_due)
        .bind(totals.amount_due)
        .bind(&input.status)
        .bind(&input.driver_name)
        .bind(&input.vehicle_number)
        .bind(input.delivery_date)
        .bind(&input.delivery_notes)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?
    };

    for item in &enriched_items {
        sqlx::query(
            "INSERT INTO invoice_items
                (invoice_id, product_id, quantity, price, unit_cost, subtotal)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(invoice_id)
        .bind(item.product_id)
        .bind(item.quantity)
        .bind(item.price)
        .bind(item.unit_cost)
        .bind(item.subtotal)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let new_qty = post_quantities
            .get(&item.product_id)
            .copied()
            .unwrap_or(Decimal::ZERO);
        sqlx::query(
            "INSERT INTO inventory_events (product_id, action, quantity, delta, branch_id)
             VALUES ($1, 'sale', $2, $3, $4)",
        )
        .bind(item.product_id)
        .bind(new_qty)
        .bind(-item.quantity)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    }

    if let Some(cid) = customer_id {
        record_customer_ledger_tx(
            &mut tx,
            CustomerLedgerParams {
                branch_id,
                customer_id: cid,
                invoice_id,
                totals: &totals,
                actor_id: auth.user.id,
                status: &input.status,
                payment_method: &input.payment_method,
            },
        )
        .await?;
    }

    let invoice = fetch_invoice_by_id_tx(&mut tx, invoice_id, branch_id)
        .await?
        .ok_or_else(|| ApiError::internal("Created invoice could not be loaded"))?;

    let low_stock_rows: Vec<LowStockAlertRow> = sqlx::query_as(
        "SELECT id, name, quantity, low_stock_threshold
         FROM products
         WHERE id = ANY($1)
           AND branch_id = $2
           AND deleted_at IS NULL
           AND quantity <= low_stock_threshold
         ORDER BY id ASC",
    )
    .bind(&sorted_ids)
    .bind(branch_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let low_stock_alerts: Vec<LowStockAlertRecord> = low_stock_rows
        .into_iter()
        .map(|r| LowStockAlertRecord {
            id: r.id,
            name: r.name,
            quantity: r.quantity.to_f64().unwrap_or(0.0),
            low_stock_threshold: r.low_stock_threshold,
        })
        .collect();

    let is_update = input.replace_invoice_id.is_some();
    let response_code: i16 = if is_update { 200 } else { 201 };
    let response_message = if is_update {
        "Invoice updated"
    } else {
        "Sale completed"
    };
    let stored_data = json!({
        "invoice": invoice,
        "low_stock_alerts": low_stock_alerts,
    });

    sqlx::query(
        "UPDATE sale_idempotency_keys
         SET invoice_id = $1,
             response_code = $2,
             response_message = $3,
             response_json = $4,
             completed_at = NOW()
         WHERE branch_id = $5
           AND idempotency_key = $6
           AND request_hash = $7
           AND completed_at IS NULL",
    )
    .bind(invoice_id)
    .bind(response_code)
    .bind(response_message)
    .bind(&stored_data)
    .bind(branch_id)
    .bind(&input.idempotency_key)
    .bind(&input.request_hash)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let action = if is_update {
        "update_reserved_invoice"
    } else {
        "create_invoice"
    };
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        action,
        "invoice",
        Some(invoice_id),
        None,
        Some(json!({
            "invoice_id": invoice_id,
            "customer_id": customer_id,
            "total": totals.total.to_f64().unwrap_or(0.0),
            "status": input.status,
            "payment_method": input.payment_method,
            "items_count": enriched_items.len(),
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    // Post-commit background loyalty job (never fails the completed sale)
    if let (Some(cid), false) = (customer_id, is_update) {
        let job_payload = json!({
            "branch_id": branch_id,
            "customer_id": cid,
            "invoice_id": invoice_id,
            "total": totals.total.to_string(),
        });
        if let Err(err) = dispatch_job(pool, "earn_loyalty_points", job_payload, 1, 3).await {
            tracing::warn!(
                invoice_id,
                customer_id = cid,
                "Unable to enqueue earn_loyalty_points job: {err}"
            );
        }
    }

    let mut response_data = stored_data;
    if let Some(obj) = response_data.as_object_mut() {
        obj.insert(
            "idempotency".to_string(),
            json!({ "key": input.idempotency_key, "replayed": false }),
        );
    }
    let http_status = if is_update {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        http_status,
        Json(ApiResponse::success(response_message, response_data)),
    )
        .into_response())
}

/// `PUT /api/v1/sales/{id}/status` — transitions a reserved invoice to completed.
pub async fn update_status(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateSaleStatusPayload>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_UPDATE_STATUS)
        .await?;
    let target = payload
        .status
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !matches!(target.as_str(), "completed" | "reserved" | "cancelled") {
        return Err(ApiError::validation(
            "حالة الفاتورة غير صالحة",
            json!({ "status": ["Status must be completed, reserved, or cancelled"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let current: Option<String> = sqlx::query_scalar(
        "SELECT status
         FROM invoices
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(current_status) = current else {
        return Err(ApiError::not_found("الفاتورة غير موجودة"));
    };

    if current_status == target {
        tx.commit()
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
        return Ok(Json(ApiResponse::success(
            "Invoice status updated successfully",
            json!(null),
        )));
    }

    if current_status != "reserved" || target != "completed" {
        return Err(ApiError::conflict(
            "This invoice status transition requires the inventory reversal workflow",
        ));
    }

    sqlx::query("UPDATE invoices SET status = $1 WHERE id = $2 AND branch_id = $3")
        .bind(&target)
        .bind(id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_invoice_status",
        "invoice",
        Some(id),
        Some(json!({ "status": current_status })),
        Some(json!({ "status": target })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "Invoice status updated successfully",
        json!(null),
    )))
}

/// `DELETE /api/v1/sales/{id}` — deletes an invoice and restores product stock atomically.
pub async fn destroy(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_INVOICES_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id
         FROM invoices
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if exists.is_none() {
        return Err(ApiError::not_found("الفاتورة غير موجودة"));
    }

    restore_invoice_items_stock_tx(&mut tx, id, branch_id).await?;

    sqlx::query("DELETE FROM customer_ledger WHERE invoice_id = $1 AND branch_id = $2")
        .bind(id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let deleted = sqlx::query("DELETE FROM invoices WHERE id = $1 AND branch_id = $2")
        .bind(id)
        .bind(branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() != 1 {
        return Err(ApiError::conflict("Invoice changed concurrently"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_invoice",
        "invoice",
        Some(id),
        None,
        None,
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("Invoice deleted", json!(null))))
}
