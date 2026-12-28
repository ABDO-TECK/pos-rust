use std::collections::{HashMap, HashSet};

use axum::extract::{Query, State};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use pos_core::permissions::PERM_PRODUCTS_VIEW;
use pos_core::AppError;
use pos_db::{generate_random_hex, PgPool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::middleware::csrf::sign_csrf_nonce;
use crate::routes::products::{load_additional_barcodes, ProductRecord, ProductRow};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct CatalogSyncQuery {
    pub checkpoint: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncCheckpoint {
    version: u8,
    branch_id: i64,
    mode: String,
    position: i64,
    catalog_version: i64,
    #[serde(default)]
    catalog_epoch: Option<String>,
}

async fn load_or_init_catalog_epoch(pool: &PgPool) -> Result<String, ApiError> {
    let existing: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'catalog_epoch' LIMIT 1")
            .fetch_optional(pool)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    if let Some(val) = existing
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Ok(val);
    }

    let fresh = generate_random_hex(16);
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('catalog_epoch', $1)
         ON CONFLICT (key) DO NOTHING",
    )
    .bind(&fresh)
    .execute(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let persisted: Option<String> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'catalog_epoch' LIMIT 1")
            .fetch_optional(pool)
            .await
            .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    Ok(persisted
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(fresh))
}

fn encode_checkpoint(secret: &str, state: &SyncCheckpoint) -> Result<String, ApiError> {
    let raw = serde_json::to_vec(state)
        .map_err(|err| ApiError::internal(format!("Failed to serialize checkpoint: {err}")))?;
    let payload = URL_SAFE_NO_PAD.encode(raw);
    let signature = sign_csrf_nonce(secret, &payload);
    Ok(format!("{payload}.{signature}"))
}

fn decode_checkpoint(secret: &str, token: &str) -> Result<SyncCheckpoint, ApiError> {
    let Some((payload, sig)) = token.split_once('.') else {
        return Err(ApiError::validation(
            "Invalid catalog checkpoint.",
            json!({ "checkpoint": ["Malformed checkpoint"] }),
        ));
    };

    let expected = sign_csrf_nonce(secret, payload);
    let valid: bool = expected
        .as_bytes()
        .ct_eq(sig.to_ascii_lowercase().as_bytes())
        .into();
    if !valid {
        return Err(ApiError::validation(
            "Invalid catalog checkpoint.",
            json!({ "checkpoint": ["Invalid signature"] }),
        ));
    }

    let decoded = URL_SAFE_NO_PAD.decode(payload).map_err(|_| {
        ApiError::validation(
            "Invalid catalog checkpoint.",
            json!({ "checkpoint": ["Invalid base64 payload"] }),
        )
    })?;
    let state: SyncCheckpoint = serde_json::from_slice(&decoded).map_err(|_| {
        ApiError::validation(
            "Invalid catalog checkpoint.",
            json!({ "checkpoint": ["Invalid checkpoint JSON"] }),
        )
    })?;

    if state.version != 1
        || !matches!(state.mode.as_str(), "snapshot" | "delta")
        || state.position < 0
        || state.catalog_version < 0
    {
        return Err(ApiError::validation(
            "Invalid catalog checkpoint.",
            json!({ "checkpoint": ["Unsupported checkpoint state"] }),
        ));
    }

    Ok(state)
}

pub async fn sync_catalog(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<CatalogSyncQuery>,
) -> Result<Json<Value>, ApiError> {
    auth.require_permission(&state, PERM_PRODUCTS_VIEW).await?;
    let pool = require_pool(&state)?;
    let branch_id = auth.user.branch_id;
    let limit = query.limit.unwrap_or(500).clamp(1, 500);

    let checkpoint_state = match query.checkpoint.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => {
            let parsed = decode_checkpoint(&state.config.csrf_secret, raw)?;
            if parsed.branch_id != branch_id {
                return Err(ApiError::validation(
                    "Catalog checkpoint belongs to another branch.",
                    json!({ "checkpoint": ["Branch mismatch"] }),
                ));
            }
            Some(parsed)
        }
    };

    let catalog_epoch = load_or_init_catalog_epoch(pool).await?;

    let current_version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(id), 0)
         FROM product_catalog_changes
         WHERE branch_id = $1",
    )
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    // After a database restore or factory reset, a valid HMAC-signed checkpoint from before
    // the restore can have a mismatched `catalog_epoch` or point beyond `current_version`.
    // Fall back cleanly to a full snapshot so Desktop and Mobile/LAN clients heal automatically.
    let stale_after_restore = checkpoint_state.as_ref().is_some_and(|s| {
        s.catalog_epoch.as_deref() != Some(catalog_epoch.as_str())
            || (s.mode == "delta" && s.position > current_version)
    });

    let is_snapshot = stale_after_restore
        || checkpoint_state
            .as_ref()
            .map(|s| s.mode == "snapshot")
            .unwrap_or(true);

    if is_snapshot {
        let after_id = if stale_after_restore {
            0
        } else {
            checkpoint_state.as_ref().map(|s| s.position).unwrap_or(0)
        };
        let catalog_version = if stale_after_restore {
            current_version
        } else {
            checkpoint_state
                .as_ref()
                .map(|s| s.catalog_version)
                .unwrap_or(current_version)
        };
        let fetch_limit = limit + 1;

        let mut rows: Vec<ProductRow> = sqlx::query_as(
            "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                    p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                    p.units_per_box, p.category_id, c.name AS category_name,
                    p.parent_product_id, p.size_name, p.branch_id,
                    p.created_at, p.updated_at, p.deleted_at
             FROM products p
             LEFT JOIN categories c ON c.id = p.category_id
             WHERE p.branch_id = $1
               AND p.deleted_at IS NULL
               AND p.id > $2
             ORDER BY p.id ASC
             LIMIT $3",
        )
        .bind(branch_id)
        .bind(after_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let has_more = rows.len() > limit as usize;
        if has_more {
            rows.truncate(limit as usize);
        }
        let last_id = rows.last().map(|r| r.id).unwrap_or(after_id);
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        let mut barcodes = load_additional_barcodes(pool, &ids).await?;

        let data: Vec<Value> = rows
            .into_iter()
            .map(|row| {
                let extra = barcodes.remove(&row.id).unwrap_or_default();
                let rec = ProductRecord::from_row(row, extra);
                serde_json::to_value(rec).unwrap_or(Value::Null)
            })
            .collect();

        let next_state = if has_more {
            SyncCheckpoint {
                version: 1,
                branch_id,
                mode: "snapshot".to_string(),
                position: last_id,
                catalog_version,
                catalog_epoch: Some(catalog_epoch.clone()),
            }
        } else {
            SyncCheckpoint {
                version: 1,
                branch_id,
                mode: "delta".to_string(),
                position: catalog_version,
                catalog_version,
                catalog_epoch: Some(catalog_epoch.clone()),
            }
        };
        let next_checkpoint = encode_checkpoint(&state.config.csrf_secret, &next_state)?;

        return Ok(Json(json!({
            "status": "success",
            "message": "success",
            "data": data,
            "catalog_scope": format!("branch:{branch_id}"),
            "catalog_version": catalog_version,
            "catalog_epoch": catalog_epoch,
            "pagination": {
                "type": "cursor",
                "mode": "snapshot",
                "limit": limit,
                "has_more": has_more,
                "truncated": has_more,
                "reset": after_id == 0,
                "next_checkpoint": next_checkpoint,
            }
        })));
    }

    let after_seq = checkpoint_state.as_ref().map(|s| s.position).unwrap_or(0);
    let fetch_limit = limit + 1;
    let mut changes: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, product_id
         FROM product_catalog_changes
         WHERE branch_id = $1 AND id > $2
         ORDER BY id ASC
         LIMIT $3",
    )
    .bind(branch_id)
    .bind(after_seq)
    .bind(fetch_limit)
    .fetch_all(pool)
    .await
    .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let has_more = changes.len() > limit as usize;
    if has_more {
        changes.truncate(limit as usize);
    }
    let last_sequence = changes.last().map(|(seq, _)| *seq).unwrap_or(after_seq);

    let mut seen = HashSet::new();
    let mut ordered_ids = Vec::new();
    for (_, pid) in changes {
        if seen.insert(pid) {
            ordered_ids.push(pid);
        }
    }

    let mut data: Vec<Value> = Vec::with_capacity(ordered_ids.len());
    if !ordered_ids.is_empty() {
        let rows: Vec<ProductRow> = sqlx::query_as(
            "SELECT p.id, p.name, p.barcode, p.box_barcode, p.price, p.cost, p.quantity,
                    p.is_weighable, p.sell_by_weight, p.unit_type, p.low_stock_threshold,
                    p.units_per_box, p.category_id, c.name AS category_name,
                    p.parent_product_id, p.size_name, p.branch_id,
                    p.created_at, p.updated_at, p.deleted_at
             FROM products p
             LEFT JOIN categories c ON c.id = p.category_id
             WHERE p.id = ANY($1) AND p.branch_id = $2",
        )
        .bind(&ordered_ids)
        .bind(branch_id)
        .fetch_all(pool)
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

        let active_ids: Vec<i64> = rows
            .iter()
            .filter(|r| r.deleted_at.is_none())
            .map(|r| r.id)
            .collect();
        let mut barcodes = load_additional_barcodes(pool, &active_ids).await?;
        let mut by_id: HashMap<i64, ProductRow> = rows.into_iter().map(|r| (r.id, r)).collect();

        for pid in ordered_ids {
            match by_id.remove(&pid) {
                Some(row) if row.deleted_at.is_none() => {
                    let extra = barcodes.remove(&row.id).unwrap_or_default();
                    let rec = ProductRecord::from_row(row, extra);
                    data.push(serde_json::to_value(rec).unwrap_or(Value::Null));
                }
                Some(row) => {
                    data.push(json!({
                        "id": row.id,
                        "parent_product_id": row.parent_product_id,
                        "_deleted": true,
                    }));
                }
                None => {
                    data.push(json!({
                        "id": pid,
                        "parent_product_id": null,
                        "_deleted": true,
                    }));
                }
            }
        }
    }

    let next_state = SyncCheckpoint {
        version: 1,
        branch_id,
        mode: "delta".to_string(),
        position: last_sequence,
        catalog_version: current_version,
        catalog_epoch: Some(catalog_epoch.clone()),
    };
    let next_checkpoint = encode_checkpoint(&state.config.csrf_secret, &next_state)?;

    Ok(Json(json!({
        "status": "success",
        "message": "success",
        "data": data,
        "catalog_scope": format!("branch:{branch_id}"),
        "catalog_version": current_version,
        "catalog_epoch": catalog_epoch,
        "pagination": {
            "type": "cursor",
            "mode": "delta",
            "limit": limit,
            "has_more": has_more,
            "truncated": has_more,
            "reset": false,
            "next_checkpoint": next_checkpoint,
        }
    })))
}
