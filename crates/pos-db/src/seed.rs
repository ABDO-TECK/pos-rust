use pos_core::AppError;
use serde::Serialize;
use sqlx::PgPool;

const DEFAULT_SETTINGS: &[(&str, &str)] = &[
    ("store_name", "سوبر ماركت"),
    ("tax_enabled", "0"),
    ("tax_rate", "15"),
    ("prevent_negative_stock", "1"),
    ("loyalty_enabled", "0"),
    ("loyalty_points_per_rial", "1"),
    ("loyalty_rial_per_point", "0.01"),
];

const DEFAULT_CATEGORIES: &[(i64, &str)] = &[
    (1, "مواد غذائية"),
    (2, "مشروبات"),
    (3, "منظفات"),
    (4, "أخرى"),
];

#[derive(Debug, Clone, Serialize)]
pub struct SeedReport {
    pub branches_seeded: u64,
    pub settings_seeded: u64,
    pub categories_seeded: u64,
}

/// Idempotently seeds the default branch, settings, and sample categories.
/// Never inserts interactive user accounts.
pub async fn seed_defaults(pool: &PgPool) -> Result<SeedReport, AppError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    let branches_seeded =
        sqlx::query("INSERT INTO branches (id, name) VALUES (1, $1) ON CONFLICT (id) DO NOTHING")
            .bind("الفرع الرئيسي")
            .execute(&mut *tx)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?
            .rows_affected();

    sqlx::query(
        "SELECT setval(
            pg_get_serial_sequence('branches', 'id'),
            COALESCE((SELECT MAX(id) FROM branches), 1),
            TRUE
        )",
    )
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let mut settings_seeded = 0u64;
    for (key, value) in DEFAULT_SETTINGS {
        settings_seeded += sqlx::query(
            "INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING",
        )
        .bind(key)
        .bind(value)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?
        .rows_affected();
    }

    let mut categories_seeded = 0u64;
    for (id, name) in DEFAULT_CATEGORIES {
        categories_seeded += sqlx::query(
            "INSERT INTO categories (id, name) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING",
        )
        .bind(id)
        .bind(name)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?
        .rows_affected();
    }

    sqlx::query(
        "SELECT setval(
            pg_get_serial_sequence('categories', 'id'),
            COALESCE((SELECT MAX(id) FROM categories), 1),
            TRUE
        )",
    )
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    Ok(SeedReport {
        branches_seeded,
        settings_seeded,
        categories_seeded,
    })
}
