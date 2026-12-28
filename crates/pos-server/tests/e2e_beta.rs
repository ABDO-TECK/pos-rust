use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use chrono::Utc;
use pos_core::hash_password;
use pos_db::{
    connect_pool, generate_random_hex, process_all_pending, run_migrations, seed_defaults, DbConfig,
};
use pos_runtime::{
    create_backup_bytes, perform_factory_reset, restore_backup_file, QzSigner, RuntimePaths,
};
use pos_server::{build_router, build_router_with_spa, AppState, LanHttpsServer, ServerConfig};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

async fn send_raw(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie_header: Option<&str>,
    xsrf_token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie_header {
        builder = builder.header(COOKIE, c);
    }
    if let Some(x) = xsrf_token {
        builder = builder.header("x-xsrf-token", x);
    }
    let req_body = if let Some(val) = body {
        builder = builder.header(CONTENT_TYPE, "application/json");
        Body::from(val.to_string())
    } else {
        Body::empty()
    };

    let response = app
        .clone()
        .oneshot(builder.body(req_body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 10 * 1024 * 1024)
        .await
        .expect("bytes");
    (status, headers, bytes.to_vec())
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie_header: Option<&str>,
    xsrf_token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let (status, headers, bytes) =
        send_raw(app, method, uri, cookie_header, xsrf_token, body).await;
    let json = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, headers, json)
}

fn merge_cookies(existing: &str, headers: &HeaderMap) -> String {
    let mut pairs: Vec<String> = existing
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    for val in headers.get_all(SET_COOKIE).iter() {
        if let Ok(s) = val.to_str() {
            if let Some(first) = s.split(';').next() {
                if let Some((k, _)) = first.split_once('=') {
                    pairs.retain(|p| !p.starts_with(&format!("{k}=")));
                }
                pairs.push(first.to_string());
            }
        }
    }
    pairs.join("; ")
}

async fn cleanup_beta_tables(pool: &pos_db::PgPool) {
    for stmt in [
        "DELETE FROM job_queue",
        "DELETE FROM loyalty_transactions",
        "DELETE FROM sale_idempotency_keys",
        "DELETE FROM supplier_ledger",
        "DELETE FROM customer_ledger",
        "DELETE FROM purchases",
        "DELETE FROM purchase_invoices",
        "DELETE FROM invoice_items",
        "DELETE FROM invoices",
        "DELETE FROM expenses",
        "DELETE FROM expense_categories",
        "DELETE FROM inventory_events",
        "DELETE FROM product_catalog_changes",
        "DELETE FROM product_barcodes",
        "DELETE FROM price_history",
        "DELETE FROM products",
        "DELETE FROM categories",
        "DELETE FROM suppliers",
        "DELETE FROM customers",
        "DELETE FROM refresh_tokens",
        "DELETE FROM tokens",
        "DELETE FROM audit_logs",
        "DELETE FROM users",
    ] {
        sqlx::query(stmt).execute(pool).await.expect(stmt);
    }
}

#[tokio::test]
async fn beta_full_journey_e2e() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect db");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("advisory lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_beta_tables(&pool).await;

    let temp_root = std::env::temp_dir().join(format!("pos_beta_e2e_{}", generate_random_hex(6)));
    let runtime_paths = RuntimePaths::from_roots(temp_root.join("cfg"), temp_root.join("data"));
    runtime_paths.ensure_dirs().expect("ensure dirs");

    let admin_email = "beta_admin@test.local";
    let admin_pw = "BetaAdmin!2026";
    let pw_hash = hash_password(admin_pw).expect("hash");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير بيتا', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(admin_email)
    .bind(&pw_hash)
    .execute(&pool)
    .await
    .expect("insert admin");

    // Enable loyalty and record baseline store setting for backup/restore verification.
    sqlx::query("UPDATE settings SET value = '1' WHERE key = 'loyalty_enabled'")
        .execute(&pool)
        .await
        .expect("enable loyalty");
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('store_name', 'متجر بيتا الأصلي')
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .execute(&pool)
    .await
    .expect("set store_name");

    let signer =
        Arc::new(QzSigner::load_or_generate(&runtime_paths.config_dir).expect("qz signer"));
    let server_cfg = ServerConfig {
        csrf_secret: "beta-e2e-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let state = AppState::with_runtime(
        pool.clone(),
        server_cfg,
        runtime_paths.clone(),
        None,
        Some(signer),
    );
    let app = build_router(state.clone());

    // 1. Auth & Token Rotation
    let (status, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf token")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, login_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": admin_email, "password": admin_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login_body}");
    let cookie = merge_cookies(&cookie, &login_headers);

    let (status, _, me_body) =
        send_json(&app, Method::GET, "/api/v1/user", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{me_body}");
    assert_eq!(me_body["data"]["email"], admin_email);

    let (status, refresh_headers, refresh_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/refresh",
        Some(&cookie),
        Some(&xsrf),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{refresh_body}");
    let cookie = merge_cookies(&cookie, &refresh_headers);

    let (status, _, me_after) =
        send_json(&app, Method::GET, "/api/v1/user", Some(&cookie), None, None).await;
    assert_eq!(status, StatusCode::OK, "{me_after}");
    assert_eq!(me_after["data"]["email"], admin_email);

    // 2. Catalog & Sync
    let (status, _, cat_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/categories",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "name": "مشروبات" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{cat_body}");
    let category_id = cat_body["data"]["id"].as_i64().expect("category id");

    let barcode = "BETA-E2E-1001";
    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "قهوة عربية فاخرة",
            "barcode": barcode,
            "price": 50.0,
            "cost": 30.0,
            "quantity": 10.0,
            "category_id": category_id,
            "low_stock_threshold": 3,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod_body}");
    let product_id = prod_body["data"]["id"].as_i64().expect("product id");

    let (status, _, by_bc) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/barcode?barcode={barcode}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{by_bc}");
    assert_eq!(by_bc["data"]["id"], product_id);

    let (status, _, sync_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/products/sync?limit=50",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sync_body}");
    assert!(sync_body["pagination"]["next_checkpoint"]
        .as_str()
        .is_some_and(|c| c.contains('.')));
    assert!(sync_body["data"]
        .as_array()
        .expect("sync items")
        .iter()
        .any(|item| item["id"] == product_id));

    // 3. POS Sales + Idempotency + Loyalty
    let (status, _, cust_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/customers",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "عميل بيتا",
            "phone": "01055556666",
            "initial_balance": 20.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{cust_body}");
    let customer_id = cust_body["data"]["id"].as_i64().expect("customer id");

    let sale_key = Uuid::new_v4().to_string();
    let sale_payload = json!({
        "idempotency_key": sale_key,
        "payment_method": "credit",
        "customer_id": customer_id,
        "amount_paid": 100.0,
        "items": [{ "product_id": product_id, "quantity": 4 }],
    });
    let (status, _, sale1) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie),
        Some(&xsrf),
        Some(sale_payload.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sale1}");
    let invoice_id = sale1["data"]["invoice"]["id"].as_i64().expect("invoice id");
    assert_eq!(sale1["data"]["invoice"]["total"], 200.0);
    assert_eq!(sale1["data"]["idempotency"]["replayed"], false);

    let (status, _, sale2) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie),
        Some(&xsrf),
        Some(sale_payload),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sale2}");
    assert_eq!(sale2["data"]["invoice"]["id"], invoice_id);
    assert_eq!(sale2["data"]["idempotency"]["replayed"], true);

    let qty_after_sale: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty after sale");
    assert_eq!(qty_after_sale, Decimal::from(6));

    let processed = process_all_pending(&pool, 10).await.expect("process jobs");
    assert!(processed >= 1, "expected at least 1 queued loyalty job");

    let loyalty_points: i32 =
        sqlx::query_scalar("SELECT loyalty_points FROM customers WHERE id = $1")
            .bind(customer_id)
            .fetch_one(&pool)
            .await
            .expect("loyalty points");
    assert!(loyalty_points > 0, "expected loyalty points accrued");

    // 4. Suppliers, Bulk Purchase & Expenses
    let (status, _, sup_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/suppliers",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "مورد بيتا",
            "phone": "01122223333",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sup_body}");
    let supplier_id = sup_body["data"]["id"].as_i64().expect("supplier id");

    let (status, _, bulk_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/purchases/bulk",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "supplier_id": supplier_id,
            "payment_type": "credit",
            "deposit": 50.0,
            "items": [{
                "product_id": product_id,
                "quantity": 5.0,
                "cost": 30.0,
                "update_cost": true,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{bulk_body}");

    let qty_after_buy: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty after buy");
    assert_eq!(qty_after_buy, Decimal::from(11));

    let today = Utc::now().date_naive().to_string();
    let (status, _, exp_cat_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/expense-categories",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "name": "تشغيل" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{exp_cat_body}");
    let exp_cat_id = exp_cat_body["data"]["id"].as_i64().expect("exp cat id");

    let (status, _, exp_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/expenses",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "category_id": exp_cat_id,
            "amount": 25.0,
            "expense_date": today,
            "notes": "مصروف بيتا",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{exp_body}");
    let expense_id = exp_body["data"]["id"].as_i64().expect("expense id");

    // 5. Ledgers & Arabic RTL PDF
    let (status, _, cust_ledger) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/customers/{customer_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cust_ledger}");

    let (status, pdf_headers, cust_pdf) = send_raw(
        &app,
        Method::GET,
        &format!("/api/v1/customers/{customer_id}/pdf"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/pdf")));
    assert!(cust_pdf.starts_with(b"%PDF-1."));

    let (status, _, sup_ledger) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/suppliers/{supplier_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sup_ledger}");

    let (status, _, sup_pdf) = send_raw(
        &app,
        Method::GET,
        &format!("/api/v1/suppliers/{supplier_id}/pdf"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sup_pdf.starts_with(b"%PDF-1."));

    // 6. All 5 Reports (rev=200, cost=120, profit=80, expenses=25, net=55)
    let (status, _, daily) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/reports/daily?date={today}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{daily}");
    assert_eq!(daily["data"]["summary"]["total_revenue"], 200.0);
    assert_eq!(daily["data"]["summary"]["total_cost"], 120.0);
    assert_eq!(daily["data"]["summary"]["total_profit"], 80.0);
    assert_eq!(daily["data"]["summary"]["total_expenses"], 25.0);
    assert_eq!(daily["data"]["summary"]["net_profit"], 55.0);

    let (status, _, monthly) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/monthly",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(monthly["data"]["net_profit"], 55.0);

    let (status, _, top_products) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/products?limit=5",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(top_products["data"][0]["id"], product_id);

    let (status, _, summary) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/summary",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["data"]["today_net_profit"], 55.0);

    let (status, _, profit) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/profit",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(profit["data"]["profit_margin"], 27.5);

    // 7. Backup & Full Round-Trip Restore
    let (backup_filename, _) = create_backup_bytes(&pool, None, &runtime_paths.backups_dir)
        .await
        .expect("create backup");
    let backup_path = runtime_paths.backups_dir.join(&backup_filename);

    sqlx::query("UPDATE settings SET value = 'اسم مؤقت معدل' WHERE key = 'store_name'")
        .execute(&pool)
        .await
        .expect("mutate store_name");
    sqlx::query("DELETE FROM expenses WHERE id = $1")
        .bind(expense_id)
        .execute(&pool)
        .await
        .expect("delete expense");

    let _safety = restore_backup_file(
        pool.clone(),
        None,
        runtime_paths.backups_dir.clone(),
        backup_path,
    )
    .await
    .expect("restore backup");

    let restored_name: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'store_name'")
            .fetch_one(&pool)
            .await
            .expect("read restored store_name");
    assert_eq!(restored_name, "متجر بيتا الأصلي");

    let restored_expense_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM expenses WHERE id = $1")
            .bind(expense_id)
            .fetch_one(&pool)
            .await
            .expect("count restored expense");
    assert_eq!(restored_expense_count, 1);

    // 8. Factory Reset & Fresh Initial Admin Login
    let fresh_admin = perform_factory_reset(&pool, None, &runtime_paths)
        .await
        .expect("factory reset");
    assert!(fresh_admin.created);
    let fresh_email = fresh_admin.email.expect("fresh admin email");
    let fresh_password = fresh_admin.password.expect("fresh admin password");

    let product_count_after_reset: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM products")
        .fetch_one(&pool)
        .await
        .expect("count products after reset");
    assert_eq!(product_count_after_reset, 0);

    let (status, _, fresh_login) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": fresh_email, "password": fresh_password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "fresh admin login: {fresh_login}");

    // 9. Real LAN HTTPS Server serving SPA + API
    let spa_dir = temp_root.join("spa");
    std::fs::create_dir_all(&spa_dir).expect("create spa dir");
    std::fs::write(
        spa_dir.join("index.html"),
        "<!doctype html><html><body>POS Beta SPA OK</body></html>",
    )
    .expect("write spa index");

    let lan_router = build_router_with_spa(state, Some(spa_dir));
    let bind_addr: SocketAddr = "127.0.0.1:0".parse().expect("loopback addr");
    let lan_server = LanHttpsServer::start(bind_addr, &runtime_paths.config_dir, lan_router)
        .await
        .expect("start lan https server");
    let lan_port = lan_server.port();

    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .expect("reqwest client");

    let health_resp: Value = client
        .get(format!("https://127.0.0.1:{lan_port}/api/v1/health"))
        .send()
        .await
        .expect("https health")
        .json()
        .await
        .expect("health json");
    assert_eq!(health_resp["status"], "success");
    assert_eq!(health_resp["data"]["channel"], "beta");

    let spa_html = client
        .get(format!("https://127.0.0.1:{lan_port}/"))
        .send()
        .await
        .expect("https spa")
        .text()
        .await
        .expect("spa text");
    assert!(spa_html.contains("POS Beta SPA OK"));

    lan_server.stop().await;

    // Cleanup temp dir & advisory lock BEFORE pool.close()
    cleanup_beta_tables(&pool).await;
    let _ = sqlx::query("DELETE FROM settings WHERE key = 'store_name'")
        .execute(&pool)
        .await;
    sqlx::query("UPDATE settings SET value = '0' WHERE key = 'loyalty_enabled'")
        .execute(&pool)
        .await
        .expect("reset loyalty");
    let _ = std::fs::remove_dir_all(&temp_root);

    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}

#[tokio::test]
async fn beta_legacy_mysql_restore_crud_updates_and_logs_e2e() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect db");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("advisory lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_beta_tables(&pool).await;

    let temp_root = std::env::temp_dir().join(format!("pos_beta4_e2e_{}", generate_random_hex(6)));
    let runtime_paths = RuntimePaths::from_roots(temp_root.join("cfg"), temp_root.join("data"));
    runtime_paths.ensure_dirs().expect("ensure dirs");

    let legacy_pw = "LegacyAdmin!2026";
    let base_hash = bcrypt::hash(legacy_pw, 4).expect("bcrypt hash");
    let php_bcrypt_hash = if let Some(rest) = base_hash.strip_prefix("$2b$") {
        format!("$2y${rest}")
    } else {
        base_hash
    };

    // Realistic legacy MySQL dump matching pos_backup_2026-08-04 (1).sql structure.
    let legacy_sql = format!(
        r#"-- POS Database Backup
SET FOREIGN_KEY_CHECKS=0;
CREATE TABLE `branches` (`id` int(11) NOT NULL) ENGINE=InnoDB;
INSERT INTO `branches` (`id`, `name`, `address`, `phone`, `is_active`, `created_at`) VALUES
('1', 'الفرع الرئيسي', NULL, NULL, '1', '2026-05-20 21:58:08');
INSERT INTO `categories` (`id`, `name`, `created_at`) VALUES
('10', 'منظفات', '2026-04-09 16:35:00');
INSERT INTO `products` (`id`, `name`, `barcode`, `box_barcode`, `price`, `cost`, `quantity`, `sell_by_weight`, `low_stock_threshold`, `units_per_box`, `category_id`, `created_at`, `updated_at`, `deleted_at`, `branch_id`) VALUES
('9', 'فوج بخاخ', '6224009160037', NULL, '110.00', '95.00', '4', '0', '5', '1', '10', '2026-04-09 16:35:36', '2026-06-11 22:45:58', NULL, '1'),
('10', 'صابون بالكيلو', '6224009160099', '', '50.00', '35.00', '10', '1', '2', '1', '10', '2026-04-09 16:35:36', '2026-06-11 22:45:58', NULL, '1');
INSERT INTO `product_barcodes` (`id`, `product_id`, `barcode`) VALUES
('1', '9', '6224009160038');
INSERT INTO `users` (`id`, `name`, `email`, `password`, `role`, `is_active`, `force_password_change`, `created_at`, `branch_id`) VALUES
('1', 'الحاج جمال', 'legacy_admin@pos.com', '{php_bcrypt_hash}', 'admin', '1', '0', '2026-04-09 16:32:28', '1');
INSERT INTO `settings` (`key`, `value`, `updated_at`) VALUES
('store_name', 'عالم المنظفات', '2026-04-09 16:43:04'),
('tax_enabled', '0', '2026-04-09 16:42:53');
INSERT INTO `suppliers` (`id`, `name`, `phone`, `email`, `address`, `initial_balance`, `created_at`, `deleted_at`) VALUES
('2', 'مورد قديم', '01011112222', NULL, NULL, '0.00', '2026-07-01 10:00:00', NULL);
INSERT INTO `purchase_invoices` (`id`, `supplier_id`, `total`, `items_count`, `notes`, `created_at`, `branch_id`) VALUES
('1', '2', '190.00', '1', NULL, '2026-07-05 22:35:13', '1');
INSERT INTO `purchases` (`id`, `purchase_invoice_id`, `supplier_id`, `product_id`, `quantity`, `cost`, `total`, `notes`, `created_at`) VALUES
('1', '1', '2', '9', '2', '95.00', '190.00', NULL, '2026-07-05 22:35:13');
INSERT INTO `invoices` (`id`, `user_id`, `customer_id`, `subtotal`, `discount`, `tax`, `total`, `payment_method`, `amount_paid`, `change_due`, `amount_due`, `status`, `created_at`, `deleted_at`, `branch_id`) VALUES
('2', '1', NULL, '110.00', '0.00', '0.00', '110.00', 'cash', '110.00', '0.00', '0.00', 'completed', '2026-06-13 23:27:57', NULL, '1');
INSERT INTO `invoice_items` (`id`, `invoice_id`, `product_id`, `quantity`, `price`, `unit_cost`, `subtotal`) VALUES
('1', '2', '9', '1', '110.00', '95.00', '110.00');
INSERT INTO `audit_logs` (`id`, `user_id`, `action`, `entity_type`, `entity_id`, `old_value`, `new_value`, `ip_address`, `created_at`) VALUES
('1', '1', 'update_product', 'product', '9', NULL, '{{\"name\":\"فوج بخاخ\",\"price\":\"110.00\"}}', '127.0.0.1', '2026-06-10 22:19:19');
INSERT INTO `migrations` (`id`, `name`) VALUES ('1', 'legacy_001');
INSERT INTO `tokens` (`id`, `user_id`, `token`) VALUES ('1', '1', 'ignored_token');
INSERT INTO `permissions` (`id`, `name`) VALUES ('1', 'ignored.perm');
"#
    );

    let legacy_path = runtime_paths.backups_dir.join("legacy_mysql_backup.sql");
    std::fs::write(&legacy_path, &legacy_sql).expect("write legacy backup");

    let _safety = restore_backup_file(
        pool.clone(),
        None,
        runtime_paths.backups_dir.clone(),
        legacy_path,
    )
    .await
    .expect("legacy mysql restore should succeed");

    let store_name: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'store_name'")
            .fetch_one(&pool)
            .await
            .expect("store_name");
    assert_eq!(store_name, "عالم المنظفات");

    let weight_unit: String = sqlx::query_scalar("SELECT unit_type FROM products WHERE id = 10")
        .fetch_one(&pool)
        .await
        .expect("unit_type");
    assert_eq!(weight_unit, "weight");

    let extra_bc_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM product_barcodes WHERE product_id = 9")
            .fetch_one(&pool)
            .await
            .expect("count extra barcode");
    assert_eq!(extra_bc_count, 1);

    // Native PostgreSQL export & restore round-trip must succeed with zero COPY stdin errors.
    let (pg_name, pg_bytes) = create_backup_bytes(&pool, None, &runtime_paths.backups_dir)
        .await
        .expect("native pg backup");
    let pg_text = String::from_utf8(pg_bytes).expect("utf8 backup");
    assert!(!pg_text.contains("FROM stdin;"));
    let _safety2 = restore_backup_file(
        pool.clone(),
        None,
        runtime_paths.backups_dir.clone(),
        runtime_paths.backups_dir.join(pg_name),
    )
    .await
    .expect("native pg restore should succeed");

    let server_cfg = ServerConfig {
        csrf_secret: "beta4-e2e-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let state = AppState::with_runtime(pool.clone(), server_cfg, runtime_paths.clone(), None, None);
    let app = build_router(state.clone());

    // 1. Login with restored legacy PHP bcrypt user & verify transparent Argon2id upgrade.
    let (status, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, login_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": "legacy_admin@pos.com", "password": legacy_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "legacy bcrypt login: {login_body}");
    let cookie = merge_cookies(&cookie, &login_headers);

    let upgraded_hash: String =
        sqlx::query_scalar("SELECT password FROM users WHERE email = 'legacy_admin@pos.com'")
            .fetch_one(&pool)
            .await
            .expect("upgraded hash");
    assert!(
        upgraded_hash.starts_with("$argon2id$"),
        "expected transparent Argon2id upgrade, got {upgraded_hash}"
    );

    // 2. Stringified CRUD regression (Products + clear category, Expenses datetime-local,
    //    Users numeric is_active, Branches numeric is_active, Inventory add/subtract/set,
    //    Purchases string IDs, Sales string IDs).
    let (status, _, prod_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "منتج بصيغة نصوص",
            "price": "45.50",
            "cost": "30.00",
            "quantity": "10",
            "low_stock_threshold": "5",
            "units_per_box": "12",
            "category_id": "10",
            "sell_by_weight": 0,
            "unit_type": "piece",
            "barcode": "STR-CRUD-100",
            "additional_barcodes": [],
            "sizes": [],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "string product create: {prod_res}"
    );
    let str_prod_id = prod_res["data"]["id"].as_i64().expect("product id");
    assert_eq!(prod_res["data"]["category_id"], 10);
    assert_eq!(prod_res["data"]["units_per_box"], 12);

    let (status, _, upd_prod) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/products/{str_prod_id}"),
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "category_id": null, "units_per_box": "6" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "product clear category: {upd_prod}");
    assert!(upd_prod["data"]["category_id"].is_null());
    assert_eq!(upd_prod["data"]["units_per_box"], 6);

    let (status, _, inv_add) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/inventory/{str_prod_id}"),
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "type": "add", "quantity": "5" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "inventory add: {inv_add}");
    assert_eq!(inv_add["data"]["quantity"], 15.0);

    let (status, _, inv_sub) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/inventory/{str_prod_id}"),
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "type": "subtract", "quantity": "3" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "inventory subtract: {inv_sub}");
    assert_eq!(inv_sub["data"]["quantity"], 12.0);

    let (status, _, exp_cat) = send_json(
        &app,
        Method::POST,
        "/api/v1/expense-categories",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "name": "كهرباء" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{exp_cat}");
    let exp_cat_id = exp_cat["data"]["id"].as_i64().expect("exp_cat_id");

    let (status, _, exp_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/expenses",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "category_id": exp_cat_id.to_string(),
            "amount": "125.50",
            "expense_date": "2026-08-04T14:30",
            "notes": "فاتورة كهرباء",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "datetime-local expense: {exp_res}"
    );

    let (status, _, branch_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/branches",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "name": "فرع ثاني", "is_active": 1 })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "numeric bool branch: {branch_res}"
    );

    let (status, _, new_user) = send_json(
        &app,
        Method::POST,
        "/api/v1/users",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "كاشير جديد",
            "email": "cashier_num@pos.com",
            "password": "CashierPass!2026",
            "role": "cashier",
            "is_active": 1,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "numeric bool user create: {new_user}"
    );
    let new_user_id = new_user["data"]["id"].as_i64().expect("new_user_id");

    let (status, _, upd_user) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/users/{new_user_id}"),
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "is_active": 0 })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "numeric bool user update: {upd_user}"
    );
    assert_eq!(upd_user["data"]["is_active"], false);

    let (status, _, pur_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/purchases/bulk",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "supplier_id": "2",
            "payment_type": "cash",
            "items": [{
                "product_id": str_prod_id.to_string(),
                "quantity": "2",
                "cost": "28.00",
                "update_cost": true,
            }],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "string bulk purchase: {pur_res}"
    );

    let (status, _, sale_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": str_prod_id.to_string(), "quantity": "2" }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "string sale: {sale_res}");

    // 3. Admin Update Center: permanent active beta & stable channels + transition preview.
    let (status, _, upd_status) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/status",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{upd_status}");
    assert_eq!(upd_status["data"]["installed_channel"], "beta");
    let channels = upd_status["data"]["available_channels"]
        .as_array()
        .expect("available_channels");
    assert!(channels.iter().any(|c| c == "stable"));
    assert!(channels.iter().any(|c| c == "beta"));

    let (status, _, sw_stable) = send_json(
        &app,
        Method::POST,
        "/api/v1/updates/channel",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "channel": "stable" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sw_stable}");

    let (status, _, preview_stable) = send_json(
        &app,
        Method::POST,
        "/api/v1/updates/transition/preview",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview_stable}");
    assert_eq!(preview_stable["data"]["selected_channel"], "stable");
    assert_eq!(preview_stable["data"]["installed"]["channel"], "beta");
    assert!(preview_stable["data"]["message"].is_string());

    let (status, _, sw_beta) = send_json(
        &app,
        Method::POST,
        "/api/v1/updates/channel",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "channel": "beta" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sw_beta}");

    let (status, _, hc) = send_json(
        &app,
        Method::POST,
        "/api/v1/admin/updates/recovery/health-check",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hc}");
    assert_eq!(hc["data"]["healthy"], true);

    // 4. Error & Event Log: startup info + captured 4xx warning with `created_at` field.
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/products/9999999",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, logs_res) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/error-logs?level=all&limit=10",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{logs_res}");
    let entries = logs_res["data"].as_array().expect("log entries");
    assert!(!entries.is_empty(), "expected startup & warning logs");
    assert!(entries[0]["created_at"].is_string());
    assert!(entries
        .iter()
        .any(|e| e["source"] == "server" && e["level"] == "info"));
    assert!(entries
        .iter()
        .any(|e| e["source"] == "server" && e["level"] == "warning"));

    cleanup_beta_tables(&pool).await;
    let _ = sqlx::query("DELETE FROM branches WHERE id > 1")
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM settings WHERE key IN ('store_name', 'update_channel')")
        .execute(&pool)
        .await;
    let _ = std::fs::remove_dir_all(&temp_root);
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}

#[tokio::test]
async fn beta5_inventory_pagination_sync_persistence_and_printers_e2e() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect db");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("advisory lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_beta_tables(&pool).await;

    let temp_root = std::env::temp_dir().join(format!("pos_beta5_e2e_{}", generate_random_hex(6)));
    let runtime_paths = RuntimePaths::from_roots(temp_root.join("cfg"), temp_root.join("data"));
    runtime_paths.ensure_dirs().expect("ensure dirs");

    let admin_email = "beta5_admin@pos.com";
    let admin_pw = "Beta5Admin!2026";
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير بيتا 5', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(admin_email)
    .bind(hash_password(admin_pw).expect("hash admin"))
    .execute(&pool)
    .await
    .expect("insert admin");

    // Server instance 1 using persistent device secret.
    let cfg1 = ServerConfig::from_runtime(&runtime_paths.config_dir);
    let state1 = AppState::with_runtime(pool.clone(), cfg1, runtime_paths.clone(), None, None);
    let app1 = build_router(state1);

    let (status, csrf_headers, csrf_body) =
        send_json(&app1, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, _) = send_json(
        &app1,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": admin_email, "password": admin_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = merge_cookies(&cookie, &login_headers);

    // Seed 5 products spanning negative (oversold/legacy), zero, low, and healthy stock.
    for (name, bc, qty, thr) in [
        ("سالب", "B5-1", 0.0, 5.0),
        ("نافد", "B5-2", 0.0, 5.0),
        ("منخفض", "B5-3", 2.0, 5.0),
        ("جيد 1", "B5-4", 15.0, 5.0),
        ("جيد 2", "B5-5", 30.0, 5.0),
    ] {
        let (st, _, body) = send_json(
            &app1,
            Method::POST,
            "/api/v1/products",
            Some(&cookie),
            Some(&xsrf),
            Some(json!({
                "name": name,
                "barcode": bc,
                "price": 10.0,
                "cost": 5.0,
                "quantity": qty,
                "low_stock_threshold": thr,
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "{body}");
    }
    sqlx::query("UPDATE products SET quantity = -2 WHERE barcode = 'B5-1'")
        .execute(&pool)
        .await
        .expect("simulate negative legacy stock");

    // 1. Inventory pagination, filters, sorting, and branch-wide summary.
    let (st, _, p1) = send_json(
        &app1,
        Method::GET,
        "/api/v1/inventory?page=1&limit=2&stock_status=all&sort=qty_asc",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{p1}");
    assert_eq!(p1["data"].as_array().expect("rows").len(), 2);
    assert_eq!(p1["pagination"]["total"], 5);
    assert_eq!(p1["pagination"]["last_page"], 3);
    assert_eq!(p1["summary"]["total_products"], 5);
    assert_eq!(p1["summary"]["low_stock_count"], 3);
    assert_eq!(p1["summary"]["out_of_stock_count"], 2);
    assert_eq!(p1["summary"]["negative_stock_count"], 1);
    assert_eq!(p1["data"][0]["barcode"], "B5-1");

    let (st, _, low_res) = send_json(
        &app1,
        Method::GET,
        "/api/v1/inventory?page=1&limit=10&stock_status=low",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(low_res["pagination"]["total"], 3);

    let (st, _, healthy_res) = send_json(
        &app1,
        Method::GET,
        "/api/v1/inventory?page=1&limit=10&stock_status=healthy",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(healthy_res["pagination"]["total"], 2);

    // 2. Catalog sync checkpoint survives server restart with persistent device secret (NO 422!).
    let (st, _, snap1) = send_json(
        &app1,
        Method::GET,
        "/api/v1/products/sync?limit=50",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let checkpoint = snap1["pagination"]["next_checkpoint"]
        .as_str()
        .expect("checkpoint")
        .to_string();

    // Restart server instance 2 pointing at same config_dir.
    let cfg2 = ServerConfig::from_runtime(&runtime_paths.config_dir);
    let state2 = AppState::with_runtime(pool.clone(), cfg2, runtime_paths.clone(), None, None);
    let app2 = build_router(state2);

    let (st, _, delta_after_restart) = send_json(
        &app2,
        Method::GET,
        &format!("/api/v1/products/sync?limit=50&checkpoint={checkpoint}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "checkpoint MUST remain valid after restart: {delta_after_restart}"
    );
    assert_eq!(delta_after_restart["pagination"]["mode"], "delta");

    // 3. Simulate DB restore shrinking product_catalog_changes -> graceful snapshot reset (200 OK).
    sqlx::query("DELETE FROM product_catalog_changes")
        .execute(&pool)
        .await
        .expect("clear catalog changes");
    let (st, _, post_restore) = send_json(
        &app2,
        Method::GET,
        &format!("/api/v1/products/sync?limit=50&checkpoint={checkpoint}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        st,
        StatusCode::OK,
        "post-restore checkpoint must recover with HTTP 200: {post_restore}"
    );
    assert_eq!(post_restore["pagination"]["mode"], "snapshot");
    assert_eq!(post_restore["pagination"]["reset"], true);

    // 4. Built-in native printer API responds cleanly.
    let (st, _, printers_res) = send_json(
        &app2,
        Method::GET,
        "/api/v1/printers",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{printers_res}");
    assert_eq!(printers_res["data"]["engine"], "pos-native-print");

    cleanup_beta_tables(&pool).await;
    let _ = std::fs::remove_dir_all(&temp_root);
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}

#[tokio::test]
async fn legacy_mysql_restore_resets_catalog_epoch_and_allows_desktop_and_lan_sales() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect db");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("advisory lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_beta_tables(&pool).await;

    let temp_root = std::env::temp_dir().join(format!("pos_beta6_e2e_{}", generate_random_hex(6)));
    let runtime_paths = RuntimePaths::from_roots(temp_root.join("cfg"), temp_root.join("data"));
    runtime_paths.ensure_dirs().expect("ensure dirs");

    let admin_pw = "Beta6Admin!2026";
    let admin_hash = bcrypt::hash(admin_pw, 4).expect("bcrypt hash");
    let php_hash = if let Some(rest) = admin_hash.strip_prefix("$2b$") {
        format!("$2y${rest}")
    } else {
        admin_hash
    };

    let server_cfg = ServerConfig {
        csrf_secret: "beta6-e2e-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let state = AppState::with_runtime(pool.clone(), server_cfg, runtime_paths.clone(), None, None);
    let app = build_router(state.clone());

    // Seed initial admin + product #1 and capture a delta checkpoint before restore.
    sqlx::query(
        "INSERT INTO users (id, name, email, password, role, branch_id, is_active, force_password_change)
         VALUES (1, 'مدير', 'admin_b6@pos.com', $1, 'admin', 1, TRUE, FALSE)",
    )
    .bind(pos_core::hash_password(admin_pw).expect("argon2"))
    .execute(&pool)
    .await
    .expect("seed admin");

    let (status, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, login_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": "admin_b6@pos.com", "password": admin_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login_body}");
    let cookie = merge_cookies(&cookie, &login_headers);

    let (st, _, p1) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "منتج قديم قبل الاستعادة",
            "barcode": "PRE-RESTORE-1",
            "price": 10.0,
            "cost": 5.0,
            "quantity": 10.0,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{p1}");

    let (st, _, pre_sync) = send_json(
        &app,
        Method::GET,
        "/api/v1/products/sync?limit=50",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{pre_sync}");
    let old_checkpoint = pre_sync["pagination"]["next_checkpoint"]
        .as_str()
        .expect("old checkpoint")
        .to_string();
    let old_epoch = pre_sync["catalog_epoch"]
        .as_str()
        .expect("old epoch")
        .to_string();

    // Restore a legacy MySQL backup whose products start at ID 9 (NO product ID 1!).
    let legacy_sql = format!(
        r#"-- POS Database Backup
SET FOREIGN_KEY_CHECKS=0;
CREATE TABLE `branches` (`id` int(11) NOT NULL) ENGINE=InnoDB;
INSERT INTO `branches` (`id`, `name`, `address`, `phone`, `is_active`, `created_at`) VALUES
('1', 'الفرع الرئيسي', NULL, NULL, '1', '2026-05-20 21:58:08');
INSERT INTO `categories` (`id`, `name`, `created_at`) VALUES
('9', 'منظفات', '2026-04-09 16:35:00');
INSERT INTO `products` (`id`, `name`, `barcode`, `box_barcode`, `price`, `cost`, `quantity`, `sell_by_weight`, `low_stock_threshold`, `units_per_box`, `category_id`, `created_at`, `updated_at`, `deleted_at`) VALUES
('9', 'فوج بخاخ مستورد', '6224009160037', NULL, '110.00', '95.00', '5', '0', '2', '1', '9', '2026-04-09 16:35:36', '2026-06-11 22:45:58', NULL),
('12', 'فريدا معطر جو مستورد', '6223006131903', NULL, '60.00', '45.00', '4', '0', '2', '1', '9', '2026-04-09 16:58:07', '2026-07-27 22:41:22', NULL);
INSERT INTO `users` (`id`, `name`, `email`, `password`, `role`, `is_active`, `force_password_change`, `created_at`, `branch_id`) VALUES
('1', 'الحاج جمال', 'legacy_b6@pos.com', '{php_hash}', 'admin', '1', '0', '2026-04-09 16:32:28', '1');
"#
    );
    let legacy_path = runtime_paths.backups_dir.join("legacy_b6.sql");
    std::fs::write(&legacy_path, &legacy_sql).expect("write legacy sql");
    let _safety = restore_backup_file(
        pool.clone(),
        None,
        runtime_paths.backups_dir.clone(),
        legacy_path,
    )
    .await
    .expect("restore legacy b6");

    // Re-login with restored legacy user (cookie auth as used by Mobile/LAN).
    let (st, csrf_headers2, csrf_body2) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    let xsrf2 = csrf_body2["data"]["csrf_token"]
        .as_str()
        .expect("csrf2")
        .to_string();
    let cookie2 = merge_cookies("", &csrf_headers2);
    let (st, login_headers2, login_body2) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie2),
        Some(&xsrf2),
        Some(json!({ "email": "legacy_b6@pos.com", "password": admin_pw })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{login_body2}");
    let cookie2 = merge_cookies(&cookie2, &login_headers2);

    // Syncing with the pre-restore checkpoint MUST reset to snapshot with new catalog_epoch.
    let (st, _, post_sync) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/sync?limit=50&checkpoint={old_checkpoint}"),
        Some(&cookie2),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{post_sync}");
    assert_eq!(post_sync["pagination"]["mode"], "snapshot");
    assert_eq!(post_sync["pagination"]["reset"], true);
    let new_epoch = post_sync["catalog_epoch"]
        .as_str()
        .expect("new epoch")
        .to_string();
    assert_ne!(new_epoch, old_epoch, "catalog_epoch must rotate on restore");

    let synced_ids: Vec<i64> = post_sync["data"]
        .as_array()
        .expect("synced data")
        .iter()
        .filter_map(|p| p["id"].as_i64())
        .collect();
    assert!(synced_ids.contains(&9), "restored product 9 must appear");
    assert!(
        !synced_ids.contains(&1),
        "deleted/missing product 1 must not appear"
    );

    // Create a brand new product and sell BOTH imported product #9 and the new product.
    let (st, _, new_prod) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie2),
        Some(&xsrf2),
        Some(json!({
            "name": "منتج جديد بعد الاستعادة",
            "barcode": "POST-RESTORE-NEW",
            "price": 30.0,
            "cost": 20.0,
            "quantity": 6.0,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{new_prod}");
    let new_prod_id = new_prod["data"]["id"].as_i64().expect("new prod id");

    let (st, _, sale_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie2),
        Some(&xsrf2),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "amount_paid": 140.0,
            "items": [
                { "product_id": 9, "quantity": 1, "price": 110.0 },
                { "product_id": new_prod_id, "quantity": 1, "price": 30.0 },
            ],
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "sale must succeed: {sale_res}");

    let qty9: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = 9")
        .fetch_one(&pool)
        .await
        .expect("qty 9");
    assert_eq!(qty9, Decimal::from(4));

    // Selling nonexistent product ID 1 must return structured diagnostic error & log warning.
    let (st, _, miss_res) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie2),
        Some(&xsrf2),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "amount_paid": 10.0,
            "items": [{ "product_id": 1, "quantity": 1, "price": 10.0 }],
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{miss_res}");
    assert_eq!(miss_res["errors"]["missing_product_id"], 1);

    // Branches endpoint returns summary + pagination parity (pages == last_page).
    let (st, _, branches_res) = send_json(
        &app,
        Method::GET,
        "/api/v1/branches?page=1&limit=10&search=%D8%A7%D9%84%D8%B1%D8%A6%D9%8A%D8%B3%D9%8A",
        Some(&cookie2),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{branches_res}");
    assert_eq!(branches_res["summary"]["total"], 1);
    assert_eq!(branches_res["summary"]["active"], 1);
    assert_eq!(
        branches_res["pagination"]["pages"],
        branches_res["pagination"]["last_page"]
    );
    assert_eq!(branches_res["data"][0]["users_count"], 1);
    assert_eq!(branches_res["data"][0]["products_count"], 3);

    cleanup_beta_tables(&pool).await;
    let _ = std::fs::remove_dir_all(&temp_root);
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
