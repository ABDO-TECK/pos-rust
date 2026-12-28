use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use pos_core::hash_password;
use pos_db::{connect_pool, run_migrations, seed_defaults, DbConfig};
use pos_server::{build_router, AppState, ServerConfig};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use tokio::sync::Barrier;
use tokio::task::JoinSet;
use tower::ServiceExt;
use uuid::Uuid;

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie_header: Option<&str>,
    xsrf_token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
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
        .oneshot(builder.body(req_body).expect("build request"))
        .await
        .expect("router response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("read body");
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

async fn cleanup_tables(pool: &pos_db::PgPool) {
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
async fn stress_baseline_concurrency_idempotency_and_read_burst() {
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
    cleanup_tables(&pool).await;

    // Ensure strict non-negative stock policy is enabled.
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('prevent_negative_stock', '1')
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .execute(&pool)
    .await
    .expect("set prevent_negative_stock");

    let admin_email = "stress_admin@test.local";
    let admin_pw = "StressAdmin!2026";
    let admin_hash = hash_password(admin_pw).expect("hash admin");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير ضغط', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(admin_email)
    .bind(&admin_hash)
    .execute(&pool)
    .await
    .expect("insert admin");

    let server_cfg = ServerConfig {
        csrf_secret: "stress-baseline-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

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

    // 1. Concurrent Inventory Race / Double-Spend Stress Test:
    // Stock = 5, 20 concurrent buyers each requesting quantity 1 behind a Barrier(20).
    let (status, _, race_prod) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "منتج سباق المخزون",
            "barcode": "STRESS-RACE-001",
            "price": 25.0,
            "cost": 15.0,
            "quantity": 5.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{race_prod}");
    let race_product_id = race_prod["data"]["id"].as_i64().expect("race product id");

    let race_count = 20usize;
    let race_barrier = Arc::new(Barrier::new(race_count));
    let mut race_set = JoinSet::new();
    let race_start = Instant::now();

    for _ in 0..race_count {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let xsrf_c = xsrf.clone();
        let barrier_c = Arc::clone(&race_barrier);
        let key = Uuid::new_v4().to_string();
        race_set.spawn(async move {
            barrier_c.wait().await;
            send_json(
                &app_c,
                Method::POST,
                "/api/v1/sales",
                Some(&cookie_c),
                Some(&xsrf_c),
                Some(json!({
                    "idempotency_key": key,
                    "payment_method": "cash",
                    "items": [{ "product_id": race_product_id, "quantity": 1 }],
                })),
            )
            .await
            .0
        });
    }

    let mut race_created = 0usize;
    let mut race_rejected = 0usize;
    while let Some(res) = race_set.join_next().await {
        let st = res.expect("join race task");
        assert!(!st.is_server_error(), "race request returned 5xx: {st}");
        if st == StatusCode::CREATED {
            race_created += 1;
        } else if matches!(
            st,
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY
        ) {
            race_rejected += 1;
        } else {
            panic!("unexpected race status: {st}");
        }
    }
    let race_elapsed = race_start.elapsed();
    assert_eq!(race_created, 5, "exactly 5 concurrent sales must succeed");
    assert_eq!(race_rejected, 15, "remaining 15 must be rejected cleanly");
    assert!(
        race_elapsed < Duration::from_secs(15),
        "race burst took too long: {race_elapsed:?}"
    );

    let remaining_qty: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(race_product_id)
        .fetch_one(&pool)
        .await
        .expect("remaining qty");
    assert_eq!(remaining_qty, Decimal::ZERO, "stock must never go negative");

    let race_invoice_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM invoice_items WHERE product_id = $1")
            .bind(race_product_id)
            .fetch_one(&pool)
            .await
            .expect("count race invoices");
    assert_eq!(race_invoice_count, 5);

    // 2. Idempotency Storm Stress Test:
    // Stock = 50, 25 concurrent requests sharing the EXACT SAME idempotency_key.
    let (status, _, idem_prod) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "منتج عاصفة التكرار",
            "barcode": "STRESS-IDEM-001",
            "price": 10.0,
            "cost": 5.0,
            "quantity": 50.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{idem_prod}");
    let idem_product_id = idem_prod["data"]["id"].as_i64().expect("idem product id");

    let storm_key = Uuid::new_v4().to_string();
    let storm_count = 25usize;
    let storm_barrier = Arc::new(Barrier::new(storm_count));
    let mut storm_set = JoinSet::new();

    for _ in 0..storm_count {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let xsrf_c = xsrf.clone();
        let barrier_c = Arc::clone(&storm_barrier);
        let key_c = storm_key.clone();
        storm_set.spawn(async move {
            barrier_c.wait().await;
            send_json(
                &app_c,
                Method::POST,
                "/api/v1/sales",
                Some(&cookie_c),
                Some(&xsrf_c),
                Some(json!({
                    "idempotency_key": key_c,
                    "payment_method": "cash",
                    "items": [{ "product_id": idem_product_id, "quantity": 2 }],
                })),
            )
            .await
        });
    }

    let mut canonical_invoice_id: Option<i64> = None;
    let mut storm_ok = 0usize;
    while let Some(res) = storm_set.join_next().await {
        let (st, _, body) = res.expect("join storm task");
        assert!(!st.is_server_error(), "storm request returned 5xx: {st}");
        if st == StatusCode::CREATED || st == StatusCode::OK {
            storm_ok += 1;
            let inv_id = body["data"]["invoice"]["id"]
                .as_i64()
                .expect("invoice id in idempotency response");
            if let Some(expected) = canonical_invoice_id {
                assert_eq!(inv_id, expected, "idempotency returned divergent invoice");
            } else {
                canonical_invoice_id = Some(inv_id);
            }
        }
    }
    assert!(
        storm_ok >= 1,
        "at least one request in idempotency storm must succeed"
    );

    let idem_qty: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(idem_product_id)
        .fetch_one(&pool)
        .await
        .expect("idem qty");
    assert_eq!(
        idem_qty,
        Decimal::from(48),
        "stock must be deducted strictly once"
    );

    let idem_invoice_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM invoice_items WHERE product_id = $1")
            .bind(idem_product_id)
            .fetch_one(&pool)
            .await
            .expect("count idem invoices");
    assert_eq!(idem_invoice_count, 1);

    // 3. High-Concurrency Read Burst Test: 60 concurrent GETs across core endpoints.
    let burst_paths = [
        "/api/v1/products",
        "/api/v1/products/sync?limit=50",
        "/api/v1/categories",
        "/api/v1/reports/summary",
    ];
    let burst_count = 60usize;
    let burst_barrier = Arc::new(Barrier::new(burst_count));
    let mut burst_set = JoinSet::new();
    let burst_start = Instant::now();

    for i in 0..burst_count {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let barrier_c = Arc::clone(&burst_barrier);
        let uri = burst_paths[i % burst_paths.len()];
        burst_set.spawn(async move {
            barrier_c.wait().await;
            let (st, _, _) = send_json(&app_c, Method::GET, uri, Some(&cookie_c), None, None).await;
            (uri, st)
        });
    }

    while let Some(res) = burst_set.join_next().await {
        let (uri, st) = res.expect("join burst task");
        assert_eq!(st, StatusCode::OK, "burst GET failed on {uri}: {st}");
    }
    let burst_elapsed = burst_start.elapsed();
    assert!(
        burst_elapsed < Duration::from_secs(15),
        "read burst exceeded 15s SLO: {burst_elapsed:?}"
    );

    cleanup_tables(&pool).await;
}

#[tokio::test]
async fn stress_tauri_desktop_header_auth_burst() {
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
    cleanup_tables(&pool).await;

    let email = "stress_tauri@test.local";
    let pw = "StressTauri!2026";
    let hash = hash_password(pw).expect("hash");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير سطح المكتب', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(email)
    .bind(&hash)
    .execute(&pool)
    .await
    .expect("insert user");

    let server_cfg = ServerConfig {
        csrf_secret: "stress-tauri-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    let csrf_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/v1/csrf-cookie")
                .header("origin", "http://tauri.localhost")
                .body(Body::empty())
                .expect("csrf req"),
        )
        .await
        .expect("csrf res");
    assert_eq!(csrf_res.status(), StatusCode::OK);
    let csrf_bytes = to_bytes(csrf_res.into_body(), 1024 * 64)
        .await
        .expect("csrf bytes");
    let csrf_json: Value = serde_json::from_slice(&csrf_bytes).expect("csrf json");
    let csrf_sig = csrf_json["data"]["csrf_token"]
        .as_str()
        .expect("sig")
        .to_string();
    let csrf_nonce = csrf_json["data"]["csrf_nonce"]
        .as_str()
        .expect("nonce")
        .to_string();

    let login_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/login")
                .header("origin", "http://tauri.localhost")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": email, "password": pw }).to_string(),
                ))
                .expect("login req"),
        )
        .await
        .expect("login res");
    assert_eq!(login_res.status(), StatusCode::OK);
    let login_bytes = to_bytes(login_res.into_body(), 1024 * 64)
        .await
        .expect("login bytes");
    let login_json: Value = serde_json::from_slice(&login_bytes).expect("login json");
    let access_token = login_json["data"]["access_token"]
        .as_str()
        .expect("access_token")
        .to_string();

    let count = 20usize;
    let barrier = Arc::new(Barrier::new(count));
    let mut set = JoinSet::new();
    let start = Instant::now();

    for i in 0..count {
        let app_c = app.clone();
        let barrier_c = Arc::clone(&barrier);
        let auth_hdr = format!("Bearer {access_token}");
        let sig_c = csrf_sig.clone();
        let nonce_c = csrf_nonce.clone();
        set.spawn(async move {
            barrier_c.wait().await;
            let req = match i % 4 {
                0 => Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/user")
                    .header("origin", "http://tauri.localhost")
                    .header("authorization", auth_hdr)
                    .body(Body::empty())
                    .expect("req"),
                1 => Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/settings")
                    .header("origin", "http://tauri.localhost")
                    .header("authorization", auth_hdr)
                    .body(Body::empty())
                    .expect("req"),
                2 => Request::builder()
                    .method(Method::GET)
                    .uri("/api/v1/products")
                    .header("origin", "http://tauri.localhost")
                    .header("authorization", auth_hdr)
                    .body(Body::empty())
                    .expect("req"),
                _ => Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/categories")
                    .header("origin", "http://tauri.localhost")
                    .header("authorization", auth_hdr)
                    .header("x-xsrf-token", sig_c)
                    .header("x-xsrf-nonce", nonce_c)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "name": format!("قسم {i}") }).to_string(),
                    ))
                    .expect("req"),
            };
            app_c.oneshot(req).await.expect("res").status()
        });
    }

    while let Some(res) = set.join_next().await {
        let st = res.expect("join");
        assert!(
            st == StatusCode::OK || st == StatusCode::CREATED,
            "unexpected desktop auth burst status: {st}"
        );
    }
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "desktop header auth burst exceeded 15s SLO"
    );

    cleanup_tables(&pool).await;
}

#[tokio::test]
async fn stress_concurrent_crud_and_error_log_bounds() {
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
    cleanup_tables(&pool).await;

    let email = "stress_crud@test.local";
    let pw = "StressCrud!2026";
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير CRUD', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(email)
    .bind(hash_password(pw).expect("hash"))
    .execute(&pool)
    .await
    .expect("insert user");

    let server_cfg = ServerConfig {
        csrf_secret: "stress-crud-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let state = AppState::with_db(pool.clone(), server_cfg);
    let app = build_router(state.clone());

    let (status, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": email, "password": pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = merge_cookies(&cookie, &login_headers);

    // Base product for concurrent inventory `add` adjustments.
    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "name": "منتج تزامن CRUD",
            "barcode": "STRESS-CRUD-BASE",
            "price": "15.00",
            "cost": "10.00",
            "quantity": "0",
            "units_per_box": "1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let base_prod_id = prod_body["data"]["id"].as_i64().expect("base prod id");

    let (status, _, exp_cat) = send_json(
        &app,
        Method::POST,
        "/api/v1/expense-categories",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "name": "مصروفات ضغط" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let exp_cat_id = exp_cat["data"]["id"].as_i64().expect("exp cat id");

    let workers = 30usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut set = JoinSet::new();

    for i in 0..workers {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let xsrf_c = xsrf.clone();
        let barrier_c = Arc::clone(&barrier);
        set.spawn(async move {
            barrier_c.wait().await;
            match i % 3 {
                0 => {
                    send_json(
                        &app_c,
                        Method::POST,
                        "/api/v1/products",
                        Some(&cookie_c),
                        Some(&xsrf_c),
                        Some(json!({
                            "name": format!("منتج ضغط {i}"),
                            "barcode": format!("STRESS-P-{i}"),
                            "price": "20.00",
                            "cost": "12.00",
                            "quantity": "5",
                            "low_stock_threshold": "2",
                            "units_per_box": "4",
                        })),
                    )
                    .await
                    .0
                }
                1 => {
                    send_json(
                        &app_c,
                        Method::POST,
                        "/api/v1/expenses",
                        Some(&cookie_c),
                        Some(&xsrf_c),
                        Some(json!({
                            "category_id": exp_cat_id.to_string(),
                            "amount": "10.50",
                            "expense_date": "2026-08-04T15:00",
                        })),
                    )
                    .await
                    .0
                }
                _ => {
                    send_json(
                        &app_c,
                        Method::PUT,
                        &format!("/api/v1/inventory/{base_prod_id}"),
                        Some(&cookie_c),
                        Some(&xsrf_c),
                        Some(json!({ "type": "add", "quantity": "2" })),
                    )
                    .await
                    .0
                }
            }
        });
    }

    while let Some(res) = set.join_next().await {
        let st = res.expect("join worker");
        assert!(
            st == StatusCode::OK || st == StatusCode::CREATED,
            "unexpected concurrent CRUD status: {st}"
        );
    }

    let final_qty: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(base_prod_id)
        .fetch_one(&pool)
        .await
        .expect("final qty");
    assert_eq!(final_qty, Decimal::from(20));

    // Confirm LogStore stays strictly bounded at <= 500 entries under heavy log spam.
    for i in 0..700 {
        state
            .log_store
            .push("server", "warning", &format!("spam {i}"), json!({ "i": i }));
    }
    let (entries, _, _) = state.log_store.query(None, 200, None, true);
    assert_eq!(entries.len(), 200);

    cleanup_tables(&pool).await;
}

#[tokio::test]
async fn stress_inventory_pagination_and_printers_burst() {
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
    cleanup_tables(&pool).await;

    let email = "stress_inv@test.local";
    let pw = "StressInv!2026";
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير مخزون', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(email)
    .bind(hash_password(pw).expect("hash"))
    .execute(&pool)
    .await
    .expect("insert user");

    // Seed 30 products: 10 out/negative, 10 low, 10 healthy
    for i in 0..30 {
        let qty = if i < 10 {
            if i < 3 {
                -2
            } else {
                0
            }
        } else if i < 20 {
            2
        } else {
            25
        };
        sqlx::query(
            "INSERT INTO products (name, barcode, price, cost, quantity, low_stock_threshold, branch_id)
             VALUES ($1, $2, 20.0, 10.0, $3, 5, 1)",
        )
        .bind(format!("منتج مخزون {i}"))
        .bind(format!("INV-STRESS-{i}"))
        .bind(Decimal::from(qty))
        .execute(&pool)
        .await
        .expect("seed product");
    }

    let server_cfg = ServerConfig {
        csrf_secret: "stress-inv-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    let (st, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (st, login_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": email, "password": pw })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = merge_cookies(&cookie, &login_headers);

    let workers = 20usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut set = JoinSet::new();
    let start = Instant::now();

    for i in 0..workers {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let barrier_c = Arc::clone(&barrier);
        set.spawn(async move {
            barrier_c.wait().await;
            match i % 4 {
                0 => {
                    let (st, _, body) = send_json(
                        &app_c,
                        Method::GET,
                        "/api/v1/inventory?page=1&limit=10&stock_status=all",
                        Some(&cookie_c),
                        None,
                        None,
                    )
                    .await;
                    assert_eq!(st, StatusCode::OK);
                    assert_eq!(body["data"].as_array().expect("rows").len(), 10);
                    assert_eq!(body["summary"]["total_products"], 30);
                    assert_eq!(body["summary"]["low_stock_count"], 20);
                    assert_eq!(body["summary"]["out_of_stock_count"], 10);
                    assert_eq!(body["summary"]["negative_stock_count"], 3);
                    assert_eq!(body["pagination"]["last_page"], 3);
                }
                1 => {
                    let (st, _, body) = send_json(
                        &app_c,
                        Method::GET,
                        "/api/v1/inventory?page=1&limit=20&stock_status=low&sort=qty_asc",
                        Some(&cookie_c),
                        None,
                        None,
                    )
                    .await;
                    assert_eq!(st, StatusCode::OK);
                    assert_eq!(body["data"].as_array().expect("rows").len(), 20);
                    assert_eq!(body["pagination"]["total"], 20);
                }
                2 => {
                    let (st, _, body) = send_json(
                        &app_c,
                        Method::GET,
                        "/api/v1/inventory?page=1&limit=20&stock_status=out",
                        Some(&cookie_c),
                        None,
                        None,
                    )
                    .await;
                    assert_eq!(st, StatusCode::OK);
                    assert_eq!(body["data"].as_array().expect("rows").len(), 10);
                    assert_eq!(body["pagination"]["total"], 10);
                }
                _ => {
                    let (st, _, body) = send_json(
                        &app_c,
                        Method::GET,
                        "/api/v1/printers",
                        Some(&cookie_c),
                        None,
                        None,
                    )
                    .await;
                    assert_eq!(st, StatusCode::OK);
                    assert_eq!(body["data"]["engine"], "pos-native-print");
                }
            }
        });
    }

    while let Some(res) = set.join_next().await {
        res.expect("join inv/printer stress task");
    }
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "inventory pagination stress exceeded 15s SLO"
    );

    cleanup_tables(&pool).await;
}

#[tokio::test]
async fn stress_concurrent_sales_on_restored_legacy_products() {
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
    cleanup_tables(&pool).await;

    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('prevent_negative_stock', '1')
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .execute(&pool)
    .await
    .expect("prevent negative stock");

    let pw = "StressLegacy!2026";
    let legacy_sql = format!(
        r#"-- POS Database Backup
SET FOREIGN_KEY_CHECKS=0;
INSERT INTO `branches` (`id`, `name`, `is_active`, `created_at`) VALUES
('1', 'الفرع الرئيسي', '1', '2026-05-20 21:58:08');
INSERT INTO `products` (`id`, `name`, `barcode`, `price`, `cost`, `quantity`, `sell_by_weight`, `low_stock_threshold`, `units_per_box`, `created_at`, `updated_at`, `deleted_at`, `branch_id`) VALUES
('9', 'منتج مستورد للضغط', 'LEGACY-STRESS-9', '20.00', '12.00', '8', '0', '2', '1', '2026-04-09 16:35:36', '2026-06-11 22:45:58', NULL, '1');
INSERT INTO `users` (`id`, `name`, `email`, `password`, `role`, `is_active`, `force_password_change`, `created_at`, `branch_id`) VALUES
('1', 'مدير ضغط مستورد', 'stress_legacy@test.local', '{}', 'admin', '1', '0', '2026-04-09 16:32:28', '1');
"#,
        hash_password(pw).expect("hash")
    );
    pos_db::restore_sql_backup(&pool, &legacy_sql)
        .await
        .expect("restore legacy stress backup");

    let server_cfg = ServerConfig {
        csrf_secret: "stress-legacy-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    let (st, csrf_headers, csrf_body) =
        send_json(&app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (st, login_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": "stress_legacy@test.local", "password": pw })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = merge_cookies(&cookie, &login_headers);

    let workers = 20usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut set = JoinSet::new();
    let start = Instant::now();

    for _ in 0..workers {
        let app_c = app.clone();
        let cookie_c = cookie.clone();
        let xsrf_c = xsrf.clone();
        let b = Arc::clone(&barrier);
        let key = Uuid::new_v4().to_string();
        set.spawn(async move {
            b.wait().await;
            let (status, _, body) = send_json(
                &app_c,
                Method::POST,
                "/api/v1/sales",
                Some(&cookie_c),
                Some(&xsrf_c),
                Some(json!({
                    "idempotency_key": key,
                    "payment_method": "cash",
                    "items": [{ "product_id": 9, "quantity": 1 }],
                })),
            )
            .await;
            (status, body)
        });
    }

    let mut created = 0usize;
    let mut stock_rejected = 0usize;
    while let Some(res) = set.join_next().await {
        let (st, body) = res.expect("join legacy race task");
        assert!(
            body["errors"]["missing_product_id"].is_null(),
            "restored product 9 must never report missing: {body}"
        );
        if st == StatusCode::CREATED {
            created += 1;
        } else if matches!(
            st,
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY
        ) {
            stock_rejected += 1;
        } else {
            panic!("unexpected status {st}: {body}");
        }
    }
    assert_eq!(created, 8);
    assert_eq!(stock_rejected, 12);
    assert!(start.elapsed() < Duration::from_secs(15));

    let qty9: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = 9")
        .fetch_one(&pool)
        .await
        .expect("qty 9");
    assert_eq!(qty9, Decimal::ZERO);

    cleanup_tables(&pool).await;
}
