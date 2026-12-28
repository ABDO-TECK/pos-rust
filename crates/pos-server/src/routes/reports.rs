use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use pos_core::permissions::PERM_REPORTS_VIEW;
use pos_core::{ApiResponse, AppError};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct DailyReportQuery {
    pub date: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct MonthlyReportQuery {
    pub month: Option<u32>,
    pub year: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct TopProductsQuery {
    pub limit: Option<i64>,
    pub from: Option<String>,
    pub from_date: Option<String>,
    pub to: Option<String>,
    pub to_date: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct DailyAggRow {
    total_invoices: i64,
    total_revenue: Decimal,
    total_discount: Decimal,
    total_tax: Decimal,
    net_revenue: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct ItemAggRow {
    total_revenue: Decimal,
    total_cost: Decimal,
    total_profit: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct MonthlyDayRow {
    date: NaiveDate,
    total_invoices: i64,
    total_revenue: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct DailyProfitRow {
    date: NaiveDate,
    revenue: Decimal,
    cost: Decimal,
    profit: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct TopProductRow {
    id: i64,
    name: String,
    barcode: Option<String>,
    total_sold: Decimal,
    total_revenue: Decimal,
    total_profit: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct TopProfitProductRow {
    id: i64,
    name: String,
    price: Decimal,
    total_sold: Decimal,
    revenue: Decimal,
    cost: Decimal,
    profit: Decimal,
    margin_pct: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct InvoiceBriefRow {
    id: i64,
    user_id: i64,
    cashier_name: String,
    customer_id: Option<i64>,
    customer_name: Option<String>,
    total: Decimal,
    discount: Decimal,
    tax: Decimal,
    payment_method: String,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct TopProductRecord {
    pub id: i64,
    pub name: String,
    pub barcode: Option<String>,
    pub total_sold: f64,
    pub total_revenue: f64,
    pub total_profit: f64,
}

#[derive(Debug, sqlx::FromRow)]
struct DashboardRevRow {
    today_revenue: Decimal,
    month_revenue: Decimal,
    today_invoices: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct DashboardItemRow {
    today_cost: Decimal,
    month_cost: Decimal,
    today_profit: Decimal,
    month_profit: Decimal,
}

#[derive(Debug, sqlx::FromRow)]
struct DashboardExpenseRow {
    today_expenses: Decimal,
    month_expenses: Decimal,
}

fn month_range(month: u32, year: i32) -> Result<(DateTime<Utc>, DateTime<Utc>), ApiError> {
    if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
        return Err(ApiError::validation(
            "الشهر أو السنة غير صالحة",
            json!({ "month": ["Invalid month/year"] }),
        ));
    }
    let start = NaiveDate::from_ymd_opt(year, month, 1).expect("month start");
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = NaiveDate::from_ymd_opt(ny, nm, 1).expect("month end");
    Ok((
        DateTime::from_naive_utc_and_offset(start.and_hms_opt(0, 0, 0).expect("midnight"), Utc),
        DateTime::from_naive_utc_and_offset(end.and_hms_opt(0, 0, 0).expect("midnight"), Utc),
    ))
}

fn d2f(d: Decimal) -> f64 {
    d.round_dp(2).to_f64().unwrap_or(0.0)
}

/// `GET /api/v1/reports/daily` — daily sales, COGS, profit, expenses & paginated invoices.
pub async fn daily(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<DailyReportQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_REPORTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;

    let date = match query
        .date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| {
            ApiError::validation("تاريخ غير صالح", json!({ "date": ["Expected YYYY-MM-DD"] }))
        })?,
        None => Utc::now().date_naive(),
    };
    let day_start = DateTime::<Utc>::from_naive_utc_and_offset(
        date.and_hms_opt(0, 0, 0).expect("midnight"),
        Utc,
    );
    let day_end = day_start + chrono::Duration::days(1);

    let page = query.page.unwrap_or(1).clamp(1, 1000);
    let limit = query.limit.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * limit;

    let agg: DailyAggRow = sqlx::query_as(
        "SELECT COUNT(*) AS total_invoices,
                COALESCE(SUM(total), 0) AS total_revenue,
                COALESCE(SUM(discount), 0) AS total_discount,
                COALESCE(SUM(tax), 0) AS total_tax,
                COALESCE(SUM(total - tax), 0) AS net_revenue
         FROM invoices
         WHERE branch_id = $1
           AND deleted_at IS NULL
           AND status = 'completed'
           AND created_at >= $2
           AND created_at < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let item_agg: ItemAggRow = sqlx::query_as(
        "SELECT COALESCE(SUM(ii.price * ii.quantity), 0) AS total_revenue,
                COALESCE(SUM(ii.unit_cost * ii.quantity), 0) AS total_cost,
                COALESCE(SUM((ii.price - ii.unit_cost) * ii.quantity), 0) AS total_profit
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $2
           AND inv.created_at < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let total_expenses: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0)
         FROM expenses
         WHERE branch_id = $1 AND expense_date >= $2 AND expense_date < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let invoices: Vec<InvoiceBriefRow> = sqlx::query_as(
        "SELECT i.id, i.user_id, u.name AS cashier_name,
                i.customer_id, c.name AS customer_name,
                i.total, i.discount, i.tax, i.payment_method, i.status, i.created_at
         FROM invoices i
         JOIN users u ON u.id = i.user_id
         LEFT JOIN customers c ON c.id = i.customer_id AND c.branch_id = i.branch_id
         WHERE i.branch_id = $1
           AND i.deleted_at IS NULL
           AND i.status = 'completed'
           AND i.created_at >= $2
           AND i.created_at < $3
         ORDER BY i.created_at DESC, i.id DESC
         LIMIT $4 OFFSET $5",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let inv_json: Vec<Value> = invoices
        .into_iter()
        .map(|i| {
            json!({
                "id": i.id,
                "user_id": i.user_id,
                "cashier_name": i.cashier_name,
                "customer_id": i.customer_id,
                "customer_name": i.customer_name,
                "total": d2f(i.total),
                "discount": d2f(i.discount),
                "tax": d2f(i.tax),
                "payment_method": i.payment_method,
                "status": i.status,
                "created_at": i.created_at,
            })
        })
        .collect();

    let total_profit = item_agg.total_profit;
    let net_profit = total_profit - total_expenses;
    let pages = if agg.total_invoices == 0 {
        0
    } else {
        (agg.total_invoices + limit - 1) / limit
    };

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "date": date.to_string(),
            "summary": {
                "total_invoices": agg.total_invoices,
                "total_revenue": d2f(agg.total_revenue),
                "total_discount": d2f(agg.total_discount),
                "total_tax": d2f(agg.total_tax),
                "net_revenue": d2f(agg.net_revenue),
                "total_cost": d2f(item_agg.total_cost),
                "total_profit": d2f(total_profit),
                "total_expenses": d2f(total_expenses),
                "net_profit": d2f(net_profit),
            },
            "invoices": inv_json,
            "pagination": {
                "type": "page",
                "page": page,
                "per_page": limit,
                "limit": limit,
                "total": agg.total_invoices,
                "last_page": pages,
                "pages": pages,
                "has_more": page < pages,
            }
        }),
    )))
}

/// `GET /api/v1/reports/monthly` — monthly revenue, cost, profit & daily breakdown.
pub async fn monthly(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<MonthlyReportQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_REPORTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let now = Utc::now().date_naive();
    let month = query.month.unwrap_or_else(|| now.month());
    let year = query.year.unwrap_or_else(|| now.year());
    let (start, end) = month_range(month, year)?;

    let breakdown: Vec<MonthlyDayRow> = sqlx::query_as(
        "SELECT DATE(created_at AT TIME ZONE 'UTC') AS date,
                COUNT(*) AS total_invoices,
                COALESCE(SUM(total), 0) AS total_revenue
         FROM invoices
         WHERE branch_id = $1
           AND deleted_at IS NULL
           AND status = 'completed'
           AND created_at >= $2
           AND created_at < $3
         GROUP BY DATE(created_at AT TIME ZONE 'UTC')
         ORDER BY date ASC",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let item_agg: ItemAggRow = sqlx::query_as(
        "SELECT COALESCE(SUM(ii.price * ii.quantity), 0) AS total_revenue,
                COALESCE(SUM(ii.unit_cost * ii.quantity), 0) AS total_cost,
                COALESCE(SUM((ii.price - ii.unit_cost) * ii.quantity), 0) AS total_profit
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $2
           AND inv.created_at < $3",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let total_expenses: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0)
         FROM expenses
         WHERE branch_id = $1 AND expense_date >= $2 AND expense_date < $3",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let total_revenue: Decimal = breakdown.iter().map(|d| d.total_revenue).sum();
    let total_invoices: i64 = breakdown.iter().map(|d| d.total_invoices).sum();
    let net_profit = item_agg.total_profit - total_expenses;

    let daily_json: Vec<Value> = breakdown
        .into_iter()
        .map(|d| {
            json!({
                "date": d.date.to_string(),
                "total_invoices": d.total_invoices,
                "total_revenue": d2f(d.total_revenue),
            })
        })
        .collect();

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "month": month,
            "year": year,
            "total_revenue": d2f(total_revenue),
            "total_cost": d2f(item_agg.total_cost),
            "total_invoices": total_invoices,
            "total_profit": d2f(item_agg.total_profit),
            "total_expenses": d2f(total_expenses),
            "net_profit": d2f(net_profit),
            "daily_breakdown": daily_json,
        }),
    )))
}

/// `GET /api/v1/reports/products` — top selling products in optional date window.
pub async fn top_products(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<TopProductsQuery>,
) -> Result<Json<ApiResponse<Vec<TopProductRecord>>>, ApiError> {
    auth.require_permission(&state, PERM_REPORTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let limit = query.limit.unwrap_or(10).clamp(1, 100);

    let from_raw = query.from.as_deref().or(query.from_date.as_deref());
    let to_raw = query.to.as_deref().or(query.to_date.as_deref());
    let from_dt = match from_raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                ApiError::validation("تاريخ غير صالح", json!({ "from": ["YYYY-MM-DD"] }))
            })?;
            Some(DateTime::<Utc>::from_naive_utc_and_offset(
                d.and_hms_opt(0, 0, 0).expect("midnight"),
                Utc,
            ))
        }
        None => None,
    };
    let to_dt = match to_raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                ApiError::validation("تاريخ غير صالح", json!({ "to": ["YYYY-MM-DD"] }))
            })?;
            Some(DateTime::<Utc>::from_naive_utc_and_offset(
                d.and_hms_opt(23, 59, 59).expect("eod"),
                Utc,
            ))
        }
        None => None,
    };

    let rows: Vec<TopProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, p.barcode,
                SUM(ii.quantity) AS total_sold,
                SUM(ii.subtotal) AS total_revenue,
                SUM((ii.price - ii.unit_cost) * ii.quantity) AS total_profit
         FROM invoice_items ii
         JOIN invoices i ON i.id = ii.invoice_id
         JOIN products p ON p.id = ii.product_id
         WHERE i.branch_id = $1
           AND i.deleted_at IS NULL
           AND i.status = 'completed'
           AND ($2::timestamptz IS NULL OR i.created_at >= $2)
           AND ($3::timestamptz IS NULL OR i.created_at <= $3)
         GROUP BY p.id, p.name, p.barcode
         ORDER BY total_sold DESC
         LIMIT $4",
    )
    .bind(auth.user.branch_id)
    .bind(from_dt)
    .bind(to_dt)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let records = rows
        .into_iter()
        .map(|r| TopProductRecord {
            id: r.id,
            name: r.name,
            barcode: r.barcode,
            total_sold: r.total_sold.to_f64().unwrap_or(0.0),
            total_revenue: d2f(r.total_revenue),
            total_profit: d2f(r.total_profit),
        })
        .collect();
    Ok(Json(ApiResponse::success("success", records)))
}

/// `GET /api/v1/reports/summary` — dashboard KPI summary for today and current month.
pub async fn summary(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_REPORTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let today = Utc::now().date_naive();
    let day_start = DateTime::<Utc>::from_naive_utc_and_offset(
        today.and_hms_opt(0, 0, 0).expect("midnight"),
        Utc,
    );
    let day_end = day_start + chrono::Duration::days(1);
    let (month_start, month_end) = month_range(today.month(), today.year())?;

    let rev: DashboardRevRow = sqlx::query_as(
        "SELECT
            COALESCE(SUM(CASE WHEN created_at >= $2 AND created_at < $3 THEN total ELSE 0 END), 0)
                AS today_revenue,
            COALESCE(SUM(total), 0) AS month_revenue,
            COALESCE(SUM(CASE WHEN created_at >= $2 AND created_at < $3 THEN 1 ELSE 0 END), 0)
                AS today_invoices
         FROM invoices
         WHERE branch_id = $1
           AND deleted_at IS NULL
           AND status = 'completed'
           AND created_at >= $4
           AND created_at < $5",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .bind(month_start)
    .bind(month_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let items: DashboardItemRow = sqlx::query_as(
        "SELECT
            COALESCE(SUM(CASE WHEN inv.created_at >= $2 AND inv.created_at < $3
                THEN ii.unit_cost * ii.quantity ELSE 0 END), 0) AS today_cost,
            COALESCE(SUM(ii.unit_cost * ii.quantity), 0) AS month_cost,
            COALESCE(SUM(CASE WHEN inv.created_at >= $2 AND inv.created_at < $3
                THEN (ii.price - ii.unit_cost) * ii.quantity ELSE 0 END), 0) AS today_profit,
            COALESCE(SUM((ii.price - ii.unit_cost) * ii.quantity), 0) AS month_profit
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $4
           AND inv.created_at < $5",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .bind(month_start)
    .bind(month_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let exp: DashboardExpenseRow = sqlx::query_as(
        "SELECT
            COALESCE(SUM(CASE WHEN expense_date >= $2 AND expense_date < $3
                THEN amount ELSE 0 END), 0) AS today_expenses,
            COALESCE(SUM(amount), 0) AS month_expenses
         FROM expenses
         WHERE branch_id = $1 AND expense_date >= $4 AND expense_date < $5",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .bind(month_start)
    .bind(month_end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let total_products: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products WHERE branch_id = $1 AND deleted_at IS NULL",
    )
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let low_stock_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM products
         WHERE branch_id = $1 AND deleted_at IS NULL AND quantity <= low_stock_threshold",
    )
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let total_suppliers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM suppliers WHERE branch_id = $1 AND deleted_at IS NULL",
    )
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "today_revenue": d2f(rev.today_revenue),
            "month_revenue": d2f(rev.month_revenue),
            "today_cost": d2f(items.today_cost),
            "month_cost": d2f(items.month_cost),
            "today_profit": d2f(items.today_profit),
            "month_profit": d2f(items.month_profit),
            "today_expenses": d2f(exp.today_expenses),
            "month_expenses": d2f(exp.month_expenses),
            "today_net_profit": d2f(items.today_profit - exp.today_expenses),
            "month_net_profit": d2f(items.month_profit - exp.month_expenses),
            "today_invoices": rev.today_invoices,
            "total_products": total_products,
            "low_stock_count": low_stock_count,
            "total_suppliers": total_suppliers,
        }),
    )))
}

/// `GET /api/v1/reports/profit` — detailed monthly profit & margin report.
pub async fn profit(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<MonthlyReportQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_REPORTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let now = Utc::now().date_naive();
    let month = query.month.unwrap_or_else(|| now.month());
    let year = query.year.unwrap_or_else(|| now.year());
    let (start, end) = month_range(month, year)?;

    let totals: ItemAggRow = sqlx::query_as(
        "SELECT COALESCE(SUM(ii.price * ii.quantity), 0) AS total_revenue,
                COALESCE(SUM(ii.unit_cost * ii.quantity), 0) AS total_cost,
                COALESCE(SUM((ii.price - ii.unit_cost) * ii.quantity), 0) AS total_profit
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $2
           AND inv.created_at < $3",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let top_rows: Vec<TopProfitProductRow> = sqlx::query_as(
        "SELECT p.id, p.name, MAX(p.price) AS price,
                SUM(ii.quantity) AS total_sold,
                SUM(ii.price * ii.quantity) AS revenue,
                SUM(ii.unit_cost * ii.quantity) AS cost,
                SUM((ii.price - ii.unit_cost) * ii.quantity) AS profit,
                ROUND(
                    CASE WHEN SUM(ii.price * ii.quantity) > 0
                    THEN 100 * SUM((ii.price - ii.unit_cost) * ii.quantity)
                         / SUM(ii.price * ii.quantity)
                    ELSE 0 END,
                    2
                ) AS margin_pct
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         JOIN products p ON p.id = ii.product_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $2
           AND inv.created_at < $3
         GROUP BY p.id, p.name
         ORDER BY profit DESC
         LIMIT 20",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let daily_rows: Vec<DailyProfitRow> = sqlx::query_as(
        "SELECT DATE(inv.created_at AT TIME ZONE 'UTC') AS date,
                COALESCE(SUM(ii.price * ii.quantity), 0) AS revenue,
                COALESCE(SUM(ii.unit_cost * ii.quantity), 0) AS cost,
                COALESCE(SUM((ii.price - ii.unit_cost) * ii.quantity), 0) AS profit
         FROM invoice_items ii
         JOIN invoices inv ON inv.id = ii.invoice_id
         WHERE inv.branch_id = $1
           AND inv.deleted_at IS NULL
           AND inv.status = 'completed'
           AND inv.created_at >= $2
           AND inv.created_at < $3
         GROUP BY DATE(inv.created_at AT TIME ZONE 'UTC')
         ORDER BY date ASC",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let expenses: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0)
         FROM expenses
         WHERE branch_id = $1 AND expense_date >= $2 AND expense_date < $3",
    )
    .bind(branch_id)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let net_profit = totals.total_profit - expenses;
    let margin = if totals.total_revenue > Decimal::ZERO {
        (net_profit * Decimal::from(100) / totals.total_revenue).round_dp(2)
    } else {
        Decimal::ZERO
    };

    let top_json: Vec<Value> = top_rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "price": d2f(r.price),
                "total_sold": r.total_sold.to_f64().unwrap_or(0.0),
                "revenue": d2f(r.revenue),
                "cost": d2f(r.cost),
                "profit": d2f(r.profit),
                "margin_pct": d2f(r.margin_pct),
            })
        })
        .collect();

    let daily_json: Vec<Value> = daily_rows
        .into_iter()
        .map(|d| {
            json!({
                "date": d.date.to_string(),
                "revenue": d2f(d.revenue),
                "cost": d2f(d.cost),
                "profit": d2f(d.profit),
            })
        })
        .collect();

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "month": month,
            "year": year,
            "total_revenue": d2f(totals.total_revenue),
            "total_cost": d2f(totals.total_cost),
            "total_profit": d2f(totals.total_profit),
            "total_expenses": d2f(expenses),
            "net_profit": d2f(net_profit),
            "profit_margin": d2f(margin),
            "top_products": top_json,
            "daily_breakdown": daily_json,
        }),
    )))
}
