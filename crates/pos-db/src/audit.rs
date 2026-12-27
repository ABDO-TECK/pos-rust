use pos_core::AppError;
use serde_json::{Map, Value};
use sqlx::{Postgres, Transaction};

/// Recursively strips sensitive object keys (`password`, `token`, `secret`)
/// before persisting audit snapshots.
pub fn redact_sensitive_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut clean = Map::with_capacity(map.len());
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if lower.contains("password")
                    || lower.contains("token")
                    || lower.contains("secret")
                {
                    continue;
                }
                clean.insert(k, redact_sensitive_json(v));
            }
            Value::Object(clean)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(redact_sensitive_json).collect()),
        other => other,
    }
}

/// Inserts a mandatory audit log entry inside an active transaction.
/// Returning an error forces the surrounding transaction to roll back.
#[allow(clippy::too_many_arguments)]
pub async fn log_audit_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Option<i64>,
    action: &str,
    entity_type: &str,
    entity_id: Option<i64>,
    old_value: Option<Value>,
    new_value: Option<Value>,
    ip_address: Option<&str>,
) -> Result<(), AppError> {
    let old_clean = old_value.map(redact_sensitive_json);
    let new_clean = new_value.map(redact_sensitive_json);

    sqlx::query(
        "INSERT INTO audit_logs
            (user_id, action, entity_type, entity_id, old_value, new_value, ip_address)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(user_id)
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .bind(old_clean)
    .bind(new_clean)
    .bind(ip_address)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_nested_sensitive_keys() {
        let input = json!({
            "name": "Ali",
            "password": "secret",
            "nested": {
                "current_password": "old",
                "api_token": "tok",
                "client_secret": "s",
                "role": "cashier"
            },
            "items": [{ "access_token": "abc", "ok": true }]
        });
        let output = redact_sensitive_json(input);
        assert_eq!(output["name"], "Ali");
        assert!(output.get("password").is_none());
        assert!(output["nested"].get("current_password").is_none());
        assert!(output["nested"].get("api_token").is_none());
        assert!(output["nested"].get("client_secret").is_none());
        assert_eq!(output["nested"]["role"], "cashier");
        assert!(output["items"][0].get("access_token").is_none());
        assert_eq!(output["items"][0]["ok"], true);
    }
}
