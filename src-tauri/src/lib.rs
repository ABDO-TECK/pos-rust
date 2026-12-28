use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use pos_core::{detect_channel, APP_VERSION};
use pos_db::{
    connect_pool, ensure_initial_admin, ensure_maintenance_jobs, process_next_job,
    reset_password_by_email, run_migrations, seed_defaults, DbConfig, InitialAdminResult, PgPool,
};
use pos_runtime::{
    check_github_release, configure_lan_firewall, create_backup_bytes, list_backups,
    perform_factory_reset, remove_lan_firewall, restore_backup_file, BackupSnapshotInfo,
    ManagedPostgres, PostgresMode, QzSigner, RuntimePaths, UpdateCheckSummary,
};
use pos_server::{
    build_router_with_spa, start_server, AppState, LanAccessStatus, LanHttpsServer, ServerConfig,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const DEFAULT_LAN_PORT: u16 = 8443;

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    pub api_base_url: String,
    pub version: String,
    pub channel: String,
    pub runtime_mode: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StartupStatus {
    pub stage: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryState {
    pub stage: String,
    pub message: String,
    pub timestamp: String,
    pub postgres_mode: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialAdminNotice {
    pub email: String,
    pub name: String,
    pub password: String,
    pub force_password_change: bool,
}

#[derive(Debug, Deserialize)]
pub struct RecoverPasswordPayload {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct FactoryResetPayload {
    #[serde(rename = "confirmationToken")]
    pub confirmation_token: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveBackupDialogResult {
    pub saved: bool,
    pub cancelled: bool,
    pub path: Option<String>,
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PickedBackupFile {
    pub cancelled: bool,
    pub path: Option<String>,
    pub filename: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopSession {
    pub access_token: String,
    pub refresh_token: String,
}

#[derive(Clone)]
pub struct DesktopState {
    pub paths: RuntimePaths,
    pub runtime_info: Arc<Mutex<RuntimeInfo>>,
    pub startup_status: Arc<std::sync::Mutex<StartupStatus>>,
    pub recovery_state: Arc<std::sync::Mutex<Option<RecoveryState>>>,
    pub desktop_session: Arc<Mutex<Option<DesktopSession>>>,
    pub postgres: Arc<Mutex<Option<ManagedPostgres>>>,
    pub pool: Arc<Mutex<Option<PgPool>>>,
    pub server_state: Arc<Mutex<Option<AppState>>>,
    pub server_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    pub worker_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    pub lan_server: Arc<Mutex<Option<LanHttpsServer>>>,
    pub qz_signer: Arc<Mutex<Option<Arc<QzSigner>>>>,
    pub initial_admin: Arc<Mutex<Option<InitialAdminResult>>>,
    pub allow_exit: Arc<AtomicBool>,
    pub shutdown_done: Arc<AtomicBool>,
}

impl DesktopState {
    fn new(paths: RuntimePaths) -> Self {
        let mode = PostgresMode::from_env();
        Self {
            paths,
            runtime_info: Arc::new(Mutex::new(RuntimeInfo {
                api_base_url: String::new(),
                version: APP_VERSION.to_string(),
                channel: detect_channel(APP_VERSION).as_str().to_string(),
                runtime_mode: mode.as_str().to_string(),
            })),
            startup_status: Arc::new(std::sync::Mutex::new(StartupStatus {
                stage: "init".to_string(),
                message: "جاري التهيئة...".to_string(),
            })),
            recovery_state: Arc::new(std::sync::Mutex::new(None)),
            desktop_session: Arc::new(Mutex::new(None)),
            postgres: Arc::new(Mutex::new(None)),
            pool: Arc::new(Mutex::new(None)),
            server_state: Arc::new(Mutex::new(None)),
            server_handle: Arc::new(Mutex::new(None)),
            worker_handle: Arc::new(Mutex::new(None)),
            lan_server: Arc::new(Mutex::new(None)),
            qz_signer: Arc::new(Mutex::new(None)),
            initial_admin: Arc::new(Mutex::new(None)),
            allow_exit: Arc::new(AtomicBool::new(false)),
            shutdown_done: Arc::new(AtomicBool::new(false)),
        }
    }

    fn set_status(&self, stage: &'static str, message: &'static str) {
        if let Ok(mut guard) = self.startup_status.lock() {
            guard.stage = stage.to_string();
            guard.message = message.to_string();
        }
    }

    fn record_failure(&self, stage: String, message: String) {
        let mode = PostgresMode::from_env();
        if let Ok(mut guard) = self.recovery_state.lock() {
            *guard = Some(RecoveryState {
                stage,
                message,
                timestamp: Utc::now().to_rfc3339(),
                postgres_mode: mode.as_str().to_string(),
                version: APP_VERSION.to_string(),
            });
        }
    }
}

async fn run_bootstrap(desktop: DesktopState) -> Result<String, (String, String)> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || handle.block_on(bootstrap_runtime(desktop)))
        .await
        .map_err(|err| ("runtime".to_string(), err.to_string()))?
}

async fn bootstrap_runtime(desktop: DesktopState) -> Result<String, (String, String)> {
    desktop.set_status("directories", "جاري تجهيز مجلدات البيانات...");
    desktop
        .paths
        .ensure_dirs()
        .map_err(|err| ("directories".to_string(), err.to_string()))?;

    desktop.set_status("postgres", "جاري تشغيل قاعدة البيانات PostgreSQL...");
    let managed =
        ManagedPostgres::start(&desktop.paths).map_err(|err| ("postgres".to_string(), err))?;
    let db_url = managed.database_url().to_string();
    let mode_str = managed.mode().as_str().to_string();
    *desktop.postgres.lock().await = Some(managed);

    desktop.set_status("connect", "جاري الاتصال بقاعدة البيانات...");
    let cfg = DbConfig::new(db_url.clone());
    let pool = connect_pool(&cfg)
        .await
        .map_err(|err| ("connect".to_string(), err.to_string()))?;

    desktop.set_status("migrate", "جاري تطبيق الترحيلات والتحقق من المخطط...");
    run_migrations(&pool)
        .await
        .map_err(|err| ("migrate".to_string(), err.to_string()))?;
    seed_defaults(&pool)
        .await
        .map_err(|err| ("seed".to_string(), err.to_string()))?;
    let admin = ensure_initial_admin(&pool)
        .await
        .map_err(|err| ("admin".to_string(), err.to_string()))?;
    if admin.created {
        *desktop.initial_admin.lock().await = Some(admin);
    }
    let _ = ensure_maintenance_jobs(&pool).await;

    desktop.set_status("certs", "جاري تهيئة شهادات الطباعة والتشفير...");
    let qz_signer = QzSigner::load_or_generate(&desktop.paths.config_dir)
        .ok()
        .map(Arc::new);
    *desktop.qz_signer.lock().await = qz_signer.clone();

    desktop.set_status("server", "جاري تشغيل خادم API المحلي...");
    let server_cfg = ServerConfig::from_env();
    let app_state = AppState::with_runtime(
        pool.clone(),
        server_cfg,
        desktop.paths.clone(),
        Some(db_url),
        qz_signer,
    );
    let bind_addr: SocketAddr = "127.0.0.1:0".parse().expect("valid loopback");
    let (local_addr, server_handle) = start_server(bind_addr, app_state.clone())
        .await
        .map_err(|err| ("server".to_string(), err.to_string()))?;
    let api_base_url = format!("http://{local_addr}");

    // Spawn lightweight background job worker and keep handle for clean exit.
    let worker_pool = pool.clone();
    let worker_handle = tokio::spawn(async move {
        loop {
            match process_next_job(&worker_pool).await {
                Ok(outcome) if outcome.processed => {}
                _ => tokio::time::sleep(Duration::from_secs(10)).await,
            }
        }
    });

    if let Some(prev) = desktop.server_handle.lock().await.replace(server_handle) {
        prev.abort();
    }
    if let Some(prev) = desktop.worker_handle.lock().await.replace(worker_handle) {
        prev.abort();
    }
    *desktop.pool.lock().await = Some(pool);
    *desktop.server_state.lock().await = Some(app_state);
    *desktop.runtime_info.lock().await = RuntimeInfo {
        api_base_url: api_base_url.clone(),
        version: APP_VERSION.to_string(),
        channel: detect_channel(APP_VERSION).as_str().to_string(),
        runtime_mode: mode_str,
    };
    if let Ok(mut guard) = desktop.recovery_state.lock() {
        *guard = None;
    }
    desktop.set_status("ready", "تم التشغيل بنجاح");

    Ok(api_base_url)
}

fn reveal_main_and_close_splash(app: &AppHandle, show_recovery: bool) {
    if let Some(main_win) = app.get_webview_window("main") {
        if show_recovery {
            let _ = main_win.eval("window.location.replace('/recovery.html');");
        }
        let _ = main_win.show();
        let _ = main_win.set_focus();
    }
    if let Some(splash_win) = app.get_webview_window("splash") {
        let _ = splash_win.close();
    }
}

fn show_and_focus_main(app: &AppHandle) {
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.unminimize();
        let _ = main_win.show();
        let _ = main_win.set_focus();
    }
}

async fn shutdown_all_services(state: &DesktopState) {
    if state.shutdown_done.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(worker) = state.worker_handle.lock().await.take() {
        worker.abort();
    }
    if let Some(server) = state.server_handle.lock().await.take() {
        server.abort();
    }
    if let Some(lan) = state.lan_server.lock().await.take() {
        lan.stop().await;
    }
    if let Some(pool) = state.pool.lock().await.take() {
        let _ = tokio::time::timeout(Duration::from_secs(3), pool.close()).await;
    }
    if let Some(mut pg) = state.postgres.lock().await.take() {
        pg.shutdown();
    }
    *state.desktop_session.lock().await = None;
}

fn setup_system_tray(app: &AppHandle, state: DesktopState) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, "tray_open", "فتح النظام", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray_quit", "إغلاق النظام نهائياً", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &separator, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("pos-desktop-tray")
        .menu(&menu)
        .tooltip("نظام نقاط البيع - POS Desktop")
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "tray_open" => show_and_focus_main(app),
            "tray_quit" => {
                let exit_state = state.clone();
                let exit_app = app.clone();
                exit_state.allow_exit.store(true, Ordering::SeqCst);
                tauri::async_runtime::spawn(async move {
                    shutdown_all_services(&exit_state).await;
                    exit_app.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => show_and_focus_main(tray.app_handle()),
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    let _ = builder.build(app)?;
    Ok(())
}

#[tauri::command]
fn get_app_version() -> &'static str {
    APP_VERSION
}

#[tauri::command]
async fn set_desktop_session(
    state: State<'_, DesktopState>,
    access_token: String,
    refresh_token: String,
) -> Result<bool, String> {
    if access_token.trim().is_empty() {
        return Err("Invalid desktop access token".to_string());
    }
    *state.desktop_session.lock().await = Some(DesktopSession {
        access_token,
        refresh_token,
    });
    Ok(true)
}

#[tauri::command]
async fn get_desktop_session(
    state: State<'_, DesktopState>,
) -> Result<Option<DesktopSession>, String> {
    Ok(state.desktop_session.lock().await.clone())
}

#[tauri::command]
async fn clear_desktop_session(state: State<'_, DesktopState>) -> Result<bool, String> {
    *state.desktop_session.lock().await = None;
    Ok(true)
}

#[tauri::command]
async fn get_runtime_info(state: State<'_, DesktopState>) -> Result<RuntimeInfo, String> {
    Ok(state.runtime_info.lock().await.clone())
}

#[tauri::command]
fn get_startup_status(state: State<'_, DesktopState>) -> Result<StartupStatus, String> {
    state
        .startup_status
        .lock()
        .map(|g| g.clone())
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn get_recovery_state(state: State<'_, DesktopState>) -> Result<Option<RecoveryState>, String> {
    state
        .recovery_state
        .lock()
        .map(|g| g.clone())
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn get_recovery_diagnostics(
    state: State<'_, DesktopState>,
) -> Result<serde_json::Value, String> {
    let runtime_info = state.runtime_info.lock().await.clone();
    let recovery = state
        .recovery_state
        .lock()
        .map(|g| g.clone())
        .unwrap_or(None);
    let backups = list_backups(&state.paths.backups_dir);
    Ok(json!({
        "version": APP_VERSION,
        "runtime_info": runtime_info,
        "paths": state.paths,
        "recovery": recovery,
        "backups_count": backups.len(),
        "latest_backup": backups.first(),
    }))
}

#[tauri::command]
async fn retry_startup(app: AppHandle, state: State<'_, DesktopState>) -> Result<bool, String> {
    let desktop = state.inner().clone();
    match run_bootstrap(desktop.clone()).await {
        Ok(_) => {
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.eval("window.location.href = 'index.html';");
            }
            Ok(true)
        }
        Err((stage, msg)) => {
            desktop.record_failure(stage, msg.clone());
            Err(msg)
        }
    }
}

#[tauri::command]
async fn get_qz_cert(state: State<'_, DesktopState>) -> Result<Option<String>, String> {
    if let Some(signer) = state.qz_signer.lock().await.clone() {
        return Ok(Some(signer.certificate_pem().to_string()));
    }
    let signer = QzSigner::load_or_generate(&state.paths.config_dir)?;
    let pem = signer.certificate_pem().to_string();
    *state.qz_signer.lock().await = Some(Arc::new(signer));
    Ok(Some(pem))
}

#[tauri::command]
async fn sign_qz_message(
    state: State<'_, DesktopState>,
    to_sign: String,
) -> Result<Option<String>, String> {
    let signer = match state.qz_signer.lock().await.clone() {
        Some(s) => s,
        None => {
            let s = Arc::new(QzSigner::load_or_generate(&state.paths.config_dir)?);
            *state.qz_signer.lock().await = Some(s.clone());
            s
        }
    };
    Ok(signer.sign_digest(&to_sign).ok())
}

fn resolve_lan_static_dir() -> Option<PathBuf> {
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let installed = exe_dir.join("frontend");
            if installed.join("index.html").exists() {
                return Some(installed);
            }
            if let Some(parent) = exe_dir.parent() {
                let workspace_dist = parent.join("frontend").join("dist");
                if workspace_dist.join("index.html").exists() {
                    return Some(workspace_dist);
                }
            }
        }
    }
    let fallback = PathBuf::from("frontend/dist");
    if fallback.join("index.html").exists() {
        return Some(fallback);
    }
    None
}

#[tauri::command]
async fn enable_lan_access(state: State<'_, DesktopState>) -> Result<LanAccessStatus, String> {
    if let Some(existing) = state.lan_server.lock().await.as_ref() {
        return Ok(LanAccessStatus {
            enabled: true,
            port: existing.port(),
            protocol: "https",
            firewall_configured: true,
            firewall_required: false,
            error: None,
        });
    }

    let Some(app_state) = state.server_state.lock().await.clone() else {
        return Err("الخادم المحلي غير جاهز بعد".to_string());
    };

    let bind_addr: SocketAddr = format!("0.0.0.0:{DEFAULT_LAN_PORT}")
        .parse()
        .map_err(|e| format!("{e}"))?;
    let router = build_router_with_spa(app_state, resolve_lan_static_dir());
    let server = LanHttpsServer::start(bind_addr, &state.paths.config_dir, router).await?;
    let port = server.port();
    *state.lan_server.lock().await = Some(server);

    let fw_ok = configure_lan_firewall(&state.paths.config_dir, port).unwrap_or(false);
    Ok(LanAccessStatus {
        enabled: true,
        port,
        protocol: "https",
        firewall_configured: fw_ok,
        firewall_required: !fw_ok,
        error: if fw_ok {
            None
        } else {
            Some("تم تشغيل الخدمة، لكن تعذر إضافة قاعدة جدار الحماية تلقائياً.".to_string())
        },
    })
}

#[tauri::command]
async fn disable_lan_access(state: State<'_, DesktopState>) -> Result<LanAccessStatus, String> {
    let port = match state.lan_server.lock().await.take() {
        Some(server) => {
            let p = server.port();
            server.stop().await;
            p
        }
        None => DEFAULT_LAN_PORT,
    };
    let fw_removed = remove_lan_firewall(&state.paths.config_dir, port).unwrap_or(false);
    Ok(LanAccessStatus {
        enabled: false,
        port,
        protocol: "https",
        firewall_configured: !fw_removed,
        firewall_required: !fw_removed,
        error: None,
    })
}

#[tauri::command]
async fn get_lan_status(state: State<'_, DesktopState>) -> Result<LanAccessStatus, String> {
    if let Some(server) = state.lan_server.lock().await.as_ref() {
        return Ok(LanAccessStatus {
            enabled: true,
            port: server.port(),
            protocol: "https",
            firewall_configured: true,
            firewall_required: false,
            error: None,
        });
    }
    Ok(LanAccessStatus {
        enabled: false,
        port: DEFAULT_LAN_PORT,
        protocol: "https",
        firewall_configured: false,
        firewall_required: false,
        error: None,
    })
}

#[tauri::command]
async fn get_initial_admin(
    state: State<'_, DesktopState>,
) -> Result<Option<InitialAdminNotice>, String> {
    let guard = state.initial_admin.lock().await;
    Ok(guard.as_ref().and_then(|a| {
        Some(InitialAdminNotice {
            email: a.email.clone()?,
            name: a.name.clone().unwrap_or_else(|| "مدير النظام".to_string()),
            password: a.password.clone()?,
            force_password_change: a.force_password_change.unwrap_or(true),
        })
    }))
}

#[tauri::command]
async fn acknowledge_initial_admin(state: State<'_, DesktopState>) -> Result<bool, String> {
    *state.initial_admin.lock().await = None;
    Ok(true)
}

#[tauri::command]
async fn recover_password(
    state: State<'_, DesktopState>,
    payload: RecoverPasswordPayload,
) -> Result<bool, String> {
    let Some(pool) = state.pool.lock().await.clone() else {
        return Err("قاعدة البيانات غير متصلة".to_string());
    };
    reset_password_by_email(&pool, &payload.email, &payload.password)
        .await
        .map_err(|err| err.to_string())?;
    Ok(true)
}

#[tauri::command]
async fn create_local_backup(state: State<'_, DesktopState>) -> Result<String, String> {
    let Some(pool) = state.pool.lock().await.clone() else {
        return Err("قاعدة البيانات غير متصلة".to_string());
    };
    let db_url = state
        .server_state
        .lock()
        .await
        .as_ref()
        .and_then(|s| s.database_url.clone());
    let (filename, _) =
        create_backup_bytes(&pool, db_url.as_deref(), &state.paths.backups_dir).await?;
    Ok(filename)
}

#[tauri::command]
async fn save_backup_dialog(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<SaveBackupDialogResult, String> {
    let Some(pool) = state.pool.lock().await.clone() else {
        return Err("قاعدة البيانات غير متصلة".to_string());
    };
    let default_name = format!("pos_backup_{}.sql", Utc::now().format("%Y-%m-%d"));
    let dialog_app = app.clone();
    let chosen = tokio::task::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .set_title("حفظ نسخة احتياطية من قاعدة البيانات")
            .add_filter("ملفات SQL", &["sql"])
            .set_file_name(&default_name)
            .blocking_save_file()
    })
    .await
    .map_err(|err| format!("تعذر فتح نافذة حفظ الملف: {err}"))?;

    let Some(file_path) = chosen else {
        return Ok(SaveBackupDialogResult {
            saved: false,
            cancelled: true,
            path: None,
            filename: None,
        });
    };

    let mut target_path = file_path
        .into_path()
        .map_err(|err| format!("المسار المختار غير صالح: {err}"))?;
    if target_path
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|ext| !ext.eq_ignore_ascii_case("sql"))
    {
        let mut os_name = target_path.into_os_string();
        os_name.push(".sql");
        target_path = PathBuf::from(os_name);
    }

    let server_state = state.server_state.lock().await.clone();
    let db_url = server_state.as_ref().and_then(|s| s.database_url.clone());
    let (backup_name, bytes) =
        create_backup_bytes(&pool, db_url.as_deref(), &state.paths.backups_dir).await?;
    std::fs::write(&target_path, &bytes)
        .map_err(|err| format!("تعذر حفظ الملف في المسار المحدد: {err}"))?;

    let chosen_name = target_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or(backup_name);
    if let Some(app_state) = server_state {
        app_state.log_store.push(
            "server",
            "info",
            &format!("تم حفظ نسخة احتياطية من قاعدة البيانات: {chosen_name}"),
            json!({
                "path": target_path.to_string_lossy().to_string(),
                "size_bytes": bytes.len(),
            }),
        );
    }

    Ok(SaveBackupDialogResult {
        saved: true,
        cancelled: false,
        path: Some(target_path.to_string_lossy().to_string()),
        filename: Some(chosen_name),
    })
}

#[tauri::command]
async fn pick_backup_file(app: AppHandle) -> Result<PickedBackupFile, String> {
    let dialog_app = app.clone();
    let chosen = tokio::task::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .set_title("اختيار ملف نسخة احتياطية SQL للاستعادة")
            .add_filter("ملفات SQL", &["sql"])
            .blocking_pick_file()
    })
    .await
    .map_err(|err| format!("تعذر فتح نافذة اختيار الملف: {err}"))?;

    let Some(file_path) = chosen else {
        return Ok(PickedBackupFile {
            cancelled: true,
            path: None,
            filename: None,
            size_bytes: 0,
        });
    };

    let path = file_path
        .into_path()
        .map_err(|err| format!("المسار المختار غير صالح: {err}"))?;
    let meta = std::fs::metadata(&path)
        .map_err(|_| "تعذر قراءة بيانات ملف النسخة الاحتياطية".to_string())?;
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(PickedBackupFile {
        cancelled: false,
        path: Some(path.to_string_lossy().to_string()),
        filename: Some(filename),
        size_bytes: meta.len(),
    })
}

#[tauri::command]
async fn list_local_backups(
    state: State<'_, DesktopState>,
) -> Result<Vec<BackupSnapshotInfo>, String> {
    Ok(list_backups(&state.paths.backups_dir))
}

#[tauri::command]
async fn restore_backup_from_path(
    state: State<'_, DesktopState>,
    path: String,
) -> Result<String, String> {
    let Some(pool) = state.pool.lock().await.clone() else {
        return Err("قاعدة البيانات غير متصلة".to_string());
    };
    let server_state = state.server_state.lock().await.clone();
    let db_url = server_state.as_ref().and_then(|s| s.database_url.clone());
    let source = PathBuf::from(&path);
    let source_name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.clone());

    match restore_backup_file(pool, db_url, state.paths.backups_dir.clone(), source).await {
        Ok(safety_name) => {
            if let Some(app_state) = server_state {
                app_state.log_store.push(
                    "server",
                    "info",
                    &format!("تمت استعادة قاعدة البيانات بنجاح من الملف: {source_name}"),
                    json!({ "source": source_name, "safety_backup": safety_name }),
                );
            }
            Ok(safety_name)
        }
        Err(err) => {
            if let Some(app_state) = server_state {
                app_state.log_store.push(
                    "server",
                    "error",
                    &format!("فشل استعادة قاعدة البيانات من الملف: {source_name}"),
                    json!({ "source": source_name, "error": err }),
                );
            }
            Err(err)
        }
    }
}

#[tauri::command]
async fn factory_reset(
    state: State<'_, DesktopState>,
    payload: FactoryResetPayload,
) -> Result<bool, String> {
    if payload.confirmation_token != "RESET_POS_DATA" {
        return Err("رمز التأكيد غير صحيح".to_string());
    }
    let Some(pool) = state.pool.lock().await.clone() else {
        return Err("قاعدة البيانات غير متصلة".to_string());
    };
    let db_url = state
        .server_state
        .lock()
        .await
        .as_ref()
        .and_then(|s| s.database_url.clone());
    let admin = perform_factory_reset(&pool, db_url.as_deref(), &state.paths).await?;
    *state.initial_admin.lock().await = Some(admin);
    Ok(true)
}

#[tauri::command]
async fn check_desktop_update() -> Result<UpdateCheckSummary, String> {
    let channel = detect_channel(APP_VERSION).as_str();
    Ok(check_github_release(channel, APP_VERSION).await)
}

/// Runs the Tauri 2 desktop application with managed PostgreSQL, Axum server,
/// splash/recovery consoles, LAN HTTPS, QZ signing, and backup/reset commands.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let paths = RuntimePaths::resolve_default();
    let desktop_state = DesktopState::new(paths);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_and_focus_main(app);
        }))
        .manage(desktop_state.clone())
        .on_window_event({
            let state = desktop_state.clone();
            move |window, event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    if window.label() == "main" && !state.allow_exit.load(Ordering::SeqCst) {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Err(err) = setup_system_tray(&handle, desktop_state.clone()) {
                tracing::warn!("Failed to initialize system tray: {err}");
            }
            let boot_state = desktop_state.clone();
            tauri::async_runtime::spawn(async move {
                match run_bootstrap(boot_state.clone()).await {
                    Ok(url) => {
                        tracing::info!("Embedded Axum server ready at {url}");
                        reveal_main_and_close_splash(&handle, false);
                    }
                    Err((stage, msg)) => {
                        tracing::error!("Startup failed at stage {stage}: {msg}");
                        boot_state.record_failure(stage, msg);
                        reveal_main_and_close_splash(&handle, true);
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_version,
            set_desktop_session,
            get_desktop_session,
            clear_desktop_session,
            get_runtime_info,
            get_startup_status,
            get_recovery_state,
            get_recovery_diagnostics,
            retry_startup,
            get_qz_cert,
            sign_qz_message,
            enable_lan_access,
            disable_lan_access,
            get_lan_status,
            get_initial_admin,
            acknowledge_initial_admin,
            recover_password,
            create_local_backup,
            save_backup_dialog,
            pick_backup_file,
            list_local_backups,
            restore_backup_from_path,
            factory_reset,
            check_desktop_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building POS Desktop");

    app.run(|handle, event| {
        let state = handle.state::<DesktopState>().inner().clone();
        match event {
            RunEvent::ExitRequested { api, .. } => {
                if !state.allow_exit.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
            RunEvent::Exit => {
                tauri::async_runtime::block_on(shutdown_all_services(&state));
            }
            _ => {}
        }
    });
}
