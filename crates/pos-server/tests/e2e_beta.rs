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
