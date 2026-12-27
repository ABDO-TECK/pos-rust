use pos_core::AppError;
use serde::Serialize;
use sqlx::PgPool;

pub const REQUIRED_TABLES: &[&str] = &[
    "branches",
    "categories",
    "products",
    "product_barcodes",
    "product_catalog_changes",
    "users",
    "tokens",
    "refresh_tokens",
    "settings",
    "expense_categories",
    "expenses",
    "customers",
    "invoices",
    "invoice_items",
    "sale_idempotency_keys",
    "suppliers",
    "purchase_invoices",
    "purchases",
    "customer_ledger",
    "supplier_ledger",
    "audit_logs",
    "job_queue",
    "inventory_events",
    "price_history",
    "loyalty_transactions",
    "permissions",
    "role_permissions",
    "update_history",
    "update_telemetry",
];

pub const REQUIRED_CATALOG_TRIGGERS: &[&str] = &[
    "trg_products_catalog_insert",
    "trg_products_catalog_update",
    "trg_products_catalog_delete",
];

#[derive(Debug, Clone, Serialize)]
pub struct DatabaseVerificationReport {
    pub ok: bool,
    pub database: &'static str,
    pub missing_tables: Vec<String>,
    pub missing_triggers: Vec<String>,
    pub default_branch_present: bool,
    pub permissions_count: i64,
}

/// Verifies connectivity, all 29 required tables, the 3 catalog change triggers,
/// the default branch row, and seeded RBAC permissions.
pub async fn verify_database(pool: &PgPool) -> Result<DatabaseVerificationReport, AppError> {
    crate::check_health(pool).await?;

    let existing_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name
         FROM information_schema.tables
         WHERE table_schema = current_schema()",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let missing_tables: Vec<String> = REQUIRED_TABLES
        .iter()
        .filter(|table| !existing_tables.iter().any(|existing| existing == *table))
        .map(|table| (*table).to_string())
        .collect();

    let missing_triggers: Vec<String> = if missing_tables.iter().any(|t| t == "products") {
        REQUIRED_CATALOG_TRIGGERS
            .iter()
            .map(|t| (*t).to_string())
            .collect()
    } else {
        let existing_triggers: Vec<String> =
            sqlx::query_scalar("SELECT trigger_name FROM product_catalog_trigger_metadata")
                .fetch_all(pool)
                .await
                .map_err(|err| AppError::Database(err.to_string()))?;

        REQUIRED_CATALOG_TRIGGERS
            .iter()
            .filter(|trg| !existing_triggers.iter().any(|existing| existing == *trg))
            .map(|trg| (*trg).to_string())
            .collect()
    };

    let default_branch_present = if missing_tables.iter().any(|t| t == "branches") {
        false
    } else {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM branches WHERE id = 1)")
            .fetch_one(pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?
    };

    let permissions_count = if missing_tables.iter().any(|t| t == "permissions") {
        0
    } else {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM permissions")
            .fetch_one(pool)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?
    };

    let ok = missing_tables.is_empty()
        && missing_triggers.is_empty()
        && default_branch_present
        && permissions_count >= 50;

    Ok(DatabaseVerificationReport {
        ok,
        database: "postgresql",
        missing_tables,
        missing_triggers,
        default_branch_present,
        permissions_count,
    })
}
