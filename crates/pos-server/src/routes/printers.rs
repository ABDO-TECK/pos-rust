use axum::extract::State;
use axum::Json;
use pos_core::ApiResponse;
use pos_runtime::{
    list_printers, open_cash_drawer, print_bitmap, print_pdf, print_test_page, PrintBitmapRequest,
    PrintJobResult, PrintPdfRequest,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::middleware::auth::AuthContext;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
pub struct PrinterActionPayload {
    pub printer_name: Option<String>,
    pub mode: Option<String>,
}

/// `GET /api/v1/printers` — discovers printers installed on the host computer.
pub async fn list(
    State(state): State<AppState>,
    _auth: AuthContext,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let printers = tokio::task::spawn_blocking(list_printers)
        .await
        .map_err(|err| ApiError::internal(format!("Print worker failed: {err}")))?
        .map_err(|err| {
            state.log_store.push(
                "server",
                "warning",
                &err,
                json!({ "action": "list_printers" }),
            );
            ApiError::bad_request(err)
        })?;
    let default_printer = printers
        .iter()
        .find(|p| p.is_default)
        .map(|p| p.name.clone());

    Ok(Json(ApiResponse::success(
        "success",
        json!({
            "engine": "pos-native-print",
            "default_printer": default_printer,
            "printers": printers,
        }),
    )))
}

/// `POST /api/v1/printers/print-bitmap` — prints a monochrome or RGBA raster image.
pub async fn print_bitmap_route(
    State(state): State<AppState>,
    _auth: AuthContext,
    Json(payload): Json<PrintBitmapRequest>,
) -> Result<Json<ApiResponse<PrintJobResult>>, ApiError> {
    let result = tokio::task::spawn_blocking(move || print_bitmap(&payload))
        .await
        .map_err(|err| ApiError::internal(format!("Print worker failed: {err}")))?
        .map_err(|err| {
            state.log_store.push(
                "server",
                "warning",
                &err,
                json!({ "action": "print_bitmap" }),
            );
            ApiError::bad_request(err)
        })?;
    Ok(Json(ApiResponse::success(result.message.clone(), result)))
}

/// `POST /api/v1/printers/print-pdf` — prints a base64 PDF document.
pub async fn print_pdf_route(
    State(state): State<AppState>,
    _auth: AuthContext,
    Json(payload): Json<PrintPdfRequest>,
) -> Result<Json<ApiResponse<PrintJobResult>>, ApiError> {
    let temp_dir = state.runtime_paths.temp_dir.clone();
    let result = tokio::task::spawn_blocking(move || print_pdf(&payload, &temp_dir))
        .await
        .map_err(|err| ApiError::internal(format!("Print worker failed: {err}")))?
        .map_err(|err| {
            state
                .log_store
                .push("server", "warning", &err, json!({ "action": "print_pdf" }));
            ApiError::bad_request(err)
        })?;
    Ok(Json(ApiResponse::success(result.message.clone(), result)))
}

/// `POST /api/v1/printers/cash-drawer` — kicks open the cash drawer via RJ11 pulse.
pub async fn cash_drawer_route(
    State(state): State<AppState>,
    _auth: AuthContext,
    payload: Option<Json<PrinterActionPayload>>,
) -> Result<Json<ApiResponse<PrintJobResult>>, ApiError> {
    let printer_name = payload.and_then(|p| p.0.printer_name);
    let result = tokio::task::spawn_blocking(move || open_cash_drawer(printer_name.as_deref()))
        .await
        .map_err(|err| ApiError::internal(format!("Print worker failed: {err}")))?
        .map_err(|err| {
            state.log_store.push(
                "server",
                "warning",
                &err,
                json!({ "action": "cash_drawer" }),
            );
            ApiError::bad_request(err)
        })?;
    Ok(Json(ApiResponse::success(result.message.clone(), result)))
}

/// `POST /api/v1/printers/test` — prints a diagnostic calibration slip.
pub async fn test_page_route(
    State(state): State<AppState>,
    _auth: AuthContext,
    payload: Option<Json<PrinterActionPayload>>,
) -> Result<Json<ApiResponse<PrintJobResult>>, ApiError> {
    let (printer_name, mode) = match payload {
        Some(Json(p)) => (p.printer_name, p.mode),
        None => (None, None),
    };
    let result = tokio::task::spawn_blocking(move || {
        print_test_page(printer_name.as_deref(), mode.as_deref())
    })
    .await
    .map_err(|err| ApiError::internal(format!("Print worker failed: {err}")))?
    .map_err(|err| {
        state
            .log_store
            .push("server", "warning", &err, json!({ "action": "print_test" }));
        ApiError::bad_request(err)
    })?;
    Ok(Json(ApiResponse::success(result.message.clone(), result)))
}
