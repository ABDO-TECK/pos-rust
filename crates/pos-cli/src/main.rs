use std::process::ExitCode;

use pos_core::{detect_channel, APP_VERSION};
use pos_db::{check_health, connect_pool, DbConfig};
use pos_runtime::{PostgresMode, RuntimePaths};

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
        "verify-db" => {
            let Some(cfg) = DbConfig::from_env() else {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "reason": "DATABASE_URL is not configured"
                    })
                );
                return ExitCode::from(2);
            };
            match connect_pool(&cfg).await {
                Ok(pool) => {
                    let result = check_health(&pool).await;
                    pool.close().await;
                    match result {
                        Ok(()) => {
                            println!(
                                "{}",
                                serde_json::json!({
                                    "ok": true,
                                    "database": "postgresql"
                                })
                            );
                            ExitCode::SUCCESS
                        }
                        Err(err) => {
                            eprintln!("Database health check failed: {err}");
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
        other => {
            eprintln!("Unknown command: {other}. Available: version, status, verify-db");
            ExitCode::from(2)
        }
    }
}
