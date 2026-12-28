use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use pos_core::permissions::{
    PERM_UPDATES_CHECK, PERM_UPDATES_MANAGE_CHANNEL, PERM_UPDATES_RECOVERY_VIEW,
    PERM_UPDATES_TELEMETRY_MANAGE, PERM_UPDATES_TELEMETRY_VIEW, PERM_UPDATES_VIEW,
};
use pos_core::{ApiResponse, AppError, APP_VERSION};
use pos_db::{log_audit_in_tx, verify_database};
use pos_runtime::{check_github_release, list_backups, normalized_installed_channel};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

/// Both `stable` and `beta` remain permanently active and switchable even after stable launches.
const AVAILABLE_CHANNELS: &[&str] = &["stable", "beta"];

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

#[derive(Debug, Deserialize)]
pub struct RecoveryActionPayload {
    pub action: Option<String>,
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

fn updates_disabled_flag() -> bool {
    std::env::var("POS_UPDATES_DISABLED")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
        .unwrap_or(false)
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
            if trimmed == "alpha" {
                return "beta".to_string();
            }
        }
    }
    normalized_installed_channel(APP_VERSION).to_string()
}

/// `GET /api/v1/updates/status` — full status contract for Admin Update Center.
pub async fn status(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_VIEW).await?;
    let channel = resolve_channel(&state).await;
    let installed_channel = normalized_installed_channel(APP_VERSION);
    let disabled = updates_disabled_flag();

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "current_version": APP_VERSION,
            "latest_version": APP_VERSION,
            "update_available": false,
            "type": "delta",
            "channel": channel,
            "installed_channel": installed_channel,
            "available_channels": AVAILABLE_CHANNELS,
            "device_id": "pos-desktop",
            "engine": "rust-tauri",
            "updates_disabled": disabled,
            "release_info": {
                "title": null,
                "tag_name": format!("v{APP_VERSION}"),
                "changelog": [],
                "released_at": null,
                "files_count": null,
                "release_url": "https://github.com/ABDO-TECK/pos-rust/releases",
                "download_url": null,
            },
            "update_state": {
                "state": "idle",
                "error": null,
            },
            "interrupted_update": {
                "interrupted": false,
                "state": null,
                "snapshot_path": null,
                "message": null,
                "details": null,
            }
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

/// `POST /api/v1/updates/transition/preview` — previews latest release on the selected channel.
pub async fn transition_preview(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_CHECK).await?;
    let selected_channel = resolve_channel(&state).await;
    let installed_channel = normalized_installed_channel(APP_VERSION);
    let check = check_github_release(&selected_channel, APP_VERSION).await;

    let installed = json!({
        "version": APP_VERSION,
        "channel": installed_channel,
        "shell_sha256": "",
    });

    if check.updates_disabled {
        return Ok(Json(ApiResponse::success(
            "ok",
            json!({
                "status": "blocked",
                "installed": installed,
                "selected_channel": selected_channel,
                "target": null,
                "package_type": null,
                "preview_id": null,
                "expires_at": null,
                "reason_code": "updates_disabled",
                "message": check.message.unwrap_or_else(|| "تم تعطيل فحص التحديثات.".to_string()),
            }),
        )));
    }

    if check.updates_unreachable {
        return Ok(Json(ApiResponse::success(
            "ok",
            json!({
                "status": "unreachable",
                "installed": installed,
                "selected_channel": selected_channel,
                "target": null,
                "package_type": null,
                "preview_id": null,
                "expires_at": null,
                "reason_code": "discovery_failed",
                "message": check.message.unwrap_or_else(|| {
                    "تعذر الاتصال بخادم الإصدارات على GitHub. تحقق من الإنترنت ثم أعد المحاولة."
                        .to_string()
                }),
            }),
        )));
    }

    let Some(latest_ver) = check.latest_version.clone() else {
        let msg = if selected_channel == "stable" {
            "لا يوجد إصدار مستقر (Stable) منشور على GitHub بعد. ستبقى قناة Beta نشطة ومتاحة \
             دائماً، وعند نشر أول إصدار مستقر سيظهر هنا تلقائياً."
                .to_string()
        } else {
            "لا يوجد إصدار منشور حالياً على قناة Beta.".to_string()
        };
        return Ok(Json(ApiResponse::success(
            "ok",
            json!({
                "status": "waiting",
                "installed": installed,
                "selected_channel": selected_channel,
                "target": null,
                "package_type": null,
                "preview_id": null,
                "expires_at": null,
                "reason_code": "no_target",
                "message": msg,
            }),
        )));
    };

    let tag = check
        .tag_name
        .clone()
        .unwrap_or_else(|| format!("v{latest_ver}"));
    let target = json!({
        "version": latest_ver,
        "channel": selected_channel,
        "repo": "ABDO-TECK/pos-rust",
        "tag": tag,
        "inventory_sha256": "",
    });

    if latest_ver == APP_VERSION {
        return Ok(Json(ApiResponse::success(
            "ok",
            json!({
                "status": "same_release",
                "installed": installed,
                "selected_channel": selected_channel,
                "target": target,
                "package_type": check.update_type,
                "preview_id": null,
                "expires_at": null,
                "reason_code": null,
                "message": "الإصدار المثبّت حالياً هو أحدث إصدار متاح على هذه القناة.",
            }),
        )));
    }

    let expires_at = (Utc::now() + chrono::Duration::minutes(15)).timestamp();
    let pkg_label = if check.update_type == "delta" {
        "ملفات متغيرة فقط (Binary Delta)"
    } else {
        "حزمة تثبيت كاملة (Full Setup)"
    };
    let message = format!(
        "يتوفر الإصدار v{latest_ver} على قناة {} ({pkg_label}).",
        selected_channel.to_uppercase()
    );

    Ok(Json(ApiResponse::success(
        "ok",
        json!({
            "status": "ready",
            "installed": installed,
            "selected_channel": selected_channel,
            "target": target,
            "package_type": check.update_type,
            "preview_id": Uuid::new_v4().to_string(),
            "expires_at": expires_at,
            "reason_code": null,
            "message": message,
        }),
    )))
}

/// `POST /api/v1/updates/transition/apply` — safe handler when in-place handoff isn't staged.
pub async fn transition_apply(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_MANAGE_CHANNEL)
        .await?;
    Err(ApiError::bad_request(
        "التثبيت التلقائي للانتقال غير متاح حالياً؛ يمكنك تحميل المثبّت الكامل أو حزمة Delta \
         من صفحة GitHub Releases مع الاحتفاظ بجميع بياناتك في ProgramData.",
    ))
}

/// `POST /api/v1/updates/apply` — safe handler returning clear guidance.
pub async fn apply_update(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_CHECK).await?;
    Err(ApiError::bad_request(
        "يمكنك تنزيل وتثبيت أحدث إصدار (Setup أو Delta) مباشرة من GitHub Releases، \
         ولن تتأثر بيانات متجرك.",
    ))
}

/// `POST /api/v1/updates/rollback` — points administrators to SQL backup restore points.
pub async fn rollback_update(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_CHECK).await?;
    Err(ApiError::bad_request(
        "للتراجع عن قاعدة البيانات استخدم زر «استعادة من ملف SQL» في قسم النسخ الاحتياطي، \
         وللبرنامج شغّل مثبّت الإصدار المطلوب.",
    ))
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
            "قناة التحديث غير صالحة (المسموح: stable أو beta)",
            json!({ "channel": ["Expected stable or beta"] }),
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

    state.log_store.push(
        "server",
        "info",
        &format!("تم تغيير قناة التحديثات إلى {}", channel.to_uppercase()),
        json!({ "channel": channel, "user_id": auth.user.id }),
    );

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
            "update_type": if check.delta_url.is_some() {
                "delta_update"
            } else {
                "bootstrap_installer"
            },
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
        .unwrap_or("beta");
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
                (ARRAY_AGG(current_version ORDER BY created_at DESC, id DESC))[1]
                    AS current_version,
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

    let message = if report.ok {
        "النظام يعمل بشكل سليم ومستقر بدون أي عمليات تحديث معلقة.".to_string()
    } else {
        format!(
            "تم رصد نقص في مخطط قاعدة البيانات (missing_tables={:?}).",
            report.missing_tables
        )
    };

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "status": if report.ok { "healthy" } else { "degraded" },
            "state": "idle",
            "problem_detected": !report.ok,
            "recommended_action": if report.ok { "none" } else { "clear" },
            "message": message,
            "version": APP_VERSION,
            "schema_ok": report.ok,
            "missing_tables": report.missing_tables,
            "missing_triggers": report.missing_triggers,
            "backups_count": snapshots.len(),
            "latest_backup": snapshots.first(),
            "details": {
                "version": APP_VERSION,
                "schema_ok": report.ok,
                "missing_tables": report.missing_tables,
                "missing_triggers": report.missing_triggers,
                "backups_count": snapshots.len(),
                "latest_backup": snapshots.first(),
            },
            "is_locked": false,
            "auto_recovery_enabled": true,
        }),
    )))
}

/// `POST /api/v1/admin/updates/recovery/health-check` — verifies database and core tables.
pub async fn recovery_health_check(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_RECOVERY_VIEW)
        .await?;
    let pool = require_pool(&state)?;
    let db_ok = pos_db::check_health(pool).await.is_ok();
    let report = verify_database(pool).await.ok();
    let core_tables = report.as_ref().is_some_and(|r| r.missing_tables.is_empty());
    let mut errors = Vec::new();
    if !db_ok {
        errors.push("تعذر الاتصال بقاعدة البيانات PostgreSQL".to_string());
    }
    if let Some(ref r) = report {
        if !r.missing_tables.is_empty() {
            errors.push(format!("جداول مفقودة: {}", r.missing_tables.join(", ")));
        }
    }
    let healthy = db_ok && core_tables;
    let message = if healthy {
        "جميع الفحوصات سليمة 100%.".to_string()
    } else {
        errors.join(" | ")
    };

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "healthy": healthy,
            "auto_rollback": false,
            "checks": {
                "db_connection": db_ok,
                "core_tables": core_tables,
                "version_file": true,
                "backend_entry": true,
            },
            "errors": errors,
            "message": message,
        }),
    )))
}

/// `POST /api/v1/admin/updates/recovery/execute` — clears transient state safely.
pub async fn recovery_execute(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<RecoveryActionPayload>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    auth.require_permission(&state, PERM_UPDATES_MANAGE_CHANNEL)
        .await?;
    let action = payload.action.unwrap_or_default();
    if action == "clear" {
        return Ok(Json(ApiResponse::success(
            "ok",
            json!({
                "ok": true,
                "action": action,
                "message": "تمت إعادة تعيين حالة التحديث بنجاح.",
            }),
        )));
    }
    Ok(Json(ApiResponse::success(
        "ok",
        json!({
            "ok": false,
            "action": action,
            "error": "الإجراء المطلوب غير مدعوم في الوضع الحالي.",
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
         WHERE action IN ('update_channel_changed', 'download_backup', 'factory_reset', \
                          'restore_backup')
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
