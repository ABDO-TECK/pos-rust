use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use pos_core::hash_password;
use pos_db::{connect_pool, generate_random_hex, run_migrations, seed_defaults, DbConfig};
use pos_runtime::{QzSigner, RuntimePaths};
use pos_server::{build_router, AppState, ServerConfig};
use serde_json::{json, Value};
use tower::ServiceExt;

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

#[tokio::test]
async fn phase8_backup_qz_updates_telemetry_and_recovery() {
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

    let temp_root =
        std::env::temp_dir().join(format!("pos_phase8_test_{}", generate_random_hex(6)));
    let runtime_paths = RuntimePaths::from_roots(temp_root.join("cfg"), temp_root.join("data"));
    runtime_paths.ensure_dirs().expect("ensure dirs");

    let email = "phase8_admin@test.local";
    let pw = "Phase8Admin!1";
    let pw_hash = hash_password(pw).expect("hash");
    sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(email)
        .execute(&pool)
        .await
        .expect("delete old admin");
    sqlx::query(
        "INSERT INTO users (name, email, password, role, branch_id, force_password_change)
         VALUES ('مدير 8', $1, $2, 'admin', 1, FALSE)",
    )
    .bind(email)
    .bind(&pw_hash)
    .execute(&pool)
    .await
    .expect("insert admin");

    let signer =
        Arc::new(QzSigner::load_or_generate(&runtime_paths.config_dir).expect("qz signer"));
    let server_cfg = ServerConfig {
        rate_limit_enabled: false,
        ..ServerConfig::default()
    };
    let state = AppState::with_runtime(
        pool.clone(),
        server_cfg,
        runtime_paths.clone(),
        None,
        Some(signer),
    );
    let app = build_router(state);

    // Disable outbound GitHub requests during automated test determinism.
    std::env::set_var("POS_UPDATES_DISABLED", "1");

    // 1. CSRF + Login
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
        Some(json!({ "email": email, "password": pw })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login_body}");
    let cookie = merge_cookies(&cookie, &login_headers);

    // 2. Backup download (pure-SQL fallback writes snapshot to temp backups_dir)
    let (status, backup_headers, backup_bytes) = send_raw(
        &app,
        Method::GET,
        "/api/v1/backup",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sql_text = String::from_utf8_lossy(&backup_bytes);
    assert!(sql_text.contains("BEGIN;") && sql_text.contains("COMMIT;"));
    assert!(backup_headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/sql")));

    // 3. QZ Cert & strict SHA-256 digest signing
    let (status, _, cert_bytes) = send_raw(
        &app,
        Method::GET,
        "/api/v1/qz/cert",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&cert_bytes).contains("BEGIN CERTIFICATE"));

    let valid_digest = "abcdef0123456789".repeat(4);
    let (status, _, sign_ok) = send_json(
        &app,
        Method::POST,
        "/api/v1/qz/sign",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "request": valid_digest })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sign_ok}");
    assert!(!sign_ok["data"]["signature"]
        .as_str()
        .expect("sig")
        .is_empty());

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/qz/sign",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "request": "arbitrary non-digest text" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 4. Updates, Channel, History & Snapshots
    let (status, _, st_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/status",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{st_body}");

    let (status, _, chk_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/check",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{chk_body}");
    assert_eq!(chk_body["data"]["updates_disabled"], true);

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/updates/channel",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "channel": "beta" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, ch_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/channel",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ch_body["data"]["channel"], "beta");

    let (status, _, hist_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/history",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hist_body}");

    let (status, _, snap_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/updates/snapshots",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{snap_body}");
    assert!(!snap_body["data"].as_array().expect("snapshots").is_empty());

    // 5. Telemetry & Fleet
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/telemetry/updates",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({
            "device_id": "phase8-test-dev",
            "current_version": "0.1.0-alpha.8",
            "channel": "alpha",
            "event_type": "check_ok",
            "success": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, fleet_st) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/fleet/stats",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fleet_st}");
    assert!(fleet_st["data"]["total_devices"].as_i64().unwrap_or(0) >= 1);

    let (status, _, fleet_dev) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/fleet/devices?search=phase8-test-dev",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fleet_dev}");
    assert_eq!(fleet_dev["data"]["total"], 1);

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/admin/fleet/purge",
        Some(&cookie),
        Some(&xsrf),
        Some(json!({ "days": 90 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 6. Recovery Diagnose & Audit
    let (status, _, diag_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/updates/recovery/diagnose",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{diag_body}");
    assert_eq!(diag_body["data"]["schema_ok"], true);

    let (status, _, audit_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/admin/updates/recovery/audit",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{audit_body}");
    assert!(audit_body["data"]["total"].as_i64().unwrap_or(0) >= 2);

    // Cleanup test records, env var, temp dir, and advisory lock BEFORE pool.close()
    std::env::remove_var("POS_UPDATES_DISABLED");
    let _ = sqlx::query("DELETE FROM update_telemetry WHERE device_id = 'phase8-test-dev'")
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM settings WHERE key = 'update_channel'")
        .execute(&pool)
        .await;
    let _ = sqlx::query(
        "DELETE FROM audit_logs WHERE action IN ('download_backup', 'update_channel_changed')",
    )
    .execute(&pool)
    .await;
    let _ = sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(email)
        .execute(&pool)
        .await;
    let _ = std::fs::remove_dir_all(&temp_root);

    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
