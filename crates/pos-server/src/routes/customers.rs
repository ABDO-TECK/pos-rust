use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{
    PERM_CUSTOMERS_CREATE, PERM_CUSTOMERS_DELETE, PERM_CUSTOMERS_LEDGER_DELETE,
    PERM_CUSTOMERS_LEDGER_UPDATE, PERM_CUSTOMERS_PAYMENT, PERM_CUSTOMERS_UPDATE,
    PERM_CUSTOMERS_VIEW,
};
use pos_core::{ApiResponse, AppError};
use pos_db::{log_audit_in_tx, PgPool};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::pdf::{render_ledger_pdf, LedgerPdfEntry, LedgerPdfInput};
use crate::state::AppState;

const LEDGER_LIMIT: i64 = 500;

#[derive(Debug, Deserialize)]
pub struct ListCustomersQuery {
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CustomerPayload {
    pub name: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub initial_balance: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct LedgerEntryPayload {
    pub amount: Option<Value>,
    #[serde(rename = "type")]
    pub entry_type: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomerRecord {
    pub id: i64,
    pub branch_id: i64,
    pub name: String,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub initial_balance: f64,
    pub loyalty_points: i32,
    pub total_debit: f64,
    pub total_credit: f64,
    pub balance: f64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomerLedgerEntryRecord {
    pub id: Option<i64>,
    pub date: DateTime<Utc>,
    pub description: Option<String>,
    pub debit: f64,
    pub credit: f64,
    pub balance: f64,
    #[serde(rename = "type")]
    pub entry_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invoice_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomerLedgerData {
    pub customer: CustomerRecord,
    pub entries: Vec<CustomerLedgerEntryRecord>,
    pub balance: f64,
    pub total_entries: i64,
    pub truncated: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct CustomerRow {
    id: i64,
    branch_id: i64,
    name: String,
    phone: Option<String>,
    address: Option<String>,
    initial_balance: Decimal,
    loyalty_points: i32,
    total_debit: Decimal,
    total_credit: Decimal,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct LedgerRow {
    id: i64,
    #[sqlx(rename = "type")]
    entry_type: String,
    amount: Decimal,
    description: Option<String>,
    invoice_id: Option<i64>,
    created_by_name: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct LedgerSummaryRow {
    total_entries: i64,
    net_change: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct ExistingEntryRow {
    customer_id: i64,
    #[sqlx(rename = "type")]
    entry_type: String,
    description: Option<String>,
}

impl From<CustomerRow> for CustomerRecord {
    fn from(row: CustomerRow) -> Self {
        let balance = (row.initial_balance + row.total_debit - row.total_credit).round_dp(2);
        Self {
            id: row.id,
            branch_id: row.branch_id,
            name: row.name,
            phone: row.phone,
            address: row.address,
            initial_balance: row.initial_balance.to_f64().unwrap_or(0.0),
            loyalty_points: row.loyalty_points,
            total_debit: row.total_debit.to_f64().unwrap_or(0.0),
            total_credit: row.total_credit.to_f64().unwrap_or(0.0),
            balance: balance.to_f64().unwrap_or(0.0),
            created_at: row.created_at,
        }
    }
}

fn parse_decimal_value(
    val: Option<&Value>,
    field: &str,
    default: Option<Decimal>,
) -> Result<Decimal, ApiError> {
    let Some(v) = val else {
        return default.ok_or_else(|| {
            ApiError::validation("قيمة رقمية مطلوبة", json!({ field: ["Required"] }))
        });
    };
    if v.is_null() {
        return default.ok_or_else(|| {
            ApiError::validation("قيمة رقمية مطلوبة", json!({ field: ["Required"] }))
        });
    }
    let raw = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => {
            return Err(ApiError::validation(
                "قيمة رقمية غير صالحة",
                json!({ field: ["Invalid number"] }),
            ));
        }
    };
    if raw.is_empty() {
        return default.ok_or_else(|| {
            ApiError::validation("قيمة رقمية مطلوبة", json!({ field: ["Required"] }))
        });
    }
    Decimal::from_str(&raw).map_err(|_| {
        ApiError::validation(
            "قيمة رقمية غير صالحة",
            json!({ field: ["Invalid decimal"] }),
        )
    })
}

fn trim_opt(val: Option<String>, field: &str, max_len: usize) -> Result<Option<String>, ApiError> {
    let Some(s) = val else { return Ok(None) };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_len {
        return Err(ApiError::validation(
            "النص أطول من الحد المسموح به",
            json!({ field: [format!("Max {max_len} chars")] }),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

async fn fetch_customer(
    pool: &PgPool,
    branch_id: i64,
    id: i64,
) -> Result<Option<CustomerRecord>, ApiError> {
    let row: Option<CustomerRow> = sqlx::query_as(
        "SELECT c.id, c.branch_id, c.name, c.phone, c.address,
                c.initial_balance, c.loyalty_points, c.created_at,
                COALESCE(SUM(CASE WHEN cl.type = 'debit' THEN cl.amount ELSE 0 END), 0)
                    AS total_debit,
                COALESCE(SUM(CASE WHEN cl.type = 'credit' THEN cl.amount ELSE 0 END), 0)
                    AS total_credit
         FROM customers c
         LEFT JOIN customer_ledger cl
           ON cl.customer_id = c.id AND cl.branch_id = c.branch_id
         WHERE c.id = $1 AND c.branch_id = $2 AND c.deleted_at IS NULL
         GROUP BY c.id",
    )
    .bind(id)
    .bind(branch_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(row.map(CustomerRecord::from))
}

pub async fn load_customer_ledger(
    pool: &PgPool,
    branch_id: i64,
    customer_id: i64,
) -> Result<Option<CustomerLedgerData>, ApiError> {
    let Some(customer) = fetch_customer(pool, branch_id, customer_id).await? else {
        return Ok(None);
    };

    let summary: LedgerSummaryRow = sqlx::query_as(
        "SELECT COUNT(*) AS total_entries,
                COALESCE(SUM(CASE WHEN type = 'debit' THEN amount ELSE -amount END), 0)
                    AS net_change
         FROM customer_ledger
         WHERE customer_id = $1 AND branch_id = $2",
    )
    .bind(customer_id)
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<LedgerRow> = sqlx::query_as(
        "SELECT recent.id, recent.type, recent.amount, recent.description,
                recent.invoice_id, recent.created_by_name, recent.created_at
         FROM (
             SELECT cl.id, cl.type, cl.amount, cl.description, cl.invoice_id,
                    u.name AS created_by_name, cl.created_at
             FROM customer_ledger cl
             LEFT JOIN users u ON u.id = cl.created_by
             WHERE cl.customer_id = $1 AND cl.branch_id = $2
             ORDER BY cl.created_at DESC, cl.id DESC
             LIMIT $3
         ) recent
         ORDER BY recent.created_at ASC, recent.id ASC",
    )
    .bind(customer_id)
    .bind(branch_id)
    .bind(LEDGER_LIMIT)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let init_bal = Decimal::from_f64_retain(customer.initial_balance).unwrap_or(Decimal::ZERO);
    let recent_change: Decimal = rows
        .iter()
        .map(|r| {
            if r.entry_type == "debit" {
                r.amount
            } else {
                -r.amount
            }
        })
        .sum();
    let total_balance = (init_bal + summary.net_change).round_dp(2);
    let mut running_bal = total_balance - recent_change;
    let truncated = summary.total_entries > LEDGER_LIMIT;

    let mut entries = Vec::with_capacity(rows.len() + 1);
    if truncated {
        let opening_date = rows
            .first()
            .map(|r| r.created_at)
            .unwrap_or(customer.created_at);
        let rb_f = running_bal.round_dp(2).to_f64().unwrap_or(0.0);
        entries.push(CustomerLedgerEntryRecord {
            id: None,
            date: opening_date,
            description: Some("رصيد افتتاحي قبل أحدث 500 قيد".to_string()),
            debit: if rb_f > 0.0 { rb_f } else { 0.0 },
            credit: if rb_f < 0.0 { rb_f.abs() } else { 0.0 },
            balance: rb_f,
            entry_type: "opening".to_string(),
            invoice_id: None,
            created_by_name: None,
        });
    } else if init_bal != Decimal::ZERO {
        running_bal = init_bal;
        let ib_f = init_bal.round_dp(2).to_f64().unwrap_or(0.0);
        entries.push(CustomerLedgerEntryRecord {
            id: None,
            date: customer.created_at,
            description: Some("رصيد مبدئي".to_string()),
            debit: if ib_f > 0.0 { ib_f } else { 0.0 },
            credit: if ib_f < 0.0 { ib_f.abs() } else { 0.0 },
            balance: ib_f,
            entry_type: "initial".to_string(),
            invoice_id: None,
            created_by_name: None,
        });
    }

    for row in rows {
        let (debit, credit) = if row.entry_type == "debit" {
            running_bal += row.amount;
            (row.amount.to_f64().unwrap_or(0.0), 0.0)
        } else {
            running_bal -= row.amount;
            (0.0, row.amount.to_f64().unwrap_or(0.0))
        };
        entries.push(CustomerLedgerEntryRecord {
            id: Some(row.id),
            date: row.created_at,
            description: row.description,
            debit,
            credit,
            balance: running_bal.round_dp(2).to_f64().unwrap_or(0.0),
            entry_type: row.entry_type,
            invoice_id: row.invoice_id,
            created_by_name: row.created_by_name,
        });
    }

    Ok(Some(CustomerLedgerData {
        customer,
        entries,
        balance: total_balance.to_f64().unwrap_or(0.0),
        total_entries: summary.total_entries,
        truncated,
    }))
}

/// `GET /api/v1/customers` — paginated customer list with CTE aggregated balances.
pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListCustomersQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;

    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * limit;
    let search_like = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM customers c
         WHERE c.branch_id = $1
           AND c.deleted_at IS NULL
           AND ($2::text IS NULL OR c.name ILIKE $2 OR c.phone ILIKE $2)",
    )
    .bind(branch_id)
    .bind(&search_like)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<CustomerRow> = sqlx::query_as(
        "WITH filtered AS (
            SELECT c.id, c.branch_id, c.name, c.phone, c.address,
                   c.initial_balance, c.loyalty_points, c.created_at
            FROM customers c
            WHERE c.branch_id = $1
              AND c.deleted_at IS NULL
              AND ($2::text IS NULL OR c.name ILIKE $2 OR c.phone ILIKE $2)
            ORDER BY c.name ASC, c.id ASC
            LIMIT $3 OFFSET $4
        ), balances AS (
            SELECT cl.branch_id, cl.customer_id,
                   COALESCE(SUM(CASE WHEN cl.type = 'debit' THEN cl.amount ELSE 0 END), 0)
                       AS total_debit,
                   COALESCE(SUM(CASE WHEN cl.type = 'credit' THEN cl.amount ELSE 0 END), 0)
                       AS total_credit
            FROM customer_ledger cl
            INNER JOIN filtered f
              ON f.branch_id = cl.branch_id AND f.id = cl.customer_id
            GROUP BY cl.branch_id, cl.customer_id
        )
        SELECT f.id, f.branch_id, f.name, f.phone, f.address,
               f.initial_balance, f.loyalty_points, f.created_at,
               COALESCE(b.total_debit, 0) AS total_debit,
               COALESCE(b.total_credit, 0) AS total_credit
        FROM filtered f
        LEFT JOIN balances b
          ON b.branch_id = f.branch_id AND b.customer_id = f.id
        ORDER BY f.name ASC, f.id ASC",
    )
    .bind(branch_id)
    .bind(&search_like)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data: Vec<CustomerRecord> = rows.into_iter().map(CustomerRecord::from).collect();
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

/// `GET /api/v1/customers/{id}` — bounded 500-entry customer account statement.
pub async fn show(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<CustomerLedgerData>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_VIEW).await?;
    let pool = require_pool(&state)?;
    let Some(ledger) = load_customer_ledger(pool, auth.user.branch_id, id).await? else {
        return Err(ApiError::not_found("العميل غير موجود"));
    };
    Ok(Json(ApiResponse::success("success", ledger)))
}

/// `POST /api/v1/customers` — creates a customer with transactional audit log.
pub async fn store(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<CustomerPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_CREATE)
        .await?;
    let name = trim_opt(payload.name, "name", 200)?
        .ok_or_else(|| ApiError::validation("اسم العميل مطلوب", json!({ "name": ["Required"] })))?;
    let phone = trim_opt(payload.phone, "phone", 30)?;
    let address = trim_opt(payload.address, "address", 1000)?;
    let initial_balance = parse_decimal_value(
        payload.initial_balance.as_ref(),
        "initial_balance",
        Some(Decimal::ZERO),
    )?;

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (branch_id, name, phone, address, initial_balance)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id",
    )
    .bind(auth.user.branch_id)
    .bind(&name)
    .bind(&phone)
    .bind(&address)
    .bind(initial_balance)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_customer",
        "customer",
        Some(id),
        None,
        Some(json!({ "name": name, "phone": phone })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let customer = fetch_customer(pool, auth.user.branch_id, id)
        .await?
        .ok_or_else(|| ApiError::internal("Created customer not found"))?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("تم إضافة العميل بنجاح", customer)),
    )
        .into_response())
}

/// `PUT /api/v1/customers/{id}` — updates a branch-scoped customer.
pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<CustomerPayload>,
) -> Result<Json<ApiResponse<CustomerRecord>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_UPDATE)
        .await?;
    let name = trim_opt(payload.name, "name", 200)?
        .ok_or_else(|| ApiError::validation("اسم العميل مطلوب", json!({ "name": ["Required"] })))?;
    let phone = trim_opt(payload.phone, "phone", 30)?;
    let address = trim_opt(payload.address, "address", 1000)?;
    let initial_balance = parse_decimal_value(
        payload.initial_balance.as_ref(),
        "initial_balance",
        Some(Decimal::ZERO),
    )?;

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let updated = sqlx::query(
        "UPDATE customers
         SET name = $1, phone = $2, address = $3, initial_balance = $4
         WHERE id = $5 AND branch_id = $6 AND deleted_at IS NULL",
    )
    .bind(&name)
    .bind(&phone)
    .bind(&address)
    .bind(initial_balance)
    .bind(id)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("العميل غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_customer",
        "customer",
        Some(id),
        None,
        Some(json!({ "name": name, "phone": phone })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let customer = fetch_customer(pool, auth.user.branch_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found("العميل غير موجود"))?;
    Ok(Json(ApiResponse::success(
        "تم تحديث العميل بنجاح",
        customer,
    )))
}

/// `DELETE /api/v1/customers/{id}` — soft-deletes a customer.
pub async fn destroy(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let deleted = sqlx::query(
        "UPDATE customers SET deleted_at = NOW()
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::not_found("العميل غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_customer",
        "customer",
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
        "تم حذف العميل بنجاح",
        json!(null),
    )))
}

/// `POST /api/v1/customers/{id}/payment` — adds a debit/credit ledger entry.
pub async fn add_payment(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<LedgerEntryPayload>,
) -> Result<Json<ApiResponse<CustomerLedgerData>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_PAYMENT)
        .await?;
    let amount = parse_decimal_value(payload.amount.as_ref(), "amount", None)?;
    if amount <= Decimal::ZERO {
        return Err(ApiError::validation(
            "يجب أن يكون المبلغ أكبر من صفر",
            json!({ "amount": ["Must be greater than zero"] }),
        ));
    }
    let entry_type = payload
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("credit")
        .to_ascii_lowercase();
    if !matches!(entry_type.as_str(), "debit" | "credit") {
        return Err(ApiError::validation(
            "نوع القيد غير صحيح",
            json!({ "type": ["Must be debit or credit"] }),
        ));
    }
    let description = trim_opt(payload.description, "description", 500)?
        .unwrap_or_else(|| "دفعة نقدية".to_string());

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM customers
            WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if !exists {
        return Err(ApiError::not_found("العميل غير موجود"));
    }

    let entry_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_ledger
            (branch_id, customer_id, type, amount, description, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id",
    )
    .bind(auth.user.branch_id)
    .bind(id)
    .bind(&entry_type)
    .bind(amount)
    .bind(&description)
    .bind(auth.user.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "customer_payment",
        "customer_ledger",
        Some(entry_id),
        None,
        Some(json!({
            "customer_id": id,
            "type": entry_type,
            "amount": amount.to_f64().unwrap_or(0.0),
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let ledger = load_customer_ledger(pool, auth.user.branch_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found("العميل غير موجود"))?;
    Ok(Json(ApiResponse::success("تم تسجيل الدفعة بنجاح", ledger)))
}

/// `PUT /api/v1/customers/ledger/{entry_id}` — updates a customer ledger entry.
pub async fn update_ledger_entry(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(entry_id): Path<i64>,
    Json(payload): Json<LedgerEntryPayload>,
) -> Result<Json<ApiResponse<CustomerLedgerData>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_LEDGER_UPDATE)
        .await?;
    let amount = parse_decimal_value(payload.amount.as_ref(), "amount", None)?;
    if amount <= Decimal::ZERO {
        return Err(ApiError::validation(
            "يجب أن يكون المبلغ أكبر من صفر",
            json!({ "amount": ["Must be greater than zero"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let existing: Option<ExistingEntryRow> = sqlx::query_as(
        "SELECT customer_id, type, description
         FROM customer_ledger
         WHERE id = $1 AND branch_id = $2
         FOR UPDATE",
    )
    .bind(entry_id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(entry) = existing else {
        return Err(ApiError::not_found("القيد غير موجود"));
    };

    let entry_type = payload
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or(entry.entry_type);
    if !matches!(entry_type.as_str(), "debit" | "credit") {
        return Err(ApiError::validation(
            "نوع القيد غير صحيح",
            json!({ "type": ["Must be debit or credit"] }),
        ));
    }
    let description = match payload.description {
        Some(_) => trim_opt(payload.description, "description", 500)?,
        None => entry.description,
    };

    sqlx::query(
        "UPDATE customer_ledger
         SET type = $1, amount = $2, description = $3
         WHERE id = $4 AND branch_id = $5",
    )
    .bind(&entry_type)
    .bind(amount)
    .bind(&description)
    .bind(entry_id)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_customer_ledger",
        "customer_ledger",
        Some(entry_id),
        None,
        Some(json!({ "type": entry_type, "amount": amount.to_f64().unwrap_or(0.0) })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let ledger = load_customer_ledger(pool, auth.user.branch_id, entry.customer_id)
        .await?
        .ok_or_else(|| ApiError::not_found("العميل غير موجود"))?;
    Ok(Json(ApiResponse::success("تم تحديث القيد بنجاح", ledger)))
}

/// `DELETE /api/v1/customers/ledger/{entry_id}` — deletes a customer ledger entry.
pub async fn delete_ledger_entry(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(entry_id): Path<i64>,
) -> Result<Json<ApiResponse<CustomerLedgerData>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_LEDGER_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let customer_id: Option<i64> = sqlx::query_scalar(
        "DELETE FROM customer_ledger
         WHERE id = $1 AND branch_id = $2
         RETURNING customer_id",
    )
    .bind(entry_id)
    .bind(auth.user.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let Some(cid) = customer_id else {
        return Err(ApiError::not_found("القيد غير موجود"));
    };

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_customer_ledger",
        "customer_ledger",
        Some(entry_id),
        None,
        Some(json!({ "customer_id": cid })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let ledger = load_customer_ledger(pool, auth.user.branch_id, cid)
        .await?
        .ok_or_else(|| ApiError::not_found("العميل غير موجود"))?;
    Ok(Json(ApiResponse::success("تم حذف القيد بنجاح", ledger)))
}

/// `GET /api/v1/customers/{id}/pdf` — generates native Rust Arabic RTL PDF statement.
pub async fn ledger_pdf(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_VIEW).await?;
    let pool = require_pool(&state)?;
    let Some(ledger) = load_customer_ledger(pool, auth.user.branch_id, id).await? else {
        return Err(ApiError::not_found("العميل غير موجود"));
    };

    let store_name: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'store_name' LIMIT 1")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "سوبر ماركت".to_string());

    let entries: Vec<LedgerPdfEntry> = ledger
        .entries
        .iter()
        .map(|e| LedgerPdfEntry {
            date: e.date.format("%Y-%m-%d %H:%M").to_string(),
            description: e.description.clone().unwrap_or_else(|| "—".to_string()),
            debit: e.debit,
            credit: e.credit,
            balance: e.balance,
        })
        .collect();

    let pdf_bytes = render_ledger_pdf(&LedgerPdfInput {
        store_name,
        title: "كشف حساب عميل".to_string(),
        party_label: "العميل".to_string(),
        party_name: ledger.customer.name,
        party_phone: ledger.customer.phone,
        party_address: ledger.customer.address,
        total_debit: ledger.customer.total_debit,
        total_credit: ledger.customer.total_credit,
        final_balance: ledger.balance,
        balance_label: "الرصيد المستحق".to_string(),
        generated_at: Utc::now().format("%Y-%m-%d %H:%M").to_string(),
        entries,
    })?;

    let disposition = format!("inline; filename=\"customer-ledger-{id}.pdf\"");
    let mut response = pdf_bytes.into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    if let Ok(val) = HeaderValue::from_str(&disposition) {
        response.headers_mut().insert(CONTENT_DISPOSITION, val);
    }
    Ok(response)
}
