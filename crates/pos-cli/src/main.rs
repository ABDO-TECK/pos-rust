use std::io::{self, Read};
use std::process::ExitCode;
use std::time::Duration;

use pos_core::{detect_channel, APP_VERSION};
use pos_db::{
    connect_pool, ensure_initial_admin, ensure_maintenance_jobs, process_all_pending,
    process_next_job, reset_password_by_email, run_migrations, seed_defaults, verify_database,
    DbConfig,
};
use pos_runtime::{PostgresMode, RuntimePaths};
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
        other => {
            eprintln!(
                "Unknown command: {other}. Available: version, status, migrate, seed, initialize-admin, reset-password, verify-db, process-jobs"
            );
            ExitCode::from(2)
        }
    }
}
