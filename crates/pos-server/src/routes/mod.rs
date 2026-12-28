pub mod audit_logs;
pub mod auth;
pub mod backup;
pub mod branches;
pub mod catalog_sync;
pub mod categories;
pub mod customers;
pub mod diagnostics;
pub mod expenses;
pub mod inventory;
pub mod loyalty;
pub mod printers;
pub mod products;
pub mod purchases;
pub mod reports;
pub mod sales;
pub mod settings;
pub mod sse;
pub mod suppliers;
pub mod updates;
pub mod users;

use serde_json::{json, Value};

use crate::error::ApiError;

/// Parses an optional `i64` from flexible JSON (`null`, `""`, integer, exact float, numeric string).
pub fn parse_opt_i64(val: Option<&Value>, field: &str) -> Result<Option<i64>, ApiError> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Ok(Some(i))
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64
                {
                    Ok(Some(f as i64))
                } else {
                    Err(ApiError::validation(
                        "قيمة رقمية صحيحة مطلوبة",
                        json!({ field: ["Expected integer"] }),
                    ))
                }
            } else {
                Err(ApiError::validation(
                    "قيمة رقمية غير صالحة",
                    json!({ field: ["Expected integer"] }),
                ))
            }
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed.parse::<i64>().map(Some).map_err(|_| {
                ApiError::validation(
                    "قيمة رقمية صحيحة مطلوبة",
                    json!({ field: ["Expected integer"] }),
                )
            })
        }
        Some(_) => Err(ApiError::validation(
            "قيمة رقمية غير صالحة",
            json!({ field: ["Expected integer"] }),
        )),
    }
}

/// Parses an optional `i32` from flexible JSON (`null`, `""`, integer, numeric string).
pub fn parse_opt_i32(val: Option<&Value>, field: &str) -> Result<Option<i32>, ApiError> {
    let Some(v) = parse_opt_i64(val, field)? else {
        return Ok(None);
    };
    i32::try_from(v).map(Some).map_err(|_| {
        ApiError::validation(
            "القيمة الرقمية خارج النطاق المسموح",
            json!({ field: ["Integer out of range"] }),
        )
    })
}

/// Parses an optional boolean from flexible JSON (`bool`, `0`/`1`, `"0"`/`"1"`/`"true"`/`"false"`).
pub fn parse_opt_bool(val: Option<&Value>, field: &str) -> Result<Option<bool>, ApiError> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(1) => Ok(Some(true)),
            Some(0) => Ok(Some(false)),
            _ => Err(ApiError::validation(
                "قيمة منطقية غير صالحة",
                json!({ field: ["Expected boolean or 0/1"] }),
            )),
        },
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "" => Ok(None),
            "1" | "true" | "yes" => Ok(Some(true)),
            "0" | "false" | "no" => Ok(Some(false)),
            _ => Err(ApiError::validation(
                "قيمة منطقية غير صالحة",
                json!({ field: ["Expected boolean or 0/1"] }),
            )),
        },
        Some(_) => Err(ApiError::validation(
            "قيمة منطقية غير صالحة",
            json!({ field: ["Expected boolean or 0/1"] }),
        )),
    }
}
