use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::Utc;
use pos_db::{
    export_sql_backup, factory_reset_database, generate_random_hex, is_legacy_mysql_backup,
    restore_sql_backup, verify_database, InitialAdminResult, PgPool,
};
use serde::{Deserialize, Serialize};

use crate::postgres::PgBinaries;
use crate::RuntimePaths;

const MAX_RESTORE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const PSQL_TIMEOUT: Duration = Duration::from_secs(120);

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

/// Detects plain `pg_dump` scripts containing `COPY ... FROM stdin;` or psql meta-commands
/// that cannot be executed directly through `sqlx::raw_sql`.
pub fn needs_psql_client(sql: &str) -> bool {
    sql.contains("FROM stdin;")
        || sql.contains("\\connect")
        || sql.lines().any(|line| line.trim() == "\\.")
}

fn run_psql_with_timeout(
    psql: &Path,
    url: &str,
    sql_file: &Path,
    log_dir: &Path,
) -> Result<(), String> {
    ensure_backups_dir(log_dir)?;
    let err_path = log_dir.join(format!("psql_restore_{}.log", generate_random_hex(4)));
    let err_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&err_path)
        .map_err(|err| format!("تعذر إنشاء سجل الاستعادة المؤقت: {err}"))?;

    let mut child = quiet_command(psql)
        .args(["--set", "ON_ERROR_STOP=1", "--dbname", url, "--file"])
        .arg(sql_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file))
        .spawn()
        .map_err(|err| format!("تعذر تشغيل psql: {err}"))?;

    let deadline = Instant::now() + PSQL_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&err_path);
                return Err("انتهت مهلة تنفيذ استعادة قاعدة البيانات عبر psql".to_string());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = std::fs::remove_file(&err_path);
                return Err(format!("فشل متابعة عملية psql: {err}"));
            }
        }
    };

    let stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&err_path);
    if !status.success() {
        return Err(format!(
            "فشل استعادة قاعدة البيانات عبر psql: {}",
            stderr.trim()
        ));
    }
    Ok(())
}

/// Generates a portable transactional PostgreSQL SQL backup (never emits `COPY ... FROM stdin;`).
pub async fn create_backup_bytes(
    pool: &PgPool,
    _database_url: Option<&str>,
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

    let bytes = export_sql_backup(pool)
        .await
        .map_err(|err| err.to_string())?
        .into_bytes();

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
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("sql"))
        {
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

/// Restores a PostgreSQL or legacy MySQL SQL backup file after saving a mandatory safety snapshot.
pub async fn restore_backup_file(
    pool: PgPool,
    database_url: Option<String>,
    backups_dir: std::path::PathBuf,
    source_path: std::path::PathBuf,
) -> Result<String, String> {
    let meta = std::fs::metadata(&source_path)
        .map_err(|_| "ملف النسخة الاحتياطية غير موجود".to_string())?;
    if !meta.is_file() {
        return Err("المسار المحدد ليس ملفاً صالحاً".to_string());
    }
    if source_path
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|ext| !ext.eq_ignore_ascii_case("sql"))
    {
        return Err("يجب اختيار ملف بصيغة .sql فقط".to_string());
    }
    if meta.len() > MAX_RESTORE_FILE_BYTES {
        return Err("حجم ملف النسخة الاحتياطية يتجاوز الحد المسموح (64 MB)".to_string());
    }

    let sql_content = std::fs::read_to_string(&source_path)
        .map_err(|err| format!("تعذر قراءة ملف النسخة الاحتياطية: {err}"))?;
    if sql_content.contains('\0') {
        return Err("ملف النسخة الاحتياطية يحتوي على بايتات غير صالحة".to_string());
    }

    let (safety_name, _) =
        create_backup_bytes(&pool, database_url.as_deref(), &backups_dir).await?;

    if is_legacy_mysql_backup(&sql_content) {
        restore_sql_backup(&pool, &sql_content)
            .await
            .map_err(|err| err.to_string())?;
        return Ok(safety_name);
    }

    let binaries = PgBinaries::discover();
    let used_psql = if needs_psql_client(&sql_content) {
        if let Some(url) = database_url.as_deref().filter(|u| !u.trim().is_empty()) {
            if PgBinaries::is_available(&binaries.psql) {
                let psql = binaries.psql.clone();
                let owned_url = url.to_string();
                let owned_path = source_path.clone();
                let owned_dir = backups_dir.clone();
                tokio::task::spawn_blocking(move || {
                    run_psql_with_timeout(&psql, &owned_url, &owned_path, &owned_dir)
                })
                .await
                .map_err(|err| format!("تعذر انتظار psql: {err}"))??;
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };

    if used_psql {
        let report = verify_database(&pool)
            .await
            .map_err(|err| err.to_string())?;
        if !report.ok {
            return Err(format!(
                "فشل التحقق من سلامة المخطط بعد الاستعادة (missing_tables={:?})",
                report.missing_tables
            ));
        }
    } else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pg_dump_copy_and_meta_commands() {
        assert!(needs_psql_client(
            "COPY public._sqlx_migrations (version) FROM stdin;\n20260101000001\tinit\n\\.\n"
        ));
        assert!(needs_psql_client("\\connect pos_db"));
        assert!(!needs_psql_client(
            "BEGIN;\nINSERT INTO \"branches\" (\"id\", \"name\") VALUES ('1', 'Main');\nCOMMIT;"
        ));
    }
}
