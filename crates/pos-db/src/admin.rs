use pos_core::{generate_temporary_password, hash_password, validate_strong_password, AppError};
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;

const INITIAL_ADMIN_EMAIL: &str = "admin@pos.local";
const INITIAL_ADMIN_NAME: &str = "Administrator";
const INITIAL_ADMIN_LOCK_ID: i64 = 7_419_204_882;

#[derive(Debug, Clone, Serialize)]
pub struct InitialAdminResult {
    pub created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_password_change: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PasswordResetResult {
    pub ok: bool,
    pub user_id: i64,
}

/// Atomically creates the first administrator account on a brand-new database.
/// Returns `created: false` if any user already exists.
pub async fn ensure_initial_admin(pool: &PgPool) -> Result<InitialAdminResult, AppError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(INITIAL_ADMIN_LOCK_ID)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let existing_users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    if existing_users > 0 {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(InitialAdminResult {
            created: false,
            email: None,
            name: None,
            password: None,
            force_password_change: None,
        });
    }

    let password = generate_temporary_password();
    let password_hash = hash_password(&password)?;

    sqlx::query(
        "INSERT INTO users (name, email, password, role, is_active, force_password_change)
         VALUES ($1, $2, $3, 'admin', TRUE, TRUE)",
    )
    .bind(INITIAL_ADMIN_NAME)
    .bind(INITIAL_ADMIN_EMAIL)
    .bind(password_hash)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(InitialAdminResult {
        created: true,
        email: Some(INITIAL_ADMIN_EMAIL.to_string()),
        name: Some(INITIAL_ADMIN_NAME.to_string()),
        password: Some(password),
        force_password_change: Some(true),
    })
}

/// Resets an active user's password locally, revokes all access and refresh tokens,
/// clears `force_password_change`, and writes a mandatory audit log entry.
pub async fn reset_password_by_email(
    pool: &PgPool,
    email: &str,
    new_password: &str,
) -> Result<PasswordResetResult, AppError> {
    let normalized_email = email.trim().to_ascii_lowercase();
    if normalized_email.is_empty()
        || normalized_email.len() > 254
        || !normalized_email.contains('@')
    {
        return Err(AppError::Validation("Invalid email address".to_string()));
    }
    validate_strong_password(new_password).map_err(AppError::Validation)?;

    let password_hash = hash_password(new_password)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let user_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM users WHERE LOWER(email) = $1 AND is_active = TRUE LIMIT 1",
    )
    .bind(&normalized_email)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let Some(user_id) = user_id else {
        return Err(AppError::NotFound("Active account not found".to_string()));
    };

    sqlx::query(
        "UPDATE users
         SET password = $1, force_password_change = FALSE
         WHERE id = $2",
    )
    .bind(password_hash)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query("DELETE FROM tokens WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query(
        "UPDATE refresh_tokens
         SET revoked_at = COALESCE(revoked_at, NOW())
         WHERE user_id = $1",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let metadata = json!({
        "sessions_revoked": true,
        "source": "desktop_recovery",
    });

    sqlx::query(
        "INSERT INTO audit_logs (user_id, action, entity_type, entity_id, new_value)
         VALUES (NULL, 'local_password_recovery', 'user', $1, $2)",
    )
    .bind(user_id)
    .bind(metadata)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(PasswordResetResult { ok: true, user_id })
}
