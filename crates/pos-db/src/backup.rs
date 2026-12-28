use std::fmt::Write as _;

use pos_core::AppError;
use sqlx::{PgPool, Row};

use crate::admin::{ensure_initial_admin, InitialAdminResult};
use crate::legacy_mysql_restore::{is_legacy_mysql_backup, restore_legacy_mysql_backup};
use crate::seed::seed_defaults;
use crate::verify::verify_database;

const MAX_RESTORE_SQL_BYTES: usize = 64 * 1024 * 1024;

/// Application tables in foreign-key-safe insertion order.
pub const BACKUP_TABLES: &[&str] = &[
    "branches",
    "categories",
    "products",
    "product_barcodes",
    "users",
    "settings",
    "expense_categories",
    "expenses",
    "customers",
    "invoices",
    "invoice_items",
    "suppliers",
    "purchase_invoices",
    "purchases",
    "customer_ledger",
    "supplier_ledger",
    "price_history",
    "loyalty_transactions",
    "inventory_events",
    "audit_logs",
    "update_history",
    "update_telemetry",
];

/// Operational tables cleared during a factory reset (RBAC & migration metadata stay intact).
pub const RESET_TABLES: &[&str] = &[
    "loyalty_transactions",
    "price_history",
    "supplier_ledger",
    "customer_ledger",
    "purchases",
    "purchase_invoices",
    "invoice_items",
    "sale_idempotency_keys",
    "invoices",
    "expenses",
    "expense_categories",
    "inventory_events",
    "product_catalog_changes",
    "product_barcodes",
    "products",
    "categories",
    "suppliers",
    "customers",
    "tokens",
    "refresh_tokens",
    "audit_logs",
    "job_queue",
    "update_history",
    "update_telemetry",
    "settings",
    "users",
    "branches",
];

/// Exports all application data into a transactional PostgreSQL SQL dump.
pub async fn export_sql_backup(pool: &PgPool) -> Result<String, AppError> {
    let mut dump = String::new();
    let _ = writeln!(dump, "-- POS Desktop PostgreSQL SQL Backup");
    let _ = writeln!(dump, "-- Generated automatically (pure-SQL fallback)");
    let _ = writeln!(dump, "BEGIN;");
    let _ = writeln!(dump);

    // Truncate in reverse order with CASCADE to guarantee clean identity resets.
    let truncate_list = BACKUP_TABLES.join(", ");
    let _ = writeln!(
        dump,
        "TRUNCATE TABLE {truncate_list} RESTART IDENTITY CASCADE;"
    );
    let _ = writeln!(dump);

    for table in BACKUP_TABLES {
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name
             FROM information_schema.columns
             WHERE table_schema = 'public' AND table_name = $1
             ORDER BY ordinal_position ASC",
        )
        .bind(*table)
        .fetch_all(pool)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

        if columns.is_empty() {
            continue;
        }

        let col_list = columns
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let quoted_exprs = columns
            .iter()
            .map(|c| format!("quote_nullable(\"{c}\"::text)"))
            .collect::<Vec<_>>()
            .join(" || ', ' || ");

        let order_by = if *table == "products" {
            " ORDER BY parent_product_id NULLS FIRST, id ASC"
        } else if columns.iter().any(|c| c == "id") {
            " ORDER BY id ASC"
        } else {
            ""
        };
        let select_sql =
            format!("SELECT ({quoted_exprs}) AS values_sql FROM \"{table}\"{order_by}");
        let rows = sqlx::query(&select_sql)
            .fetch_all(pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;

        if rows.is_empty() {
            continue;
        }

        let _ = writeln!(dump, "-- Data for {table} ({} rows)", rows.len());
        for row in rows {
            let values_sql: String = row
                .try_get("values_sql")
                .map_err(|err| AppError::Database(err.to_string()))?;
            let _ = writeln!(
                dump,
                "INSERT INTO \"{table}\" ({col_list}) VALUES ({values_sql});"
            );
        }

        // Advance any identity/serial sequence for this table.
        if columns.iter().any(|c| c == "id") {
            let _ = writeln!(
                dump,
                "SELECT CASE WHEN pg_get_serial_sequence('{table}', 'id') IS NOT NULL \
                 THEN setval(pg_get_serial_sequence('{table}', 'id'), \
                 COALESCE((SELECT MAX(id) FROM \"{table}\"), 1), \
                 (SELECT COUNT(*) > 0 FROM \"{table}\")) END;"
            );
        }
        let _ = writeln!(dump);
    }

    let _ = writeln!(dump, "COMMIT;");
    Ok(dump)
}

async fn rotate_catalog_epoch(pool: &PgPool) -> Result<(), AppError> {
    let epoch = crate::generate_random_hex(16);
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('catalog_epoch', $1)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(&epoch)
    .execute(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;
    Ok(())
}

/// Restores a PostgreSQL or legacy MySQL SQL backup string and verifies schema integrity.
pub async fn restore_sql_backup(pool: &PgPool, sql: &str) -> Result<(), AppError> {
    if sql.trim().is_empty() {
        return Err(AppError::Validation(
            "ملف النسخة الاحتياطية فارغ".to_string(),
        ));
    }
    if sql.len() > MAX_RESTORE_SQL_BYTES {
        return Err(AppError::Validation(
            "حجم ملف النسخة الاحتياطية يتجاوز الحد المسموح (64 MB)".to_string(),
        ));
    }
    if sql.contains('\0') {
        return Err(AppError::Validation(
            "ملف النسخة الاحتياطية يحتوي على بايتات غير صالحة".to_string(),
        ));
    }

    if is_legacy_mysql_backup(sql) {
        return restore_legacy_mysql_backup(pool, sql).await;
    }

    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .map_err(|err| AppError::Database(format!("فشل تنفيذ الاستعادة: {err}")))?;

    rotate_catalog_epoch(pool).await?;

    let report = verify_database(pool).await?;
    if !report.ok {
        return Err(AppError::Database(format!(
            "فشل التحقق من سلامة المخطط بعد الاستعادة (missing_tables={:?})",
            report.missing_tables
        )));
    }

    Ok(())
}

/// Clears all operational data, preserves RBAC/migration tables, re-seeds defaults,
/// and provisions a fresh temporary administrator account.
pub async fn factory_reset_database(pool: &PgPool) -> Result<InitialAdminResult, AppError> {
    let truncate_sql = format!(
        "TRUNCATE TABLE {} RESTART IDENTITY CASCADE",
        RESET_TABLES.join(", ")
    );
    sqlx::query(&truncate_sql)
        .execute(pool)
        .await
        .map_err(|err| AppError::Database(err.to_string()))?;

    seed_defaults(pool).await?;
    rotate_catalog_epoch(pool).await?;
    ensure_initial_admin(pool).await
}
