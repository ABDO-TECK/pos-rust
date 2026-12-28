pub mod backup;
pub mod delta_updater;
pub mod firewall;
pub mod postgres;
pub mod printer;
pub mod qz_signing;
pub mod session_store;
pub mod tls;
pub mod updater;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use backup::{
    create_backup_bytes, list_backups, perform_factory_reset, restore_backup_file,
    BackupSnapshotInfo,
};
pub use delta_updater::{
    apply_staged_directory_with_rollback, apply_vcdiff_delta, decompress_zstd_to_file,
    directory_manifest_sha256, download_and_stage_github_update, extract_app_payload_tar,
    file_sha256_hex, find_xdelta3, inspect_local_update_file, pack_app_payload_tar,
    spawn_windows_update_handoff, stage_update_package, LocalUpdateInspection, LocalUpdateKind,
    PackedPayloadInfo, StagedUpdateInfo, UpdateApplyOutcome, APP_TARGETS,
};
pub use firewall::{configure_lan_firewall, remove_lan_firewall};
pub use postgres::{ManagedPostgres, PgBinaries};
pub use printer::{
    build_test_receipt_mono1, encode_mono1_to_escpos_raster, list_printers, mono1_to_bgra,
    open_cash_drawer, print_bitmap, print_pdf, print_test_page, rgba_to_bgra, rgba_to_mono1,
    validate_printer_name, PrintBitmapRequest, PrintJobResult, PrintPdfRequest, SystemPrinterInfo,
    CASH_DRAWER_KICK_CMD,
};
pub use qz_signing::{normalize_qz_digest, QzSigner};
pub use session_store::{
    clear_desktop_session, load_desktop_session, load_or_create_server_secret,
    save_desktop_session, secret_fingerprint, PersistedDesktopSession,
};
pub use tls::LanTlsMaterial;
pub use updater::{
    check_github_release, compare_versions, is_newer_version, normalized_installed_channel,
    parse_semver, verify_sha256_hex, version_matches_channel, UpdateCheckSummary,
};

/// Determines whether the desktop app runs its own bundled PostgreSQL runtime
/// or connects to an external PostgreSQL server supplied via `DATABASE_URL`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "value", rename_all = "lowercase")]
pub enum PostgresMode {
    Embedded,
    External,
}

impl PostgresMode {
    pub fn from_env() -> Self {
        match std::env::var("DATABASE_URL") {
            Ok(v) if !v.trim().is_empty() => Self::External,
            _ => Self::Embedded,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::External => "external",
        }
    }
}

/// Persistent runtime directories kept strictly outside the installation folder
/// so updates never wipe store data or device credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub pgdata_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub temp_dir: PathBuf,
}

impl RuntimePaths {
    pub fn from_roots(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        let pgdata_dir = data_dir.join("pgdata");
        let backups_dir = data_dir.join("backups");
        let logs_dir = data_dir.join("logs");
        let temp_dir = data_dir.join("temp");
        Self {
            config_dir,
            data_dir,
            pgdata_dir,
            backups_dir,
            logs_dir,
            temp_dir,
        }
    }

    /// Resolves platform-standard runtime directories for POS Desktop.
    pub fn resolve_default() -> Self {
        #[cfg(target_os = "windows")]
        let (config_root, data_root) = {
            let appdata = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let programdata = std::env::var_os("PROGRAMDATA")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
                .unwrap_or_else(|| appdata.clone());
            (appdata.join("POS System"), programdata.join("POS System"))
        };

        #[cfg(not(target_os = "windows"))]
        let (config_root, data_root) = {
            let base = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
                .unwrap_or_else(|| PathBuf::from("."));
            let cfg = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
                .unwrap_or_else(|| base.clone());
            (cfg.join("pos-system"), base.join("pos-system"))
        };

        Self::from_roots(config_root, data_root)
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.pgdata_dir,
            &self.backups_dir,
            &self.logs_dir,
            &self.temp_dir,
        ] {
            ensure_dir(dir)?;
        }
        Ok(())
    }
}

fn ensure_dir(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        std::fs::create_dir_all(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_expected_runtime_subdirectories() {
        let paths = RuntimePaths::from_roots(
            PathBuf::from("/cfg/POS System"),
            PathBuf::from("/data/POS System"),
        );
        assert_eq!(paths.pgdata_dir, PathBuf::from("/data/POS System/pgdata"));
        assert_eq!(paths.backups_dir, PathBuf::from("/data/POS System/backups"));
        assert_eq!(paths.logs_dir, PathBuf::from("/data/POS System/logs"));
        assert_eq!(paths.temp_dir, PathBuf::from("/data/POS System/temp"));
    }

    #[test]
    fn postgres_mode_string_values_are_stable() {
        assert_eq!(PostgresMode::Embedded.as_str(), "embedded");
        assert_eq!(PostgresMode::External.as_str(), "external");
    }
}
