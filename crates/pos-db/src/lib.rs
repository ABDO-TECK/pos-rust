pub mod admin;
pub mod audit;
pub mod auth;
pub mod backup;
pub mod jobs;
pub mod legacy_mysql_restore;
pub mod loyalty;
pub mod migrate;
pub mod roles;
pub mod seed;
pub mod verify;

use std::fmt;
use std::time::Duration;

use pos_core::AppError;
use sqlx::postgres::PgPoolOptions;
pub use sqlx::PgPool;

pub use admin::{
    ensure_initial_admin, reset_password_by_email, InitialAdminResult, PasswordResetResult,
};
pub use audit::{log_audit_in_tx, redact_sensitive_json};
pub use auth::{
    authenticate_access_token, create_access_token, create_refresh_token, delete_access_token,
    find_user_by_id, find_user_for_login, generate_random_hex, hash_token_sha256,
    revoke_all_user_sessions_in_tx, revoke_refresh_token, role_has_permission,
    rotate_refresh_token, AuthenticatedUser, RefreshRotation,
};
pub use backup::{export_sql_backup, factory_reset_database, restore_sql_backup, BACKUP_TABLES};
pub use legacy_mysql_restore::{is_legacy_mysql_backup, restore_legacy_mysql_backup};
pub use jobs::{
    dispatch_job, dispatch_job_unique, ensure_maintenance_jobs, find_job, process_all_pending,
    process_next_job, JobRecord, ProcessJobOutcome,
};
pub use loyalty::{
    earn_loyalty_points, get_loyalty_config, get_loyalty_history, redeem_loyalty_points,
    LoyaltyConfig, LoyaltyStatusResponse, LoyaltyTransactionRecord, RedeemLoyaltyParams,
    RedeemLoyaltyResult,
};
pub use migrate::run_migrations;
pub use roles::{ensure_least_privilege_app_role, validate_role_identifier};
pub use seed::{seed_defaults, SeedReport};
pub use verify::{verify_database, DatabaseVerificationReport, REQUIRED_TABLES};

/// PostgreSQL connection configuration. Password is always redacted in `Debug`.
#[derive(Clone)]
pub struct DbConfig {
    database_url: String,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
}

impl fmt::Debug for DbConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbConfig")
            .field("database_url", &"<redacted>")
            .field("max_connections", &self.max_connections)
            .field("acquire_timeout", &self.acquire_timeout)
            .finish()
    }
}

impl DbConfig {
    pub fn new(database_url: impl Into<String>) -> Self {
        Self {
            database_url: database_url.into(),
            max_connections: 10,
            acquire_timeout: Duration::from_secs(5),
        }
    }

    /// Reads `DATABASE_URL` from the environment if present and non-empty.
    pub fn from_env() -> Option<Self> {
        let url = std::env::var("DATABASE_URL").ok()?;
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(Self::new(trimmed.to_string()))
    }

    pub fn database_url(&self) -> &str {
        &self.database_url
    }
}

impl Default for DbConfig {
    fn default() -> Self {
        Self::new("postgres://postgres:postgres@127.0.0.1:5432/pos_db")
    }
}

/// Opens a pooled PostgreSQL connection using `sqlx`.
pub async fn connect_pool(config: &DbConfig) -> Result<PgPool, AppError> {
    PgPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(config.acquire_timeout)
        .connect(config.database_url())
        .await
        .map_err(|err| AppError::Database(err.to_string()))
}

/// Verifies PostgreSQL connectivity with a lightweight `SELECT 1` probe.
pub async fn check_health(pool: &PgPool) -> Result<(), AppError> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .map(|_| ())
        .map_err(|err| AppError::Database(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_database_url() {
        let cfg = DbConfig::new("postgres://admin:super_secret_pw@localhost/pos_db");
        let debug_str = format!("{cfg:?}");
        assert!(!debug_str.contains("super_secret_pw"));
        assert!(debug_str.contains("<redacted>"));
    }

    #[tokio::test]
    async fn connects_and_checks_health_when_database_url_is_set() {
        let Some(cfg) = DbConfig::from_env() else {
            return;
        };
        let pool = connect_pool(&cfg).await.expect("connect to postgres");
        check_health(&pool).await.expect("select 1 health check");
        pool.close().await;
    }
}
