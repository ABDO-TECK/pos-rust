use std::net::SocketAddr;

use pos_core::{detect_channel, APP_VERSION};
use pos_runtime::PostgresMode;
use pos_server::{start_server, AppState};
use serde::Serialize;
use tauri::{Manager, State};

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    pub api_base_url: String,
    pub version: String,
    pub channel: String,
    pub runtime_mode: String,
}

#[tauri::command]
fn get_app_version() -> &'static str {
    APP_VERSION
}

#[tauri::command]
fn get_runtime_info(info: State<'_, RuntimeInfo>) -> RuntimeInfo {
    info.inner().clone()
}

/// Runs the Tauri 2 desktop application with an embedded Axum API server.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let bind_addr: SocketAddr = "127.0.0.1:0".parse().expect("valid loopback address");
    let mode = PostgresMode::from_env();

    tauri::Builder::default()
        .setup(move |app| {
            let api_base_url = tauri::async_runtime::block_on(async {
                let (addr, _handle) = start_server(bind_addr, AppState::default())
                    .await
                    .expect("start embedded Axum server");
                format!("http://{addr}")
            });

            tracing::info!("Embedded Axum server listening at {api_base_url}");

            app.manage(RuntimeInfo {
                api_base_url,
                version: APP_VERSION.to_string(),
                channel: detect_channel(APP_VERSION).as_str().to_string(),
                runtime_mode: mode.as_str().to_string(),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![get_app_version, get_runtime_info])
        .run(tauri::generate_context!())
        .expect("error while running POS Desktop");
}
