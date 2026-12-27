use std::sync::OnceLock;

use pos_core::verify_password;
use pos_db::{
    connect_pool, ensure_initial_admin, reset_password_by_email, run_migrations, seed_defaults,
    verify_database, DbConfig,
};
use tokio::sync::{Mutex, MutexGuard};

async fn db_test_guard() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().await
}

#[tokio::test]
async fn migrations_seeds_triggers_branch_isolation_and_admin_lifecycle() {
    let Some(cfg) = DbConfig::from_env() else {
        return;
    };
    let _guard = db_test_guard().await;
    let pool = connect_pool(&cfg).await.expect("connect to postgres");
    let mut lock_conn = pool.acquire().await.expect("acquire test lock conn");
    sqlx::query("SELECT pg_advisory_lock(7419204999)")
        .execute(&mut *lock_conn)
        .await
        .expect("acquire cross-process test lock");

    // 1. Migrations and seeds must be idempotent
    run_migrations(&pool).await.expect("first migration run");
    run_migrations(&pool).await.expect("second migration run");
    seed_defaults(&pool).await.expect("first seed run");
    seed_defaults(&pool).await.expect("second seed run");

    let report = verify_database(&pool).await.expect("verify database");
    assert!(report.ok, "unexpected verification failure: {report:?}");
    assert!(report.missing_tables.is_empty());
    assert!(report.missing_triggers.is_empty());
    assert!(report.default_branch_present);
    assert!(report.permissions_count >= 54);

    // 2. Product catalog change triggers (INSERT -> UPDATE -> DELETE)
    let barcode = format!("TEST-TRG-{}", uuid::Uuid::new_v4());
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (name, barcode, price, cost, quantity, branch_id)
         VALUES ($1, $2, 10.50, 7.25, 5.000, 1)
         RETURNING id",
    )
    .bind("منتج اختبار التريجر")
    .bind(&barcode)
    .fetch_one(&pool)
    .await
    .expect("insert test product");

    sqlx::query("UPDATE products SET price = 12.00 WHERE id = $1")
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("update test product");

    sqlx::query("DELETE FROM products WHERE id = $1")
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("delete test product");

    let change_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM product_catalog_changes WHERE product_id = $1")
            .bind(product_id)
            .fetch_one(&pool)
            .await
            .expect("count catalog changes");
    assert_eq!(change_count, 3);

    sqlx::query("DELETE FROM product_catalog_changes WHERE product_id = $1")
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("cleanup catalog changes");

    // 3. Composite FK branch isolation on customer_ledger
    let branch_2_id: i64 =
        sqlx::query_scalar("INSERT INTO branches (name) VALUES ($1) RETURNING id")
            .bind("فرع اختبار العزل")
            .fetch_one(&pool)
            .await
            .expect("insert branch 2");

    let customer_id: i64 =
        sqlx::query_scalar("INSERT INTO customers (branch_id, name) VALUES (1, $1) RETURNING id")
            .bind("عميل فرع 1")
            .fetch_one(&pool)
            .await
            .expect("insert customer in branch 1");

    let cross_branch_result = sqlx::query(
        "INSERT INTO customer_ledger (branch_id, customer_id, type, amount, description)
         VALUES ($1, $2, 'debit', 50.00, 'cross branch should fail')",
    )
    .bind(branch_2_id)
    .bind(customer_id)
    .execute(&pool)
    .await;
    assert!(
        cross_branch_result.is_err(),
        "cross-branch ledger insert must violate composite FK"
    );

    sqlx::query("DELETE FROM customers WHERE id = $1")
        .bind(customer_id)
        .execute(&pool)
        .await
        .expect("cleanup customer");
    sqlx::query("DELETE FROM branches WHERE id = $1")
        .bind(branch_2_id)
        .execute(&pool)
        .await
        .expect("cleanup branch 2");

    // 4. Initial admin bootstrap + local password recovery + session revocation
    let created = ensure_initial_admin(&pool)
        .await
        .expect("first initial admin call");
    assert!(created.created);
    let temp_pw = created.password.expect("temp password returned");
    let email = created.email.expect("admin email returned");

    let second = ensure_initial_admin(&pool)
        .await
        .expect("second initial admin call");
    assert!(!second.created);

    let admin_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE LOWER(email) = $1")
        .bind(email.to_ascii_lowercase())
        .fetch_one(&pool)
        .await
        .expect("fetch admin id");

    let stored_temp_hash: String = sqlx::query_scalar("SELECT password FROM users WHERE id = $1")
        .bind(admin_id)
        .fetch_one(&pool)
        .await
        .expect("fetch temp hash");
    assert!(verify_password(&temp_pw, &stored_temp_hash));

    sqlx::query("INSERT INTO tokens (user_id, token) VALUES ($1, $2)")
        .bind(admin_id)
        .bind("a".repeat(64))
        .execute(&pool)
        .await
        .expect("insert dummy access token");

    sqlx::query(
        "INSERT INTO refresh_tokens (user_id, token, family_id, expires_at)
         VALUES ($1, $2, $3, NOW() + INTERVAL '30 days')",
    )
    .bind(admin_id)
    .bind("b".repeat(128))
    .bind("c".repeat(64))
    .execute(&pool)
    .await
    .expect("insert dummy refresh token");

    let reset = reset_password_by_email(&pool, "ADMIN@POS.LOCAL", "RecoveredPass123!")
        .await
        .expect("reset password");
    assert!(reset.ok);
    assert_eq!(reset.user_id, admin_id);

    let (new_hash, force_change): (String, bool) =
        sqlx::query_as("SELECT password, force_password_change FROM users WHERE id = $1")
            .bind(admin_id)
            .fetch_one(&pool)
            .await
            .expect("fetch reset user state");
    assert!(verify_password("RecoveredPass123!", &new_hash));
    assert!(!force_change);

    let remaining_tokens: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tokens WHERE user_id = $1")
            .bind(admin_id)
            .fetch_one(&pool)
            .await
            .expect("count remaining tokens");
    assert_eq!(remaining_tokens, 0);

    let active_refresh: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM refresh_tokens WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(admin_id)
    .fetch_one(&pool)
    .await
    .expect("count active refresh tokens");
    assert_eq!(active_refresh, 0);

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs
         WHERE action = 'local_password_recovery' AND entity_id = $1",
    )
    .bind(admin_id)
    .fetch_one(&pool)
    .await
    .expect("count audit logs");
    assert_eq!(audit_count, 1);

    // Cleanup test user/audit records so subsequent CLI smoke tests see a clean DB
    sqlx::query("DELETE FROM audit_logs WHERE entity_type = 'user' AND entity_id = $1")
        .bind(admin_id)
        .execute(&pool)
        .await
        .expect("cleanup audit log");
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(admin_id)
        .execute(&pool)
        .await
        .expect("cleanup admin user");

    let _ = sqlx::query("SELECT pg_advisory_unlock(7419204999)")
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    pool.close().await;
}
