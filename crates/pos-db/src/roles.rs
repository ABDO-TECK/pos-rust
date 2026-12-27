use pos_core::AppError;
use sqlx::PgPool;

/// Strictly validates a PostgreSQL role identifier (`^[a-z_][a-z0-9_]{0,62}$`).
pub fn validate_role_identifier(name: &str) -> Result<(), AppError> {
    if name.is_empty() || name.len() > 63 {
        return Err(AppError::Validation(
            "Role identifier must be 1..=63 characters".to_string(),
        ));
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(AppError::Validation(
            "Role identifier cannot be empty".to_string(),
        ));
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return Err(AppError::Validation(
            "Role identifier must start with lowercase ASCII letter or '_'".to_string(),
        ));
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(AppError::Validation(
            "Role identifier must contain only lowercase ASCII letters, digits, or '_'".to_string(),
        ));
    }
    Ok(())
}

/// Ensures a least-privilege application LOGIN role exists with DML-only grants
/// on schema `public` (no DDL, no DROP, no SUPERUSER).
pub async fn ensure_least_privilege_app_role(
    admin_pool: &PgPool,
    role_name: &str,
    password: &str,
) -> Result<(), AppError> {
    validate_role_identifier(role_name)?;
    if password.len() < 16 {
        return Err(AppError::Validation(
            "App role password must be at least 16 characters".to_string(),
        ));
    }

    let escaped_pw = password.replace('\'', "''");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_roles WHERE rolname = $1)")
            .bind(role_name)
            .fetch_one(admin_pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;

    let role_sql = if exists {
        format!(
            "ALTER ROLE \"{role_name}\" LOGIN PASSWORD '{escaped_pw}' NOSUPERUSER NOCREATEDB NOCREATEROLE"
        )
    } else {
        format!(
            "CREATE ROLE \"{role_name}\" LOGIN PASSWORD '{escaped_pw}' NOSUPERUSER NOCREATEDB NOCREATEROLE"
        )
    };

    sqlx::query(&role_sql)
        .execute(admin_pool)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let grants = [
        format!("GRANT USAGE ON SCHEMA public TO \"{role_name}\""),
        format!(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO \"{role_name}\""
        ),
        format!("GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO \"{role_name}\""),
        format!(
            "ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO \"{role_name}\""
        ),
        format!(
            "ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT USAGE, SELECT ON SEQUENCES TO \"{role_name}\""
        ),
    ];

    for stmt in grants {
        sqlx::query(&stmt)
            .execute(admin_pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_role_identifiers_strictly() {
        assert!(validate_role_identifier("pos_app").is_ok());
        assert!(validate_role_identifier("_reader1").is_ok());
        assert!(validate_role_identifier("POS_APP").is_err());
        assert!(validate_role_identifier("1role").is_err());
        assert!(validate_role_identifier("pos; DROP TABLE users;--").is_err());
        assert!(validate_role_identifier("").is_err());
    }
}
