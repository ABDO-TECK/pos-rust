use std::convert::Infallible;
use std::time::Duration;

use async_stream::stream;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_core::Stream;
use pos_core::permissions::PERM_INVENTORY_VIEW;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::postgres::PgListener;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SseInventoryQuery {
    pub last_id: Option<i64>,
    pub once: Option<u8>,
}

/// Real-time inventory SSE endpoint backed by PostgreSQL `LISTEN/NOTIFY`.
/// Supports optional `?once=1` for deterministic replay/short-poll clients.
pub async fn inventory(
    State(state): State<AppState>,
    auth: AuthContext,
    headers: HeaderMap,
    Query(query): Query<SseInventoryQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    auth.require_permission(&state, PERM_INVENTORY_VIEW).await?;
    if state.config.rate_limit_enabled {
        let key = format!("user_{}", auth.user.id);
        if let Err(retry) = state.rate_limiter.check("inventory_sse", &key, 10, 60) {
            return Err(ApiError::rate_limited(retry));
        }
    }

    let pool = require_pool(&state)?.clone();
    let branch_id = auth.user.branch_id;
    let once = query.once == Some(1);

    let header_last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok());
    let start_id = match query.last_id.or(header_last_id) {
        Some(id) if id >= 0 => id,
        _ => sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(id), 0) FROM inventory_events WHERE branch_id = $1",
        )
        .bind(branch_id)
        .fetch_one(&pool)
        .await
        .unwrap_or(0),
    };

    let replay_rows: Vec<(
        i64,
        i64,
        String,
        Decimal,
        Decimal,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT id, product_id, action, quantity, delta, created_at
         FROM inventory_events
         WHERE branch_id = $1 AND id > $2
         ORDER BY id ASC
         LIMIT 200",
    )
    .bind(branch_id)
    .bind(start_id)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let event_stream = stream! {
        let mut last_sent_id = start_id;
        for (id, product_id, action, quantity, delta, created_at) in replay_rows {
            last_sent_id = id;
            let payload = json!({
                "product_id": product_id,
                "action": action,
                "quantity": quantity.to_f64().unwrap_or(0.0),
                "delta": delta.to_f64().unwrap_or(0.0),
                "timestamp": created_at,
            });
            yield Ok(
                Event::default()
                    .id(id.to_string())
                    .event("inventory_update")
                    .data(payload.to_string()),
            );
        }

        if once {
            if last_sent_id == start_id {
                yield Ok(Event::default().comment("heartbeat"));
            }
            return;
        }

        let mut listener = match PgListener::connect_with(&pool).await {
            Ok(l) => l,
            Err(err) => {
                tracing::warn!("Failed to open PgListener for inventory SSE: {err}");
                return;
            }
        };
        if let Err(err) = listener.listen("pos_inventory_events").await {
            tracing::warn!("Failed to listen on pos_inventory_events: {err}");
            return;
        }

        loop {
            match listener.recv().await {
                Ok(notification) => {
                    let Ok(val) = serde_json::from_str::<Value>(notification.payload()) else {
                        continue;
                    };
                    let ev_branch = val.get("branch_id").and_then(Value::as_i64).unwrap_or(-1);
                    let ev_id = val.get("id").and_then(Value::as_i64).unwrap_or(0);
                    if ev_branch != branch_id || ev_id <= last_sent_id {
                        continue;
                    }
                    last_sent_id = ev_id;
                    let payload = json!({
                        "product_id": val.get("product_id"),
                        "action": val.get("action"),
                        "quantity": val.get("quantity"),
                        "delta": val.get("delta"),
                        "timestamp": val.get("timestamp"),
                    });
                    yield Ok(
                        Event::default()
                            .id(ev_id.to_string())
                            .event("inventory_update")
                            .data(payload.to_string()),
                    );
                }
                Err(err) => {
                    tracing::warn!("PgListener recv error on inventory SSE: {err}");
                    break;
                }
            }
        }
    };

    Ok(Sse::new(event_stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("heartbeat"),
    ))
}
