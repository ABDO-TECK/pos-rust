use serde::{Deserialize, Serialize};

use crate::ErrorCode;

/// Uniform JSON response envelope shared across all POS API endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse<T> {
    pub status: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<serde_json::Value>,
}

impl<T> ApiResponse<T> {
    pub fn success(message: impl Into<String>, data: T) -> Self {
        Self {
            status: "success".to_string(),
            message: message.into(),
            data: Some(data),
            error_code: None,
            errors: None,
        }
    }

    pub fn error(
        message: impl Into<String>,
        code: ErrorCode,
        errors: Option<serde_json::Value>,
    ) -> Self {
        Self {
            status: "error".to_string(),
            message: message.into(),
            data: None,
            error_code: Some(code.as_str().to_string()),
            errors,
        }
    }
}
