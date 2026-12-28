use std::collections::{HashMap, HashSet};

use pos_core::AppError;
use sqlx::PgPool;

use crate::backup::RESET_TABLES;
use crate::seed::seed_defaults;
use crate::verify::verify_database;

/// Whitelisted operational tables in strict foreign-key-safe insertion order.
/// Legacy session/migration/RBAC tables are intentionally excluded so PostgreSQL
/// `_sqlx_migrations`, `permissions`, and `role_permissions` stay intact.
const LEGACY_IMPORT_ORDER: &[&str] = &[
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
    "job_queue",
    "update_history",
    "update_telemetry",
];

#[derive(Debug, Clone)]
struct ColumnMeta {
    data_type: String,
    is_nullable: bool,
}

#[derive(Debug, Clone)]
struct ParsedInsert {
    table: String,
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
}

#[derive(Default)]
struct ImportedIds {
    branches: HashSet<i64>,
    categories: HashSet<i64>,
    products: HashSet<i64>,
    users: HashSet<i64>,
    customers: HashSet<i64>,
    invoices: HashSet<i64>,
    suppliers: HashSet<i64>,
    purchase_invoices: HashSet<i64>,
    expense_categories: HashSet<i64>,
}

/// Detects whether a SQL dump was exported from the legacy MySQL POS database.
pub fn is_legacy_mysql_backup(sql: &str) -> bool {
    let head = if sql.len() > 262_144 {
        let mut end = 262_144;
        while !sql.is_char_boundary(end) {
            end -= 1;
        }
        &sql[..end]
    } else {
        sql
    };
    head.contains("CREATE TABLE `")
        || head.contains("INSERT INTO `")
        || head.contains("SET FOREIGN_KEY_CHECKS")
        || head.contains("ENGINE=InnoDB")
}

/// Safely restores a legacy MySQL POS SQL backup into PostgreSQL 16 by parsing
/// only `INSERT INTO` row data from whitelisted operational tables.
/// Arbitrary DDL/DML statements in the uploaded file are never executed.
pub async fn restore_legacy_mysql_backup(pool: &PgPool, sql: &str) -> Result<(), AppError> {
    if sql.contains('\0') {
        return Err(AppError::Validation(
            "ملف النسخة الاحتياطية يحتوي على بايتات غير صالحة".to_string(),
        ));
    }

    let parsed = parse_legacy_inserts(sql)?;
    if parsed.is_empty() {
        return Err(AppError::Validation(
            "لم يتم العثور على بيانات INSERT صالحة داخل ملف MySQL".to_string(),
        ));
    }

    let mut by_table: HashMap<String, Vec<ParsedInsert>> = HashMap::new();
    for stmt in parsed {
        if LEGACY_IMPORT_ORDER.contains(&stmt.table.as_str()) {
            by_table.entry(stmt.table.clone()).or_default().push(stmt);
        }
    }

    let schema = load_pg_schema(pool).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Database(format!("فشل بدء معاملة الاستعادة: {err}")))?;

    let truncate_sql = format!(
        "TRUNCATE TABLE {} RESTART IDENTITY CASCADE",
        RESET_TABLES.join(", ")
    );
    sqlx::query(&truncate_sql)
        .execute(&mut *tx)
        .await
        .map_err(|err| AppError::Database(format!("فشل تهيئة الجداول للاستعادة: {err}")))?;

    let mut imported = ImportedIds::default();
    let mut skipped_orphans: u64 = 0;

    for table in LEGACY_IMPORT_ORDER {
        let Some(table_meta) = schema.get(*table) else {
            continue;
        };
        let stmts = by_table.remove(*table).unwrap_or_default();

        if *table == "branches" && stmts.iter().all(|s| s.rows.is_empty()) {
            sqlx::query(
                "INSERT INTO branches (id, name, is_active) VALUES (1, $1, TRUE) \
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind("الفرع الرئيسي")
            .execute(&mut *tx)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
            imported.branches.insert(1);
            continue;
        }

        let mut all_rows: Vec<(Vec<String>, Vec<Option<String>>)> = Vec::new();
        for stmt in stmts {
            for row in stmt.rows {
                if row.len() == stmt.columns.len() {
                    all_rows.push((stmt.columns.clone(), row));
                }
            }
        }

        if *table == "products" {
            all_rows.sort_by_key(|(cols, vals)| {
                let parent_null = find_col(cols, vals, "parent_product_id")
                    .and_then(|v| v.as_deref())
                    .map(str::trim)
                    .is_none_or(|s| s.is_empty());
                let id_val = find_col(cols, vals, "id")
                    .and_then(|v| parse_i64_opt(v.as_deref()))
                    .unwrap_or(i64::MAX);
                (!parent_null, id_val)
            });
        }

        for (cols, vals) in all_rows {
            let mut row_map: HashMap<String, Option<String>> = HashMap::with_capacity(cols.len());
            for (c, v) in cols.into_iter().zip(vals) {
                row_map.insert(c.to_ascii_lowercase(), v);
            }

            if !sanitize_row_foreign_keys(table, &mut row_map, &imported) {
                skipped_orphans += 1;
                continue;
            }

            let mut target_cols = Vec::new();
            let mut target_vals = Vec::new();

            let mut col_names: Vec<String> = row_map
                .keys()
                .filter(|c| table_meta.contains_key(*c))
                .cloned()
                .collect();
            col_names.sort();

            for col_name in col_names {
                let meta = &table_meta[&col_name];
                let raw = row_map.get(&col_name).and_then(|v| v.as_deref());
                let sql_val = convert_value_for_pg(table, &col_name, raw, meta);
                target_cols.push(format!("\"{col_name}\""));
                target_vals.push(sql_val);
            }

            if target_cols.is_empty() {
                continue;
            }

            let conflict_clause = match *table {
                "branches" | "settings" | "expense_categories" | "product_barcodes" => {
                    " ON CONFLICT DO NOTHING"
                }
                _ => "",
            };
            let insert_sql = format!(
                "INSERT INTO \"{table}\" ({}) VALUES ({}){conflict_clause}",
                target_cols.join(", "),
                target_vals.join(", ")
            );

            sqlx::query(&insert_sql)
                .execute(&mut *tx)
                .await
                .map_err(|err| {
                    AppError::Database(format!(
                        "فشل استيراد صف في جدول {table} من نسخة MySQL: {err}"
                    ))
                })?;

            record_imported_id(table, &row_map, &mut imported);
        }

        if *table == "branches" && imported.branches.is_empty() {
            sqlx::query(
                "INSERT INTO branches (id, name, is_active) VALUES (1, $1, TRUE) \
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind("الفرع الرئيسي")
            .execute(&mut *tx)
            .await
            .map_err(|err| AppError::Database(err.to_string()))?;
            imported.branches.insert(1);
        }
    }

    if skipped_orphans > 0 {
        tracing::warn!(
            skipped_orphans,
            "Skipped legacy MySQL rows with missing required parent foreign keys"
        );
    }

    sqlx::query(
        "UPDATE products SET is_weighable = TRUE, unit_type = 'weight' \
         WHERE sell_by_weight = TRUE AND unit_type = 'piece'",
    )
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    for table in LEGACY_IMPORT_ORDER {
        let Some(table_meta) = schema.get(*table) else {
            continue;
        };
        if table_meta.contains_key("id") {
            let seq_sql = format!(
                "SELECT CASE WHEN pg_get_serial_sequence('{table}', 'id') IS NOT NULL \
                 THEN setval(pg_get_serial_sequence('{table}', 'id'), \
                 COALESCE((SELECT MAX(id) FROM \"{table}\"), 1), \
                 (SELECT COUNT(*) > 0 FROM \"{table}\")) END"
            );
            sqlx::query(&seq_sql)
                .execute(&mut *tx)
                .await
                .map_err(|err| AppError::Database(err.to_string()))?;
        }
    }

    let catalog_epoch = crate::generate_random_hex(16);
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('catalog_epoch', $1)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(&catalog_epoch)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    tx.commit()
        .await
        .map_err(|err| AppError::Database(format!("فشل اعتماد معاملة الاستعادة: {err}")))?;

    seed_defaults(pool).await?;

    let report = verify_database(pool).await?;
    if !report.ok {
        return Err(AppError::Database(format!(
            "فشل التحقق من سلامة المخطط بعد استيراد نسخة MySQL (missing_tables={:?})",
            report.missing_tables
        )));
    }

    Ok(())
}

fn find_col<'a>(
    cols: &[String],
    vals: &'a [Option<String>],
    target: &str,
) -> Option<&'a Option<String>> {
    cols.iter()
        .position(|c| c.eq_ignore_ascii_case(target))
        .and_then(|idx| vals.get(idx))
}

fn parse_i64_opt(val: Option<&str>) -> Option<i64> {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok())
}

fn nullify_if_missing(row: &mut HashMap<String, Option<String>>, col: &str, valid: &HashSet<i64>) {
    if let Some(existing) = row.get(col).and_then(|v| v.as_deref()) {
        match parse_i64_opt(Some(existing)) {
            Some(id) if valid.contains(&id) => {}
            _ => {
                row.insert(col.to_string(), None);
            }
        }
    }
}

fn ensure_valid_branch(row: &mut HashMap<String, Option<String>>, branches: &HashSet<i64>) {
    let fallback = branches.iter().copied().min().unwrap_or(1);
    let valid = row
        .get("branch_id")
        .and_then(|v| parse_i64_opt(v.as_deref()))
        .is_some_and(|id| branches.contains(&id));
    if !valid {
        row.insert("branch_id".to_string(), Some(fallback.to_string()));
    }
}

fn has_valid_id(row: &HashMap<String, Option<String>>, col: &str, valid: &HashSet<i64>) -> bool {
    row.get(col)
        .and_then(|v| parse_i64_opt(v.as_deref()))
        .is_some_and(|id| valid.contains(&id))
}

fn sanitize_row_foreign_keys(
    table: &str,
    row: &mut HashMap<String, Option<String>>,
    imported: &ImportedIds,
) -> bool {
    match table {
        "products" => {
            nullify_if_missing(row, "category_id", &imported.categories);
            nullify_if_missing(row, "parent_product_id", &imported.products);
            ensure_valid_branch(row, &imported.branches);
        }
        "product_barcodes" => {
            if !has_valid_id(row, "product_id", &imported.products) {
                return false;
            }
        }
        "users" | "customers" | "suppliers" => {
            ensure_valid_branch(row, &imported.branches);
        }
        "expenses" => {
            if !has_valid_id(row, "category_id", &imported.expense_categories)
                || !has_valid_id(row, "user_id", &imported.users)
            {
                return false;
            }
            ensure_valid_branch(row, &imported.branches);
        }
        "invoices" => {
            if !has_valid_id(row, "user_id", &imported.users) {
                return false;
            }
            nullify_if_missing(row, "customer_id", &imported.customers);
            ensure_valid_branch(row, &imported.branches);
        }
        "invoice_items" => {
            if !has_valid_id(row, "invoice_id", &imported.invoices)
                || !has_valid_id(row, "product_id", &imported.products)
            {
                return false;
            }
        }
        "purchase_invoices" => {
            if !has_valid_id(row, "supplier_id", &imported.suppliers) {
                return false;
            }
            ensure_valid_branch(row, &imported.branches);
        }
        "purchases" => {
            if !has_valid_id(row, "supplier_id", &imported.suppliers)
                || !has_valid_id(row, "product_id", &imported.products)
            {
                return false;
            }
            nullify_if_missing(row, "purchase_invoice_id", &imported.purchase_invoices);
        }
        "customer_ledger" => {
            if !has_valid_id(row, "customer_id", &imported.customers) {
                return false;
            }
            nullify_if_missing(row, "invoice_id", &imported.invoices);
            nullify_if_missing(row, "created_by", &imported.users);
            ensure_valid_branch(row, &imported.branches);
        }
        "supplier_ledger" => {
            if !has_valid_id(row, "supplier_id", &imported.suppliers) {
                return false;
            }
            nullify_if_missing(row, "purchase_invoice_id", &imported.purchase_invoices);
            nullify_if_missing(row, "created_by", &imported.users);
            ensure_valid_branch(row, &imported.branches);
        }
        "price_history" => {
            if !has_valid_id(row, "product_id", &imported.products) {
                return false;
            }
            nullify_if_missing(row, "changed_by", &imported.users);
        }
        "loyalty_transactions" => {
            if !has_valid_id(row, "customer_id", &imported.customers) {
                return false;
            }
            nullify_if_missing(row, "invoice_id", &imported.invoices);
        }
        "inventory_events" => {
            ensure_valid_branch(row, &imported.branches);
        }
        "audit_logs" => {
            nullify_if_missing(row, "user_id", &imported.users);
        }
        _ => {}
    }
    true
}

fn record_imported_id(
    table: &str,
    row: &HashMap<String, Option<String>>,
    imported: &mut ImportedIds,
) {
    let Some(id) = row.get("id").and_then(|v| parse_i64_opt(v.as_deref())) else {
        return;
    };
    match table {
        "branches" => {
            imported.branches.insert(id);
        }
        "categories" => {
            imported.categories.insert(id);
        }
        "products" => {
            imported.products.insert(id);
        }
        "users" => {
            imported.users.insert(id);
        }
        "customers" => {
            imported.customers.insert(id);
        }
        "invoices" => {
            imported.invoices.insert(id);
        }
        "suppliers" => {
            imported.suppliers.insert(id);
        }
        "purchase_invoices" => {
            imported.purchase_invoices.insert(id);
        }
        "expense_categories" => {
            imported.expense_categories.insert(id);
        }
        _ => {}
    }
}

async fn load_pg_schema(
    pool: &PgPool,
) -> Result<HashMap<String, HashMap<String, ColumnMeta>>, AppError> {
    let tables: Vec<String> = LEGACY_IMPORT_ORDER
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT table_name, column_name, data_type, is_nullable
         FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = ANY($1)
         ORDER BY table_name, ordinal_position",
    )
    .bind(tables)
    .fetch_all(pool)
    .await
    .map_err(|err| AppError::Database(err.to_string()))?;

    let mut schema: HashMap<String, HashMap<String, ColumnMeta>> = HashMap::new();
    for (tbl, col, data_type, is_nullable) in rows {
        schema.entry(tbl).or_default().insert(
            col.to_ascii_lowercase(),
            ColumnMeta {
                data_type: data_type.to_ascii_lowercase(),
                is_nullable: is_nullable.eq_ignore_ascii_case("YES"),
            },
        );
    }
    Ok(schema)
}

fn pg_quote_literal(value: &str) -> String {
    let escaped = value.replace('\'', "''");
    format!("'{escaped}'")
}

fn is_safe_number_literal(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let start = usize::from(bytes[0] == b'-');
    if start >= bytes.len() {
        return false;
    }
    let mut seen_dot = false;
    let mut seen_digit = false;
    for &b in &bytes[start..] {
        if b.is_ascii_digit() {
            seen_digit = true;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
        } else {
            return false;
        }
    }
    seen_digit
}

fn convert_value_for_pg(table: &str, col: &str, raw: Option<&str>, meta: &ColumnMeta) -> String {
    let Some(text) = raw else {
        return if meta.is_nullable {
            "NULL".to_string()
        } else {
            default_non_null_literal(&meta.data_type)
        };
    };

    match meta.data_type.as_str() {
        "boolean" => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "t" | "yes" => "TRUE".to_string(),
            "0" | "false" | "f" | "no" => "FALSE".to_string(),
            "" if meta.is_nullable => "NULL".to_string(),
            _ => "FALSE".to_string(),
        },
        "smallint" | "integer" | "bigint" | "numeric" | "double precision" | "real" => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                if meta.is_nullable {
                    "NULL".to_string()
                } else {
                    "0".to_string()
                }
            } else if is_safe_number_literal(trimmed) {
                trimmed.to_string()
            } else if meta.is_nullable {
                "NULL".to_string()
            } else {
                "0".to_string()
            }
        }
        "jsonb" | "json" => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return "NULL".to_string();
            }
            match serde_json::from_str::<serde_json::Value>(trimmed) {
                Ok(val) => {
                    let clean = serde_json::to_string(&val).unwrap_or_else(|_| "null".to_string());
                    format!("{}::jsonb", pg_quote_literal(&clean))
                }
                Err(_) => "NULL".to_string(),
            }
        }
        "timestamp with time zone" | "timestamp without time zone" | "date" => {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.starts_with("0000-00-00") {
                if meta.is_nullable {
                    "NULL".to_string()
                } else {
                    "NOW()".to_string()
                }
            } else {
                pg_quote_literal(trimmed)
            }
        }
        _ => {
            if table == "products" && col == "box_barcode" && text.trim().is_empty() {
                return "NULL".to_string();
            }
            pg_quote_literal(text)
        }
    }
}

fn default_non_null_literal(data_type: &str) -> String {
    match data_type {
        "boolean" => "FALSE".to_string(),
        "smallint" | "integer" | "bigint" | "numeric" | "double precision" | "real" => {
            "0".to_string()
        }
        "timestamp with time zone" | "timestamp without time zone" | "date" => "NOW()".to_string(),
        _ => "''".to_string(),
    }
}

fn parse_legacy_inserts(sql: &str) -> Result<Vec<ParsedInsert>, AppError> {
    let chars: Vec<char> = sql.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut results = Vec::new();

    while i < len {
        skip_ws_and_comments(&chars, &mut i);
        if i >= len {
            break;
        }
        if matches_keyword_ci(&chars, i, "INSERT") {
            let start = i;
            let mut probe = i + 6;
            skip_ws_and_comments(&chars, &mut probe);
            if matches_keyword_ci(&chars, probe, "INTO") {
                probe += 4;
                skip_ws_and_comments(&chars, &mut probe);
                if let Some(stmt) = parse_insert_body(&chars, &mut probe)? {
                    results.push(stmt);
                    i = probe;
                    continue;
                }
                i = start + 6;
            }
        }
        skip_to_next_statement(&chars, &mut i);
    }

    Ok(results)
}

fn parse_insert_body(chars: &[char], i: &mut usize) -> Result<Option<ParsedInsert>, AppError> {
    let len = chars.len();
    let Some(table) = read_identifier(chars, i) else {
        skip_to_next_statement(chars, i);
        return Ok(None);
    };

    skip_ws_and_comments(chars, i);
    let mut columns = Vec::new();
    if *i < len && chars[*i] == '(' {
        *i += 1;
        loop {
            skip_ws_and_comments(chars, i);
            if *i >= len {
                break;
            }
            if chars[*i] == ')' {
                *i += 1;
                break;
            }
            if let Some(col) = read_identifier(chars, i) {
                columns.push(col);
            }
            skip_ws_and_comments(chars, i);
            if *i < len && chars[*i] == ',' {
                *i += 1;
            } else if *i < len && chars[*i] == ')' {
                *i += 1;
                break;
            } else {
                skip_to_next_statement(chars, i);
                return Ok(None);
            }
        }
    }

    skip_ws_and_comments(chars, i);
    if !matches_keyword_ci(chars, *i, "VALUES") {
        skip_to_next_statement(chars, i);
        return Ok(None);
    }
    *i += 6;

    let mut rows = Vec::new();
    loop {
        skip_ws_and_comments(chars, i);
        if *i >= len || chars[*i] == ';' {
            if *i < len {
                *i += 1;
            }
            break;
        }
        if chars[*i] == '(' {
            let row = parse_tuple(chars, i)?;
            rows.push(row);
            skip_ws_and_comments(chars, i);
            if *i < len && chars[*i] == ',' {
                *i += 1;
            } else if *i < len && chars[*i] == ';' {
                *i += 1;
                break;
            }
        } else {
            skip_to_next_statement(chars, i);
            break;
        }
    }

    if columns.is_empty() || rows.is_empty() {
        return Ok(None);
    }

    Ok(Some(ParsedInsert {
        table: table.to_ascii_lowercase(),
        columns,
        rows,
    }))
}

fn parse_tuple(chars: &[char], i: &mut usize) -> Result<Vec<Option<String>>, AppError> {
    let len = chars.len();
    *i += 1; // consume '('
    let mut values = Vec::new();

    loop {
        skip_ws_and_comments(chars, i);
        if *i >= len {
            return Err(AppError::Validation(
                "نهاية غير متوقعة داخل جملة VALUES في ملف MySQL".to_string(),
            ));
        }
        if chars[*i] == ')' {
            *i += 1;
            break;
        }

        let val = if chars[*i] == '\'' {
            Some(read_mysql_string(chars, i)?)
        } else {
            let raw = read_bare_token(chars, i);
            if raw.eq_ignore_ascii_case("NULL") {
                None
            } else {
                Some(raw)
            }
        };
        values.push(val);

        skip_ws_and_comments(chars, i);
        if *i < len && chars[*i] == ',' {
            *i += 1;
        } else if *i < len && chars[*i] == ')' {
            *i += 1;
            break;
        } else {
            return Err(AppError::Validation(
                "تنسيق غير صالح داخل صف VALUES في ملف MySQL".to_string(),
            ));
        }
    }

    Ok(values)
}

fn read_mysql_string(chars: &[char], i: &mut usize) -> Result<String, AppError> {
    let len = chars.len();
    *i += 1; // opening '\''
    let mut out = String::new();
    while *i < len {
        let ch = chars[*i];
        if ch == '\\' && *i + 1 < len {
            *i += 1;
            match chars[*i] {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => {}
                'b' => out.push('\u{0008}'),
                'Z' => out.push('\u{001A}'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
            *i += 1;
        } else if ch == '\'' {
            if *i + 1 < len && chars[*i + 1] == '\'' {
                out.push('\'');
                *i += 2;
            } else {
                *i += 1;
                return Ok(out);
            }
        } else {
            out.push(ch);
            *i += 1;
        }
    }
    Err(AppError::Validation(
        "سلسلة نصية غير مغلقة داخل ملف MySQL".to_string(),
    ))
}

fn read_identifier(chars: &[char], i: &mut usize) -> Option<String> {
    let len = chars.len();
    skip_ws_and_comments(chars, i);
    if *i >= len {
        return None;
    }
    let quote = if chars[*i] == '`' || chars[*i] == '"' {
        let q = chars[*i];
        *i += 1;
        Some(q)
    } else {
        None
    };
    let mut out = String::new();
    while *i < len {
        let ch = chars[*i];
        if let Some(q) = quote {
            if ch == q {
                *i += 1;
                break;
            }
            out.push(ch);
            *i += 1;
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            *i += 1;
        } else {
            break;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn read_bare_token(chars: &[char], i: &mut usize) -> String {
    let len = chars.len();
    let mut out = String::new();
    while *i < len {
        let ch = chars[*i];
        if ch == ',' || ch == ')' || ch.is_whitespace() {
            break;
        }
        out.push(ch);
        *i += 1;
    }
    out
}

fn skip_ws_and_comments(chars: &[char], i: &mut usize) {
    let len = chars.len();
    while *i < len {
        if chars[*i].is_whitespace() {
            *i += 1;
        } else if *i + 1 < len && chars[*i] == '-' && chars[*i + 1] == '-' {
            while *i < len && chars[*i] != '\n' {
                *i += 1;
            }
        } else if *i + 1 < len && chars[*i] == '/' && chars[*i + 1] == '*' {
            *i += 2;
            while *i + 1 < len && !(chars[*i] == '*' && chars[*i + 1] == '/') {
                *i += 1;
            }
            *i = (*i + 2).min(len);
        } else {
            break;
        }
    }
}

fn skip_to_next_statement(chars: &[char], i: &mut usize) {
    let len = chars.len();
    let mut in_single = false;
    let mut in_backtick = false;
    while *i < len {
        let ch = chars[*i];
        if in_single {
            if ch == '\\' && *i + 1 < len {
                *i += 2;
                continue;
            }
            if ch == '\'' {
                if *i + 1 < len && chars[*i + 1] == '\'' {
                    *i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_backtick {
            if ch == '`' {
                in_backtick = false;
            }
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '`' {
            in_backtick = true;
        } else if ch == ';' {
            *i += 1;
            return;
        }
        *i += 1;
    }
}

fn matches_keyword_ci(chars: &[char], start: usize, kw: &str) -> bool {
    let kw_len = kw.len();
    if start + kw_len > chars.len() {
        return false;
    }
    for (offset, expected) in kw.chars().enumerate() {
        if !chars[start + offset].eq_ignore_ascii_case(&expected) {
            return false;
        }
    }
    let after = start + kw_len;
    after == chars.len() || !(chars[after].is_ascii_alphanumeric() || chars[after] == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_legacy_mysql_dumps() {
        let sample = "-- POS Database Backup\nSET FOREIGN_KEY_CHECKS=0;\n\
            CREATE TABLE `products` (`id` int NOT NULL) ENGINE=InnoDB;";
        assert!(is_legacy_mysql_backup(sample));
        assert!(!is_legacy_mysql_backup(
            "BEGIN;\nTRUNCATE TABLE branches;\nCOMMIT;"
        ));
    }

    #[test]
    fn parses_mysql_inserts_with_arabic_json_and_escapes() {
        let sql = r#"
SET FOREIGN_KEY_CHECKS=0;
INSERT INTO `products` (`id`, `name`, `price`, `box_barcode`, `sell_by_weight`) VALUES
('9', 'فريدا معطر ''لافندر''', '45.00', NULL, '0'),
('10', 'سكر ناعم', '30.50', '', '1');
INSERT INTO `audit_logs` (`id`, `user_id`, `action`, `entity_type`, `new_value`) VALUES
('1', '1', 'update_product', 'product', '{\"name\":\"بلوب واكس\",\"price\":\"40.00\"}');
"#;
        let parsed = parse_legacy_inserts(sql).expect("parse legacy sql");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].table, "products");
        assert_eq!(parsed[0].rows.len(), 2);
        assert_eq!(parsed[0].rows[0][1].as_deref(), Some("فريدا معطر 'لافندر'"));
        assert_eq!(parsed[0].rows[0][3], None);
        assert_eq!(parsed[0].rows[1][4].as_deref(), Some("1"));
        assert_eq!(parsed[1].table, "audit_logs");
        let json_str = parsed[1].rows[0][4].as_deref().expect("json payload");
        let val: serde_json::Value = serde_json::from_str(json_str).expect("valid json");
        assert_eq!(val["name"], "بلوب واكس");
    }

    #[test]
    fn sanitizes_numbers_dates_booleans_and_sqli_strings() {
        let bool_meta = ColumnMeta {
            data_type: "boolean".to_string(),
            is_nullable: false,
        };
        assert_eq!(
            convert_value_for_pg("p", "a", Some("1"), &bool_meta),
            "TRUE"
        );
        assert_eq!(
            convert_value_for_pg("p", "a", Some("0"), &bool_meta),
            "FALSE"
        );

        let num_meta = ColumnMeta {
            data_type: "numeric".to_string(),
            is_nullable: false,
        };
        assert_eq!(
            convert_value_for_pg("p", "price", Some("1; DROP TABLE users;--"), &num_meta),
            "0"
        );
        assert_eq!(
            convert_value_for_pg("p", "price", Some("45.25"), &num_meta),
            "45.25"
        );

        let ts_meta = ColumnMeta {
            data_type: "timestamp with time zone".to_string(),
            is_nullable: true,
        };
        assert_eq!(
            convert_value_for_pg("p", "deleted_at", Some("0000-00-00 00:00:00"), &ts_meta),
            "NULL"
        );

        let text_meta = ColumnMeta {
            data_type: "character varying".to_string(),
            is_nullable: true,
        };
        assert_eq!(
            convert_value_for_pg("products", "box_barcode", Some(""), &text_meta),
            "NULL"
        );
        assert_eq!(
            convert_value_for_pg(
                "products",
                "name",
                Some("'; DROP TABLE users;--"),
                &text_meta
            ),
            "'''; DROP TABLE users;--'"
        );

        let json_meta = ColumnMeta {
            data_type: "jsonb".to_string(),
            is_nullable: true,
        };
        assert_eq!(
            convert_value_for_pg("audit_logs", "new_value", Some("{bad json"), &json_meta),
            "NULL"
        );
    }
}
