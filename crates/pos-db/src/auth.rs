use chrono::{DateTime, Utc};
use pos_core::AppError;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool, Postgres, Transaction};

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AuthenticatedUser {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: String,
    pub branch_id: i64,
    pub force_password_change: bool,
}

#[derive(Debug, FromRow)]
struct LoginUserRow {
    id: i64,
    name: String,
    email: String,
    password: String,
    role: String,
    branch_id: i64,
    force_password_change: bool,
}

#[derive(Debug, FromRow)]
struct RefreshTokenRow {
    id: i64,
    user_id: i64,
    family_id: String,
    used_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    expires_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum RefreshRotation {
    Ok {
        user: AuthenticatedUser,
        access_token: String,
        refresh_token: String,
    },
    Reused {
        user_id: i64,
    },
    Invalid,
}

/// Computes lowercase SHA-256 hex digest of an opaque token.
pub fn hash_token_sha256(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

/// Generates a CSPRNG lowercase hex string of `byte_len * 2` characters.
pub fn generate_random_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

pub async fn find_user_for_login(
    pool: &PgPool,
    email: &str,
) -> Result<Option<(AuthenticatedUser, String)>, AppError> {
    let normalized = email.trim().to_ascii_lowercase();
    let row: Option<LoginUserRow> = sqlx::query_as(
        "SELECT id, name, email, password, role, branch_id, force_password_change
         FROM users
         WHERE LOWER(email) = $1 AND is_active = TRUE
         LIMIT 1",
    )
    .bind(normalized)
    .fetch_optional(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(row.map(|r| {
        (
            AuthenticatedUser {
                id: r.id,
                name: r.name,
                email: r.email,
                role: r.role,
                branch_id: r.branch_id,
                force_password_change: r.force_password_change,
            },
            r.password,
        )
    }))
}

pub async fn find_user_by_id(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<AuthenticatedUser>, AppError> {
    sqlx::query_as(
        "SELECT id, name, email, role, branch_id, force_password_change
         FROM users
         WHERE id = $1 AND is_active = TRUE
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}

/// Creates a 64-hex opaque access token, storing only its SHA-256 hash.
pub async fn create_access_token(
    pool: &PgPool,
    user_id: i64,
    ttl_secs: i64,
) -> Result<String, AppError> {
    let raw = generate_random_hex(32);
    let hashed = hash_token_sha256(&raw);
    sqlx::query(
        "INSERT INTO tokens (user_id, token, expires_at)
         VALUES ($1, $2, NOW() + make_interval(secs => $3))",
    )
    .bind(user_id)
    .bind(hashed)
    .bind(ttl_secs as f64)
    .execute(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;
    Ok(raw)
}

/// Creates a 128-hex opaque refresh token with a new rotation `family_id`.
pub async fn create_refresh_token(
    pool: &PgPool,
    user_id: i64,
    ttl_secs: i64,
) -> Result<String, AppError> {
    let raw = generate_random_hex(64);
    let hashed = hash_token_sha256(&raw);
    let family_id = generate_random_hex(32);
    sqlx::query(
        "INSERT INTO refresh_tokens (user_id, token, family_id, expires_at)
         VALUES ($1, $2, $3, NOW() + make_interval(secs => $4))",
    )
    .bind(user_id)
    .bind(hashed)
    .bind(family_id)
    .bind(ttl_secs as f64)
    .execute(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;
    Ok(raw)
}

pub async fn authenticate_access_token(
    pool: &PgPool,
    raw_token: &str,
) -> Result<Option<AuthenticatedUser>, AppError> {
    if raw_token.is_empty() || raw_token.len() > 256 {
        return Ok(None);
    }
    let hashed = hash_token_sha256(raw_token);
    sqlx::query_as(
        "SELECT u.id, u.name, u.email, u.role, u.branch_id, u.force_password_change
         FROM tokens t
         JOIN users u ON u.id = t.user_id
         WHERE t.token = $1
           AND u.is_active = TRUE
           AND (t.expires_at IS NULL OR t.expires_at > NOW())
         LIMIT 1",
    )
    .bind(hashed)
    .fetch_optional(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}

/// Atomically rotates a refresh token using `FOR UPDATE`. If an already-used or
/// revoked token is replayed, the entire token family and all access tokens for
/// that user are immediately revoked.
pub async fn rotate_refresh_token(
    pool: &PgPool,
    raw_refresh: &str,
    access_ttl_secs: i64,
    refresh_ttl_secs: i64,
) -> Result<RefreshRotation, AppError> {
    if raw_refresh.is_empty() || raw_refresh.len() > 512 {
        return Ok(RefreshRotation::Invalid);
    }
    let hashed = hash_token_sha256(raw_refresh);
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let row: Option<RefreshTokenRow> = sqlx::query_as(
        "SELECT id, user_id, family_id, used_at, revoked_at, expires_at
         FROM refresh_tokens
         WHERE token = $1
         FOR UPDATE",
    )
    .bind(&hashed)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let Some(row) = row else {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(RefreshRotation::Invalid);
    };

    if row.used_at.is_some() || row.revoked_at.is_some() {
        let family_trimmed = row.family_id.trim().to_string();
        sqlx::query(
            "UPDATE refresh_tokens
             SET revoked_at = COALESCE(revoked_at, NOW())
             WHERE family_id = $1",
        )
        .bind(family_trimmed)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

        sqlx::query("DELETE FROM tokens WHERE user_id = $1")
            .bind(row.user_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;

        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(RefreshRotation::Reused {
            user_id: row.user_id,
        });
    }

    if row.expires_at <= Utc::now() {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(RefreshRotation::Invalid);
    }

    let user: Option<AuthenticatedUser> = sqlx::query_as(
        "SELECT id, name, email, role, branch_id, force_password_change
         FROM users
         WHERE id = $1 AND is_active = TRUE
         LIMIT 1",
    )
    .bind(row.user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let Some(user) = user else {
        tx.commit()
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
        return Ok(RefreshRotation::Invalid);
    };

    let new_access = generate_random_hex(32);
    let new_access_hash = hash_token_sha256(&new_access);
    let new_refresh = generate_random_hex(64);
    let new_refresh_hash = hash_token_sha256(&new_refresh);
    let family_trimmed = row.family_id.trim().to_string();

    sqlx::query(
        "UPDATE refresh_tokens
         SET used_at = NOW(), replaced_by_token = $1
         WHERE id = $2",
    )
    .bind(&new_refresh_hash)
    .bind(row.id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query(
        "INSERT INTO refresh_tokens (user_id, token, family_id, expires_at)
         VALUES ($1, $2, $3, NOW() + make_interval(secs => $4))",
    )
    .bind(user.id)
    .bind(&new_refresh_hash)
    .bind(family_trimmed)
    .bind(refresh_ttl_secs as f64)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query(
        "INSERT INTO tokens (user_id, token, expires_at)
         VALUES ($1, $2, NOW() + make_interval(secs => $3))",
    )
    .bind(user.id)
    .bind(new_access_hash)
    .bind(access_ttl_secs as f64)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(RefreshRotation::Ok {
        user,
        access_token: new_access,
        refresh_token: new_refresh,
    })
}

pub async fn delete_access_token(pool: &PgPool, raw_token: &str) -> Result<(), AppError> {
    if raw_token.is_empty() {
        return Ok(());
    }
    let hashed = hash_token_sha256(raw_token);
    sqlx::query("DELETE FROM tokens WHERE token = $1")
        .bind(hashed)
        .execute(pool)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;
    Ok(())
}

pub async fn revoke_refresh_token(pool: &PgPool, raw_refresh: &str) -> Result<(), AppError> {
    if raw_refresh.is_empty() {
        return Ok(());
    }
    let hashed = hash_token_sha256(raw_refresh);
    sqlx::query(
        "UPDATE refresh_tokens
         SET revoked_at = COALESCE(revoked_at, NOW())
         WHERE token = $1",
    )
    .bind(hashed)
    .execute(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;
    Ok(())
}

/// Revokes all active access and refresh tokens for a user inside a transaction,
/// keeping revoked refresh rows so replay attempts can still be detected.
pub async fn revoke_all_user_sessions_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: i64,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM tokens WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query(
        "UPDATE refresh_tokens
         SET revoked_at = COALESCE(revoked_at, NOW())
         WHERE user_id = $1",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(())
}

/// Checks DB-backed RBAC permissions. Administrators bypass permission checks.
pub async fn role_has_permission(
    pool: &PgPool,
    role: &str,
    permission: &str,
) -> Result<bool, AppError> {
    if role == "admin" {
        return Ok(true);
    }
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1
            FROM role_permissions rp
            JOIN permissions p ON p.id = rp.permission_id
            WHERE rp.role = $1 AND p.name = $2
        )",
    )
    .bind(role)
    .bind(permission)
    .fetch_one(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))
}
