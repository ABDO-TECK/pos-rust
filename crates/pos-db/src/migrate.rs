use pos_core::AppError;
use sqlx::PgPool;

const MIGRATION_ADVISORY_LOCK_ID: i64 = 7_419_204_881;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// Runs all embedded PostgreSQL migrations under a session-level advisory lock
/// so concurrent desktop/server processes never race during startup.
pub async fn run_migrations(pool: &PgPool) -> Result<(), AppError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_ADVISORY_LOCK_ID)
        .execute(&mut *conn)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let migration_result = MIGRATOR
        .run(&mut *conn)
        .await
        .map_err(|err| AppError::Database(format!("Migration failed: {err}")));

    let unlock_result = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_ADVISORY_LOCK_ID)
        .execute(&mut *conn)
        .await;

    if let Err(err) = unlock_result {
        tracing::warn!("Failed to release PostgreSQL migration advisory lock: {err}");
    }

    migration_result
}
