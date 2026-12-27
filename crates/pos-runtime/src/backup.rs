use std::path::Path;
use std::process::Command;

use chrono::Utc;
use pos_db::{
    export_sql_backup, factory_reset_database, generate_random_hex, restore_sql_backup,
    InitialAdminResult, PgPool,
};
use serde::{Deserialize, Serialize};

use crate::postgres::PgBinaries;
use crate::RuntimePaths;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
fn quiet_command(program: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn quiet_command(program: &Path) -> Command {
    Command::new(program)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSnapshotInfo {
    pub filename: String,
    pub path: String,
    pub size_bytes: u64,
    pub created_at: String,
}

fn ensure_backups_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        std::fs::create_dir_all(dir)
            .map_err(|err| format!("تعذر إنشاء مجلد النسخ الاحتياطية: {err}"))?;
    }
    Ok(())
}

/// Generates a PostgreSQL SQL backup using `pg_dump` if available, otherwise falls
/// back cleanly to the transactional pure-SQL exporter in `pos-db`.
pub async fn create_backup_bytes(
    pool: &PgPool,
    database_url: Option<&str>,
    backups_dir: &Path,
) -> Result<(String, Vec<u8>), String> {
    ensure_backups_dir(backups_dir)?;

    let stamp = Utc::now().format("%Y-%m-%d_%H%M%S_%3f");
    let mut filename = format!("pos_backup_{stamp}.sql");
    let mut target_path = backups_dir.join(&filename);
    if target_path.exists() {
        filename = format!("pos_backup_{stamp}_{}.sql", generate_random_hex(3));
        target_path = backups_dir.join(&filename);
    }
    let binaries = PgBinaries::discover();

    let bytes = if let Some(url) = database_url.filter(|u| !u.trim().is_empty()) {
        if PgBinaries::is_available(&binaries.pg_dump) {
            let pg_dump = binaries.pg_dump.clone();
            let owned_url = url.to_string();
            let dump_res = tokio::task::spawn_blocking(move || {
                quiet_command(&pg_dump)
                    .args([
                        "--clean",
                        "--if-exists",
                        "--no-owner",
                        "--no-privileges",
                        "--format=plain",
                        "--dbname",
                        &owned_url,
                    ])
                    .output()
            })
            .await
            .map_err(|err| format!("تعذر انتظار pg_dump: {err}"))?;

            match dump_res {
                Ok(out) if out.status.success() && !out.stdout.is_empty() => out.stdout,
                _ => export_sql_backup(pool)
                    .await
                    .map_err(|err| err.to_string())?
                    .into_bytes(),
            }
        } else {
            export_sql_backup(pool)
                .await
                .map_err(|err| err.to_string())?
                .into_bytes()
        }
    } else {
        export_sql_backup(pool)
            .await
            .map_err(|err| err.to_string())?
            .into_bytes()
    };

    std::fs::write(&target_path, &bytes)
        .map_err(|err| format!("تعذر حفظ النسخة الاحتياطية على القرص: {err}"))?;

    Ok((filename, bytes))
}

/// Lists SQL backup files stored in `backups_dir` newest first.
pub fn list_backups(backups_dir: &Path) -> Vec<BackupSnapshotInfo> {
    let Ok(entries) = std::fs::read_dir(backups_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let created_at = meta
            .modified()
            .ok()
            .map(|t| chrono::DateTime::<Utc>::from(t).to_rfc3339())
            .unwrap_or_default();
        let filename = entry.file_name().to_string_lossy().to_string();
        items.push(BackupSnapshotInfo {
            filename,
            path: path.to_string_lossy().to_string(),
            size_bytes: meta.len(),
            created_at,
        });
    }
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    items
}

/// Restores a SQL backup file after saving a mandatory safety snapshot first.
pub async fn restore_backup_file(
    pool: PgPool,
    database_url: Option<String>,
    backups_dir: std::path::PathBuf,
    source_path: std::path::PathBuf,
) -> Result<String, String> {
    if !source_path.exists() {
        return Err("ملف النسخة الاحتياطية غير موجود".to_string());
    }
    let sql_content = std::fs::read_to_string(&source_path)
        .map_err(|err| format!("تعذر قراءة ملف النسخة الاحتياطية: {err}"))?;

    let (safety_name, _) =
        create_backup_bytes(&pool, database_url.as_deref(), &backups_dir).await?;

    let binaries = PgBinaries::discover();
    let used_psql = if let Some(url) = database_url.as_deref().filter(|u| !u.trim().is_empty()) {
        if PgBinaries::is_available(&binaries.psql) && sql_content.contains("\\connect") {
            let psql = binaries.psql.clone();
            let owned_url = url.to_string();
            let owned_path = source_path.clone();
            let res = tokio::task::spawn_blocking(move || {
                quiet_command(&psql)
                    .args(["--set", "ON_ERROR_STOP=1", "--dbname", &owned_url, "--file"])
                    .arg(&owned_path)
                    .output()
            })
            .await
            .map_err(|err| format!("تعذر انتظار psql: {err}"))?;
            match res {
                Ok(out) if out.status.success() => true,
                Ok(out) => {
                    return Err(format!(
                        "فشل استعادة قاعدة البيانات عبر psql: {}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                Err(_) => false,
            }
        } else {
            false
        }
    } else {
        false
    };

    if !used_psql {
        restore_sql_backup(&pool, &sql_content)
            .await
            .map_err(|err| err.to_string())?;
    }

    Ok(safety_name)
}

/// Saves a safety backup, clears operational data, re-seeds defaults, and creates
/// a temporary administrator account.
pub async fn perform_factory_reset(
    pool: &PgPool,
    database_url: Option<&str>,
    paths: &RuntimePaths,
) -> Result<InitialAdminResult, String> {
    let _ = create_backup_bytes(pool, database_url, &paths.backups_dir).await?;
    factory_reset_database(pool)
        .await
        .map_err(|err| err.to_string())
}
