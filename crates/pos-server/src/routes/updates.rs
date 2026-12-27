use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{
    PERM_UPDATES_CHECK, PERM_UPDATES_MANAGE_CHANNEL, PERM_UPDATES_RECOVERY_VIEW,
    PERM_UPDATES_TELEMETRY_MANAGE, PERM_UPDATES_TELEMETRY_VIEW, PERM_UPDATES_VIEW,
};
use pos_core::{detect_channel, ApiResponse, AppError, APP_VERSION};
use pos_db::{log_audit_in_tx, verify_database};
use pos_runtime::{check_github_release, list_backups};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

const AVAILABLE_CHANNELS: &[&str] = &["stable", "beta", "alpha"];

#[derive(Debug, Deserialize)]
pub struct ChannelPayload {
    pub channel: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FleetDevicesQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub search: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PurgePayload {
    pub days: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RecoveryAuditQuery {
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UpdateHistoryRow {
    pub id: i64,
    pub from_version: String,
    pub to_version: String,
    #[sqlx(rename = "type")]
    pub update_type: String,
    pub source: String,
    pub release_tag: Option<String>,
    pub status: String,
    pub channel: String,
    pub files_count: i32,
    pub backup_path: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct FleetDeviceRow {
    device_id: String,
    current_version: String,
    channel: String,
    last_event: String,
    last_seen: DateTime<Utc>,
    events_count: i64,
    failures_count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct AuditLogBriefRow {
    id: i64,
    action: String,
    entity_type: String,
    new_value: Option<Value>,
    created_at: DateTime<Utc>,
}

async fn resolve_channel(state: &AppState) -> String {
    if let Some(pool) = &state.db {
        let row: Result<Option<String>, _> =
            sqlx::query_scalar("SELECT value FROM settings WHERE key = 'update_channel' LIMIT 1")
                .fetch_optional(pool)
                .await;
        if let Ok(Some(val)) = row {
            let trimmed = val.trim().to_ascii_lowercase();
            if AVAILABLE_CHANNELS.contains(&trimmed.as_str()) {
                return trimmed;
            }
        }
    }
    detect_channel(APP_VERSION).as_str().to_string()
}

/// `GET /api/v1/updates/status` — current version & channel status.
pub async fn status(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let channel = resolve_channel(&state).await;
    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "current_version": APP_VERSION,
            "channel": channel,
            "engine": "rust-tauri",
            "updates_disabled": std::env::var("POS_UPDATES_DISABLED")
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
                .unwrap_or(false),
        }),
    )))
}

/// `GET /api/v1/updates/check` — checks GitHub Releases according to active channel.
pub async fn check(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_CHECK).await?;
    let channel = resolve_channel(&state).await;
    let result = check_github_release(&channel, APP_VERSION).await;
    Ok(Json(ApiResponse::success(
        "success",
        serde_json::to_value(result).unwrap_or_else(|_| json!({})),
    )))
}

/// `GET /api/v1/updates/history` — lists update history entries.
pub async fn history(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Vec<UpdateHistoryRow>>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let pool = require_pool(&state)?;
    let rows: Vec<UpdateHistoryRow> = sqlx::query_as(
        "SELECT id, from_version, to_version, type, source, release_tag, status, channel,
                files_count, backup_path, error_message, created_at
         FROM update_history
         ORDER BY created_at DESC, id DESC
         LIMIT 50",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success("success", rows)))
}

/// `GET /api/v1/updates/snapshots` — lists local SQL backup snapshots.
pub async fn snapshots(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let items = list_backups(&state.runtime_paths.backups_dir);
    Ok(Json(ApiResponse::success("success", json!(items))))
}

/// `GET /api/v1/updates/channel` — reads current release update channel.
pub async fn get_channel(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let channel = resolve_channel(&state).await;
    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "channel": channel,
            "available_channels": AVAILABLE_CHANNELS,
            "device_id": "pos-desktop",
        }),
    )))
}

/// `POST /api/v1/updates/channel` — updates the release channel setting and logs audit trail.
pub async fn set_channel(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<ChannelPayload>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_MANAGE_CHANNEL)
        .await?;
    let channel = payload
        .channel
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !AVAILABLE_CHANNELS.contains(&channel.as_str()) {
        return Err(ApiError::validation(
            "قناة التحديث غير صالحة",
            json!({ "channel": ["Expected stable, beta, or alpha"] }),
        ));
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    sqlx::query(
        "INSERT INTO settings (key, value)
         VALUES ('update_channel', $1)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(&channel)
    .execute(&mut *tx)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_channel_changed",
        "settings",
        None,
        None,
        Some(json!({ "channel": channel })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "تم تحديث قناة التحديثات",
        json!({ "ok": true, "channel": channel }),
    )))
}

/// `GET /api/v1/updates/customer-status` — summarizes latest available update for UI.
pub async fn customer_status(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let channel = resolve_channel(&state).await;
    let check = check_github_release(&channel, APP_VERSION).await;
    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "current_version": check.current_version,
            "available_version": check.latest_version,
            "update_available": check.has_update,
            "update_type": "bootstrap_installer",
            "size": 0,
            "release_notes": check.changelog.join("\n"),
            "mandatory": false,
            "installer_name": null,
        }),
    )))
}

/// `POST /api/v1/updates/customer-result` — records a customer update outcome in telemetry.
pub async fn customer_result(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let event = body
        .get("event")
        .or_else(|| body.get("event_type"))
        .and_then(Value::as_str)
        .unwrap_or("customer_result")
        .chars()
        .take(64)
        .collect::<String>();
    insert_telemetry(&state, &event, &body).await?;
    Ok(Json(ApiResponse::success(
        "success",
        json!({ "recorded": true, "event": event }),
    )))
}

/// `POST /api/v1/telemetry/updates` — records an update telemetry event.
pub async fn store_telemetry(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(body): Json<Value>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let event = body
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("update_event")
        .chars()
        .take(64)
        .collect::<String>();
    insert_telemetry(&state, &event, &body).await?;
    Ok(Json(ApiResponse::success(
        "success",
        json!({ "recorded": true }),
    )))
}

async fn insert_telemetry(
    state: &AppState,
    event_type: &str,
    body: &Value,
) -> Result<(), ApiError> {
    let pool = require_pool(state)?;
    let device_id: String = body
        .get("device_id")
        .and_then(Value::as_str)
        .unwrap_or("pos-desktop")
        .chars()
        .take(64)
        .collect();
    let current_version: String = body
        .get("current_version")
        .and_then(Value::as_str)
        .unwrap_or(APP_VERSION)
        .chars()
        .take(32)
        .collect();
    let target_version: Option<String> = body
        .get("target_version")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(32).collect());
    let channel = body
        .get("channel")
        .and_then(Value::as_str)
        .filter(|s| AVAILABLE_CHANNELS.contains(s))
        .unwrap_or("alpha");
    let success = body.get("success").and_then(Value::as_bool).unwrap_or(true);
    let error_code: Option<String> = body
        .get("error_code")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(64).collect());
    let duration_ms: Option<i32> = body
        .get("duration_ms")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok());
    let metadata = body.get("metadata").cloned();

    sqlx::query(
        "INSERT INTO update_telemetry
            (device_id, current_version, target_version, channel, event_type,
             success, error_code, duration_ms, metadata)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(device_id)
    .bind(current_version)
    .bind(target_version)
    .bind(channel)
    .bind(event_type)
    .bind(success)
    .bind(error_code)
    .bind(duration_ms)
    .bind(metadata)
    .execute(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(())
}

/// `GET /api/v1/admin/fleet/stats` — aggregate update telemetry stats.
pub async fn fleet_stats(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_TELEMETRY_VIEW)
        .await?;
    let pool = require_pool(&state)?;
    let total_events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM update_telemetry")
        .fetch_one(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let total_devices: i64 =
        sqlx::query_scalar("SELECT COUNT(DISTINCT device_id) FROM update_telemetry")
            .fetch_one(pool)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let success_events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM update_telemetry WHERE success = TRUE")
            .fetch_one(pool)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let failed_events = total_events - success_events;
    let success_rate = if total_events > 0 {
        ((success_events as f64 / total_events as f64) * 10000.0).round() / 100.0
    } else {
        100.0
    };

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "total_devices": total_devices,
            "total_events": total_events,
            "success_events": success_events,
            "failed_events": failed_events,
            "success_rate": success_rate,
        }),
    )))
}

/// `GET /api/v1/admin/fleet/devices` — paginated device summary from telemetry.
pub async fn fleet_devices(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<FleetDevicesQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_TELEMETRY_VIEW)
        .await?;
    let pool = require_pool(&state)?;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{s}%"));

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT device_id) FROM update_telemetry
         WHERE ($1::text IS NULL OR device_id ILIKE $1)",
    )
    .bind(&search)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let devices: Vec<FleetDeviceRow> = sqlx::query_as(
        "SELECT device_id,
                (ARRAY_AGG(current_version ORDER BY created_at DESC, id DESC))[1] AS current_version,
                (ARRAY_AGG(channel ORDER BY created_at DESC, id DESC))[1] AS channel,
                (ARRAY_AGG(event_type ORDER BY created_at DESC, id DESC))[1] AS last_event,
                MAX(created_at) AS last_seen,
                COUNT(*) AS events_count,
                SUM(CASE WHEN success = FALSE THEN 1 ELSE 0 END) AS failures_count
         FROM update_telemetry
         WHERE ($1::text IS NULL OR device_id ILIKE $1)
         GROUP BY device_id
         ORDER BY last_seen DESC
         LIMIT $2 OFFSET $3",
    )
    .bind(&search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "devices": devices,
            "total": total,
            "limit": limit,
            "offset": offset,
        }),
    )))
}

/// `POST /api/v1/admin/fleet/purge` — purges telemetry rows older than `days`.
pub async fn fleet_purge(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<PurgePayload>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_TELEMETRY_MANAGE)
        .await?;
    let pool = require_pool(&state)?;
    let days = payload.days.unwrap_or(90).clamp(1, 3650);
    let cutoff = Utc::now() - chrono::Duration::days(days);
    let res = sqlx::query("DELETE FROM update_telemetry WHERE created_at < $1")
        .bind(cutoff)
        .execute(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "deleted_count": res.rows_affected(),
            "retention_days": days,
        }),
    )))
}

/// `GET /api/v1/admin/updates/recovery/diagnose` — verifies DB & backup readiness.
pub async fn recovery_diagnose(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_RECOVERY_VIEW)
        .await?;
    let pool = require_pool(&state)?;
    let report = verify_database(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let snapshots = list_backups(&state.runtime_paths.backups_dir);

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "status": if report.ok { "healthy" } else { "degraded" },
            "version": APP_VERSION,
            "schema_ok": report.ok,
            "missing_tables": report.missing_tables,
            "missing_triggers": report.missing_triggers,
            "backups_count": snapshots.len(),
            "latest_backup": snapshots.first(),
        }),
    )))
}

/// `GET /api/v1/admin/updates/recovery/audit` — reads recovery/update/backup audit entries.
pub async fn recovery_audit(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<RecoveryAuditQuery>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_RECOVERY_VIEW)
        .await?;
    let pool = require_pool(&state)?;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let logs: Vec<AuditLogBriefRow> = sqlx::query_as(
        "SELECT id, action, entity_type, new_value, created_at
         FROM audit_logs
         WHERE action IN ('update_channel_changed', 'download_backup', 'factory_reset', 'restore_backup')
         ORDER BY created_at DESC, id DESC
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    let total = logs.len();

    Ok(Json(ApiResponse::success(
        "success",
        json!({ "logs": logs, "total": total }),
    )))
}
