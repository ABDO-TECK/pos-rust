use std::net::UdpSocket;
use std::time::Instant;

use axum::extract::{Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use pos_core::permissions::{PERM_AUDIT_VIEW, PERM_SETTINGS_UPDATE, PERM_SETTINGS_VIEW};
use pos_core::{ApiResponse, APP_VERSION};
use pos_db::verify_database;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ClientLogsQuery {
    pub level: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<u64>,
}

fn redact_url_query(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let clean_pairs: Vec<String> = query
        .split('&')
        .map(|part| {
            let Some((k, _)) = part.split_once('=') else {
                return part.to_string();
            };
            let lower = k.to_ascii_lowercase();
            if matches!(lower.as_str(), "token" | "key" | "secret" | "password") {
                format!("{k}=[REDACTED]")
            } else {
                part.to_string()
            }
        })
        .collect();
    format!("{base}?{}", clean_pairs.join("&"))
}

fn detect_local_ipv4() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip();
                if ip.is_ipv4() && !ip.is_loopback() {
                    ips.push(ip.to_string());
                }
            }
        }
    }
    ips
}

/// `GET /api/v1/health/diagnostics` — deep health check for administrators.
pub async fn diagnostics(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_UPDATE)
        .await?;
    let pool = require_pool(&state)?;

    let db_start = Instant::now();
    let db_ok = pos_db::check_health(pool).await.is_ok();
    let latency_ms = (db_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

    let report = verify_database(pool).await.ok();
    let schema_ok = report.as_ref().is_some_and(|r| r.ok);
    let critical_failed = !db_ok || !schema_ok;
    let status_text = if critical_failed { "failed" } else { "ok" };

    let body = json!({
        "status": status_text,
        "critical_failed": critical_failed,
        "version": APP_VERSION,
        "checks": {
            "database": {
                "status": if db_ok { "ok" } else { "failed" },
                "severity": "critical",
                "latency_ms": latency_ms,
                "engine": "postgresql",
            },
            "core_tables": {
                "status": if schema_ok { "ok" } else { "failed" },
                "severity": "critical",
                "missing_tables": report
                    .as_ref()
                    .map(|r| r.missing_tables.clone())
                    .unwrap_or_default(),
            },
            "schema_integrity": {
                "status": if schema_ok { "ok" } else { "failed" },
                "severity": "warning",
                "missing_triggers": report
                    .as_ref()
                    .map(|r| r.missing_triggers.clone())
                    .unwrap_or_default(),
                "permissions_count": report.as_ref().map(|r| r.permissions_count).unwrap_or(0),
            },
            "runtime": {
                "status": "ok",
                "severity": "info",
                "engine": "rust-axum",
            },
            "version": {
                "status": "ok",
                "severity": "info",
                "message": format!("Version: {APP_VERSION}"),
            }
        }
    });

    let code = if critical_failed {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    Ok((code, Json(body)).into_response())
}

/// `GET /api/v1/health/metrics` — PostgreSQL & activity metrics (cached 30s).
pub async fn metrics(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_UPDATE)
        .await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;

    let active_connections: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_stat_activity WHERE datname = current_database()",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let db_size_bytes: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let size_mb = ((db_size_bytes as f64) / (1024.0 * 1024.0) * 100.0).round() / 100.0;

    let table_names = [
        "products",
        "invoices",
        "invoice_items",
        "customers",
        "suppliers",
        "expenses",
        "audit_logs",
    ];
    let mut table_counts = Map::new();
    for table in table_names {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let count: i64 = sqlx::query_scalar(&sql).fetch_one(pool).await.unwrap_or(-1);
        table_counts.insert(table.to_string(), json!(count));
    }

    let today_start = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("midnight");
    let day_start = chrono::DateTime::<Utc>::from_naive_utc_and_offset(today_start, Utc);
    let day_end = day_start + chrono::Duration::days(1);

    let today_sales_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM invoices
         WHERE branch_id = $1 AND deleted_at IS NULL AND created_at >= $2 AND created_at < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let today_sales_total: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(total), 0) FROM invoices
         WHERE branch_id = $1 AND deleted_at IS NULL AND status = 'completed'
           AND created_at >= $2 AND created_at < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .unwrap_or(rust_decimal::Decimal::ZERO);

    let today_expenses_total: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM expenses
         WHERE branch_id = $1 AND expense_date >= $2 AND expense_date < $3",
    )
    .bind(branch_id)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await
    .unwrap_or(rust_decimal::Decimal::ZERO);

    use rust_decimal::prelude::ToPrimitive;
    let payload = json!({
        "database": {
            "active_connections": active_connections,
            "size_mb": size_mb,
        },
        "tables": table_counts,
        "today": {
            "sales_count": today_sales_count,
            "sales_total": today_sales_total.round_dp(2).to_f64().unwrap_or(0.0),
            "expenses_total": today_expenses_total.round_dp(2).to_f64().unwrap_or(0.0),
        },
        "system": {
            "engine": "rust-axum",
            "version": APP_VERSION,
            "timestamp": Utc::now().to_rfc3339(),
        }
    });

    let mut response = Json(ApiResponse::success("success", payload)).into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=30"),
    );
    Ok(response)
}

/// `GET /api/v1/admin/health/slow-queries` — returns PostgreSQL EXPLAIN JSON plans.
pub async fn slow_queries(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_UPDATE)
        .await?;
    let pool = require_pool(&state)?;

    let queries = [
        (
            "invoices_by_date",
            "EXPLAIN (FORMAT JSON) SELECT * FROM invoices
             WHERE created_at >= CURRENT_DATE AND status = 'completed'
             ORDER BY created_at DESC LIMIT 50",
        ),
        (
            "top_products",
            "EXPLAIN (FORMAT JSON) SELECT p.name, SUM(ii.quantity) AS sold
             FROM invoice_items ii JOIN products p ON p.id = ii.product_id
             GROUP BY p.id, p.name ORDER BY sold DESC LIMIT 10",
        ),
        (
            "low_stock",
            "EXPLAIN (FORMAT JSON) SELECT * FROM products
             WHERE quantity <= low_stock_threshold AND deleted_at IS NULL",
        ),
        (
            "customer_balance",
            "EXPLAIN (FORMAT JSON) SELECT customer_id,
                SUM(CASE WHEN type = 'debit' THEN amount ELSE -amount END) AS balance
             FROM customer_ledger GROUP BY customer_id",
        ),
        (
            "expenses_by_date",
            "EXPLAIN (FORMAT JSON) SELECT * FROM expenses
             WHERE expense_date >= CURRENT_DATE - INTERVAL '30 days'
             ORDER BY expense_date DESC",
        ),
    ];

    let mut results = Map::new();
    for (name, sql) in queries {
        let plan_res: Result<Value, sqlx::Error> = sqlx::query_scalar(sql).fetch_one(pool).await;
        match plan_res {
            Ok(plan) => {
                results.insert(name.to_string(), json!({ "plan": plan }));
            }
            Err(err) => {
                results.insert(name.to_string(), json!({ "error": err.to_string() }));
            }
        }
    }

    Ok(Json(ApiResponse::success(
        "success",
        Value::Object(results),
    )))
}

/// `GET /api/v1/system/network-info` — returns LAN IPv4 addresses for mobile access.
pub async fn network_info(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_VIEW).await?;
    let port = std::env::var("PORT").unwrap_or_else(|_| "8000".to_string());
    let protocol = if state.config.secure_cookies {
        "https"
    } else {
        "http"
    };
    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "ips": detect_local_ipv4(),
            "port": port,
            "protocol": protocol,
        }),
    )))
}

/// `POST /api/v1/client-log` — ingests single or batched frontend log entries.
pub async fn store_client_log(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    if state.config.rate_limit_enabled {
        let key = format!("user_{}", auth.user.id);
        if let Err(retry) = state.rate_limiter.check("client_log", &key, 30, 60) {
            return Err(ApiError::rate_limited(retry));
        }
    }

    let entries: Vec<Value> = match body.get("logs").and_then(Value::as_array) {
        Some(arr) => arr.iter().take(50).cloned().collect(),
        None if body.is_object() => vec![body],
        None => return Err(ApiError::validation("Invalid log payload", json!({}))),
    };

    for entry in entries {
        let Some(level_raw) = entry.get("level").and_then(Value::as_str) else {
            continue;
        };
        let level = level_raw.trim().to_ascii_lowercase();
        if !matches!(level.as_str(), "info" | "warning" | "error") {
            continue;
        }
        let Some(msg_raw) = entry.get("message").and_then(Value::as_str) else {
            continue;
        };
        let short_msg: String = msg_raw.chars().take(1000).collect();
        let message = format!("[CLIENT] {short_msg}");

        let mut clean_ctx = Map::new();
        if let Some(ctx_obj) = entry.get("context").and_then(Value::as_object) {
            for allowed_key in ["url", "stack", "component", "userAgent", "timestamp"] {
                if let Some(val) = ctx_obj.get(allowed_key) {
                    let raw_str = val
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| val.to_string());
                    let max_len = if allowed_key == "stack" { 8000 } else { 1000 };
                    let bounded: String = raw_str.chars().take(max_len).collect();
                    let final_val = if allowed_key == "url" {
                        redact_url_query(&bounded)
                    } else {
                        bounded
                    };
                    clean_ctx.insert(allowed_key.to_string(), Value::String(final_val));
                }
            }
        }
        clean_ctx.insert(
            "client_ip".to_string(),
            Value::String(auth.client_ip().to_string()),
        );

        let ctx_value = Value::Object(clean_ctx);
        match level.as_str() {
            "error" => tracing::error!(message = %message, "Client error logged"),
            "warning" => tracing::warn!(message = %message, "Client warning logged"),
            _ => tracing::info!(message = %message, "Client info logged"),
        }
        state.log_store.push("client", &level, &message, ctx_value);
    }

    Ok(Json(ApiResponse::success("Logs received", json!(null))))
}

/// `GET /api/v1/admin/client-logs` — paginated client-only log viewer.
pub async fn list_client_logs(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ClientLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_AUDIT_VIEW).await?;
    respond_logs(&state, query, false)
}

/// `GET /api/v1/admin/error-logs` — paginated client + server log viewer.
pub async fn list_error_logs(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<ClientLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_AUDIT_VIEW).await?;
    respond_logs(&state, query, true)
}

fn respond_logs(
    state: &AppState,
    query: ClientLogsQuery,
    include_all: bool,
) -> Result<Json<Value>, ApiError> {
    let level_filter = query
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "critical" | "error" | "warning" | "info" | "debug"));
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let (data, next_cursor, has_more) =
        state
            .log_store
            .query(level_filter, limit, query.cursor, include_all);

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
        "pagination": {
            "type": "cursor",
            "limit": limit,
            "has_more": has_more,
            "next_cursor": next_cursor,
        }
    })))
}
