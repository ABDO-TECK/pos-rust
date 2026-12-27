use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use pos_db::{connect_pool, ensure_initial_admin, run_migrations, seed_defaults, DbConfig};
use pos_server::{build_router, AppState, ServerConfig};
use serde_json::{json, Value};
use sqlx::postgres::PgListener;
use tower::ServiceExt;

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

async fn send_text(
    app: &Router,
    uri: &str,
    cookie_header: &str,
) -> (StatusCode, HeaderMap, String) {
    let req = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(COOKIE, cookie_header)
        .body(Body::empty())
        .expect("build request");
    let resp = app.clone().oneshot(req).await.expect("router response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let text = String::from_utf8(bytes.to_vec()).unwrap_or_default();
    (status, headers, text)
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
async fn phase4_categories_products_sync_inventory_and_live_sse() {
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
    let admin_email = admin_seed.email.expect("admin email");
    let admin_temp_pw = admin_seed.password.expect("admin temp pw");

    let server_cfg = ServerConfig {
        csrf_secret: "phase4-test-csrf-secret-key-0123456789abcdef".to_string(),
        token_lifetime_secs: 3600,
        refresh_token_lifetime_secs: 86_400,
        secure_cookies: false,
        rate_limit_enabled: false,
    };
    let app = build_router(AppState::with_db(pool.clone(), server_cfg));
    let (xsrf_nonce, xsrf_sig) = fetch_csrf(&app).await;
    let xsrf_cookie = format!("XSRF-TOKEN={xsrf_nonce}");

    // Login & clear forced password change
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
    let admin_id = login_body["data"]["user"]["id"].as_i64().expect("admin id");
    let init_token = extract_set_cookie_value(&login_headers, "pos_token").expect("pos_token");
    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/users/{admin_id}"),
        Some(&format!("{xsrf_cookie}; pos_token={init_token}")),
        Some(&xsrf_sig),
        Some(json!({
            "current_password": admin_temp_pw,
            "password": "Phase4AdminPassword1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, login2_headers, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/login",
        None,
        None,
        Some(json!({ "email": admin_email, "password": "Phase4AdminPassword1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = extract_set_cookie_value(&login2_headers, "pos_token").expect("token");
    let cookie = format!("{xsrf_cookie}; pos_token={token}");

    // 1. Categories CRUD
    let (status, _, cat_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/categories",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "مشروبات اختبار" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let category_id = cat_body["data"]["id"].as_i64().expect("category id");

    // 2. Create parent product with box barcode, additional barcodes, and 2 sizes
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let main_bc = format!("P4-MAIN-{unique}");
    let box_bc = format!("P4-BOX-{unique}");
    let extra_bc = format!("P4-EXT-{unique}");
    let (status, _, prod_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "عصير برتقال طبيعي",
            "barcode": main_bc,
            "box_barcode": box_bc,
            "additional_barcodes": [extra_bc, ""],
            "price": 25.0,
            "cost": 18.0,
            "quantity": 12.0,
            "low_stock_threshold": 5,
            "units_per_box": 12,
            "unit_type": "liter",
            "category_id": category_id,
            "sizes": [
                { "size_name": "صغير", "price": 15.0, "cost": 10.0, "quantity": 6 },
                { "size_name": "كبير", "price": 30.0, "cost": 21.0, "quantity": 4 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let product_id = prod_body["data"]["id"].as_i64().expect("product id");
    assert_eq!(prod_body["data"]["sizes"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        prod_body["data"]["additional_barcodes"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    // Second product for delete tombstone + barcode reuse verification
    let del_bc = format!("P4-DEL-{unique}");
    let (status, _, del_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({
            "name": "منتج للحذف",
            "barcode": del_bc,
            "price": 5.0,
            "cost": 3.0,
            "quantity": 2
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let del_id = del_body["data"]["id"].as_i64().expect("del product id");

    // Duplicate barcode rejected
    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "مكرر", "barcode": main_bc, "price": 1.0 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Barcode lookup: box_barcode sets scanned_as_box = true
    let (status, _, box_lookup) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/barcode?barcode={box_bc}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(box_lookup["data"]["id"], product_id);
    assert_eq!(box_lookup["data"]["scanned_as_box"], true);

    // Arabic search via pg_trgm
    let (status, _, search_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/products?search=%D8%A8%D8%B1%D8%AA%D9%82%D8%A7%D9%84",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(search_body["data"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|p| p["id"] == product_id)));

    // Partial update (sizes omitted) preserves existing 2 sizes and logs price_history
    let (status, _, upd_body) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/products/{product_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "price": 27.5, "cost": 19.0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(upd_body["data"]["sizes"].as_array().map(Vec::len), Some(2));

    let (status, _, hist_body) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/{product_id}/price-history"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(hist_body["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(hist_body["data"][0]["old_price"], 25.0);
    assert_eq!(hist_body["data"][0]["new_price"], 27.5);

    // 3. Resumable HMAC Catalog Sync (snapshot -> delta -> tombstone)
    let (status, _, snap1) = send_json(
        &app,
        Method::GET,
        "/api/v1/products/sync?limit=1",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snap1["pagination"]["mode"], "snapshot");
    assert_eq!(snap1["pagination"]["has_more"], true);
    assert_eq!(snap1["pagination"]["reset"], true);

    // Tampered checkpoint rejected with 422
    let bad_cp = format!(
        "{}0",
        snap1["pagination"]["next_checkpoint"]
            .as_str()
            .expect("checkpoint")
    );
    let (status, _, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/sync?checkpoint={bad_cp}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Drain snapshot pages until transitioning to delta
    let mut cp = snap1["pagination"]["next_checkpoint"]
        .as_str()
        .expect("cp")
        .to_string();
    let mut reached_delta = false;
    for _ in 0..20 {
        let (status, _, page) = send_json(
            &app,
            Method::GET,
            &format!("/api/v1/products/sync?limit=5&checkpoint={cp}"),
            Some(&cookie),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        cp = page["pagination"]["next_checkpoint"]
            .as_str()
            .expect("next cp")
            .to_string();
        if !page["pagination"]["has_more"].as_bool().unwrap_or(false) {
            reached_delta = true;
            break;
        }
    }
    assert!(reached_delta);

    // Update product & soft-delete second product, then fetch delta
    let (status, _, _) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/products/{product_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "price": 29.0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/v1/products/{del_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, delta_page) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/products/sync?limit=50&checkpoint={cp}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(delta_page["pagination"]["mode"], "delta");
    let delta_items = delta_page["data"].as_array().expect("delta array");
    assert!(delta_items.iter().any(|p| p["id"] == product_id));
    assert!(delta_items
        .iter()
        .any(|p| p["id"] == del_id && p["_deleted"] == true));

    // Deleted barcode can now be reused cleanly
    let (status, _, reused_body) = send_json(
        &app,
        Method::POST,
        "/api/v1/products",
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "name": "منتج جديد بنفس الباركود", "barcode": del_bc, "price": 6.0 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let reused_id = reused_body["data"]["id"].as_i64().expect("reused id");

    // 4. Inventory adjust + low stock + live PostgreSQL LISTEN/NOTIFY + SSE replay
    let before_event_id: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM inventory_events")
            .fetch_one(&pool)
            .await
            .expect("max inventory event id");

    let mut listener = PgListener::connect_with(&pool)
        .await
        .expect("connect pg listener");
    listener
        .listen("pos_inventory_events")
        .await
        .expect("listen pos_inventory_events");

    let (status, _, adj_body) = send_json(
        &app,
        Method::PUT,
        &format!("/api/v1/inventory/{product_id}"),
        Some(&cookie),
        Some(&xsrf_sig),
        Some(json!({ "quantity": 2.5 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(adj_body["data"]["quantity"], 2.5);

    // Live notification arrives on LISTEN/NOTIFY
    let notif = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .expect("timeout waiting for pg_notify")
        .expect("pg_notify recv");
    let notif_json: Value = serde_json::from_str(notif.payload()).expect("valid notify json");
    assert_eq!(notif_json["product_id"], product_id);
    assert_eq!(notif_json["action"], "adjust");

    // Low stock includes adjusted product
    let (status, _, low_body) = send_json(
        &app,
        Method::GET,
        "/api/v1/inventory/low-stock",
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(low_body["data"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|p| p["id"] == product_id)));

    // SSE replay endpoint returns text/event-stream with inventory_update
    let (status, sse_headers, sse_text) = send_text(
        &app,
        &format!("/api/sse/inventory?last_id={before_event_id}&once=1"),
        &cookie,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(sse_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/event-stream")));
    assert!(sse_text.contains("event: inventory_update"));
    assert!(sse_text.contains(&format!("\"product_id\":{product_id}")));

    // Cleanup test data
    sqlx::query("DELETE FROM inventory_events")
        .execute(&pool)
        .await
        .expect("clean inventory_events");
    sqlx::query("DELETE FROM product_catalog_changes")
        .execute(&pool)
        .await
        .expect("clean catalog changes");
    sqlx::query("DELETE FROM products WHERE id = ANY($1) OR parent_product_id = $2")
        .bind(vec![product_id, del_id, reused_id])
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("clean products");
    sqlx::query("DELETE FROM categories WHERE id = $1")
        .bind(category_id)
        .execute(&pool)
        .await
        .expect("clean category");
    sqlx::query("DELETE FROM audit_logs")
        .execute(&pool)
        .await
        .expect("clean audit logs");
    sqlx::query("DELETE FROM users")
        .execute(&pool)
        .await
        .expect("clean users");

    // Drop PgListener and release advisory lock BEFORE closing the pool to avoid sqlx 0.8 shutdown deadlock
    drop(listener);
    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
