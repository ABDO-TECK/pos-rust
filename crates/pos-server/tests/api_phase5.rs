use axum::body::{to_bytes, Body};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use pos_db::{
    connect_pool, ensure_initial_admin, ensure_maintenance_jobs, process_all_pending,
    run_migrations, seed_defaults, DbConfig, PgPool,
};
use pos_server::{build_router, AppState, ServerConfig};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

async fn send_json(
    app: &Router,
    method: Method,
    uri: &str,
    cookie_header: Option<&str>,
    csrf_header: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(cookie) = cookie_header {
        builder = builder.header(COOKIE, cookie);
    }
    if let Some(csrf) = csrf_header {
        builder = builder.header("x-xsrf-token", csrf);
    }
    let req_body = match body {
        Some(val) => {
            builder = builder.header("content-type", "application/json");
            Body::from(val.to_string())
        }
        None => Body::empty(),
    };
    let req = builder.body(req_body).expect("build request");
    let resp = app.clone().oneshot(req).await.expect("router response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

fn extract_set_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for raw in headers.get_all(SET_COOKIE) {
        let Ok(s) = raw.to_str() else { continue };
        if let Some(rest) = s.strip_prefix(&prefix) {
            let val = rest.split(';').next().unwrap_or("");
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

async fn fetch_csrf(app: &Router) -> (String, String) {
    let (status, headers, body) =
        send_json(app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let nonce = extract_set_cookie_value(&headers, "XSRF-TOKEN").expect("xsrf cookie");
    let sig = body["data"]["csrf_token"]
        .as_str()
        .expect("csrf_token")
        .to_string();
    (nonce, sig)
}

async fn login_and_change_if_needed(
    app: &Router,
    email: &str,
    initial_password: &str,
    final_password: &str,
    force_change: bool,
) -> (String, String) {
    let (xsrf_nonce, xsrf_sig) = fetch_csrf(app).await;
    let init_cookie = format!("XSRF-TOKEN={xsrf_nonce}");
    let (status, headers, body) = send_json(
        app,
        Method::POST,
        "/api/v1/login",
        Some(&init_cookie),
        Some(&xsrf_sig),
        Some(json!({ "email": email, "password": initial_password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login failed: {body}");
    let token = extract_set_cookie_value(&headers, "pos_token").expect("pos_token");
    let cookie = format!("XSRF-TOKEN={xsrf_nonce}; pos_token={token}");

    if !force_change {
        return (cookie, xsrf_sig);
    }

    let user_id = body["data"]["user"]["id"].as_i64().expect("user id");
    let (status, _, ch_body) = send_json(
        app,
        Method::PUT,
        &format!("/api/v1/users/{user_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": initial_password,
            "password": final_password,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "password change failed: {ch_body}");

    let (status, headers, _) = send_json(
        app,
        Method::POST,
        "/api/v1/login",
        Some(&init_cookie),
        Some(&xsrf_sig),
        Some(json!({ "email": email, "password": final_password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let new_token = extract_set_cookie_value(&headers, "pos_token").expect("new pos_token");
    (
        format!("XSRF-TOKEN={xsrf_nonce}; pos_token={new_token}"),
        xsrf_sig,
    )
}

async fn cleanup_phase5(pool: &PgPool) {
    for stmt in [
        "DELETE FROM job_queue",
        "DELETE FROM loyalty_transactions",
        "DELETE FROM sale_idempotency_keys",
        "DELETE FROM customer_ledger",
        "DELETE FROM invoice_items",
        "DELETE FROM invoices",
        "DELETE FROM inventory_events",
        "DELETE FROM product_catalog_changes",
        "DELETE FROM customers",
        "DELETE FROM products",
        "DELETE FROM categories",
        "DELETE FROM audit_logs",
        "DELETE FROM users",
    ] {
        sqlx::query(stmt).execute(pool).await.expect(stmt);
    }
    sqlx::query("UPDATE settings SET value = '0' WHERE key = 'loyalty_enabled'")
        .execute(pool)
        .await
        .expect("reset loyalty_enabled");
    sqlx::query("UPDATE settings SET value = '1' WHERE key = 'loyalty_points_per_rial'")
        .execute(pool)
        .await
        .expect("reset loyalty_points_per_rial");
    sqlx::query("UPDATE settings SET value = '0.01' WHERE key = 'loyalty_rial_per_point'")
        .execute(pool)
        .await
        .expect("reset loyalty_rial_per_point");
    sqlx::query("UPDATE settings SET value = '0' WHERE key = 'tax_enabled'")
        .execute(pool)
        .await
        .expect("reset tax_enabled");
    sqlx::query("UPDATE settings SET value = '1' WHERE key = 'prevent_negative_stock'")
        .execute(pool)
        .await
        .expect("reset prevent_negative_stock");
}

#[tokio::test]
async fn phase5_sales_idempotency_reserved_loyalty_and_job_queue() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect postgres");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("acquire cross-process test lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_phase5(&pool).await;

    let admin_seed = ensure_initial_admin(&pool).await.expect("bootstrap admin");
    let admin_email = admin_seed.email.expect("admin email");
    let admin_temp_pw = admin_seed.password.expect("admin temp pw");

    let server_cfg = ServerConfig {
        csrf_secret: "phase5-test-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    let (admin_cookie, admin_csrf) =
        login_and_change_if_needed(&app, &admin_email, &admin_temp_pw, "AdminP@ss1234", true).await;

    // Create cashier user
    let cashier_email = "cashier5@pos.local";
    let cashier_pw = "CashierP@ss1234";
    let (status, _, cu_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/users",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "كاشير اختبار 5",
            "email": cashier_email,
            "password": cashier_pw,
            "role": "cashier",
            "branch_id": 1,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create cashier: {cu_body}");

    let (cashier_cookie, cashier_csrf) =
        login_and_change_if_needed(&app, cashier_email, cashier_pw, "CashierF!nal5", true).await;

    // Create test product (stock=10, low_stock_threshold=3, price=50, cost=30)
    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "name": "شاي أخضر فاخر",
            "barcode": "P5-TEA-001",
            "price": 50.0,
            "cost": 30.0,
            "quantity": 10.0,
            "low_stock_threshold": 3,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create product: {prod_body}");
    let product_id = prod_body["data"]["id"].as_i64().expect("product id");

    // 1. Cashier RBAC checks
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "discount": 5.0,
            "items": [{ "product_id": product_id, "quantity": 1 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "cashier discount forbidden");

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": 1, "price": 40.0 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "cashier price override");

    // 2. Enable loyalty and make a valid cashier credit sale with inline new customer
    sqlx::query("UPDATE settings SET value = '1' WHERE key = 'loyalty_enabled'")
        .execute(&pool)
        .await
        .expect("enable loyalty");
    let (status, _, loy_status) = send_json(
        &app,
        Method::GET,
        "/api/v1/loyalty/status",
        Some(&cashier_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(loy_status["data"]["enabled"], true);

    let sale_key = Uuid::new_v4().to_string();
    let sale_payload = json!({
        "idempotency_key": sale_key,
        "payment_method": "credit",
        "amount_paid": 100.0,
        "new_customer": {
            "name": "أحمد محمد",
            "phone": "01000000001",
            "address": "القاهرة",
        },
        "items": [{ "product_id": product_id, "quantity": 8 }],
    });
    let (status, _, sale_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(sale_payload.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "sale failed: {sale_body}");
    let invoice_id = sale_body["data"]["invoice"]["id"]
        .as_i64()
        .expect("invoice id");
    let customer_id = sale_body["data"]["invoice"]["customer_id"]
        .as_i64()
        .expect("customer id");
    assert_eq!(sale_body["data"]["invoice"]["total"], 400.0);
    assert_eq!(sale_body["data"]["invoice"]["amount_paid"], 100.0);
    assert_eq!(sale_body["data"]["invoice"]["amount_due"], 300.0);
    assert_eq!(sale_body["data"]["invoice"]["items"][0]["unit_cost"], 30.0);
    assert_eq!(sale_body["data"]["idempotency"]["replayed"], false);
    assert!(!sale_body["data"]["low_stock_alerts"]
        .as_array()
        .expect("alerts")
        .is_empty());

    // Stock decremented atomically: 10 - 8 = 2
    let qty_after: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("read qty");
    assert_eq!(qty_after, Decimal::from(2));

    // Customer ledger has debit=400 and credit=100
    let ledger_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM customer_ledger WHERE invoice_id = $1")
            .bind(invoice_id)
            .fetch_one(&pool)
            .await
            .expect("ledger count");
    assert_eq!(ledger_count, 2);

    // 3. Idempotency replay returns original invoice with no double deduction
    let (status, _, replay_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(sale_payload),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(replay_body["data"]["invoice"]["id"], invoice_id);
    assert_eq!(replay_body["data"]["idempotency"]["replayed"], true);
    let qty_after_replay: Decimal =
        sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
            .bind(product_id)
            .fetch_one(&pool)
            .await
            .expect("read qty replay");
    assert_eq!(qty_after_replay, Decimal::from(2));

    // Idempotency conflict on different payload with same key
    let (status, _, conflict_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({
            "idempotency_key": sale_key,
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": 1 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict_body["error_code"], "ERR_IDEMPOTENCY_CONFLICT");

    // 4. Prevent negative stock enforcement (available = 2, requested = 5)
    let (status, _, stock_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": 5 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(stock_body["error_code"], "ERR_INSUFFICIENT_STOCK");

    // 5. Loyalty job queue processing + history + redeem
    let processed = process_all_pending(&pool, 20)
        .await
        .expect("process loyalty job");
    assert!(processed >= 1);

    let (status, _, hist_body) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/loyalty/{customer_id}/history"),
        Some(&cashier_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hist = hist_body["data"].as_array().expect("loyalty history");
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0]["points"], 400);
    assert_eq!(hist[0]["type"], "earn");

    let (status, _, redeem_body) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/loyalty/{customer_id}/redeem"),
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({ "points": 100 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "redeem failed: {redeem_body}");
    assert_eq!(redeem_body["data"]["discount"], 1.0);
    assert_eq!(redeem_body["data"]["remaining_points"], 300);

    let (status, _, over_redeem) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/loyalty/{customer_id}/redeem"),
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({ "points": 999 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{over_redeem}");

    // 6. Reserved invoice creation, cashier 403, admin replace, status transition & delete
    let (status, _, res_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "status": "reserved",
            "discount": 10.0,
            "items": [{ "product_id": product_id, "quantity": 2 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "reserved create: {res_body}");
    let reserved_id = res_body["data"]["invoice"]["id"]
        .as_i64()
        .expect("reserved id");

    // Stock now 0
    let qty_zero: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty zero");
    assert_eq!(qty_zero, Decimal::ZERO);

    // Cashier forbidden from updating reserved invoice
    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/sales/{reserved_id}"),
        Some(&cashier_cookie),
        Some(&cashier_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "status": "reserved",
            "items": [{ "product_id": product_id, "quantity": 1 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Admin replaces reserved invoice (2 -> 1), restoring 1 unit to stock
    let (status, _, upd_body) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/sales/{reserved_id}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "status": "reserved",
            "items": [{ "product_id": product_id, "quantity": 1 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reserved update: {upd_body}");
    let qty_one: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty one");
    assert_eq!(qty_one, Decimal::from(1));

    // Transition reserved -> completed, reject completed -> cancelled
    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/sales/{reserved_id}/status"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "status": "completed" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/sales/{reserved_id}/status"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        Some(json!({ "status": "cancelled" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 7. Sales list pagination & Arabic search + show
    let (status, _, list_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/sales?page=1&limit=10&status=all&search=%D8%B4%D8%A7%D9%8A",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list_body["pagination"]["total"], 2);

    let (status, _, show_body) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/sales/{invoice_id}"),
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        show_body["data"]["items"][0]["product_name"],
        "شاي أخضر فاخر"
    );

    // 8. Delete invoice restores stock & logs audit_logs
    let (status, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/sales/{reserved_id}"),
        Some(&admin_cookie),
        Some(&admin_csrf),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let qty_two: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty restored");
    assert_eq!(qty_two, Decimal::from(2));

    let delete_audit: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs
         WHERE action = 'delete_invoice' AND entity_id = $1",
    )
    .bind(reserved_id)
    .fetch_one(&pool)
    .await
    .expect("delete audit count");
    assert_eq!(delete_audit, 1);

    // Maintenance jobs dispatch & drain cleanly
    ensure_maintenance_jobs(&pool)
        .await
        .expect("ensure maintenance jobs");
    let maint_processed = process_all_pending(&pool, 20)
        .await
        .expect("drain maintenance jobs");
    assert!(maint_processed >= 2);

    cleanup_phase5(&pool).await;

    // Release advisory lock and drop connection BEFORE closing pool (sqlx 0.8)
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
