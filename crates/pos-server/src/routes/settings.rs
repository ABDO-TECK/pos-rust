use std::collections::HashMap;

use axum::extract::State;
use axum::Json;
use pos_core::permissions::{PERM_SETTINGS_UPDATE, PERM_SETTINGS_VIEW};
use pos_core::ApiResponse;
use pos_db::log_audit_in_tx;
use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

const EXPOSED_KEYS: &[&str] = &[
    "store_name",
    "tax_enabled",
    "tax_rate",
    "prevent_negative_stock",
    "loyalty_enabled",
    "loyalty_points_per_rial",
    "loyalty_rial_per_point",
    "store_logo",
];

const MAX_LOGO_BYTES: usize = 3 * 1024 * 1024;

fn validate_setting(key: &str, raw: &str) -> Result<(), String> {
    match key {
        "store_logo" => {
            if raw.is_empty() {
                return Ok(());
            }
            if raw.len() > MAX_LOGO_BYTES {
                return Err("Logo exceeds 3 MiB limit".to_string());
            }
            let valid_prefix = raw.starts_with("data:image/png;base64,")
                || raw.starts_with("data:image/jpeg;base64,")
                || raw.starts_with("data:image/webp;base64,");
            if !valid_prefix {
                return Err("Logo must be PNG, JPEG, or WebP base64 data URI".to_string());
            }
            Ok(())
        }
        "tax_rate" => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() && (0.0..=100.0).contains(&v) => Ok(()),
            _ => Err("tax_rate must be between 0 and 100".to_string()),
        },
        "loyalty_points_per_rial" | "loyalty_rial_per_point" => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0 => Ok(()),
            _ => Err(format!("{key} must be a non-negative number")),
        },
        _ => Ok(()),
    }
}

fn value_to_setting_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

async fn fetch_exposed_settings(
    pool: &pos_db::PgPool,
) -> Result<HashMap<String, String>, ApiError> {
    let keys: Vec<String> = EXPOSED_KEYS.iter().map(|k| (*k).to_string()).collect();
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT key, value FROM settings WHERE key = ANY($1)")
            .bind(keys)
            .fetch_all(pool)
            .await
            .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let mut map = HashMap::with_capacity(rows.len());
    for (k, v) in rows {
        map.insert(k, v.unwrap_or_default());
    }
    Ok(map)
}

pub async fn index(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Json<ApiResponse<HashMap<String, String>>>, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_VIEW).await?;
    let pool = require_pool(&state)?;
    let settings = fetch_exposed_settings(pool).await?;
    Ok(Json(ApiResponse::success("ok", settings)))
}

pub async fn update(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<Map<String, Value>>,
) -> Result<Json<ApiResponse<HashMap<String, String>>>, ApiError> {
    auth.require_permission(&state, PERM_SETTINGS_UPDATE)
        .await?;

    let mut updates: Vec<(&'static str, String)> = Vec::new();
    for key in EXPOSED_KEYS {
        if let Some(value) = payload.get(*key) {
            let string_val = value_to_setting_string(value);
            if let Err(err) = validate_setting(key, &string_val) {
                return Err(ApiError::validation(
                    "قيمة إعداد غير صالحة",
                    json!({ (*key): [err] }),
                ));
            }
            updates.push((*key, string_val));
        }
    }

    let pool = require_pool(&state)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    for (key, value) in &updates {
        sqlx::query(
            "INSERT INTO settings (key, value)
             VALUES ($1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
        )
        .bind(*key)
        .bind(value)
        .execute(&mut *tx)
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;
    }

    let updated_keys: Vec<&str> = updates.iter().map(|(k, _)| *k).collect();
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "update_settings",
        "settings",
        None,
        None,
        Some(json!({ "keys": updated_keys })),
        Some(auth.client_ip()),
    )
    .await?;

    tx.commit()
        .await
        .map_err(|err| ApiError::from(pos_core::AppError::Database(err.to_string())))?;

    let settings = fetch_exposed_settings(pool).await?;
    Ok(Json(ApiResponse::success("Settings updated", settings)))
}
