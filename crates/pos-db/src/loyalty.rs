use std::str::FromStr;

use chrono::{DateTime, Utc};
use pos_core::AppError;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;

use crate::audit::log_audit_in_tx;

#[derive(Debug, Clone)]
pub struct LoyaltyConfig {
    pub enabled: bool,
    pub points_per_rial: i32,
    pub rial_per_point: Decimal,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoyaltyStatusResponse {
    pub enabled: bool,
    pub points_per_rial: i32,
    pub rial_per_point: f64,
}

impl From<LoyaltyConfig> for LoyaltyStatusResponse {
    fn from(cfg: LoyaltyConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            points_per_rial: cfg.points_per_rial,
            rial_per_point: cfg.rial_per_point.to_f64().unwrap_or(0.01),
        }
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct LoyaltyTransactionRecord {
    pub id: i64,
    pub customer_id: i64,
    pub invoice_id: Option<i64>,
    pub points: i32,
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub tx_type: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RedeemLoyaltyResult {
    pub discount: f64,
    pub points_used: i32,
    pub remaining_points: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct RedeemLoyaltyParams<'a> {
    pub branch_id: i64,
    pub customer_id: i64,
    pub points: i32,
    pub invoice_id: Option<i64>,
    pub actor_id: Option<i64>,
    pub ip_address: Option<&'a str>,
}

/// Reads loyalty program configuration from the `settings` table.
pub async fn get_loyalty_config(pool: &PgPool) -> Result<LoyaltyConfig, AppError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value
         FROM settings
         WHERE key IN ('loyalty_enabled', 'loyalty_points_per_rial', 'loyalty_rial_per_point')",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let mut enabled = false;
    let mut points_per_rial = 1_i32;
    let mut rial_per_point = Decimal::new(1, 2); // 0.01

    for (key, value) in rows {
        let trimmed = value.trim();
        match key.as_str() {
            "loyalty_enabled" => {
                enabled = matches!(trimmed, "1" | "true" | "TRUE" | "yes" | "on");
            }
            "loyalty_points_per_rial" => {
                if let Ok(parsed) = trimmed.parse::<i32>() {
                    points_per_rial = parsed.max(0);
                }
            }
            "loyalty_rial_per_point" => {
                if let Ok(parsed) = Decimal::from_str(trimmed) {
                    if parsed >= Decimal::ZERO {
                        rial_per_point = parsed;
                    }
                }
            }
            _ => {}
        }
    }

    Ok(LoyaltyConfig {
        enabled,
        points_per_rial,
        rial_per_point,
    })
}

/// Returns up to 100 recent loyalty transactions for a branch-scoped customer.
pub async fn get_loyalty_history(
    pool: &PgPool,
    branch_id: i64,
    customer_id: i64,
) -> Result<Vec<LoyaltyTransactionRecord>, AppError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM customers
            WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
        )",
    )
    .bind(customer_id)
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if !exists {
        return Err(AppError::NotFound("العميل غير موجود".to_string()));
    }

    sqlx::query_as(
        "SELECT lt.id, lt.customer_id, lt.invoice_id, lt.points,
                lt.type, lt.description, lt.created_at
         FROM loyalty_transactions lt
         JOIN customers c ON c.id = lt.customer_id
         WHERE lt.customer_id = $1
           AND c.branch_id = $2
           AND c.deleted_at IS NULL
         ORDER BY lt.created_at DESC, lt.id DESC
         LIMIT 100",
    )
    .bind(customer_id)
    .bind(branch_id)
    .fetch_all(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}

/// Awards loyalty points for a completed sale invoice.
/// Idempotent per `(customer_id, invoice_id, 'earn')` so retries never double-credit.
pub async fn earn_loyalty_points(
    pool: &PgPool,
    branch_id: i64,
    customer_id: i64,
    invoice_id: i64,
    total: Decimal,
) -> Result<i32, AppError> {
    let config = get_loyalty_config(pool).await?;
    if !config.enabled || total <= Decimal::ZERO || config.points_per_rial <= 0 {
        return Ok(0);
    }

    let points = (total * Decimal::from(config.points_per_rial))
        .floor()
        .to_i32()
        .unwrap_or(0);
    if points <= 0 {
        return Ok(0);
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let customer_exists: Option<i32> = sqlx::query_scalar(
        "SELECT loyalty_points
         FROM customers
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(customer_id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if customer_exists.is_none() {
        return Err(AppError::NotFound("العميل غير موجود".to_string()));
    }

    let invoice_ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM invoices
            WHERE id = $1 AND branch_id = $2 AND customer_id = $3 AND deleted_at IS NULL
        )",
    )
    .bind(invoice_id)
    .bind(branch_id)
    .bind(customer_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if !invoice_ok {
        return Err(AppError::NotFound("الفاتورة غير موجودة".to_string()));
    }

    let already_earned: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM loyalty_transactions
            WHERE customer_id = $1 AND invoice_id = $2 AND type = 'earn'
        )",
    )
    .bind(customer_id)
    .bind(invoice_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if already_earned {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(0);
    }

    let description = format!("اكتساب نقاط من فاتورة #{invoice_id}");
    sqlx::query(
        "INSERT INTO loyalty_transactions (customer_id, invoice_id, points, type, description)
         VALUES ($1, $2, $3, 'earn', $4)",
    )
    .bind(customer_id)
    .bind(invoice_id)
    .bind(points)
    .bind(&description)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query(
        "UPDATE customers
         SET loyalty_points = loyalty_points + $1
         WHERE id = $2 AND branch_id = $3 AND deleted_at IS NULL",
    )
    .bind(points)
    .bind(customer_id)
    .bind(branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(points)
}

/// Redeems loyalty points atomically with a transactional audit log entry.
pub async fn redeem_loyalty_points(
    pool: &PgPool,
    params: RedeemLoyaltyParams<'_>,
) -> Result<RedeemLoyaltyResult, AppError> {
    if params.points <= 0 {
        return Err(AppError::Validation("عدد النقاط غير صالح".to_string()));
    }

    let config = get_loyalty_config(pool).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let current_points: Option<i32> = sqlx::query_scalar(
        "SELECT loyalty_points
         FROM customers
         WHERE id = $1 AND branch_id = $2 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(params.customer_id)
    .bind(params.branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let Some(current) = current_points else {
        return Err(AppError::NotFound("العميل غير موجود".to_string()));
    };

    if current < params.points {
        return Err(AppError::Validation("رصيد النقاط غير كافي".to_string()));
    }

    if let Some(inv_id) = params.invoice_id {
        let invoice_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM invoices
                WHERE id = $1 AND branch_id = $2 AND customer_id = $3 AND deleted_at IS NULL
            )",
        )
        .bind(inv_id)
        .bind(params.branch_id)
        .bind(params.customer_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

        if !invoice_ok {
            return Err(AppError::NotFound("الفاتورة غير موجودة".to_string()));
        }
    }

    let discount_dec = (Decimal::from(params.points) * config.rial_per_point).round_dp(2);
    let discount = discount_dec.to_f64().unwrap_or(0.0);
    let description = format!("استرداد {} نقطة", params.points);

    sqlx::query(
        "INSERT INTO loyalty_transactions (customer_id, invoice_id, points, type, description)
         VALUES ($1, $2, $3, 'redeem', $4)",
    )
    .bind(params.customer_id)
    .bind(params.invoice_id)
    .bind(-params.points)
    .bind(&description)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let remaining_points: i32 = sqlx::query_scalar(
        "UPDATE customers
         SET loyalty_points = loyalty_points - $1
         WHERE id = $2 AND branch_id = $3 AND deleted_at IS NULL
         RETURNING loyalty_points",
    )
    .bind(params.points)
    .bind(params.customer_id)
    .bind(params.branch_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    log_audit_in_tx(
        &mut tx,
        params.actor_id,
        "redeem_loyalty_points",
        "customer",
        Some(params.customer_id),
        Some(json!({ "loyalty_points": current })),
        Some(json!({
            "loyalty_points": remaining_points,
            "points_used": params.points,
            "discount": discount,
            "invoice_id": params.invoice_id,
        })),
        params.ip_address,
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(RedeemLoyaltyResult {
        discount,
        points_used: params.points,
        remaining_points,
    })
}
