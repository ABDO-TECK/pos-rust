use std::sync::OnceLock;

use axum::body::{to_bytes, Body};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use pos_db::{connect_pool, ensure_initial_admin, run_migrations, seed_defaults, DbConfig};
use pos_server::{build_router, AppState, ServerConfig};
use serde_json::{json, Value};
use tokio::sync::{Mutex, MutexGuard};
use tower::ServiceExt;

async fn api_test_guard() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().await
}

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
        .expect("read response body");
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

#[tokio::test]
async fn phase3_auth_csrf_rotation_rbac_and_admin_endpoints() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let _guard = api_test_guard().await;
    let pool = connect_pool(&cfg).await.expect("connect postgres");
    let mut lock_conn = pool.acquire().await.expect("acquire test lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("acquire cross-process test lock");
    run_migrations(&pool).await.expect("migrate");
    seed_defaults(&pool).await.expect("seed");

    // Ensure clean users slate before test
    sqlx::query("DELETE FROM audit_logs")
        .execute(&pool)
        .await
        .expect("clean audit logs");
    sqlx::query("DELETE FROM users")
        .execute(&pool)
        .await
        .expect("clean users");

    let admin_seed = ensure_initial_admin(&pool)
        .await
        .expect("bootstrap initial admin");
    assert!(admin_seed.created);
    let admin_email = admin_seed.email.expect("admin email");
    let admin_temp_pw = admin_seed.password.expect("admin temp pw");

    let server_cfg = ServerConfig {
        csrf_secret: "phase3-test-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));

    // 1. CSRF enforcement on mutating endpoint
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/branches",
        None,
        None,
        Some(json!({ "name": "Blocked" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (xsrf_nonce, xsrf_sig) = fetch_csrf(&app).await;
    let xsrf_cookie = format!("XSRF-TOKEN={xsrf_nonce}");

    // 2. Admin login (force_password_change = 1)
    let (status, login_headers, login_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": admin_email, "password": admin_temp_pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(login_body["data"]["user"]["force_password_change"], 1);
    let admin_id = login_body["data"]["user"]["id"].as_i64().expect("admin id");
    let admin_token = extract_set_cookie_value(&login_headers, "pos_token").expect("pos_token");
    let admin_cookie = format!("{xsrf_cookie}; pos_token={admin_token}");

    // 3. force_password_change blocks normal routes with 403
    let (status, _, body) = send_json(
        &app,
        Method::GET,
        "/api/v1/branches",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["errors"]["force_password_change"], true);

    // 4. Wrong current_password rejected with 422
    let self_url = format!("/api/v1/users/{admin_id}");
    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &self_url,
        Some(&admin_cookie),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": "WrongPassword99",
            "password": "AdminStrongPassword123"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 5. Valid self password change clears force flag and revokes old session
    let (status, _, pw_body) = send_json(
        &app,
        Method::PUT,
        &self_url,
        Some(&admin_cookie),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": admin_temp_pw,
            "password": "AdminStrongPassword123"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pw_body["sessions_revoked"], true);
    assert_eq!(pw_body["requires_reauthentication"], true);

    // Old access token must now fail with 401
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/user",
        Some(&admin_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 6. Refresh token rotation & reuse detection
    let (status, login2_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": admin_email, "password": "AdminStrongPassword123" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let old_refresh =
        extract_set_cookie_value(&login2_headers, "pos_refresh_token").expect("refresh token");

    let refresh_cookie_old = format!("{xsrf_cookie}; pos_refresh_token={old_refresh}");
    let (status, rotated_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/refresh",
        Some(&refresh_cookie_old),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rotated_access =
        extract_set_cookie_value(&rotated_headers, "pos_token").expect("rotated access token");

    // Replaying OLD refresh token must trigger reuse detection and revoke rotated access token
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/refresh",
        Some(&refresh_cookie_old),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let rotated_cookie = format!("{xsrf_cookie}; pos_token={rotated_access}");
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/user",
        Some(&rotated_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 7. Admin login for CRUD & RBAC verification
    let (status, admin3_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": admin_email, "password": "AdminStrongPassword123" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin3_token = extract_set_cookie_value(&admin3_headers, "pos_token").expect("pos_token");
    let admin3_cookie = format!("{xsrf_cookie}; pos_token={admin3_token}");

    // Branches create & update
    let (status, _, branch_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/branches",
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "فرع المرحلة 3", "phone": "01000000000" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let branch_id = branch_body["data"]["id"].as_i64().expect("branch id");

    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/branches/{branch_id}"),
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "فرع المرحلة 3 محدث" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Settings reject invalid logo and persist valid settings
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/settings",
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        Some(json!({ "store_logo": "https://evil.example/logo.svg" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _, settings_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/settings",
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        Some(json!({ "store_name": "سوبر ماركت Rust", "tax_rate": 14 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings_body["data"]["store_name"], "سوبر ماركت Rust");

    // Admin creates cashier
    let (status, _, cashier_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/users",
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "كاشير الاختبار",
            "email": "cashier.test@pos.local",
            "password": "CashierTempPassword1",
            "role": "cashier"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let cashier_id = cashier_body["data"]["id"].as_i64().expect("cashier id");

    // Cashier logs in, changes forced password, then checks RBAC boundaries
    let (status, c_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": "cashier.test@pos.local", "password": "CashierTempPassword1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let c_token = extract_set_cookie_value(&c_headers, "pos_token").expect("cashier token");
    let c_cookie = format!("{xsrf_cookie}; pos_token={c_token}");

    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/users/{cashier_id}"),
        Some(&c_cookie),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": "CashierTempPassword1",
            "password": "CashierNewPassword99"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, c2_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": "cashier.test@pos.local", "password": "CashierNewPassword99" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let c2_token = extract_set_cookie_value(&c2_headers, "pos_token").expect("cashier token 2");
    let c2_cookie = format!("{xsrf_cookie}; pos_token={c2_token}");

    // Cashier allowed: GET /branches
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/branches",
        Some(&c2_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Cashier forbidden: POST /branches, GET /users, GET /admin/audit-logs, PUT admin user
    for (method, path, body) in [
        (
            Method::POST,
            "/api/v1/branches".to_string(),
            Some(json!({ "name": "Nope" })),
        ),
        (Method::GET, "/api/v1/users".to_string(), None),
        (Method::GET, "/api/v1/admin/audit-logs".to_string(), None),
        (
            Method::PUT,
            format!("/api/v1/users/{admin_id}"),
            Some(json!({ "name": "Hacked" })),
        ),
    ] {
        let (status, _, _) =
            send_json(&app, method, &path, Some(&c2_cookie), Some(&xsrf_sig), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "expected 403 for {path}");
    }

    // Admin views audit logs
    let (status, _, audit_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/audit-logs?per_page=20",
        Some(&admin3_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(audit_body["pagination"]["total"].as_i64().unwrap_or(0) >= 4);

    // Admin deactivates cashier -> cashier session immediately revoked
    let (status, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/users/{cashier_id}"),
        Some(&admin3_cookie),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/user",
        Some(&c2_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 8. Dedicated login rate-limit check (6th request => 429)
    let rl_app = build_router(AppState::with_db(pool.clone(), ServerConfig::default()));
    for i in 0..6 {
        let (status, _, _) = send_json(
            &rl_app,
            Method::POST,
            "/api/v1/login",
            None,
            None,
            Some(json!({ "email": "unknown@pos.local", "password": "wrong" })),
        )
        .await;
        if i < 5 {
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        }
    }

    // Restore clean database state for downstream CLI smoke steps
    sqlx::query("DELETE FROM audit_logs")
        .execute(&pool)
        .await
        .expect("cleanup audit logs");
    sqlx::query("DELETE FROM users")
        .execute(&pool)
        .await
        .expect("cleanup users");
    sqlx::query("DELETE FROM branches WHERE id = $1")
        .bind(branch_id)
        .execute(&pool)
        .await
        .expect("cleanup branch");
    sqlx::query("UPDATE settings SET value = 'سوبر ماركت' WHERE key = 'store_name'")
        .execute(&pool)
        .await
        .expect("restore store_name");
    sqlx::query("UPDATE settings SET value = '15' WHERE key = 'tax_rate'")
        .execute(&pool)
        .await
        .expect("restore tax_rate");

    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
