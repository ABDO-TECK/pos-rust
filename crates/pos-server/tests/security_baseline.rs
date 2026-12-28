use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use pos_core::hash_password;
use pos_db::{connect_pool, run_migrations, seed_defaults, DbConfig};
use pos_server::{build_router, AppState, ServerConfig};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

async fn send_request(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie_header: Option<&str>,
    xsrf_token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie_header {
        builder = builder.header(COOKIE, c);
    }
    if let Some(x) = xsrf_token {
        builder = builder.header("x-xsrf-token", x);
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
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
        send_request(app, method, uri, cookie_header, xsrf_token, &[], body).await;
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

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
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

async fn login_user(app: &axum::Router, email: &str, password: &str) -> (String, String) {
    let (status, csrf_headers, csrf_body) =
        send_json(app, Method::GET, "/api/v1/csrf-cookie", None, None, None).await;
    assert_eq!(status, StatusCode::OK);
    let xsrf = csrf_body["data"]["csrf_token"]
        .as_str()
        .expect("csrf token")
        .to_string();
    let cookie = merge_cookies("", &csrf_headers);

    let (status, login_headers, login_body) = send_json(
        app,
        Method::POST,
        "/api/v1/login",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login failed: {login_body}");
    (merge_cookies(&cookie, &login_headers), xsrf)
}

#[tokio::test]
async fn security_headers_and_request_id_sanitization() {
    let app = build_router(AppState::default());
    let oversized_id = "a".repeat(200);

    let (status, headers, _) = send_request(
        &app,
        Method::GET,
        "/api/v1/health",
        None,
        None,
        &[("x-request-id", &oversized_id)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("strict-origin-when-cross-origin")
    );
    assert_eq!(
        headers.get("x-api-version").and_then(|v| v.to_str().ok()),
        Some("v1")
    );

    let returned_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("x-request-id present");
    assert_ne!(returned_id, oversized_id);
    assert!(returned_id.len() <= 64);

    // Reject invalid characters in x-request-id and substitute a clean UUID.
    let (_, bad_headers, _) = send_request(
        &app,
        Method::GET,
        "/api/v1/health",
        None,
        None,
        &[("x-request-id", "bad id; DROP TABLE users")],
        None,
    )
    .await;
    let sanitized_id = bad_headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("sanitized x-request-id");
    assert!(sanitized_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
}

#[tokio::test]
async fn security_baseline_enforces_auth_csrf_rbac_tokens_sqli_and_validation() {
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

    let admin_email = "sec_admin@test.local";
    let admin_pw = "SecAdmin!2026";
    let admin_hash = hash_password(admin_pw).expect("hash admin");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير أمن', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(admin_email)
    .bind(&admin_hash)
    .execute(&pool)
    .await
    .expect("insert admin");

    let cashier_email = "sec_cashier@test.local";
    let cashier_pw = "SecCashier!2026";
    let cashier_hash = hash_password(cashier_pw).expect("hash cashier");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('كاشير أمن', $1, $2, 'cashier', 1, FALSE)",
    )
    .bind(cashier_email)
    .bind(&cashier_hash)
    .execute(&pool)
    .await
    .expect("insert cashier");

    let server_cfg = ServerConfig {
        csrf_secret: "security-baseline-csrf-secret-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    // 1. Unauthenticated access must return 401 on all protected endpoints.
    for path in [
        "/api/v1/user",
        "/api/v1/products",
        "/api/v1/sales",
        "/api/v1/settings",
        "/api/v1/admin/audit-logs",
        "/api/v1/backup",
    ] {
        let (status, _, _) = send_json(&app, Method::GET, path, None, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "expected 401 for {path}");
    }

    // 2. CSRF HMAC enforcement on mutating endpoints.
    let (admin_cookie, admin_xsrf) = login_user(&app, admin_email, admin_pw).await;

    // Missing x-xsrf-token header
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/categories",
        Some(&admin_cookie),
        None,
        Some(json!({ "name": "CSRF Missing Header" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Forged x-xsrf-token signature
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/categories",
        Some(&admin_cookie),
        Some(&"0".repeat(64)),
        Some(json!({ "name": "CSRF Forged Header" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Missing XSRF-TOKEN cookie (only pos_token sent)
    let cookie_without_xsrf: String = admin_cookie
        .split(';')
        .map(str::trim)
        .filter(|p| !p.starts_with("XSRF-TOKEN="))
        .collect::<Vec<_>>()
        .join("; ");
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/categories",
        Some(&cookie_without_xsrf),
        Some(&admin_xsrf),
        Some(json!({ "name": "CSRF Missing Cookie" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. RBAC privilege escalation prevention for cashier.
    let (cashier_cookie, cashier_xsrf) = login_user(&app, cashier_email, cashier_pw).await;

    for (method, path, payload) in [
        (Method::GET, "/api/v1/users", None),
        (
            Method::POST,
            "/api/v1/users",
            Some(json!({
                "name": "Hacker",
                "email": "hack@test.local",
                "password": "Password!123",
                "role": "admin",
                "branch_id": 1,
            })),
        ),
        (
            Method::POST,
            "/api/v1/settings",
            Some(json!({ "store_name": "Pwned" })),
        ),
        (Method::GET, "/api/v1/admin/audit-logs", None),
        (Method::GET, "/api/v1/backup", None),
    ] {
        let (status, _, _) = send_json(
            &app,
            method.clone(),
            path,
            Some(&cashier_cookie),
            Some(&cashier_xsrf),
            payload,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "cashier must be denied {method} {path}"
        );
    }

    // 4. Refresh token rotation & replay detection.
    let (status, refresh_headers, refresh_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/refresh",
        Some(&admin_cookie),
        Some(&admin_xsrf),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "first refresh failed: {refresh_body}"
    );
    let rotated_cookie = merge_cookies(&admin_cookie, &refresh_headers);

    // Replay the OLD refresh cookie -> must be rejected with 401.
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/refresh",
        Some(&admin_cookie),
        Some(&admin_xsrf),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "replayed refresh must 401"
    );

    // Confirm the compromised token family was revoked (rotated cookie is also rejected).
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/user",
        Some(&rotated_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "rotated cookie from compromised family must be revoked"
    );

    // Re-authenticate with a fresh session for SQLi and business-logic tests.
    let (fresh_cookie, fresh_xsrf) = login_user(&app, admin_email, admin_pw).await;

    // 5. SQL injection resilience across auth, catalog search, barcode, and customers.
    let sqli_payloads = [
        "' OR '1'='1",
        "'; DROP TABLE users; --",
        "\" UNION SELECT id, email, password FROM users --",
    ];
    for payload in sqli_payloads {
        let (login_status, _, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/login",
            None,
            None,
            Some(json!({ "email": payload, "password": payload })),
        )
        .await;
        assert!(
            !login_status.is_success() && !login_status.is_server_error(),
            "SQLi login payload unexpected status {login_status}"
        );

        let encoded = percent_encode(payload);
        for uri in [
            format!("/api/v1/products?search={encoded}"),
            format!("/api/v1/products/barcode?barcode={encoded}"),
            format!("/api/v1/customers?search={encoded}"),
        ] {
            let (st, _, raw) = send_request(
                &app,
                Method::GET,
                &uri,
                Some(&fresh_cookie),
                None,
                &[],
                None,
            )
            .await;
            assert!(
                !st.is_server_error(),
                "SQLi query payload caused 5xx on {uri}: {st}"
            );
            let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
            assert!(
                !text.contains("syntax error") && !text.contains("sqlx"),
                "response leaked SQL internals on {uri}"
            );
        }
    }

    // Verify users table is untouched after SQLi attempts.
    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .expect("count users");
    assert_eq!(user_count, 2);

    // 6. Business-logic & input manipulation resistance on sales endpoint.
    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&fresh_cookie),
        Some(&fresh_xsrf),
        Some(json!({
            "name": "منتج اختبار أمني",
            "barcode": "SEC-PROD-001",
            "price": 100.0,
            "cost": 50.0,
            "quantity": 10.0,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{prod_body}");
    let product_id = prod_body["data"]["id"].as_i64().expect("product id");

    for invalid_sale in [
        // Negative quantity
        json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": -5 }],
        }),
        // Zero quantity
        json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "items": [{ "product_id": product_id, "quantity": 0 }],
        }),
        // Invalid payment method
        json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "crypto_exploit",
            "items": [{ "product_id": product_id, "quantity": 1 }],
        }),
        // Negative discount
        json!({
            "idempotency_key": Uuid::new_v4().to_string(),
            "payment_method": "cash",
            "discount": -25.0,
            "items": [{ "product_id": product_id, "quantity": 1 }],
        }),
    ] {
        let (st, _, raw) = send_request(
            &app,
            Method::POST,
            "/api/v1/sales",
            Some(&fresh_cookie),
            Some(&fresh_xsrf),
            &[],
            Some(invalid_sale),
        )
        .await;
        assert!(
            st == StatusCode::BAD_REQUEST || st == StatusCode::UNPROCESSABLE_ENTITY,
            "expected 400/422 for invalid sale, got {st}"
        );
        let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
        assert!(!text.contains("panicked") && !text.contains("sqlx::"));
    }

    cleanup_tables(&pool).await;
}
