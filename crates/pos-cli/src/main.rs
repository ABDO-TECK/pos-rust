use std::io::{self, Read};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pos_core::{detect_channel, APP_VERSION};
use pos_db::{
    connect_pool, ensure_initial_admin, ensure_maintenance_jobs, process_all_pending,
    process_next_job, reset_password_by_email, run_migrations, seed_defaults, verify_database,
    DbConfig,
};
use pos_runtime::{
    file_sha256_hex, pack_app_payload_tar, stage_update_package, ManagedPostgres, PostgresMode,
    QzSigner, RuntimePaths,
};
use pos_server::{build_router_with_spa, serve_router, AppState, ServerConfig};
use serde::Deserialize;

#[derive(Deserialize)]
struct ResetPasswordInput {
    email: String,
    password: String,
}

fn require_db_config() -> Result<DbConfig, ExitCode> {
    match DbConfig::from_env() {
        Some(cfg) => Ok(cfg),
        None => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "reason": "DATABASE_URL is not configured"
                })
            );
            Err(ExitCode::from(2))
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("version");

    match command {
        "version" => {
            println!("{APP_VERSION}");
            ExitCode::SUCCESS
        }
        "status" => {
            let paths = RuntimePaths::resolve_default();
            let mode = PostgresMode::from_env();
            let payload = serde_json::json!({
                "version": APP_VERSION,
                "channel": detect_channel(APP_VERSION).as_str(),
                "postgres_mode": mode.as_str(),
                "config_dir": paths.config_dir,
                "data_dir": paths.data_dir,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).expect("serialize status")
            );
            ExitCode::SUCCESS
        }
        "migrate" => {
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result = run_migrations(&pool).await;
                    pool.close().await;
                    match result {
                        Ok(()) => {
                            println!("{}", serde_json::json!({ "ok": true, "action": "migrate" }));
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("Migration failed: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "seed" => {
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result = seed_defaults(&pool).await;
                    pool.close().await;
                    match result {
                        Ok(report) => {
                            println!(
                                "{}",
                                serde_json::to_string(&report).expect("serialize seed report")
                            );
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("Seed failed: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "initialize-admin" => {
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result = ensure_initial_admin(&pool).await;
                    pool.close().await;
                    match result {
                        Ok(info) => {
                            println!(
                                "{}",
                                serde_json::to_string(&info).expect("serialize admin info")
                            );
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("Initial admin bootstrap failed: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "reset-password" => {
            let mut input = String::new();
            if let Err(err) = io::stdin().read_to_string(&mut input) {
                eprintln!("Failed to read stdin: {err}");
                return ExitCode::from(2);
            }
            let payload: ResetPasswordInput = match serde_json::from_str(&input) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("Invalid JSON on stdin: {err}");
                    return ExitCode::from(2);
                }
            };
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result =
                        reset_password_by_email(&pool, &payload.email, &payload.password).await;
                    pool.close().await;
                    match result {
                        Ok(info) => {
                            println!(
                                "{}",
                                serde_json::to_string(&info).expect("serialize reset result")
                            );
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("Password reset failed: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "verify-db" => {
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result = verify_database(&pool).await;
                    pool.close().await;
                    match result {
                        Ok(report) => {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&report)
                                    .expect("serialize verify report")
                            );
                            if report.ok {
                                ExitCode::SUCCESS
                            } else {
                                ExitCode::FAILURE
                            }
                        }
                        Err(err) => {
                            eprintln!("Database verification failed: {err}");
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "process-jobs" => {
            let daemon = args.iter().any(|a| a == "--daemon");
            let max_jobs: usize = args
                .iter()
                .find_map(|a| a.strip_prefix("--max="))
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(100);

            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    if let Err(err) = ensure_maintenance_jobs(&pool).await {
                        eprintln!("Failed to ensure maintenance jobs: {err}");
                        pool.close().await;
                        return ExitCode::FAILURE;
                    }

                    if daemon {
                        let mut processed: usize = 0;
                        loop {
                            tokio::select! {
                                _ = tokio::signal::ctrl_c() => {
                                    break;
                                }
                                res = process_next_job(&pool) => {
                                    match res {
                                        Ok(outcome) if outcome.processed => {
                                            processed += 1;
                                        }
                                        Ok(_) => {
                                            tokio::select! {
                                                _ = tokio::signal::ctrl_c() => break,
                                                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                                            }
                                        }
                                        Err(err) => {
                                            eprintln!("Job worker error: {err}");
                                            tokio::select! {
                                                _ = tokio::signal::ctrl_c() => break,
                                                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        pool.close().await;
                        println!(
                            "{}",
                            serde_json::json!({
                                "ok": true,
                                "action": "process-jobs",
                                "daemon": true,
                                "processed": processed
                            })
                        );
                        ExitCode::SUCCESS
                    } else {
                        let result = process_all_pending(&pool, max_jobs).await;
                        pool.close().await;
                        match result {
                            Ok(processed) => {
                                println!(
                                    "{}",
                                    serde_json::json!({
                                        "ok": true,
                                        "action": "process-jobs",
                                        "processed": processed
                                    })
                                );
                                ExitCode::SUCCESS
                            }
                            Err(err) => {
                                eprintln!("Job processing failed: {err}");
                                ExitCode::FAILURE
                            }
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "serve" => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
                .try_init();

            let host = args
                .iter()
                .find_map(|a| a.strip_prefix("--host="))
                .unwrap_or("0.0.0.0");
            let port: u16 = args
                .iter()
                .find_map(|a| a.strip_prefix("--port="))
                .and_then(|s| s.parse().ok())
                .unwrap_or(8000);
            let static_dir = args
                .iter()
                .find_map(|a| a.strip_prefix("--static-dir="))
                .map(PathBuf::from)
                .or_else(|| {
                    let candidate = PathBuf::from("frontend/dist");
                    candidate.exists().then_some(candidate)
                });

            let bind_addr: SocketAddr = match format!("{host}:{port}").parse() {
                Ok(a) => a,
                Err(err) => {
                    eprintln!("Invalid bind address {host}:{port}: {err}");
                    return ExitCode::from(2);
                }
            };
            let Ok(cfg) = require_db_config() else {
                return ExitCode::from(2);
            };
            let pool = match connect_pool(&cfg).await {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Database connection failed: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(err) = run_migrations(&pool).await {
                eprintln!("Migration failed: {err}");
                pool.close().await;
                return ExitCode::FAILURE;
            }
            if let Err(err) = seed_defaults(&pool).await {
                eprintln!("Seed failed: {err}");
                pool.close().await;
                return ExitCode::FAILURE;
            }
            if let Ok(admin) = ensure_initial_admin(&pool).await {
                if admin.created {
                    tracing::info!(
                        email = admin.email.as_deref().unwrap_or("admin@pos.local"),
                        "Initial admin provisioned"
                    );
                }
            }
            let _ = ensure_maintenance_jobs(&pool).await;

            let paths = RuntimePaths::resolve_default();
            let _ = paths.ensure_dirs();
            let qz_signer = QzSigner::load_or_generate(&paths.config_dir)
                .ok()
                .map(Arc::new);
            let server_cfg = ServerConfig::from_runtime(&paths.config_dir);
            let state = AppState::with_runtime(
                pool.clone(),
                server_cfg,
                paths,
                Some(cfg.database_url().to_string()),
                qz_signer,
            );
            let router = build_router_with_spa(state, static_dir);

            let worker_pool = pool.clone();
            let worker = tokio::spawn(async move {
                loop {
                    match process_next_job(&worker_pool).await {
                        Ok(outcome) if outcome.processed => {}
                        _ => tokio::time::sleep(Duration::from_secs(10)).await,
                    }
                }
            });

            let listener = match tokio::net::TcpListener::bind(bind_addr).await {
                Ok(l) => l,
                Err(err) => {
                    eprintln!("Failed to bind {bind_addr}: {err}");
                    worker.abort();
                    pool.close().await;
                    return ExitCode::FAILURE;
                }
            };
            tracing::info!("POS server listening on http://{bind_addr}");
            let _ = tokio::select! {
                res = serve_router(listener, router) => res,
                _ = tokio::signal::ctrl_c() => Ok(()),
            };
            worker.abort();
            pool.close().await;
            ExitCode::SUCCESS
        }
        "smoke-embedded" => {
            let root = args
                .iter()
                .find_map(|a| a.strip_prefix("--root="))
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::temp_dir().join(format!("pos-smoke-embedded-{}", std::process::id()))
                });
            let cycles: usize = args
                .iter()
                .find_map(|a| a.strip_prefix("--cycles="))
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(3);

            match run_smoke_embedded(root, cycles).await {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize smoke report")
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Embedded PostgreSQL smoke test failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        "verify-delta" => {
            let install_dir = args
                .iter()
                .find_map(|a| a.strip_prefix("--install-dir="))
                .map(PathBuf::from);
            let delta_file = args
                .iter()
                .find_map(|a| a.strip_prefix("--delta="))
                .map(PathBuf::from);
            let payload_zst = args
                .iter()
                .find_map(|a| a.strip_prefix("--payload-zst="))
                .map(PathBuf::from);
            let expected_tar_sha = args
                .iter()
                .find_map(|a| a.strip_prefix("--expected-tar-sha256="));
            let expected_src_sha = args
                .iter()
                .find_map(|a| a.strip_prefix("--expected-source-sha256="));

            let Some(install_dir) = install_dir else {
                eprintln!("Usage: pos-cli verify-delta --install-dir=<dir> [--delta=<file.xdelta> | --payload-zst=<file.tar.zst>] [--expected-tar-sha256=<hex>]");
                return ExitCode::from(2);
            };
            let work =
                std::env::temp_dir().join(format!("pos-verify-delta-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&work);
            if let Err(err) = std::fs::create_dir_all(&work) {
                eprintln!("Failed to create work dir: {err}");
                return ExitCode::FAILURE;
            }

            let res = if let Some(delta_path) = delta_file {
                stage_update_package(
                    &delta_path,
                    &install_dir,
                    &work,
                    None,
                    expected_src_sha,
                    expected_tar_sha,
                )
            } else if let Some(zst_path) = payload_zst {
                stage_update_package(&zst_path, &install_dir, &work, None, None, expected_tar_sha)
            } else {
                let packed_tar = work.join("packed.tar");
                match pack_app_payload_tar(&install_dir, &packed_tar) {
                    Ok(info) => {
                        let verified_sha = file_sha256_hex(&packed_tar).unwrap_or_default();
                        let _ = std::fs::remove_dir_all(&work);
                        println!(
                            "{}",
                            serde_json::json!({
                                "ok": true,
                                "action": "pack-payload",
                                "files": info.files,
                                "size": info.size,
                                "sha256": verified_sha,
                            })
                        );
                        return ExitCode::SUCCESS;
                    }
                    Err(err) => Err(err),
                }
            };

            let _ = std::fs::remove_dir_all(&work);
            match res {
                Ok(staged) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "action": "verify-delta",
                            "kind": staged.kind,
                            "version": staged.version,
                            "files_extracted": staged.files_extracted,
                            "source_tar_sha256": staged.source_tar_sha256,
                            "target_tar_sha256": staged.target_tar_sha256,
                        }))
                        .expect("serialize verify-delta")
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("verify-delta failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!(
                "Unknown command: {other}. Available: version, status, migrate, seed, initialize-admin, reset-password, verify-db, process-jobs, serve, smoke-embedded, verify-delta"
            );
            ExitCode::from(2)
        }
    }
}

async fn run_smoke_embedded(root: PathBuf, cycles: usize) -> Result<serde_json::Value, String> {
    std::env::remove_var("DATABASE_URL");
    let start = Instant::now();
    let paths = RuntimePaths::from_roots(root.join("cfg"), root.join("data"));
    paths
        .ensure_dirs()
        .map_err(|err| format!("ensure_dirs failed: {err}"))?;

    // 1. Cold start + full bootstrap (initdb -> pos_db -> migrate -> seed -> admin -> jobs)
    let pg1 = ManagedPostgres::start(&paths)?;
    if *pg1.mode() != PostgresMode::Embedded {
        return Err(format!("expected embedded mode, got {:?}", pg1.mode()));
    }
    let port1 = pg1.port().ok_or("missing embedded port on cold start")?;
    let pool1 = connect_pool(&DbConfig::new(pg1.database_url().to_string()))
        .await
        .map_err(|err| format!("cold connect failed: {err}"))?;
    run_migrations(&pool1)
        .await
        .map_err(|err| format!("migrate failed: {err}"))?;
    seed_defaults(&pool1)
        .await
        .map_err(|err| format!("seed failed: {err}"))?;
    let admin = ensure_initial_admin(&pool1)
        .await
        .map_err(|err| format!("initialize-admin failed: {err}"))?;
    if !admin.created {
        return Err("expected initial admin to be created on cold start".to_string());
    }
    let report1 = verify_database(&pool1)
        .await
        .map_err(|err| format!("verify-db failed: {err}"))?;
    if !report1.ok {
        return Err(format!("verify-db reported errors: {report1:?}"));
    }
    let _ = process_all_pending(&pool1, 20)
        .await
        .map_err(|err| format!("process-jobs failed: {err}"))?;
    pool1.close().await;

    // 2. Live orphan recovery: start a second handle while pg1 is still alive (no shutdown).
    let mut pg2 = ManagedPostgres::start(&paths)?;
    let port2 = pg2
        .port()
        .ok_or("missing embedded port on orphan recovery")?;
    let pool2 = connect_pool(&DbConfig::new(pg2.database_url().to_string()))
        .await
        .map_err(|err| format!("orphan recovery connect failed: {err}"))?;
    let report2 = verify_database(&pool2)
        .await
        .map_err(|err| format!("orphan recovery verify-db failed: {err}"))?;
    if !report2.ok {
        return Err(format!("orphan recovery verify-db failed: {report2:?}"));
    }
    pool2.close().await;
    // pg2 now owns the live embedded server; forget pg1 so we shut down exactly once.
    std::mem::forget(pg1);
    pg2.shutdown();

    // 3. Stale postmaster.pid recovery.
    let pid_file = paths.pgdata_dir.join("postmaster.pid");
    std::fs::write(&pid_file, "999999\nfake\n0\n54321\n\n127.0.0.1\n\nready\n")
        .map_err(|err| format!("write stale postmaster.pid failed: {err}"))?;
    let mut pg3 = ManagedPostgres::start(&paths)?;
    let pool3 = connect_pool(&DbConfig::new(pg3.database_url().to_string()))
        .await
        .map_err(|err| format!("stale pid connect failed: {err}"))?;
    let report3 = verify_database(&pool3)
        .await
        .map_err(|err| format!("stale pid verify-db failed: {err}"))?;
    if !report3.ok {
        return Err(format!("stale pid verify-db failed: {report3:?}"));
    }
    pool3.close().await;
    pg3.shutdown();

    // 4. Repeated start/verify/stop stress cycles.
    for cycle in 1..=cycles {
        let mut pg = ManagedPostgres::start(&paths)
            .map_err(|err| format!("stress cycle {cycle} start failed: {err}"))?;
        let pool = connect_pool(&DbConfig::new(pg.database_url().to_string()))
            .await
            .map_err(|err| format!("stress cycle {cycle} connect failed: {err}"))?;
        let rep = verify_database(&pool)
            .await
            .map_err(|err| format!("stress cycle {cycle} verify-db failed: {err}"))?;
        pool.close().await;
        pg.shutdown();
        if !rep.ok {
            return Err(format!("stress cycle {cycle} verify-db not ok: {rep:?}"));
        }
    }

    Ok(serde_json::json!({
        "ok": true,
        "action": "smoke-embedded",
        "cold_port": port1,
        "orphan_recovery_port": port2,
        "stale_pid_recovered": true,
        "cycles": cycles,
        "elapsed_ms": start.elapsed().as_millis(),
    }))
}
