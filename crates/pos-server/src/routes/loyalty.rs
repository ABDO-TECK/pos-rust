use axum::extract::{Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Response};
use axum::Json;
use pos_core::permissions::{PERM_CUSTOMERS_VIEW, PERM_LOYALTY_REDEEM};
use pos_core::ApiResponse;
use pos_db::{
    get_loyalty_config, get_loyalty_history, redeem_loyalty_points, LoyaltyStatusResponse,
    LoyaltyTransactionRecord, RedeemLoyaltyParams, RedeemLoyaltyResult,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::routes::{parse_opt_i32, parse_opt_i64};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct RedeemPayload {
    pub points: Option<Value>,
    pub invoice_id: Option<Value>,
}

/// `GET /api/v1/loyalty/status` — returns whether loyalty is enabled and its conversion rates.
pub async fn status(
    State(state): State<AppState>,
    _auth: AuthContext,
) -> Result<Response, ApiError> {
    let pool = require_pool(&state)?;
    let cfg = get_loyalty_config(pool).await?;
    let payload = LoyaltyStatusResponse::from(cfg);
    let mut response = Json(ApiResponse::success("success", payload)).into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(response)
}

/// `GET /api/v1/loyalty/{customer_id}/history` — recent loyalty ledger for a customer.
pub async fn history(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(customer_id): Path<i64>,
) -> Result<Json<ApiResponse<Vec<LoyaltyTransactionRecord>>>, ApiError> {
    auth.require_permission(&state, PERM_CUSTOMERS_VIEW).await?;
    let pool = require_pool(&state)?;
    let rows = get_loyalty_history(pool, auth.user.branch_id, customer_id).await?;
    Ok(Json(ApiResponse::success("success", rows)))
}

/// `POST /api/v1/loyalty/{customer_id}/redeem` — redeems points atomically into a discount.
pub async fn redeem(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(customer_id): Path<i64>,
    Json(payload): Json<RedeemPayload>,
) -> Result<Json<ApiResponse<RedeemLoyaltyResult>>, ApiError> {
    auth.require_permission(&state, PERM_LOYALTY_REDEEM).await?;
    let points = parse_opt_i32(payload.points.as_ref(), "points")?.unwrap_or(0);
    if points <= 0 {
        return Err(ApiError::validation(
            "عدد النقاط غير صالح",
            json!({ "points": ["Points must be greater than zero"] }),
        ));
    }
    let invoice_id = parse_opt_i64(payload.invoice_id.as_ref(), "invoice_id")?;

    let pool = require_pool(&state)?;
    let result = redeem_loyalty_points(
        pool,
        RedeemLoyaltyParams {
            branch_id: auth.user.branch_id,
            customer_id,
            points,
            invoice_id,
            actor_id: Some(auth.user.id),
            ip_address: Some(auth.client_ip()),
        },
    )
    .await?;

    Ok(Json(ApiResponse::success(
        "تم استرداد النقاط بنجاح",
        result,
    )))
}
