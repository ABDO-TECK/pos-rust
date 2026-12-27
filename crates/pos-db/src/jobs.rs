use std::fs;
use std::path::Path;
use std::str::FromStr;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use pos_core::AppError;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::loyalty::earn_loyalty_points;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct JobRecord {
    pub id: i64,
    pub job_name: String,
    pub status: String,
    pub attempts: i16,
    pub max_attempts: i16,
    pub last_error: Option<String>,
    pub failure_code: Option<i16>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessJobOutcome {
    pub processed: bool,
    pub job_id: Option<i64>,
    pub job_name: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ClaimedJob {
    id: i64,
    job_name: String,
    payload: Option<Value>,
    attempts: i16,
    max_attempts: i16,
}

fn parse_json_decimal(val: Option<&Value>) -> Decimal {
    match val {
        Some(Value::Number(n)) => Decimal::from_str(&n.to_string()).unwrap_or(Decimal::ZERO),
        Some(Value::String(s)) => Decimal::from_str(s.trim()).unwrap_or(Decimal::ZERO),
        _ => Decimal::ZERO,
    }
}

fn parse_days(payload: &Value, default_days: i32) -> i32 {
    payload
        .get("days")
        .and_then(Value::as_i64)
        .map(|d| d.clamp(1, 3650) as i32)
        .unwrap_or(default_days)
}

/// Inserts a new pending job into `job_queue`.
pub async fn dispatch_job(
    pool: &PgPool,
    job_name: &str,
    payload: Value,
    priority: i16,
    max_attempts: i16,
) -> Result<i64, AppError> {
    let clamped_attempts = max_attempts.clamp(1, 10);
    sqlx::query_scalar(
        "INSERT INTO job_queue (job_name, payload, priority, max_attempts, status, created_at)
         VALUES ($1, $2, $3, $4, 'pending', NOW())
         RETURNING id",
    )
    .bind(job_name)
    .bind(payload)
    .bind(priority)
    .bind(clamped_attempts)
    .fetch_one(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}

/// Enqueues at most one pending or processing job with the given `job_name`.
pub async fn dispatch_job_unique(
    pool: &PgPool,
    job_name: &str,
    payload: Value,
    priority: i16,
    max_attempts: i16,
) -> Result<i64, AppError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id
         FROM job_queue
         WHERE job_name = $1 AND status IN ('pending', 'processing')
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(job_name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if let Some(id) = existing {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(id);
    }

    let clamped_attempts = max_attempts.clamp(1, 10);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO job_queue (job_name, payload, priority, max_attempts, status, created_at)
         VALUES ($1, $2, $3, $4, 'pending', NOW())
         RETURNING id",
    )
    .bind(job_name)
    .bind(payload)
    .bind(priority)
    .bind(clamped_attempts)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(id)
}

/// Ensures daily maintenance jobs exist in `job_queue`.
pub async fn ensure_maintenance_jobs(pool: &PgPool) -> Result<(), AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM job_queue
         WHERE job_name IN ('cleanup_old_jobs', 'cleanup_inventory_events')
           AND status IN ('pending', 'processing')
           AND created_at >= NOW() - INTERVAL '1 day'",
    )
    .fetch_one(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    if count == 0 {
        dispatch_job(pool, "cleanup_old_jobs", json!({ "days": 7 }), -10, 3).await?;
        dispatch_job(
            pool,
            "cleanup_inventory_events",
            json!({ "days": 7 }),
            -10,
            3,
        )
        .await?;
    }

    Ok(())
}

/// Loads metadata for a single queued job.
pub async fn find_job(pool: &PgPool, id: i64) -> Result<Option<JobRecord>, AppError> {
    sqlx::query_as(
        "SELECT id, job_name, status, attempts, max_attempts,
                last_error, failure_code, created_at, completed_at
         FROM job_queue
         WHERE id = $1
         LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}

fn cleanup_expired_log_files(days: i32) {
    let Ok(logs_dir) = std::env::var("LOGS_PATH") else {
        return;
    };
    let dir = Path::new(logs_dir.trim());
    if !dir.is_dir() {
        return;
    }
    let max_age = Duration::from_secs(u64::try_from(days.max(1)).unwrap_or(30) * 86_400);
    let cutoff = SystemTime::now().checked_sub(max_age);
    let (Some(cutoff), Ok(entries)) = (cutoff, fs::read_dir(dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified < cutoff {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

async fn execute_job_handler(
    pool: &PgPool,
    job_name: &str,
    payload: &Value,
) -> Result<(), (i16, String)> {
    match job_name {
        "earn_loyalty_points" => {
            let branch_id = payload
                .get("branch_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let customer_id = payload
                .get("customer_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let invoice_id = payload
                .get("invoice_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let total = parse_json_decimal(payload.get("total"));

            if branch_id <= 0 || customer_id <= 0 || invoice_id <= 0 || total <= Decimal::ZERO {
                return Ok(());
            }

            let points = earn_loyalty_points(pool, branch_id, customer_id, invoice_id, total)
                .await
                .map_err(|err| (500, err.to_string()))?;

            if points > 0 {
                tracing::info!(
                    customer_id,
                    invoice_id,
                    points,
                    "Loyalty points awarded by job worker"
                );
            }
            Ok(())
        }
        "cleanup_old_jobs" => {
            let days = parse_days(payload, 7);
            sqlx::query(
                "DELETE FROM job_queue
                 WHERE status IN ('completed', 'failed')
                   AND created_at < NOW() - make_interval(days => $1)",
            )
            .bind(days)
            .execute(pool)
            .await
            .map_err(|err| (500, err.to_string()))?;
            Ok(())
        }
        "cleanup_inventory_events" => {
            let days = parse_days(payload, 7);
            sqlx::query(
                "DELETE FROM inventory_events
                 WHERE created_at < NOW() - make_interval(days => $1)",
            )
            .bind(days)
            .execute(pool)
            .await
            .map_err(|err| (500, err.to_string()))?;
            Ok(())
        }
        "cleanup_old_logs" => {
            let days = parse_days(payload, 30);
            cleanup_expired_log_files(days);
            Ok(())
        }
        "send_low_stock_alert" => {
            let product_id = payload
                .get("product_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Unknown");
            let qty = parse_json_decimal(payload.get("quantity"));
            tracing::warn!(product_id, name, %qty, "Low stock alert");
            Ok(())
        }
        "log_audit_event" => {
            let action = payload
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            tracing::info!(action, "Queued audit event");
            Ok(())
        }
        other => Err((400, format!("Unknown job: {other}"))),
    }
}

/// Claims and processes a single pending job using `SELECT ... FOR UPDATE SKIP LOCKED`.
pub async fn process_next_job(pool: &PgPool) -> Result<ProcessJobOutcome, AppError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let claimed: Option<ClaimedJob> = sqlx::query_as(
        "SELECT id, job_name, payload, attempts, max_attempts
         FROM job_queue
         WHERE status = 'pending' AND attempts < max_attempts
         ORDER BY priority DESC, id ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let Some(job) = claimed else {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(ProcessJobOutcome {
            processed: false,
            job_id: None,
            job_name: None,
            status: None,
        });
    };

    sqlx::query(
        "UPDATE job_queue
         SET status = 'processing', attempts = attempts + 1
         WHERE id = $1",
    )
    .bind(job.id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let payload = job.payload.unwrap_or_else(|| json!({}));
    let final_status = match execute_job_handler(pool, &job.job_name, &payload).await {
        Ok(()) => {
            sqlx::query(
                "UPDATE job_queue
                 SET status = 'completed',
                     last_error = NULL,
                     failure_code = NULL,
                     completed_at = NOW()
                 WHERE id = $1",
            )
            .bind(job.id)
            .execute(pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
            "completed"
        }
        Err((code, message)) => {
            tracing::error!(
                job_id = job.id,
                job_name = %job.job_name,
                code,
                "Job failed: {message}"
            );
            let next_status = if job.attempts + 1 >= job.max_attempts {
                "failed"
            } else {
                "pending"
            };
            sqlx::query(
                "UPDATE job_queue
                 SET status = $1, last_error = $2, failure_code = $3
                 WHERE id = $4",
            )
            .bind(next_status)
            .bind(&message)
            .bind(code)
            .bind(job.id)
            .execute(pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
            next_status
        }
    };

    Ok(ProcessJobOutcome {
        processed: true,
        job_id: Some(job.id),
        job_name: Some(job.job_name),
        status: Some(final_status.to_string()),
    })
}

/// Processes up to `max_jobs` pending jobs sequentially, stopping when the queue drains.
pub async fn process_all_pending(pool: &PgPool, max_jobs: usize) -> Result<usize, AppError> {
    let mut processed_count = 0_usize;
    while processed_count < max_jobs {
        let outcome = process_next_job(pool).await?;
        if !outcome.processed {
            break;
        }
        processed_count += 1;
    }
    Ok(processed_count)
}
