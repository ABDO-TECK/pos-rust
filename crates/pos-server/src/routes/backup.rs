use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use pos_core::permissions::{PERM_BACKUP_MANAGE, PERM_PRINTING_USE};
use pos_core::{ApiResponse, AppError};
use pos_db::log_audit_in_tx;
use pos_runtime::{create_backup_bytes, normalize_qz_digest, QzSigner};
use serde::Deserialize;
use serde_json::json;

use crate::error::ApiError;
use crate::middleware::auth::{require_pool, AuthContext};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct QzSignPayload {
    pub request: Option<String>,
    #[serde(rename = "toSign")]
    pub to_sign: Option<String>,
}

/// `GET /api/v1/backup` — exports a downloadable SQL backup and records an audit entry.
pub async fn download_backup(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_BACKUP_MANAGE).await?;
    let pool = require_pool(&state)?;

    let (filename, bytes) = create_backup_bytes(
        pool,
        state.database_url.as_deref(),
        &state.runtime_paths.backups_dir,
    )
    .await
    .map_err(|err| ApiError::from(AppError::Database(err)))?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;
    log_audit_in_tx(
        &mut tx,
        Some(auth.user.id),
        "download_backup",
        "backup",
        None,
        None,
        Some(json!({ "filename": filename, "size_bytes": bytes.len() })),
        Some(auth.client_ip()),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| ApiError::from(AppError::Database(err.to_string())))?;

    let mut response = (StatusCode::OK, bytes).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/sql; charset=utf-8"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        response.headers_mut().insert(CONTENT_DISPOSITION, disp);
    }
    Ok(response)
}

/// `GET /api/v1/qz/cert` — returns the public PEM certificate for QZ Tray message signing.
pub async fn qz_cert(
    State(state): State<AppState>,
    auth: AuthContext,
) -> Result<Response, ApiError> {
    auth.require_permission(&state, PERM_PRINTING_USE).await?;

    let pem = if let Some(signer) = &state.qz_signer {
        signer.certificate_pem().to_string()
    } else {
        let signer = QzSigner::load_or_generate(&state.runtime_paths.config_dir)
            .map_err(|err| ApiError::from(AppError::Internal(err)))?;
        signer.certificate_pem().to_string()
    };

    let mut response = (StatusCode::OK, pem).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    Ok(response)
}

/// `POST /api/v1/qz/sign` — signs a strict 64-hex SHA-256 digest for QZ Tray.
pub async fn qz_sign(
    State(state): State<AppState>,
    auth: AuthContext,
    Json(payload): Json<QzSignPayload>,
) -> Result<Json<ApiResponse<serde_json::Value>>, ApiError> {
    auth.require_permission(&state, PERM_PRINTING_USE).await?;

    let raw = payload.request.or(payload.to_sign).unwrap_or_default();
    let Some(digest) = normalize_qz_digest(&raw) else {
        return Err(ApiError::validation(
            "قيمة التوقيع غير صالحة (يجب أن تكون بصمة SHA-256 بطول 64 حرفاً)",
            json!({ "request": ["Expected 64-char hex SHA-256 digest"] }),
        ));
    };

    let signature = if let Some(signer) = &state.qz_signer {
        signer
            .sign_digest(&digest)
            .map_err(|err| ApiError::from(AppError::Internal(err)))?
    } else {
        let signer = QzSigner::load_or_generate(&state.runtime_paths.config_dir)
            .map_err(|err| ApiError::from(AppError::Internal(err)))?;
        signer
            .sign_digest(&digest)
            .map_err(|err| ApiError::from(AppError::Internal(err)))?
    };

    Ok(Json(ApiResponse::success(
        "signed",
        json!({ "signature": signature }),
    )))
}
