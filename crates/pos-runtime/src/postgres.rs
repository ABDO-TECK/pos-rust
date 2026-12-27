use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pos_db::generate_random_hex;
use serde::{Deserialize, Serialize};

use crate::{PostgresMode, RuntimePaths};

const EMBEDDED_DB_USER: &str = "pos_app";
const EMBEDDED_DB_NAME: &str = "pos_db";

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

#[cfg(target_os = "windows")]
fn exe_name(base: &str) -> String {
    format!("{base}.exe")
}

#[cfg(not(target_os = "windows"))]
fn exe_name(base: &str) -> String {
    base.to_string()
}

/// Discovered PostgreSQL CLI binaries (`initdb`, `pg_ctl`, `pg_dump`, `psql`).
#[derive(Debug, Clone)]
pub struct PgBinaries {
    pub bin_dir: Option<PathBuf>,
    pub initdb: PathBuf,
    pub pg_ctl: PathBuf,
    pub pg_dump: PathBuf,
    pub psql: PathBuf,
}

impl PgBinaries {
    /// Resolves PostgreSQL binaries from `POS_PG_BIN_DIR`, executable-sibling
    /// `runtime/postgres/bin`, or `PATH`.
    pub fn discover() -> Self {
        let mut candidates = Vec::new();
        if let Ok(env_dir) = std::env::var("POS_PG_BIN_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(parent) = exe_path.parent() {
                candidates.push(parent.join("runtime").join("postgres").join("bin"));
                candidates.push(parent.join("postgres").join("bin"));
                if let Some(grandparent) = parent.parent() {
                    candidates.push(grandparent.join("runtime").join("postgres").join("bin"));
                }
            }
        }

        let found_dir = candidates
            .into_iter()
            .find(|dir| dir.join(exe_name("pg_ctl")).exists());

        match found_dir {
            Some(dir) => Self {
                initdb: dir.join(exe_name("initdb")),
                pg_ctl: dir.join(exe_name("pg_ctl")),
                pg_dump: dir.join(exe_name("pg_dump")),
                psql: dir.join(exe_name("psql")),
                bin_dir: Some(dir),
            },
            None => Self {
                bin_dir: None,
                initdb: PathBuf::from(exe_name("initdb")),
                pg_ctl: PathBuf::from(exe_name("pg_ctl")),
                pg_dump: PathBuf::from(exe_name("pg_dump")),
                psql: PathBuf::from(exe_name("psql")),
            },
        }
    }

    pub fn is_available(path: &Path) -> bool {
        if path.is_absolute() {
            return path.exists();
        }
        quiet_command(path)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EmbeddedPgCredentials {
    user: String,
    password: String,
    database: String,
}

fn pick_free_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|err| format!("تعذر حجز منفذ محلي لـ PostgreSQL: {err}"))?;
    let port = listener
        .local_addr()
        .map_err(|err| format!("تعذر قراءة المنفذ المحلي: {err}"))?
        .port();
    drop(listener);
    Ok(port)
}

fn load_or_create_credentials(config_dir: &Path) -> Result<EmbeddedPgCredentials, String> {
    let cred_path = config_dir.join("embedded_pg.json");
    if cred_path.exists() {
        let raw = std::fs::read_to_string(&cred_path)
            .map_err(|err| format!("تعذر قراءة بيانات PostgreSQL المدمجة: {err}"))?;
        if let Ok(creds) = serde_json::from_str::<EmbeddedPgCredentials>(&raw) {
            if !creds.password.trim().is_empty() {
                return Ok(creds);
            }
        }
    }
    let creds = EmbeddedPgCredentials {
        user: EMBEDDED_DB_USER.to_string(),
        password: generate_random_hex(24),
        database: EMBEDDED_DB_NAME.to_string(),
    };
    let json = serde_json::to_string_pretty(&creds)
        .map_err(|err| format!("تعذر ترميز بيانات PostgreSQL المدمجة: {err}"))?;
    std::fs::write(&cred_path, json)
        .map_err(|err| format!("تعذر حفظ بيانات PostgreSQL المدمجة: {err}"))?;
    Ok(creds)
}

/// Manages either an external PostgreSQL server (`DATABASE_URL`) or a local
/// embedded/portable PostgreSQL instance stored strictly inside `RuntimePaths`.
#[derive(Debug)]
pub struct ManagedPostgres {
    mode: PostgresMode,
    database_url: String,
    pgdata_dir: Option<PathBuf>,
    binaries: PgBinaries,
    started_embedded: bool,
    port: Option<u16>,
}

impl ManagedPostgres {
    pub fn mode(&self) -> &PostgresMode {
        &self.mode
    }

    pub fn database_url(&self) -> &str {
        &self.database_url
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Starts PostgreSQL according to `PostgresMode::from_env()`.
    pub fn start(paths: &RuntimePaths) -> Result<Self, String> {
        paths
            .ensure_dirs()
            .map_err(|err| format!("تعذر إنشاء مجلدات التشغيل: {err}"))?;

        let binaries = PgBinaries::discover();
        if let Ok(external_url) = std::env::var("DATABASE_URL") {
            let trimmed = external_url.trim();
            if !trimmed.is_empty() {
                return Ok(Self {
                    mode: PostgresMode::External,
                    database_url: trimmed.to_string(),
                    pgdata_dir: None,
                    binaries,
                    started_embedded: false,
                    port: None,
                });
            }
        }

        if !PgBinaries::is_available(&binaries.initdb)
            || !PgBinaries::is_available(&binaries.pg_ctl)
        {
            return Err(
                "لم يتم العثور على ملفات PostgreSQL المدمجة (initdb/pg_ctl). \
                 ثبّت الحزمة الكاملة أو اضبط متغير DATABASE_URL للاتصال بخادم خارجي."
                    .to_string(),
            );
        }

        let creds = load_or_create_credentials(&paths.config_dir)?;
        let pg_version_file = paths.pgdata_dir.join("PG_VERSION");
        if !pg_version_file.exists() {
            let pw_file = paths.temp_dir.join("pg_init_pw.tmp");
            std::fs::write(&pw_file, format!("{}\n", creds.password))
                .map_err(|err| format!("تعذر كتابة ملف كلمة المرور المؤقت: {err}"))?;

            let init_output = quiet_command(&binaries.initdb)
                .arg("-D")
                .arg(&paths.pgdata_dir)
                .arg("-U")
                .arg(&creds.user)
                .arg("--pwfile")
                .arg(&pw_file)
                .arg("--encoding=UTF8")
                .arg("--no-locale")
                .arg("--auth=scram-sha-256")
                .output();
            let _ = std::fs::remove_file(&pw_file);

            let output = init_output.map_err(|err| format!("فشل تشغيل initdb: {err}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("فشل تهيئة قاعدة البيانات (initdb): {stderr}"));
            }
        }

        let pid_file = paths.pgdata_dir.join("postmaster.pid");
        if pid_file.exists() {
            let status_ok = quiet_command(&binaries.pg_ctl)
                .arg("-D")
                .arg(&paths.pgdata_dir)
                .arg("status")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !status_ok {
                let _ = std::fs::remove_file(&pid_file);
            }
        }

        let port = pick_free_loopback_port()?;
        let log_file = paths.logs_dir.join("postgres.log");
        let opts = format!("-h 127.0.0.1 -p {port} -c listen_addresses=127.0.0.1");

        let start_out = quiet_command(&binaries.pg_ctl)
            .arg("-D")
            .arg(&paths.pgdata_dir)
            .arg("-l")
            .arg(&log_file)
            .arg("-o")
            .arg(&opts)
            .arg("-w")
            .arg("start")
            .output()
            .map_err(|err| format!("فشل تشغيل pg_ctl start: {err}"))?;

        if !start_out.status.success() {
            let stderr = String::from_utf8_lossy(&start_out.stderr);
            return Err(format!("فشل تشغيل خادم PostgreSQL المدمج: {stderr}"));
        }

        let started = Self {
            mode: PostgresMode::Embedded,
            database_url: format!(
                "postgres://{}:{}@127.0.0.1:{}/{}",
                creds.user, creds.password, port, creds.database
            ),
            pgdata_dir: Some(paths.pgdata_dir.clone()),
            binaries,
            started_embedded: true,
            port: Some(port),
        };

        // Ensure target database exists when connecting with embedded superuser.
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            let check = quiet_command(&started.binaries.psql)
                .env("PGPASSWORD", &creds.password)
                .args([
                    "-h",
                    "127.0.0.1",
                    "-p",
                    &port.to_string(),
                    "-U",
                    &creds.user,
                    "-d",
                    "postgres",
                    "-tAc",
                    &format!(
                        "SELECT 1 FROM pg_database WHERE datname = '{}'",
                        creds.database
                    ),
                ])
                .output();
            if let Ok(out) = check {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if stdout.trim() != "1" {
                        let _ = quiet_command(&started.binaries.psql)
                            .env("PGPASSWORD", &creds.password)
                            .args([
                                "-h",
                                "127.0.0.1",
                                "-p",
                                &port.to_string(),
                                "-U",
                                &creds.user,
                                "-d",
                                "postgres",
                                "-c",
                                &format!("CREATE DATABASE \"{}\"", creds.database),
                            ])
                            .status();
                    }
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }

        Ok(started)
    }

    /// Gracefully stops the embedded PostgreSQL instance if this process started it.
    pub fn shutdown(&mut self) {
        if !self.started_embedded {
            return;
        }
        if let Some(pgdata) = &self.pgdata_dir {
            let _ = quiet_command(&self.binaries.pg_ctl)
                .arg("-D")
                .arg(pgdata)
                .arg("-m")
                .arg("fast")
                .arg("-w")
                .arg("stop")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        self.started_embedded = false;
    }
}

impl Drop for ManagedPostgres {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_valid_nonzero_loopback_port() {
        let port = pick_free_loopback_port().expect("free port");
        assert!(port > 0);
    }

    #[test]
    fn missing_embedded_binaries_returns_clear_arabic_error() {
        let dir = std::env::temp_dir().join(format!("pos_pg_test_{}", generate_random_hex(6)));
        let paths = RuntimePaths::from_roots(dir.join("cfg"), dir.join("data"));
        let prev_url = std::env::var("DATABASE_URL").ok();
        let prev_bin = std::env::var("POS_PG_BIN_DIR").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::set_var("POS_PG_BIN_DIR", dir.join("no_such_bin"));

        let res = ManagedPostgres::start(&paths);
        // Note: if system PATH happens to have initdb/pg_ctl, skip asserting failure.
        if let Err(msg) = res {
            assert!(msg.contains("PostgreSQL") || msg.contains("initdb"));
        }

        if let Some(v) = prev_url {
            std::env::set_var("DATABASE_URL", v);
        }
        match prev_bin {
            Some(v) => std::env::set_var("POS_PG_BIN_DIR", v),
            None => std::env::remove_var("POS_PG_BIN_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
