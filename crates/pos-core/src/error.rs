use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Machine-readable error codes matching the existing POS API contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    #[serde(rename = "ERR_VALIDATION_FAILED")]
    ValidationFailed,
    #[serde(rename = "ERR_UNAUTHORIZED")]
    Unauthorized,
    #[serde(rename = "ERR_FORBIDDEN")]
    Forbidden,
    #[serde(rename = "ERR_NOT_FOUND")]
    NotFound,
    #[serde(rename = "ERR_CONFLICT")]
    Conflict,
    #[serde(rename = "ERR_IDEMPOTENCY_CONFLICT")]
    IdempotencyConflict,
    #[serde(rename = "ERR_INSUFFICIENT_STOCK")]
    InsufficientStock,
    #[serde(rename = "ERR_DATABASE")]
    Database,
    #[serde(rename = "ERR_RATE_LIMITED")]
    RateLimited,
    #[serde(rename = "ERR_INTERNAL")]
    Internal,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ValidationFailed => "ERR_VALIDATION_FAILED",
            Self::Unauthorized => "ERR_UNAUTHORIZED",
            Self::Forbidden => "ERR_FORBIDDEN",
            Self::NotFound => "ERR_NOT_FOUND",
            Self::Conflict => "ERR_CONFLICT",
            Self::IdempotencyConflict => "ERR_IDEMPOTENCY_CONFLICT",
            Self::InsufficientStock => "ERR_INSUFFICIENT_STOCK",
            Self::Database => "ERR_DATABASE",
            Self::RateLimited => "ERR_RATE_LIMITED",
            Self::Internal => "ERR_INTERNAL",
        }
    }
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Validation failed: {0}")]
    Validation(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
    #[error("Forbidden: {0}")]
    Forbidden(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("Database error: {0}")]
    Database(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Validation(_) => ErrorCode::ValidationFailed,
            Self::Unauthorized(_) => ErrorCode::Unauthorized,
            Self::Forbidden(_) => ErrorCode::Forbidden,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::Conflict(_) => ErrorCode::Conflict,
            Self::Database(_) => ErrorCode::Database,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::Validation(_) => 422,
            Self::Unauthorized(_) => 401,
            Self::Forbidden(_) => 403,
            Self::NotFound(_) => 404,
            Self::Conflict(_) => 409,
            Self::Database(_) => 503,
            Self::Internal(_) => 500,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_match_contract() {
        assert_eq!(
            ErrorCode::ValidationFailed.as_str(),
            "ERR_VALIDATION_FAILED"
        );
        assert_eq!(
            ErrorCode::IdempotencyConflict.as_str(),
            "ERR_IDEMPOTENCY_CONFLICT"
        );
        assert_eq!(AppError::NotFound("item".into()).http_status(), 404);
    }
}
