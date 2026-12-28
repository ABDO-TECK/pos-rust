use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use pos_core::permissions::{
    PERM_EXPENSES_CREATE, PERM_EXPENSES_DELETE, PERM_EXPENSES_UPDATE, PERM_EXPENSES_VIEW,
};
use pos_core::{ApiResponse, AppError};
use pos_db::log_audit_in_tx;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::parse_opt_i64;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ExpenseCategoryPayload {
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExpensePayload {
    pub category_id: Option<Value>,
    pub amount: Option<Value>,
    pub notes: Option<String>,
    pub expense_date: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListExpensesQuery {
    pub date: Option<String>,
    pub month: Option<u32>,
    pub year: Option<i32>,
    pub category_id: Option<i64>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ExpenseCategoryRecord {
    pub id: i64,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpenseRecord {
    pub id: i64,
    pub branch_id: i64,
    pub category_id: i64,
    pub category_name: String,
    pub user_id: i64,
    pub user_name: String,
    pub amount: f64,
    pub notes: Option<String>,
    pub expense_date: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExpenseRow {
    id: i64,
    branch_id: i64,
    category_id: i64,
    category_name: String,
    user_id: i64,
    user_name: String,
    amount: Decimal,
    notes: Option<String>,
    expense_date: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<ExpenseRow> for ExpenseRecord {
    fn from(r: ExpenseRow) -> Self {
        Self {
            id: r.id,
            branch_id: r.branch_id,
            category_id: r.category_id,
            category_name: r.category_name,
            user_id: r.user_id,
            user_name: r.user_name,
            amount: r.amount.to_f64().unwrap_or(0.0),
            notes: r.notes,
            expense_date: r.expense_date,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

fn parse_amount(val: Option<&Value>) -> Result<Decimal, ApiError> {
    let raw = match val {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.trim().to_string(),
        _ => {
            return Err(ApiError::validation(
                "المبلغ مطلوب",
                json!({ "amount": ["Required"] }),
            ));
        }
    };
    let parsed = Decimal::from_str(&raw).map_err(|_| {
        ApiError::validation("المبلغ غير صالح", json!({ "amount": ["Invalid decimal"] }))
    })?;
    if parsed <= Decimal::ZERO || parsed > Decimal::new(9_999_999_999, 2) {
        return Err(ApiError::validation(
            "يجب أن يكون المبلغ أكبر من صفر",
            json!({ "amount": ["Must be > 0"] }),
        ));
    }
    Ok(parsed.round_dp(2))
}

fn parse_expense_datetime(raw: Option<&str>, field: &str) -> Result<DateTime<Utc>, ApiError> {
    let s = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            ApiError::validation("تاريخ المصروف مطلوب", json!({ field: ["Required"] }))
        })?;

    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(DateTime::from_naive_utc_and_offset(ndt, Utc));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(DateTime::from_naive_utc_and_offset(
            d.and_hms_opt(0, 0, 0).expect("midnight"),
            Utc,
        ));
    }
    Err(ApiError::validation(
        "صيغة التاريخ غير صالحة",
        json!({ field: ["Expected YYYY-MM-DD, YYYY-MM-DDTHH:MM, or RFC3339"] }),
    ))
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db_err| db_err.code())
        .is_some_and(|code| code == "23505")
}

/// `GET /api/v1/expense-categories` — lists all expense categories.
pub async fn list_categories(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_VIEW).await?;
    let pool = require_pool(&state)?;
    let rows: Vec<ExpenseCategoryRecord> = sqlx::query_as(
        "SELECT id, name, created_at
         FROM expense_categories
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut response = Json(ApiResponse::success("success", rows)).into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(response)
}

/// `POST /api/v1/expense-categories` — creates an expense category.
pub async fn create_category(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<ExpenseCategoryPayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_CREATE)
        .await?;
    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::validation(
            "اسم التصنيف مطلوب",
            json!({ "name": ["Required (1..=120 chars)"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let result: Result<ExpenseCategoryRecord, sqlx::Error> = sqlx::query_as(
        "INSERT INTO expense_categories (name)
         VALUES ($1)
         RETURNING id, name, created_at",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await;

    let category = match result {
        Ok(c) => c,
        Err(ref err) if is_unique_violation(err) => {
            return Err(ApiError::validation(
                "هذا التصنيف موجود مسبقاً",
                json!({ "name": ["Already exists"] }),
            ));
        }
        Err(err) => return Err(ApiError::from(AppError::Database(err.to_string()))),
    };

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_expense_category",
        "expense_category",
        Some(category.id),
        None,
        Some(json!({ "name": category.name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("تم إضافة التصنيف بنجاح", category)),
    )
        .into_response())
}

/// `PUT /api/v1/expense-categories/{id}` — updates an expense category.
pub async fn update_category(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<ExpenseCategoryPayload>,
) -> Result<Json<ApiResponse<ExpenseCategoryRecord>>, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_UPDATE)
        .await?;
    let name = payload.name.unwrap_or_default().trim().to_string();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::validation(
            "اسم التصنيف مطلوب",
            json!({ "name": ["Required (1..=120 chars)"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let result: Result<Option<ExpenseCategoryRecord>, sqlx::Error> = sqlx::query_as(
        "UPDATE expense_categories
         SET name = $1
         WHERE id = $2
         RETURNING id, name, created_at",
    )
    .bind(&name)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await;

    let category = match result {
        Ok(Some(c)) => c,
        Ok(None) => return Err(ApiError::not_found("التصنيف غير موجود")),
        Err(ref err) if is_unique_violation(err) => {
            return Err(ApiError::validation(
                "هذا التصنيف موجود مسبقاً",
                json!({ "name": ["Already exists"] }),
            ));
        }
        Err(err) => return Err(ApiError::from(AppError::Database(err.to_string()))),
    };

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_expense_category",
        "expense_category",
        Some(id),
        None,
        Some(json!({ "name": category.name })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "تم تحديث التصنيف بنجاح",
        category,
    )))
}

/// `DELETE /api/v1/expense-categories/{id}` — deletes an unused expense category.
pub async fn delete_category(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let in_use: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM expenses WHERE category_id = $1)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if in_use {
        return Err(ApiError::validation(
            "لا يمكن حذف هذا التصنيف لوجود مصروفات مرتبطة به",
            json!({ "id": ["Category has linked expenses"] }),
        ));
    }

    let deleted = sqlx::query("DELETE FROM expense_categories WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::not_found("التصنيف غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_expense_category",
        "expense_category",
        Some(id),
        None,
        None,
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("تم الحذف بنجاح", json!(null))))
}

/// `GET /api/v1/expenses` — paginated branch-scoped expenses list.
pub async fn list_expenses(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ListExpensesQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_VIEW).await?;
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
        let start = parse_expense_datetime(Some(raw_date), "date")?;
        date_start = Some(start);
        date_end = Some(start + chrono::Duration::days(1));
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
    } else {
        if let Some(sd) = query
            .start_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            date_start = Some(parse_expense_datetime(Some(sd), "start_date")?);
        }
        if let Some(ed) = query
            .end_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let parsed_end = parse_expense_datetime(Some(ed), "end_date")?;
            date_end = Some(parsed_end + chrono::Duration::days(1));
        }
    }

    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * limit;

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM expenses e
         WHERE e.branch_id = $1
           AND ($2::bigint IS NULL OR e.category_id = $2)
           AND ($3::timestamptz IS NULL OR e.expense_date >= $3)
           AND ($4::timestamptz IS NULL OR e.expense_date < $4)",
    )
    .bind(branch_id)
    .bind(query.category_id)
    .bind(date_start)
    .bind(date_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let rows: Vec<ExpenseRow> = sqlx::query_as(
        "SELECT e.id, e.branch_id, e.category_id, c.name AS category_name,
                e.user_id, u.name AS user_name, e.amount, e.notes,
                e.expense_date, e.created_at, e.updated_at
         FROM expenses e
         JOIN expense_categories c ON c.id = e.category_id
         JOIN users u ON u.id = e.user_id
         WHERE e.branch_id = $1
           AND ($2::bigint IS NULL OR e.category_id = $2)
           AND ($3::timestamptz IS NULL OR e.expense_date >= $3)
           AND ($4::timestamptz IS NULL OR e.expense_date < $4)
         ORDER BY e.expense_date DESC, e.id DESC
         LIMIT $5 OFFSET $6",
    )
    .bind(branch_id)
    .bind(query.category_id)
    .bind(date_start)
    .bind(date_end)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let data: Vec<ExpenseRecord> = rows.into_iter().map(ExpenseRecord::from).collect();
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

/// `POST /api/v1/expenses` — records an expense.
pub async fn create_expense(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<ExpensePayload>,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_CREATE)
        .await?;
    let category_id = parse_opt_i64(payload.category_id.as_ref(), "category_id")?
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            ApiError::validation("التصنيف مطلوب", json!({ "category_id": ["Required"] }))
        })?;
    let amount = parse_amount(payload.amount.as_ref())?;
    let expense_date = parse_expense_datetime(payload.expense_date.as_deref(), "expense_date")?;
    let notes = payload
        .notes
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let cat_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM expense_categories WHERE id = $1)")
            .bind(category_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if !cat_exists {
        return Err(ApiError::not_found("التصنيف غير موجود"));
    }

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO expenses (branch_id, category_id, user_id, amount, notes, expense_date)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id",
    )
    .bind(auth.user.branch_id)
    .bind(category_id)
    .bind(auth.user.id)
    .bind(amount)
    .bind(&notes)
    .bind(expense_date)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "create_expense",
        "expense",
        Some(id),
        None,
        Some(json!({
            "category_id": category_id,
            "amount": amount.to_f64().unwrap_or(0.0),
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let row: ExpenseRow = sqlx::query_as(
        "SELECT e.id, e.branch_id, e.category_id, c.name AS category_name,
                e.user_id, u.name AS user_name, e.amount, e.notes,
                e.expense_date, e.created_at, e.updated_at
         FROM expenses e
         JOIN expense_categories c ON c.id = e.category_id
         JOIN users u ON u.id = e.user_id
         WHERE e.id = $1 AND e.branch_id = $2",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success(
            "تم تسجيل المصروف بنجاح",
            ExpenseRecord::from(row),
        )),
    )
        .into_response())
}

/// `PUT /api/v1/expenses/{id}` — updates a branch-scoped expense.
pub async fn update_expense(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
    Json(payload): Json<ExpensePayload>,
) -> Result<Json<ApiResponse<ExpenseRecord>>, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_UPDATE)
        .await?;
    let category_id = parse_opt_i64(payload.category_id.as_ref(), "category_id")?
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            ApiError::validation("التصنيف مطلوب", json!({ "category_id": ["Required"] }))
        })?;
    let amount = parse_amount(payload.amount.as_ref())?;
    let expense_date = parse_expense_datetime(payload.expense_date.as_deref(), "expense_date")?;
    let notes = payload
        .notes
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let updated = sqlx::query(
        "UPDATE expenses
         SET category_id = $1, amount = $2, notes = $3, expense_date = $4
         WHERE id = $5 AND branch_id = $6",
    )
    .bind(category_id)
    .bind(amount)
    .bind(&notes)
    .bind(expense_date)
    .bind(id)
    .bind(auth.user.branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("المصروف غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_expense",
        "expense",
        Some(id),
        None,
        Some(json!({
            "category_id": category_id,
            "amount": amount.to_f64().unwrap_or(0.0),
        })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let row: ExpenseRow = sqlx::query_as(
        "SELECT e.id, e.branch_id, e.category_id, c.name AS category_name,
                e.user_id, u.name AS user_name, e.amount, e.notes,
                e.expense_date, e.created_at, e.updated_at
         FROM expenses e
         JOIN expense_categories c ON c.id = e.category_id
         JOIN users u ON u.id = e.user_id
         WHERE e.id = $1 AND e.branch_id = $2",
    )
    .bind(id)
    .bind(auth.user.branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "تم تعديل المصروف بنجاح",
        ExpenseRecord::from(row),
    )))
}

/// `DELETE /api/v1/expenses/{id}` — deletes a branch-scoped expense.
pub async fn delete_expense(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<i64>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_EXPENSES_DELETE)
        .await?;
    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let deleted = sqlx::query("DELETE FROM expenses WHERE id = $1 AND branch_id = $2")
        .bind(id)
        .bind(auth.user.branch_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::not_found("المصروف غير موجود"));
    }

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "delete_expense",
        "expense",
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
        "تم حذف المصروف بنجاح",
        json!(null),
    )))
}
