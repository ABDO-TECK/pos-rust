use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use chrono::Utc;
use pos_db::{connect_pool, ensure_initial_admin, run_migrations, seed_defaults, DbConfig, PgPool};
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
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("read body");
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

async fn send_bytes(
    app: &Router,
    uri: &str,
    cookie_header: &str,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(COOKIE, cookie_header)
        .body(Body::empty())
        .expect("build request");
    let resp = app.clone().oneshot(req).await.expect("router response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("read body");
    (status, headers, bytes.to_vec())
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

async fn cleanup_phase6(pool: &PgPool) {
    for stmt in [
        "DELETE FROM job_queue",
        "DELETE FROM loyalty_transactions",
        "DELETE FROM sale_idempotency_keys",
        "DELETE FROM customer_ledger",
        "DELETE FROM supplier_ledger",
        "DELETE FROM invoice_items",
        "DELETE FROM invoices",
        "DELETE FROM purchases",
        "DELETE FROM purchase_invoices",
        "DELETE FROM expenses",
        "DELETE FROM expense_categories",
        "DELETE FROM price_history",
        "DELETE FROM inventory_events",
        "DELETE FROM product_catalog_changes",
        "DELETE FROM customers",
        "DELETE FROM suppliers",
        "DELETE FROM products",
        "DELETE FROM categories",
        "DELETE FROM audit_logs",
        "DELETE FROM users",
    ] {
        sqlx::query(stmt).execute(pool).await.expect(stmt);
    }
}

#[tokio::test]
async fn phase6_ledgers_purchases_expenses_reports_pdf_and_diagnostics() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let pool = connect_pool(&cfg).await.expect("connect postgres");
    let mut lock_conn = pool.acquire().await.expect("acquire lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("acquire lock");

    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");
    cleanup_phase6(&pool).await;

    let admin_seed = ensure_initial_admin(&pool).await.expect("bootstrap admin");
    let admin_email = admin_seed.email.expect("admin email");
    let admin_temp_pw = admin_seed.password.expect("admin temp pw");

    let server_cfg = ServerConfig {
        csrf_secret: "phase6-test-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    let (xsrf_nonce, xsrf_sig) = fetch_csrf(&app).await;
    let init_cookie = format!("XSRF-TOKEN={xsrf_nonce}");
    let (status, headers, login_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&init_cookie),
        Some(&xsrf_sig),
        Some(json!({ "email": admin_email, "password": admin_temp_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_id = login_body["data"]["user"]["id"].as_i64().expect("admin id");
    let temp_tok = extract_set_cookie_value(&headers, "pos_token").expect("tok");
    let temp_cookie = format!("XSRF-TOKEN={xsrf_nonce}; pos_token={temp_tok}");

    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/users/{admin_id}"),
        Some(&temp_cookie),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": admin_temp_pw,
            "password": "AdminPhase6!123",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        Some(&init_cookie),
        Some(&xsrf_sig),
        Some(json!({ "email": admin_email, "password": "AdminPhase6!123" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tok = extract_set_cookie_value(&headers, "pos_token").expect("tok");
    let cookie = format!("XSRF-TOKEN={xsrf_nonce}; pos_token={tok}");

    // 1. Customers CRUD, ledger payment/update/delete & Arabic RTL PDF
    let (status, _, cust_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/customers",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "شركة النيل للتجارة",
            "phone": "01012345678",
            "address": "الجيزة",
            "initial_balance": 100.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{cust_body}");
    let customer_id = cust_body["data"]["id"].as_i64().expect("customer id");

    let (status, _, pay_body) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/customers/{customer_id}/payment"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "amount": 40.0,
            "type": "credit",
            "description": "دفعة نقدية",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pay_body}");
    assert_eq!(pay_body["data"]["balance"], 60.0);
    let entry_id = pay_body["data"]["entries"][1]["id"]
        .as_i64()
        .expect("ledger entry id");

    let (status, _, upd_entry) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/customers/ledger/{entry_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "amount": 25.0, "type": "credit" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(upd_entry["data"]["balance"], 75.0);

    let (status, _, cust_list) = send_json(
        &app,
        Method::GET,
        "/api/v1/customers?page=1&limit=10",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cust_list["data"][0]["balance"], 75.0);

    let (status, pdf_headers, pdf_bytes) = send_bytes(
        &app,
        &format!("/api/v1/customers/{customer_id}/pdf"),
        &cookie,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(pdf_headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/pdf")));
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let (status, _, del_entry) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/customers/ledger/{entry_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_entry["data"]["balance"], 100.0);

    // 2. Suppliers CRUD, Bulk Purchase, Replace, Delete & Arabic RTL PDF
    let (status, _, sup_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/suppliers",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "مورد الأمل",
            "phone": "01199998888",
            "email": "hope@sup.local",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sup_body}");
    let supplier_id = sup_body["data"]["id"].as_i64().expect("supplier id");

    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "سكر أبيض 1 كجم",
            "barcode": "P6-SUGAR-01",
            "price": 40.0,
            "cost": 20.0,
            "quantity": 5.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let product_id = prod_body["data"]["id"].as_i64().expect("product id");

    let (status, _, bulk_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/purchases/bulk",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "supplier_id": supplier_id,
            "payment_type": "credit",
            "deposit": 50.0,
            "items": [{
                "product_id": product_id,
                "quantity": 10.0,
                "cost": 25.0,
                "update_cost": true,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{bulk_body}");
    let pinv_id = bulk_body["data"]["invoice_id"].as_i64().expect("pinv id");

    let qty_after_buy: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty");
    let cost_after_buy: Decimal = sqlx::query_scalar("SELECT cost FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("cost");
    assert_eq!(qty_after_buy, Decimal::from(15));
    assert_eq!(cost_after_buy, Decimal::from(25));

    // Replace purchase invoice (10 -> 6, deposit 50 -> 0)
    let (status, _, rep_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/purchases/bulk",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "supplier_id": supplier_id,
            "replace_invoice_id": pinv_id,
            "payment_type": "credit",
            "deposit": 0.0,
            "items": [{
                "product_id": product_id,
                "quantity": 6.0,
                "cost": 25.0,
                "update_cost": false,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rep_body}");
    let qty_after_rep: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty");
    assert_eq!(qty_after_rep, Decimal::from(11));

    let (status, sup_pdf_headers, sup_pdf_bytes) = send_bytes(
        &app,
        &format!("/api/v1/suppliers/{supplier_id}/pdf"),
        &cookie,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sup_pdf_headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/pdf")));
    assert!(sup_pdf_bytes.starts_with(b"%PDF-"));

    let (status, _, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/purchase-invoices/{pinv_id}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/purchase-invoices/{pinv_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let qty_restored: Decimal = sqlx::query_scalar("SELECT quantity FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("qty");
    assert_eq!(qty_restored, Decimal::from(5));

    // 3. Expenses & Categories CRUD (duplicate & in-use guards)
    let today = Utc::now().date_naive().to_string();
    let (status, _, cat_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/expense-categories",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "كهرباء ومياه" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{cat_body}");
    let exp_cat_id = cat_body["data"]["id"].as_i64().expect("exp cat id");

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/expense-categories",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "كهرباء ومياه" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _, exp_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/expenses",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "category_id": exp_cat_id,
            "amount": 20.0,
            "expense_date": today,
            "notes": "فاتورة كهرباء",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{exp_body}");

    let (status, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/expense-categories/{exp_cat_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Create a completed sale (qty=4, price=40, cost=25 -> rev=160, cost=100, profit=60)
    let (status, _, sale_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sales",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": 4 }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sale_body}");

    // Verify all 5 reports (profit=60, expenses=20, net_profit=40)
    let (status, _, daily) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/reports/daily?date={today}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(daily["data"]["summary"]["total_revenue"], 160.0);
    assert_eq!(daily["data"]["summary"]["total_cost"], 100.0);
    assert_eq!(daily["data"]["summary"]["total_profit"], 60.0);
    assert_eq!(daily["data"]["summary"]["total_expenses"], 20.0);
    assert_eq!(daily["data"]["summary"]["net_profit"], 40.0);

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
    assert_eq!(monthly["data"]["net_profit"], 40.0);

    let (status, _, top) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/products?limit=5",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(top["data"][0]["id"], product_id);

    let (status, _, sum_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/summary",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sum_body["data"]["today_net_profit"], 40.0);

    let (status, _, prof_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/reports/profit",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prof_body["data"]["profit_margin"], 25.0);

    // 5. Diagnostics, Metrics, Slow Queries, Network Info & Client Logs (with redaction)
    let (status, _, diag) = send_json(
        &app,
        Method::GET,
        "/api/v1/health/diagnostics",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(diag["status"], "ok");

    let (status, _, met) = send_json(
        &app,
        Method::GET,
        "/api/v1/health/metrics",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(met["data"]["today"]["sales_count"], 1);

    let (status, _, sq) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/health/slow-queries",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sq["data"]["invoices_by_date"]["plan"].is_array());

    let (status, _, net) = send_json(
        &app,
        Method::GET,
        "/api/v1/system/network-info",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(net["data"]["ips"].is_array());

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/client-log",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "level": "error",
            "message": "UI crash test",
            "context": {
                "url": "https://pos.local/sales?token=supersecret123&page=1",
                "component": "POS"
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, logs_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/client-logs?level=error",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let logged_url = logs_body["data"][0]["context"]["url"]
        .as_str()
        .expect("logged url");
    assert!(!logged_url.contains("supersecret123"));
    assert!(logged_url.contains("token=[REDACTED]"));

    let (status, _, err_logs_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/error-logs",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!err_logs_body["data"].as_array().expect("logs").is_empty());

    cleanup_phase6(&pool).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
