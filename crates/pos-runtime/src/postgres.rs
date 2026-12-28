use std::fs::File;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use pos_db::generate_random_hex;
use serde::{Deserialize, Serialize};

use crate::{PostgresMode, RuntimePaths};

const EMBEDDED_DB_USER: &str = "pos_app";
const EMBEDDED_DB_NAME: &str = "pos_db";
const INITDB_TIMEOUT: Duration = Duration::from_secs(60);
const PG_CTL_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const PG_CTL_START_TIMEOUT: Duration = Duration::from_secs(35);
const PG_CTL_STOP_TIMEOUT: Duration = Duration::from_secs(20);
const PSQL_TIMEOUT: Duration = Duration::from_secs(10);
const DB_READY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LOG_EXCERPT_CHARS: usize = 2000;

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

/// Validates a PostgreSQL role or database identifier strictly to prevent SQL injection.
pub fn validate_pg_identifier(ident: &str) -> Result<(), String> {
    let trimmed = ident.trim();
    if trimmed.is_empty() || trimmed.len() > 63 || trimmed != ident {
        return Err("معرّف قاعدة البيانات غير صالح".to_string());
    }
    let first_ok = trimmed
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    let all_ok = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !first_ok || !all_ok {
        return Err("معرّف قاعدة البيانات يحتوي على أحرف غير مسموح بها".to_string());
    }
    Ok(())
}

/// Extracts the TCP port from line 4 (1-indexed) of a PostgreSQL `postmaster.pid` file.
pub fn parse_postmaster_port(pid_file: &Path) -> Option<u16> {
    let content = std::fs::read_to_string(pid_file).ok()?;
    let line4 = content.lines().nth(3)?.trim();
    let port: u16 = line4.parse().ok()?;
    (port > 0).then_some(port)
}

/// Reads the trailing lines of a log file, redacts any secret string, and caps length.
pub fn sanitize_log_excerpt(log_file: &Path, secret: &str, max_lines: usize) -> String {
    let Ok(raw) = std::fs::read_to_string(log_file) else {
        return String::new();
    };
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let mut excerpt = lines[start..].join("\n");
    if !secret.is_empty() {
        excerpt = excerpt.replace(secret, "[REDACTED]");
    }
    if excerpt.chars().count() > MAX_LOG_EXCERPT_CHARS {
        let keep: String = excerpt
            .chars()
            .rev()
            .take(MAX_LOG_EXCERPT_CHARS)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return format!("...{keep}");
    }
    excerpt
}

/// Waits for a spawned child process with an explicit timeout, killing it if it hangs.
fn wait_child_with_timeout(
    child: &mut Child,
    timeout: Duration,
    label: &str,
) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("انتهت مهلة انتظار العملية ({label})"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("تعذر متابعة حالة العملية ({label}): {err}"));
            }
        }
    }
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
        let Ok(mut child) = quiet_command(path)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        wait_child_with_timeout(&mut child, Duration::from_secs(5), "version")
            .is_ok_and(|s| s.success())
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
                validate_pg_identifier(&creds.user)?;
                validate_pg_identifier(&creds.database)?;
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

/// Runs `psql` with `Stdio::null()` (no pipe handles that can deadlock on Windows).
fn run_psql_null(
    psql: &Path,
    port: u16,
    creds: &EmbeddedPgCredentials,
    database: &str,
    sql: &str,
) -> Result<bool, String> {
    let port_str = port.to_string();
    let mut child = quiet_command(psql)
        .env("PGPASSWORD", &creds.password)
        .args([
            "-h",
            "127.0.0.1",
            "-p",
            &port_str,
            "-U",
            &creds.user,
            "-d",
            database,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("فشل تشغيل psql: {err}"))?;

    let status = wait_child_with_timeout(&mut child, PSQL_TIMEOUT, "psql")?;
    Ok(status.success())
}

fn ensure_database_exists(
    binaries: &PgBinaries,
    port: u16,
    creds: &EmbeddedPgCredentials,
    log_file: &Path,
) -> Result<(), String> {
    validate_pg_identifier(&creds.user)?;
    validate_pg_identifier(&creds.database)?;

    let deadline = Instant::now() + DB_READY_TIMEOUT;
    let create_sql = format!("CREATE DATABASE \"{}\"", creds.database);

    while Instant::now() < deadline {
        if let Ok(true) = run_psql_null(&binaries.psql, port, creds, &creds.database, "SELECT 1") {
            return Ok(());
        }

        if let Ok(true) = run_psql_null(&binaries.psql, port, creds, "postgres", "SELECT 1") {
            let _ = run_psql_null(&binaries.psql, port, creds, "postgres", &create_sql);
            if let Ok(true) =
                run_psql_null(&binaries.psql, port, creds, &creds.database, "SELECT 1")
            {
                return Ok(());
            }
        }

        std::thread::sleep(Duration::from_millis(300));
    }

    let excerpt = sanitize_log_excerpt(log_file, &creds.password, 20);
    if excerpt.is_empty() {
        Err(format!(
            "تعذر تجهيز أو الاتصال بقاعدة البيانات '{}' على المنفذ {port} خلال المهلة المحددة.",
            creds.database
        ))
    } else {
        Err(format!(
            "تعذر تجهيز أو الاتصال بقاعدة البيانات '{}' على المنفذ {port}:\n{excerpt}",
            creds.database
        ))
    }
}

fn pg_ctl_stop_no_pipes(pg_ctl: &Path, pgdata_dir: &Path) {
    let Ok(mut child) = quiet_command(pg_ctl)
        .arg("-D")
        .arg(pgdata_dir)
        .arg("-m")
        .arg("fast")
        .arg("-t")
        .arg("15")
        .arg("-w")
        .arg("stop")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    let _ = wait_child_with_timeout(&mut child, PG_CTL_STOP_TIMEOUT, "pg_ctl stop");
}

fn pg_ctl_status_running(pg_ctl: &Path, pgdata_dir: &Path) -> bool {
    let Ok(mut child) = quiet_command(pg_ctl)
        .arg("-D")
        .arg(pgdata_dir)
        .arg("status")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    wait_child_with_timeout(&mut child, PG_CTL_STATUS_TIMEOUT, "pg_ctl status")
        .is_ok_and(|s| s.success())
}

fn build_embedded_instance(
    paths: &RuntimePaths,
    binaries: PgBinaries,
    creds: &EmbeddedPgCredentials,
    port: u16,
) -> ManagedPostgres {
    ManagedPostgres {
        mode: PostgresMode::Embedded,
        database_url: format!(
            "postgres://{}:{}@127.0.0.1:{}/{}",
            creds.user, creds.password, port, creds.database
        ),
        pgdata_dir: Some(paths.pgdata_dir.clone()),
        binaries,
        started_embedded: true,
        port: Some(port),
    }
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
            || !PgBinaries::is_available(&binaries.psql)
        {
            return Err(
                "لم يتم العثور على ملفات PostgreSQL المدمجة (initdb/pg_ctl/psql). \
                 ثبّت الحزمة الكاملة أو اضبط متغير DATABASE_URL للاتصال بخادم خارجي."
                    .to_string(),
            );
        }

        let creds = load_or_create_credentials(&paths.config_dir)?;
        let log_file = paths.logs_dir.join("postgres.log");
        let pg_version_file = paths.pgdata_dir.join("PG_VERSION");

        if !pg_version_file.exists() {
            let pw_file = paths.temp_dir.join("pg_init_pw.tmp");
            std::fs::write(&pw_file, format!("{}\n", creds.password))
                .map_err(|err| format!("تعذر كتابة ملف كلمة المرور المؤقت: {err}"))?;

            let init_log = paths.logs_dir.join("initdb.log");
            let stdout_file = File::create(&init_log).ok();
            let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

            let spawn_res = quiet_command(&binaries.initdb)
                .arg("-D")
                .arg(&paths.pgdata_dir)
                .arg("-U")
                .arg(&creds.user)
                .arg("--pwfile")
                .arg(&pw_file)
                .arg("--encoding=UTF8")
                .arg("--no-locale")
                .arg("--auth=scram-sha-256")
                .stdin(Stdio::null())
                .stdout(stdout_file.map(Stdio::from).unwrap_or_else(Stdio::null))
                .stderr(stderr_file.map(Stdio::from).unwrap_or_else(Stdio::null))
                .spawn();

            let mut child = match spawn_res {
                Ok(c) => c,
                Err(err) => {
                    let _ = std::fs::remove_file(&pw_file);
                    return Err(format!("فشل تشغيل initdb: {err}"));
                }
            };

            let status = wait_child_with_timeout(&mut child, INITDB_TIMEOUT, "initdb");
            let _ = std::fs::remove_file(&pw_file);

            let status = status?;
            if !status.success() {
                let excerpt = sanitize_log_excerpt(&init_log, &creds.password, 20);
                return Err(format!("فشل تهيئة قاعدة البيانات (initdb): {excerpt}"));
            }
        }

        // Recover stale postmaster.pid or reuse/restart an orphan embedded PostgreSQL process.
        let pid_file = paths.pgdata_dir.join("postmaster.pid");
        if pid_file.exists() {
            if !pg_ctl_status_running(&binaries.pg_ctl, &paths.pgdata_dir) {
                let _ = std::fs::remove_file(&pid_file);
            } else {
                if let Some(existing_port) = parse_postmaster_port(&pid_file) {
                    if let Ok(true) = run_psql_null(
                        &binaries.psql,
                        existing_port,
                        &creds,
                        "postgres",
                        "SELECT 1",
                    ) {
                        ensure_database_exists(&binaries, existing_port, &creds, &log_file)?;
                        return Ok(build_embedded_instance(
                            paths,
                            binaries,
                            &creds,
                            existing_port,
                        ));
                    }
                }
                // Unresponsive or unparseable orphan server: stop cleanly before starting fresh.
                pg_ctl_stop_no_pipes(&binaries.pg_ctl, &paths.pgdata_dir);
                if pid_file.exists() && !pg_ctl_status_running(&binaries.pg_ctl, &paths.pgdata_dir)
                {
                    let _ = std::fs::remove_file(&pid_file);
                }
            }
        }

        let port = pick_free_loopback_port()?;
        let opts = format!("-h 127.0.0.1 -p {port} -c listen_addresses=127.0.0.1");

        // CRITICAL (Windows): Always use Stdio::null() for pg_ctl start.
        // Using Command::output() creates inheritable anonymous pipes that postgres.exe keeps open
        // forever, causing an indefinite hang on "Starting PostgreSQL...".
        let mut start_child = quiet_command(&binaries.pg_ctl)
            .arg("-D")
            .arg(&paths.pgdata_dir)
            .arg("-l")
            .arg(&log_file)
            .arg("-o")
            .arg(&opts)
            .arg("-w")
            .arg("-t")
            .arg("30")
            .arg("start")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("فشل تشغيل pg_ctl start: {err}"))?;

        let start_status =
            wait_child_with_timeout(&mut start_child, PG_CTL_START_TIMEOUT, "pg_ctl start")?;
        if !start_status.success() {
            let excerpt = sanitize_log_excerpt(&log_file, &creds.password, 20);
            return Err(format!("فشل تشغيل خادم PostgreSQL المدمج:\n{excerpt}"));
        }

        let mut started = build_embedded_instance(paths, binaries, &creds, port);
        if let Err(err) = ensure_database_exists(&started.binaries, port, &creds, &log_file) {
            started.shutdown();
            return Err(err);
        }

        Ok(started)
    }

    /// Gracefully stops the embedded PostgreSQL instance if this process started it.
    pub fn shutdown(&mut self) {
        if !self.started_embedded {
            return;
        }
        if let Some(pgdata) = &self.pgdata_dir {
            pg_ctl_stop_no_pipes(&self.binaries.pg_ctl, pgdata);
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
    fn validates_pg_identifiers_against_injection() {
        assert!(validate_pg_identifier("pos_db").is_ok());
        assert!(validate_pg_identifier("pos_app").is_ok());
        assert!(validate_pg_identifier("_valid123").is_ok());

        assert!(validate_pg_identifier("").is_err());
        assert!(validate_pg_identifier("1starts_with_digit").is_err());
        assert!(validate_pg_identifier("pos_db\"; DROP TABLE users; --").is_err());
        assert!(validate_pg_identifier("pos db").is_err());
        assert!(validate_pg_identifier(&"a".repeat(64)).is_err());
    }

    #[test]
    fn parses_valid_and_rejects_malformed_postmaster_pid() {
        let dir = std::env::temp_dir().join(format!("pos_pid_test_{}", generate_random_hex(6)));
        std::fs::create_dir_all(&dir).expect("create dir");
        let pid_file = dir.join("postmaster.pid");

        std::fs::write(
            &pid_file,
            "22060\nC:/ProgramData/POS System/pgdata\n1798415851\n53398\r\n\n127.0.0.1\n\nready\n",
        )
        .expect("write valid pid");
        assert_eq!(parse_postmaster_port(&pid_file), Some(53398));

        std::fs::write(&pid_file, "22060\npgdata\n123\n0\n").expect("write zero port");
        assert_eq!(parse_postmaster_port(&pid_file), None);

        std::fs::write(&pid_file, "22060\npgdata\n").expect("write short pid");
        assert_eq!(parse_postmaster_port(&pid_file), None);

        std::fs::write(&pid_file, "22060\npgdata\n123\nnotaport\n").expect("write bad port");
        assert_eq!(parse_postmaster_port(&pid_file), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_log_excerpt_and_redacts_secrets() {
        let dir = std::env::temp_dir().join(format!("pos_log_test_{}", generate_random_hex(6)));
        std::fs::create_dir_all(&dir).expect("create dir");
        let log_file = dir.join("postgres.log");

        let mut lines = Vec::new();
        for i in 0..30 {
            lines.push(format!("line {i}: secret=SUPER_SECRET_HEX_99"));
        }
        std::fs::write(&log_file, lines.join("\n")).expect("write log");

        let excerpt = sanitize_log_excerpt(&log_file, "SUPER_SECRET_HEX_99", 5);
        assert!(!excerpt.contains("SUPER_SECRET_HEX_99"));
        assert!(excerpt.contains("[REDACTED]"));
        assert!(excerpt.contains("line 29"));
        assert!(!excerpt.contains("line 0"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wait_child_with_timeout_kills_hung_process() {
        #[cfg(target_os = "windows")]
        let mut child = quiet_command(Path::new("ping"))
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping");

        #[cfg(not(target_os = "windows"))]
        let mut child = quiet_command(Path::new("sleep"))
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sleep");

        let start = Instant::now();
        let res = wait_child_with_timeout(&mut child, Duration::from_millis(200), "hung_test");
        assert!(res.is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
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
        // Note: if system PATH happens to have initdb/pg_ctl/psql, skip asserting failure.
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
