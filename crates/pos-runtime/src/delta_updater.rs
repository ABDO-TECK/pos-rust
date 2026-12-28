use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pos_db::generate_random_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::updater::{compare_versions, is_newer_version, version_matches_channel};

const BLOCK_SIZE: usize = 512;
const MAX_TAR_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TAR_FILES: usize = 10_000;
const XDELTA_TIMEOUT: Duration = Duration::from_secs(120);
const GITHUB_RELEASES_API: &str = "https://api.github.com/repos/ABDO-TECK/pos-rust/releases";

const VCDIFF_MAGIC: &[u8] = &[0xD6, 0xC3, 0xC4];
const ZSTD_MAGIC: &[u8] = &[0x28, 0xB5, 0x2F, 0xFD];
const PE_MAGIC: &[u8] = &[0x4D, 0x5A];

/// Exact set of payload targets packed into `POS-Desktop-AppPayload-*.tar.zst`.
/// MUST stay identical to `scripts/pack-app-payload.mjs`.
pub const APP_TARGETS: &[&str] = &[
    "pos-desktop.exe",
    "bin/pos-cli.exe",
    "frontend",
    "migrations",
    "docs",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedPayloadInfo {
    pub files: usize,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalUpdateKind {
    Xdelta,
    TarZst,
    Exe,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalUpdateInspection {
    pub path: String,
    pub filename: String,
    pub size_bytes: u64,
    pub kind: LocalUpdateKind,
    pub sha256: String,
    pub detected_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StagedUpdateInfo {
    pub kind: LocalUpdateKind,
    pub version: Option<String>,
    pub staged_dir: Option<PathBuf>,
    pub installer_path: Option<PathBuf>,
    pub source_tar_sha256: Option<String>,
    pub target_tar_sha256: Option<String>,
    pub files_extracted: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateApplyOutcome {
    pub ok: bool,
    pub mode: String,
    pub version: Option<String>,
    pub safety_backup: Option<String>,
    pub requires_restart: bool,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct GhAssetRef {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GhReleaseRef {
    tag_name: String,
    draft: Option<bool>,
    assets: Option<Vec<GhAssetRef>>,
}

#[derive(Debug, Deserialize)]
struct ManifestAsset {
    filename: String,
    sha256: String,
    url: String,
}

#[derive(Debug, Deserialize)]
struct ManifestPayload {
    filename: String,
    sha256: String,
    uncompressed_tar_sha256: Option<String>,
    url: String,
}

#[derive(Debug, Deserialize)]
struct ManifestDelta {
    from_version: String,
    filename: String,
    sha256: String,
    source_tar_sha256: Option<String>,
    target_tar_sha256: Option<String>,
    url: String,
}

#[derive(Debug, Deserialize)]
struct UpdateManifestFile {
    version: String,
    runtime_postgres_sha256: Option<String>,
    full_installer: ManifestAsset,
    app_payload: Option<ManifestPayload>,
    binary_delta: Option<ManifestDelta>,
}

/// Computes lowercase hex SHA-256 of a file using streaming reads.
pub fn file_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|err| format!("تعذر قراءة الملف: {err}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|err| format!("تعذر قراءة بيانات الملف: {err}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Computes a deterministic SHA-256 manifest hash over a directory tree
/// (matching `Get-DirectoryManifestHash` in `scripts/build-binary-delta.ps1`).
pub fn directory_manifest_sha256(dir: &Path) -> Result<Option<String>, String> {
    if !dir.exists() {
        return Ok(None);
    }
    let mut entries = Vec::new();
    collect_all_files(dir, "", &mut entries)?;
    entries.sort_by(|a, b| a.1.cmp(&b.1));

    let mut lines = Vec::with_capacity(entries.len());
    for (abs, rel) in entries {
        let meta = fs::metadata(&abs).map_err(|err| format!("تعذر قراءة بيانات الملف: {err}"))?;
        let hash = file_sha256_hex(&abs)?;
        lines.push(format!("{rel}|{}|{hash}", meta.len()));
    }
    let combined = lines.join("\n");
    Ok(Some(hex::encode(Sha256::digest(combined.as_bytes()))))
}

fn collect_all_files(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let mut children: Vec<_> = fs::read_dir(dir)
        .map_err(|err| format!("تعذر قراءة المجلد: {err}"))?
        .filter_map(Result::ok)
        .collect();
    children.sort_by_key(|e| e.file_name().to_string_lossy().to_string());

    for entry in children {
        let name = entry.file_name().to_string_lossy().to_string();
        let abs = entry.path();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let meta = fs::symlink_metadata(&abs)
            .map_err(|err| format!("تعذر فحص المسار {}: {err}", abs.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            out.push((abs, rel));
        } else if meta.is_dir() {
            collect_all_files(&abs, &rel, out)?;
        }
    }
    Ok(())
}

fn collect_target_files(src_root: &Path) -> Result<Vec<(PathBuf, String, u64)>, String> {
    let mut results = Vec::new();
    for target in APP_TARGETS {
        let mut abs = src_root.to_path_buf();
        for seg in target.split('/') {
            abs.push(seg);
        }
        if !abs.exists() {
            continue;
        }
        let meta =
            fs::symlink_metadata(&abs).map_err(|err| format!("تعذر قراءة بيانات المسار: {err}"))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            results.push((abs, (*target).to_string(), meta.len()));
        } else if meta.is_dir() {
            let mut nested = Vec::new();
            collect_all_files(&abs, target, &mut nested)?;
            for (path, rel) in nested {
                let len = fs::metadata(&path)
                    .map_err(|err| format!("تعذر قراءة حجم الملف: {err}"))?
                    .len();
                results.push((path, rel, len));
            }
        }
    }
    results.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(results)
}

fn split_tar_path(posix_path: &str) -> Result<(String, String), String> {
    if posix_path.len() <= 100 {
        return Ok((posix_path.to_string(), String::new()));
    }
    let mut split_idx = None;
    for (i, ch) in posix_path.char_indices() {
        if ch == '/' {
            let prefix = &posix_path[..i];
            let name = &posix_path[i + 1..];
            if prefix.len() <= 155 && name.len() <= 100 {
                split_idx = Some(i);
            }
        }
    }
    let Some(idx) = split_idx else {
        return Err(format!("مسار طويل جداً داخل حزمة التحديث: {posix_path}"));
    };
    Ok((
        posix_path[idx + 1..].to_string(),
        posix_path[..idx].to_string(),
    ))
}

fn write_tar_string(buf: &mut [u8], offset: usize, len: usize, value: &str) -> Result<(), String> {
    let bytes = value.as_bytes();
    if bytes.len() > len {
        return Err(format!("قيمة حقل TAR أطول من المسموح: {value}"));
    }
    buf[offset..offset + bytes.len()].copy_from_slice(bytes);
    Ok(())
}

fn write_tar_octal(buf: &mut [u8], offset: usize, len: usize, value: u64) -> Result<(), String> {
    let width = len - 1;
    let formatted = format!("{value:0width$o}\0");
    if formatted.len() != len {
        return Err(format!("تجاوز حقل TAR الثماني للقيمة {value}"));
    }
    buf[offset..offset + len].copy_from_slice(formatted.as_bytes());
    Ok(())
}

fn build_ustar_header(rel_posix: &str, size: u64) -> Result<[u8; BLOCK_SIZE], String> {
    let mut header = [0u8; BLOCK_SIZE];
    let (name, prefix) = split_tar_path(rel_posix)?;
    let mode = if rel_posix.to_ascii_lowercase().ends_with(".exe") {
        0o100755
    } else {
        0o100644
    };

    write_tar_string(&mut header, 0, 100, &name)?;
    write_tar_octal(&mut header, 100, 8, mode)?;
    write_tar_octal(&mut header, 108, 8, 0)?;
    write_tar_octal(&mut header, 116, 8, 0)?;
    write_tar_octal(&mut header, 124, 12, size)?;
    write_tar_octal(&mut header, 136, 12, 0)?;
    header[148..156].fill(b' ');
    header[156] = b'0';
    write_tar_string(&mut header, 257, 6, "ustar\0")?;
    write_tar_string(&mut header, 263, 2, "00")?;
    write_tar_string(&mut header, 345, 155, &prefix)?;

    let checksum: u64 = header.iter().map(|&b| u64::from(b)).sum();
    let chksum_str = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(chksum_str.as_bytes());
    Ok(header)
}

/// Packs `APP_TARGETS` from `src_dir` into a deterministic POSIX ustar `.tar` archive
/// matching `scripts/pack-app-payload.mjs` bit-for-bit.
pub fn pack_app_payload_tar(src_dir: &Path, out_tar: &Path) -> Result<PackedPayloadInfo, String> {
    if !src_dir.exists() {
        return Err("مجلد التطبيق الحالي غير موجود".to_string());
    }
    let files = collect_target_files(src_dir)?;
    if files.is_empty() {
        return Err("لم يتم العثور على ملفات التطبيق الأساسية لحزمها".to_string());
    }
    if let Some(parent) = out_tar.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("تعذر إنشاء مجلد التحضير المؤقت: {err}"))?;
    }

    let mut out = File::create(out_tar).map_err(|err| format!("تعذر إنشاء ملف الحزمة: {err}"))?;
    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;

    let mut emit = |bytes: &[u8]| -> Result<(), String> {
        out.write_all(bytes)
            .map_err(|err| format!("تعذر الكتابة إلى ملف الحزمة: {err}"))?;
        hasher.update(bytes);
        total_bytes += bytes.len() as u64;
        Ok(())
    };

    for (abs_path, rel_posix, size) in &files {
        let header = build_ustar_header(rel_posix, *size)?;
        emit(&header)?;
        let mut src =
            File::open(abs_path).map_err(|err| format!("تعذر قراءة الملف {rel_posix}: {err}"))?;
        let mut copied: u64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|err| format!("تعذر نسخ الملف {rel_posix}: {err}"))?;
            if n == 0 {
                break;
            }
            emit(&buf[..n])?;
            copied += n as u64;
        }
        if copied != *size {
            return Err(format!("تغير حجم الملف أثناء تجهيز التحديث: {rel_posix}"));
        }
        let rem = (copied as usize) % BLOCK_SIZE;
        if rem != 0 {
            let pad = vec![0u8; BLOCK_SIZE - rem];
            emit(&pad)?;
        }
    }

    emit(&[0u8; BLOCK_SIZE * 2])?;
    out.flush()
        .map_err(|err| format!("تعذر إنهاء ملف الحزمة: {err}"))?;

    Ok(PackedPayloadInfo {
        files: files.len(),
        size: total_bytes,
        sha256: hex::encode(hasher.finalize()),
    })
}

fn read_tar_octal(buf: &[u8], offset: usize, len: usize) -> Result<u64, String> {
    let slice = &buf[offset..offset + len];
    let text = String::from_utf8_lossy(slice);
    let clean = text.split('\0').next().unwrap_or("").trim();
    if clean.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(clean, 8)
        .map_err(|_| "قيمة رقمية غير صالحة في رأس حزمة التحديث".to_string())
}

fn read_tar_str(buf: &[u8], offset: usize, len: usize) -> String {
    let slice = &buf[offset..offset + len];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(len);
    String::from_utf8_lossy(&slice[..end]).to_string()
}

fn is_allowed_payload_path(rel_posix: &str) -> bool {
    if rel_posix.is_empty()
        || rel_posix.starts_with('/')
        || rel_posix.contains('\\')
        || rel_posix.contains('\0')
        || rel_posix.chars().any(|c| c.is_control())
    {
        return false;
    }
    if rel_posix
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return false;
    }
    APP_TARGETS.iter().any(|target| {
        rel_posix == *target
            || rel_posix
                .strip_prefix(target)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Strictly verifies and extracts a POSIX ustar `.tar` archive into `dest_dir`.
/// Rejects path traversal, symlinks, hardlinks, devices, oversized archives, and unexpected paths.
pub fn extract_app_payload_tar(tar_path: &Path, dest_dir: &Path) -> Result<usize, String> {
    let meta = fs::metadata(tar_path).map_err(|err| format!("تعذر قراءة حزمة التحديث: {err}"))?;
    if meta.len() == 0 || meta.len() > MAX_TAR_BYTES || meta.len() % (BLOCK_SIZE as u64) != 0 {
        return Err("حجم حزمة التحديث غير صالح أو يتجاوز الحد المسموح".to_string());
    }

    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir).map_err(|err| format!("تعذر تنظيف مجلد التحضير: {err}"))?;
    }
    fs::create_dir_all(dest_dir).map_err(|err| format!("تعذر إنشاء مجلد التحضير: {err}"))?;

    let mut file = File::open(tar_path).map_err(|err| format!("تعذر فتح حزمة التحديث: {err}"))?;
    let mut header = [0u8; BLOCK_SIZE];
    let mut extracted = 0usize;
    let mut saw_eof = false;
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(format!("تعذر قراءة رأس حزمة التحديث: {err}")),
        }

        if header.iter().all(|&b| b == 0) {
            saw_eof = true;
            break;
        }

        if &header[257..263] != b"ustar\0" {
            return Err("تنسيق حزمة التحديث غير معتمد (ustar مطلوب)".to_string());
        }

        let stored_checksum = read_tar_octal(&header, 148, 8)?;
        let computed: u64 = header
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    u64::from(b' ')
                } else {
                    u64::from(b)
                }
            })
            .sum();
        if stored_checksum != computed {
            return Err("فشل التحقق من سلامة رأس حزمة التحديث".to_string());
        }

        let type_flag = header[156];
        if type_flag != b'0' && type_flag != 0 {
            return Err("حزمة التحديث تحتوي على نوع ملف غير مسموح (مثل رابط رمزي)".to_string());
        }

        let name = read_tar_str(&header, 0, 100);
        let prefix = read_tar_str(&header, 345, 155);
        let rel_posix = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if !is_allowed_payload_path(&rel_posix) {
            return Err(format!(
                "تم رفض مسار غير مصرح به داخل حزمة التحديث: {rel_posix}"
            ));
        }

        extracted += 1;
        if extracted > MAX_TAR_FILES {
            return Err("عدد الملفات داخل حزمة التحديث يتجاوز الحد المسموح".to_string());
        }

        let file_size = read_tar_octal(&header, 124, 12)?;
        let mut target_path = dest_dir.to_path_buf();
        for seg in rel_posix.split('/') {
            target_path.push(seg);
        }
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("تعذر إنشاء مجلد فرعي أثناء الفك: {err}"))?;
        }

        let mut out = File::create(&target_path)
            .map_err(|err| format!("تعذر استخراج الملف {rel_posix}: {err}"))?;
        let mut remaining = file_size;
        while remaining > 0 {
            let chunk_len = (remaining as usize).min(buf.len());
            file.read_exact(&mut buf[..chunk_len])
                .map_err(|_| format!("حزمة التحديث مبتورة أثناء استخراج {rel_posix}"))?;
            out.write_all(&buf[..chunk_len])
                .map_err(|err| format!("تعذر كتابة الملف {rel_posix}: {err}"))?;
            remaining -= chunk_len as u64;
        }
        out.flush()
            .map_err(|err| format!("تعذر حفظ الملف {rel_posix}: {err}"))?;

        let rem = (file_size as usize) % BLOCK_SIZE;
        if rem != 0 {
            let skip = BLOCK_SIZE - rem;
            file.read_exact(&mut buf[..skip])
                .map_err(|_| "حزمة التحديث مبتورة في نهاية البيانات".to_string())?;
        }
    }

    if !saw_eof || extracted == 0 {
        return Err("حزمة التحديث فارغة أو غير مكتملة".to_string());
    }
    Ok(extracted)
}

/// Decompresses a `.tar.zst` file using pure-Rust `ruzstd` with strict bomb protection.
pub fn decompress_zstd_to_file(zst_path: &Path, out_tar: &Path) -> Result<u64, String> {
    let input =
        File::open(zst_path).map_err(|err| format!("تعذر فتح ملف التحديث المضغوط: {err}"))?;
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(input)
        .map_err(|err| format!("ملف التحديث المضغوط تالف أو غير صالح: {err}"))?;

    if let Some(parent) = out_tar.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("تعذر إنشاء مجلد التحضير: {err}"))?;
    }
    let mut output =
        File::create(out_tar).map_err(|err| format!("تعذر إنشاء ملف الفك المؤقت: {err}"))?;

    let mut written: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = decoder
            .read(&mut buf)
            .map_err(|err| format!("فشل فك ضغط حزمة التحديث: {err}"))?;
        if n == 0 {
            break;
        }
        written += n as u64;
        if written > MAX_TAR_BYTES {
            let _ = fs::remove_file(out_tar);
            return Err("حجم حزمة التحديث بعد فك الضغط يتجاوز الحد المسموح".to_string());
        }
        output
            .write_all(&buf[..n])
            .map_err(|err| format!("تعذر كتابة البيانات المفكوكة: {err}"))?;
    }
    output
        .flush()
        .map_err(|err| format!("تعذر حفظ البيانات المفكوكة: {err}"))?;
    Ok(written)
}

fn is_runnable_xdelta3(path: &Path) -> bool {
    let mut cmd = Command::new(path);
    cmd.arg("-V")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.status().is_ok_and(|s| s.success())
}

/// Finds a runnable `xdelta3` binary in the installation directory (`bin/xdelta3.exe`)
/// or falls back to system `PATH` (skipping broken legacy shims).
pub fn find_xdelta3(install_dir: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "xdelta3.exe"
    } else {
        "xdelta3"
    };
    let candidates = [
        install_dir.join("bin").join(exe_name),
        install_dir.join(exe_name),
    ];
    for c in candidates {
        if c.is_file() && is_runnable_xdelta3(&c) {
            return Some(c);
        }
    }
    // Check PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() && is_runnable_xdelta3(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Applies an `xdelta3` VCDIFF patch (`source_tar` + `delta_path` -> `out_tar`) with bounded timeout.
pub fn apply_vcdiff_delta(
    source_tar: &Path,
    delta_path: &Path,
    out_tar: &Path,
    install_dir: &Path,
) -> Result<String, String> {
    let mut header = [0u8; 4];
    let mut df = File::open(delta_path).map_err(|err| format!("تعذر قراءة ملف الديلتا: {err}"))?;
    df.read_exact(&mut header)
        .map_err(|_| "ملف الديلتا تالف أو صغير جداً".to_string())?;
    if &header[..3] != VCDIFF_MAGIC {
        return Err("الملف المحدد ليس حزمة تحديث جزئي (VCDIFF / xdelta3) صالحة".to_string());
    }
    drop(df);

    let xdelta3 = find_xdelta3(install_dir).ok_or_else(|| {
        "أداة تطبيق التحديث الجزئي غير موجودة في مجلد التثبيت. استخدم المثبّت الكامل أو حزمة tar.zst."
            .to_string()
    })?;

    if let Some(parent) = out_tar.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("تعذر إنشاء مجلد التحضير: {err}"))?;
    }
    if out_tar.exists() {
        let _ = fs::remove_file(out_tar);
    }

    let stderr_log = out_tar.with_extension("xdelta.err");
    let stderr_file =
        File::create(&stderr_log).map_err(|err| format!("تعذر تجهيز سجل التحقق: {err}"))?;

    let mut cmd = Command::new(&xdelta3);
    cmd.args(["-d", "-f", "-s"])
        .arg(source_tar)
        .arg(delta_path)
        .arg(out_tar)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("تعذر تشغيل أداة تطبيق التحديث الجزئي: {err}"))?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() > XDELTA_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&stderr_log);
                    return Err("انتهت مهلة تطبيق ملف التحديث الجزئي".to_string());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(err) => {
                let _ = fs::remove_file(&stderr_log);
                return Err(format!("تعذرت متابعة عملية التحديث الجزئي: {err}"));
            }
        }
    };

    let stderr_text = fs::read_to_string(&stderr_log).unwrap_or_default();
    let _ = fs::remove_file(&stderr_log);

    if !status.success() {
        let _ = fs::remove_file(out_tar);
        let detail = stderr_text.trim();
        if detail.is_empty() {
            return Err(
                "فشل تطبيق ملف التحديث الجزئي؛ تأكد أنه مخصص للإصدار المثبت حالياً".to_string(),
            );
        }
        return Err(format!(
            "فشل تطبيق ملف التحديث الجزئي (تأكد من مطابقة الإصدار): {detail}"
        ));
    }

    file_sha256_hex(out_tar)
}

fn detect_version_in_filename(filename: &str) -> Option<String> {
    let lower = filename.to_ascii_lowercase();
    if let Some((_, rest)) = lower.split_once("-to-") {
        let cleaned = rest
            .trim_end_matches("-x64.xdelta")
            .trim_end_matches(".xdelta")
            .trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_string());
        }
    }
    for prefix in ["pos-desktop-apppayload-", "pos-desktop-setup-"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let cleaned = rest
                .trim_end_matches("-x64.tar.zst")
                .trim_end_matches(".tar.zst")
                .trim_end_matches("-x64.exe")
                .trim_end_matches(".exe")
                .trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

/// Inspects a local update file (`.xdelta`, `.tar.zst`, or `.exe`) by extension and magic bytes.
pub fn inspect_local_update_file(path: &Path) -> Result<LocalUpdateInspection, String> {
    if !path.is_file() {
        return Err("الملف المحدد غير موجود".to_string());
    }
    let meta = fs::metadata(path).map_err(|err| format!("تعذر قراءة بيانات الملف: {err}"))?;
    if meta.len() == 0 {
        return Err("ملف التحديث فارغ".to_string());
    }
    let mut magic = [0u8; 4];
    let mut f = File::open(path).map_err(|err| format!("تعذر فتح ملف التحديث: {err}"))?;
    let n = f
        .read(&mut magic)
        .map_err(|err| format!("تعذر قراءة ترويسة الملف: {err}"))?;
    drop(f);

    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let lower = filename.to_ascii_lowercase();

    let kind = if (lower.ends_with(".xdelta") || lower.ends_with(".vcdiff"))
        && n >= 3
        && &magic[..3] == VCDIFF_MAGIC
    {
        LocalUpdateKind::Xdelta
    } else if lower.ends_with(".tar.zst") && n >= 4 && &magic[..4] == ZSTD_MAGIC {
        LocalUpdateKind::TarZst
    } else if lower.ends_with(".exe") && n >= 2 && &magic[..2] == PE_MAGIC {
        LocalUpdateKind::Exe
    } else {
        LocalUpdateKind::Unknown
    };

    let sha256 = file_sha256_hex(path)?;
    let detected_version = detect_version_in_filename(&filename);

    Ok(LocalUpdateInspection {
        path: path.to_string_lossy().to_string(),
        filename,
        size_bytes: meta.len(),
        kind,
        sha256,
        detected_version,
    })
}

/// Validates and stages a `.xdelta`, `.tar.zst`, or `.exe` update package into `staging_root`.
pub fn stage_update_package(
    source_file: &Path,
    install_dir: &Path,
    staging_root: &Path,
    expected_file_sha256: Option<&str>,
    expected_source_tar_sha256: Option<&str>,
    expected_target_tar_sha256: Option<&str>,
) -> Result<StagedUpdateInfo, String> {
    let info = inspect_local_update_file(source_file)?;
    if let Some(expected) = expected_file_sha256 {
        if !info.sha256.eq_ignore_ascii_case(expected.trim()) {
            return Err(
                "فشل التحقق من بصمة الملف (SHA-256)؛ قد يكون الملف تالفاً أو معدّلاً".to_string(),
            );
        }
    }

    match info.kind {
        LocalUpdateKind::Exe => Ok(StagedUpdateInfo {
            kind: LocalUpdateKind::Exe,
            version: info.detected_version,
            staged_dir: None,
            installer_path: Some(source_file.to_path_buf()),
            source_tar_sha256: None,
            target_tar_sha256: None,
            files_extracted: 0,
        }),
        LocalUpdateKind::TarZst => {
            let work = staging_root.join(format!("stage-{}", generate_random_hex(6)));
            fs::create_dir_all(&work).map_err(|err| format!("تعذر إنشاء مجلد التحضير: {err}"))?;
            let tar_path = work.join("payload.tar");
            let extracted_dir = work.join("files");

            let res = (|| {
                decompress_zstd_to_file(source_file, &tar_path)?;
                let target_sha = file_sha256_hex(&tar_path)?;
                if let Some(expected_tar) = expected_target_tar_sha256 {
                    if !target_sha.eq_ignore_ascii_case(expected_tar.trim()) {
                        return Err(
                            "فشل التحقق من بصمة محتوى الحزمة بعد فك الضغط (SHA-256)".to_string()
                        );
                    }
                }
                let count = extract_app_payload_tar(&tar_path, &extracted_dir)?;
                let _ = fs::remove_file(&tar_path);
                if !extracted_dir.join("pos-desktop.exe").exists()
                    || !extracted_dir.join("frontend").join("index.html").exists()
                {
                    return Err(
                        "حزمة التحديث ناقصة (ملفات البرنامج الأساسية غير مكتملة)".to_string()
                    );
                }
                Ok(StagedUpdateInfo {
                    kind: LocalUpdateKind::TarZst,
                    version: info.detected_version,
                    staged_dir: Some(extracted_dir),
                    installer_path: None,
                    source_tar_sha256: None,
                    target_tar_sha256: Some(target_sha),
                    files_extracted: count,
                })
            })();
            if res.is_err() {
                let _ = fs::remove_dir_all(&work);
            }
            res
        }
        LocalUpdateKind::Xdelta => {
            let work = staging_root.join(format!("stage-{}", generate_random_hex(6)));
            fs::create_dir_all(&work).map_err(|err| format!("تعذر إنشاء مجلد التحضير: {err}"))?;
            let src_tar = work.join("source.tar");
            let out_tar = work.join("target.tar");
            let extracted_dir = work.join("files");

            let res = (|| {
                let packed = pack_app_payload_tar(install_dir, &src_tar)?;
                if let Some(expected_src) = expected_source_tar_sha256 {
                    if !packed.sha256.eq_ignore_ascii_case(expected_src.trim()) {
                        return Err(
                            "ملف التحديث الجزئي غير مخصص للإصدار المثبت حالياً على هذا الجهاز"
                                .to_string(),
                        );
                    }
                }
                let target_sha = apply_vcdiff_delta(&src_tar, source_file, &out_tar, install_dir)?;
                let _ = fs::remove_file(&src_tar);
                if let Some(expected_target) = expected_target_tar_sha256 {
                    if !target_sha.eq_ignore_ascii_case(expected_target.trim()) {
                        return Err(
                            "فشل التحقق من بصمة الإصدار الناتج عن الديلتا (SHA-256)".to_string()
                        );
                    }
                }
                let count = extract_app_payload_tar(&out_tar, &extracted_dir)?;
                let _ = fs::remove_file(&out_tar);
                if !extracted_dir.join("pos-desktop.exe").exists()
                    || !extracted_dir.join("frontend").join("index.html").exists()
                {
                    return Err("ملفات الإصدار الناتج عن الديلتا غير مكتملة".to_string());
                }
                Ok(StagedUpdateInfo {
                    kind: LocalUpdateKind::Xdelta,
                    version: info.detected_version,
                    staged_dir: Some(extracted_dir),
                    installer_path: None,
                    source_tar_sha256: Some(packed.sha256),
                    target_tar_sha256: Some(target_sha),
                    files_extracted: count,
                })
            })();
            if res.is_err() {
                let _ = fs::remove_dir_all(&work);
            }
            res
        }
        LocalUpdateKind::Unknown => Err(
            "صيغة ملف التحديث غير مدعومة. الصيغ المدعومة: .xdelta أو .tar.zst أو .exe".to_string(),
        ),
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|err| format!("تعذر إنشاء المجلد {}: {err}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|err| format!("تعذر قراءة المجلد: {err}"))?
    {
        let entry = entry.map_err(|err| format!("تعذر قراءة عنصر بالمجلد: {err}"))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path)
                .map_err(|err| format!("تعذر نسخ الملف {}: {err}", dst_path.display()))?;
        }
    }
    Ok(())
}

fn copy_target_entry(from_root: &Path, to_root: &Path, target: &str) -> Result<(), String> {
    let mut src = from_root.to_path_buf();
    let mut dst = to_root.to_path_buf();
    for seg in target.split('/') {
        src.push(seg);
        dst.push(seg);
    }
    if !src.exists() {
        return Ok(());
    }
    if src.is_dir() {
        if dst.exists() {
            fs::remove_dir_all(&dst)
                .map_err(|err| format!("تعذر استبدال المجلد {target}: {err}"))?;
        }
        copy_dir_recursive(&src, &dst)
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("تعذر إنشاء المجلد الأب لـ {target}: {err}"))?;
        }
        fs::copy(&src, &dst)
            .map(|_| ())
            .map_err(|err| format!("تعذر نسخ الملف {target}: {err}"))
    }
}

/// Atomically swaps `APP_TARGETS` from `staged_dir` into `install_dir` with full rollback backup
/// inside `rollback_dir`. Leaves `runtime/postgres`, `bin/xdelta3.exe`, and user data untouched.
pub fn apply_staged_directory_with_rollback(
    install_dir: &Path,
    staged_dir: &Path,
    rollback_dir: &Path,
) -> Result<(), String> {
    if rollback_dir.exists() {
        let _ = fs::remove_dir_all(rollback_dir);
    }
    fs::create_dir_all(rollback_dir)
        .map_err(|err| format!("تعذر إنشاء مجلد نقطة التراجع: {err}"))?;

    if !staged_dir.join("pos-desktop.exe").exists()
        || !staged_dir.join("frontend").join("index.html").exists()
    {
        return Err(
            "حزمة التحديث المجهزة ناقصة؛ تم إلغاء الاستبدال دون المساس بالنسخة الحالية".to_string(),
        );
    }

    for target in APP_TARGETS {
        copy_target_entry(install_dir, rollback_dir, target)?;
    }

    let swap_res: Result<(), String> = (|| {
        for target in APP_TARGETS {
            copy_target_entry(staged_dir, install_dir, target)?;
        }
        if !install_dir.join("pos-desktop.exe").exists()
            || !install_dir.join("frontend").join("index.html").exists()
        {
            return Err("فشل التحقق من الملفات بعد الاستبدال".to_string());
        }
        Ok(())
    })();

    if let Err(err) = swap_res {
        for target in APP_TARGETS {
            let _ = copy_target_entry(rollback_dir, install_dir, target);
        }
        return Err(format!("{err} — تم التراجع التلقائي إلى النسخة السابقة"));
    }

    Ok(())
}

/// Downloads the best compatible update asset from the latest GitHub Release for `channel`
/// and stages it cleanly with SHA-256 verification.
pub async fn download_and_stage_github_update(
    channel: &str,
    current_version: &str,
    install_dir: &Path,
    temp_dir: &Path,
) -> Result<Option<StagedUpdateInfo>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("pos-desktop-rust")
        .build()
        .map_err(|err| format!("تعذر تهيئة الاتصال بخادم التحديثات: {err}"))?;

    let releases: Vec<GhReleaseRef> = client
        .get(GITHUB_RELEASES_API)
        .send()
        .await
        .map_err(|_| "تعذر الاتصال بخادم التحديثات على الإنترنت".to_string())?
        .error_for_status()
        .map_err(|err| format!("استجاب خادم التحديثات بخطأ: {err}"))?
        .json()
        .await
        .map_err(|_| "تعذرت قراءة قائمة الإصدارات".to_string())?;

    let best = releases
        .into_iter()
        .filter(|r| !r.draft.unwrap_or(false))
        .map(|r| (r.tag_name.trim_start_matches('v').to_string(), r))
        .filter(|(ver, _)| version_matches_channel(ver, channel))
        .max_by(|(va, _), (vb, _)| compare_versions(va, vb).unwrap_or(std::cmp::Ordering::Equal));

    let Some((latest_ver, rel)) = best else {
        return Ok(None);
    };
    if !is_newer_version(&latest_ver, current_version) {
        return Ok(None);
    }

    let manifest_url = rel
        .assets
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.name == "update-manifest.json")
        .map(|a| a.browser_download_url)
        .ok_or_else(|| "الإصدار المتاح لا يحتوي على ملف توصيف التحديث".to_string())?;

    let manifest: UpdateManifestFile = client
        .get(&manifest_url)
        .send()
        .await
        .map_err(|_| "تعذر تحميل ملف توصيف التحديث".to_string())?
        .error_for_status()
        .map_err(|err| format!("فشل تحميل توصيف التحديث: {err}"))?
        .json()
        .await
        .map_err(|_| "ملف توصيف التحديث غير صالح".to_string())?;

    let local_pg_hash = directory_manifest_sha256(&install_dir.join("runtime").join("postgres"))?;
    let pg_runtime_compatible = match (&manifest.runtime_postgres_sha256, &local_pg_hash) {
        (Some(expected), Some(actual)) => expected.eq_ignore_ascii_case(actual),
        _ => false,
    };

    let dl_dir = temp_dir.join("updates-download");
    fs::create_dir_all(&dl_dir).map_err(|err| format!("تعذر إنشاء مجلد التنزيل: {err}"))?;

    // Choose: 1) binary_delta if compatible & matching version, 2) app_payload .tar.zst, 3) full installer .exe
    let (dl_url, dl_name, expected_sha, src_tar_sha, tgt_tar_sha) = if pg_runtime_compatible {
        if let Some(delta) = manifest
            .binary_delta
            .filter(|d| d.from_version == current_version)
        {
            (
                delta.url,
                delta.filename,
                delta.sha256,
                delta.source_tar_sha256,
                delta.target_tar_sha256,
            )
        } else if let Some(payload) = manifest.app_payload {
            (
                payload.url,
                payload.filename,
                payload.sha256,
                None,
                payload.uncompressed_tar_sha256,
            )
        } else {
            (
                manifest.full_installer.url,
                manifest.full_installer.filename,
                manifest.full_installer.sha256,
                None,
                None,
            )
        }
    } else {
        (
            manifest.full_installer.url,
            manifest.full_installer.filename,
            manifest.full_installer.sha256,
            None,
            None,
        )
    };

    let safe_name: String = dl_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if safe_name.is_empty() {
        return Err("اسم ملف التحديث غير صالح".to_string());
    }
    let dl_path = dl_dir.join(&safe_name);
    let bytes = client
        .get(&dl_url)
        .send()
        .await
        .map_err(|_| "تعذر تنزيل ملف التحديث".to_string())?
        .error_for_status()
        .map_err(|err| format!("فشل تنزيل التحديث: {err}"))?
        .bytes()
        .await
        .map_err(|_| "انقطع الاتصال أثناء تنزيل التحديث".to_string())?;
    fs::write(&dl_path, &bytes).map_err(|err| format!("تعذر حفظ ملف التحديث المؤقت: {err}"))?;

    let mut staged = stage_update_package(
        &dl_path,
        install_dir,
        &temp_dir.join("updates-stage"),
        Some(&expected_sha),
        src_tar_sha.as_deref(),
        tgt_tar_sha.as_deref(),
    )?;
    staged.version = Some(manifest.version);
    Ok(Some(staged))
}

/// Spawns the detached OS handoff that completes either a staged binary swap (with rollback)
/// or launches a full Inno Setup `.exe` installer once the current process exits.
#[cfg(target_os = "windows")]
pub fn spawn_windows_update_handoff(
    install_dir: &Path,
    staged: &StagedUpdateInfo,
    temp_dir: &Path,
    current_pid: u32,
) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    if staged.kind == LocalUpdateKind::Exe {
        let installer = staged
            .installer_path
            .as_ref()
            .ok_or_else(|| "مسار ملف التثبيت مفقود".to_string())?;
        let verb = to_wide("runas");
        let file = to_wide(&installer.to_string_lossy());
        let params = to_wide("/CLOSEAPPLICATIONS /RESTARTAPPLICATIONS");
        let code = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                ptr::null(),
                1,
            )
        };
        if code <= 32 {
            return Err("تعذر تشغيل ملف التثبيت الكامل (تم إلغاء الصلاحيات أو حدث خطأ)".to_string());
        }
        return Ok(());
    }

    let staged_dir = staged
        .staged_dir
        .as_ref()
        .ok_or_else(|| "مجلد الملفات المجهزة مفقود".to_string())?;
    let rollback_dir = temp_dir.join(format!("rollback-{}", generate_random_hex(4)));
    let result_file = temp_dir.join("last-update-result.json");
    let script_path = temp_dir.join(format!("apply-update-{}.ps1", generate_random_hex(4)));

    let escape_ps = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$targetPid = {pid}
$installDir = '{install}'
$stagedDir = '{staged}'
$rollbackDir = '{rollback}'
$resultFile = '{result}'
$targets = @('pos-desktop.exe', 'bin\pos-cli.exe', 'frontend', 'migrations', 'docs')

try {{
  for ($i = 0; $i -lt 60; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 500
  }}
  Start-Sleep -Milliseconds 700
  if (Test-Path $rollbackDir) {{ Remove-Item -Path $rollbackDir -Recurse -Force }}
  New-Item -ItemType Directory -Force -Path $rollbackDir | Out-Null
  foreach ($t in $targets) {{
    $src = Join-Path $installDir $t
    if (Test-Path $src) {{
      $dst = Join-Path $rollbackDir $t
      $parent = Split-Path -Parent $dst
      if (-not (Test-Path $parent)) {{ New-Item -ItemType Directory -Force -Path $parent | Out-Null }}
      Copy-Item -Path $src -Destination $dst -Recurse -Force
    }}
  }}
  foreach ($t in $targets) {{
    $src = Join-Path $stagedDir $t
    if (Test-Path $src) {{
      $dst = Join-Path $installDir $t
      if ((Get-Item $src).PSIsContainer -and (Test-Path $dst)) {{
        Remove-Item -Path $dst -Recurse -Force
      }}
      $parent = Split-Path -Parent $dst
      if (-not (Test-Path $parent)) {{ New-Item -ItemType Directory -Force -Path $parent | Out-Null }}
      Copy-Item -Path $src -Destination $dst -Recurse -Force
    }}
  }}
  if (-not (Test-Path (Join-Path $installDir 'pos-desktop.exe'))) {{
    throw 'Missing pos-desktop.exe after update swap'
  }}
  @{{ ok = $true; updated_at = (Get-Date).ToUniversalTime().ToString('o') }} | ConvertTo-Json | Set-Content -Path $resultFile -Encoding utf8
}} catch {{
  foreach ($t in $targets) {{
    $bak = Join-Path $rollbackDir $t
    if (Test-Path $bak) {{
      $dst = Join-Path $installDir $t
      if ((Get-Item $bak).PSIsContainer -and (Test-Path $dst)) {{
        Remove-Item -Path $dst -Recurse -Force -ErrorAction SilentlyContinue
      }}
      Copy-Item -Path $bak -Destination $dst -Recurse -Force -ErrorAction SilentlyContinue
    }}
  }}
  @{{ ok = $false; error = $_.Exception.Message; updated_at = (Get-Date).ToUniversalTime().ToString('o') }} | ConvertTo-Json | Set-Content -Path $resultFile -Encoding utf8
}} finally {{
  $exe = Join-Path $installDir 'pos-desktop.exe'
  if (Test-Path $exe) {{ Start-Process -FilePath $exe }}
}}
"#,
        pid = current_pid,
        install = escape_ps(install_dir),
        staged = escape_ps(staged_dir),
        rollback = escape_ps(&rollback_dir),
        result = escape_ps(&result_file),
    );
    fs::write(&script_path, script).map_err(|err| format!("تعذر تجهيز سكربت التحديث: {err}"))?;

    // Probe write permission in install_dir to decide whether UAC elevation is needed.
    let probe = install_dir.join(format!(".pos-write-probe-{}", generate_random_hex(4)));
    let writable = fs::write(&probe, b"ok").is_ok();
    if writable {
        let _ = fs::remove_file(&probe);
    }

    let args = format!(
        "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"{}\"",
        script_path.to_string_lossy()
    );
    if writable {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("تعذر تشغيل عملية استبدال ملفات التحديث: {err}"))?;
    } else {
        let verb = to_wide("runas");
        let file = to_wide("powershell.exe");
        let params = to_wide(&args);
        let code = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                ptr::null(),
                0,
            )
        };
        if code <= 32 {
            return Err("تم إلغاء منح صلاحيات التحديث من النظام".to_string());
        }
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_windows_update_handoff(
    _install_dir: &Path,
    _staged: &StagedUpdateInfo,
    _temp_dir: &Path,
    _current_pid: u32,
) -> Result<(), String> {
    Err("التثبيت الذاتي للتحديثات متاح على نظام Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pos-delta-test-{name}-{}-{}",
            std::process::id(),
            generate_random_hex(4)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn seed_fake_app(dir: &Path, version_marker: &str) {
        fs::create_dir_all(dir.join("bin")).expect("bin");
        fs::create_dir_all(dir.join("frontend")).expect("frontend");
        fs::create_dir_all(dir.join("migrations")).expect("migrations");
        fs::create_dir_all(dir.join("docs")).expect("docs");
        fs::create_dir_all(dir.join("runtime/postgres")).expect("pg");
        fs::write(
            dir.join("pos-desktop.exe"),
            format!("MZ-POS-{version_marker}"),
        )
        .expect("exe");
        fs::write(
            dir.join("bin/pos-cli.exe"),
            format!("MZ-CLI-{version_marker}"),
        )
        .expect("cli");
        fs::write(
            dir.join("frontend/index.html"),
            format!("<html><body>{version_marker}</body></html>"),
        )
        .expect("index");
        fs::write(
            dir.join("migrations/20260101000001_initial_schema.sql"),
            "SELECT 1;\n",
        )
        .expect("sql");
        fs::write(dir.join("docs/README.md"), "# POS\n").expect("readme");
        fs::write(dir.join("runtime/postgres/keep.txt"), "KEEP_PG").expect("keep pg");
    }

    #[test]
    fn deterministic_tar_pack_extract_and_parity_with_node_script() {
        let root = make_temp("tar-parity");
        let app = root.join("app");
        seed_fake_app(&app, "v1");

        let rust_tar = root.join("rust.tar");
        let info = pack_app_payload_tar(&app, &rust_tar).expect("pack tar");
        assert_eq!(info.files, 5);

        // Compare bit-for-bit against scripts/pack-app-payload.mjs when node is available.
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/pack-app-payload.mjs");
        if script.exists() {
            let node_tar = root.join("node.tar");
            if let Ok(status) = Command::new("node")
                .arg(&script)
                .arg("--src")
                .arg(&app)
                .arg("--out")
                .arg(&node_tar)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                if status.success() {
                    let node_sha = file_sha256_hex(&node_tar).expect("node sha");
                    assert_eq!(
                        info.sha256, node_sha,
                        "Rust tar MUST match scripts/pack-app-payload.mjs bit-for-bit"
                    );
                }
            }
        }

        let extracted = root.join("extracted");
        let count = extract_app_payload_tar(&rust_tar, &extracted).expect("extract tar");
        assert_eq!(count, 5);
        assert!(extracted.join("pos-desktop.exe").exists());
        assert!(!extracted.join("runtime/postgres/keep.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_zip_slip_and_disallowed_paths_in_tar() {
        let root = make_temp("tar-security");
        let evil_tar = root.join("evil.tar");
        let mut out = File::create(&evil_tar).expect("create evil tar");
        let hdr = build_ustar_header("../evil.exe", 4).expect("header");
        out.write_all(&hdr).expect("write hdr");
        let mut data = [0u8; BLOCK_SIZE];
        data[..4].copy_from_slice(b"evil");
        out.write_all(&data).expect("write data");
        out.write_all(&[0u8; BLOCK_SIZE * 2]).expect("write eof");
        drop(out);

        let err = extract_app_payload_tar(&evil_tar, &root.join("out"));
        assert!(err.is_err());

        let symlink_tar = root.join("symlink.tar");
        let mut out2 = File::create(&symlink_tar).expect("create symlink tar");
        let mut hdr2 = build_ustar_header("docs/link", 0).expect("header");
        hdr2[156] = b'2'; // symlink
        let checksum: u64 = hdr2
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    u64::from(b' ')
                } else {
                    u64::from(b)
                }
            })
            .sum();
        let chksum_str = format!("{checksum:06o}\0 ");
        hdr2[148..156].copy_from_slice(chksum_str.as_bytes());
        out2.write_all(&hdr2).expect("write hdr");
        out2.write_all(&[0u8; BLOCK_SIZE * 2]).expect("write eof");
        drop(out2);

        let err2 = extract_app_payload_tar(&symlink_tar, &root.join("out2"));
        assert!(err2.is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn real_xdelta3_and_zstd_roundtrip_when_tools_installed() {
        let root = make_temp("delta-e2e");
        let v1_dir = root.join("v1");
        let v2_dir = root.join("v2");
        seed_fake_app(&v1_dir, "0.1.0-beta.4");
        seed_fake_app(&v2_dir, "0.1.0-beta.5");

        let v1_tar = root.join("v1.tar");
        let v2_tar = root.join("v2.tar");
        let p1 = pack_app_payload_tar(&v1_dir, &v1_tar).expect("pack v1");
        let p2 = pack_app_payload_tar(&v2_dir, &v2_tar).expect("pack v2");

        if let Some(xdelta) = find_xdelta3(&v1_dir) {
            let delta = root.join("POS-Desktop-Delta-0.1.0-beta.4-to-0.1.0-beta.5-x64.xdelta");
            let status = Command::new(&xdelta)
                .args(["-9", "-e", "-f", "-s"])
                .arg(&v1_tar)
                .arg(&v2_tar)
                .arg(&delta)
                .status()
                .expect("run xdelta3");
            assert!(status.success());

            let staged = stage_update_package(
                &delta,
                &v1_dir,
                &root.join("stage"),
                None,
                Some(&p1.sha256),
                Some(&p2.sha256),
            )
            .expect("stage real delta");
            assert_eq!(staged.kind, LocalUpdateKind::Xdelta);
            assert_eq!(staged.version.as_deref(), Some("0.1.0-beta.5"));

            let html = fs::read_to_string(
                staged
                    .staged_dir
                    .as_ref()
                    .expect("staged dir")
                    .join("frontend/index.html"),
            )
            .expect("read staged html");
            assert!(html.contains("0.1.0-beta.5"));

            // Corrupted delta must fail cleanly.
            let mut bad = fs::read(&delta).expect("read delta");
            let last = bad.len() - 1;
            bad[last] ^= 0xFF;
            let bad_delta = root.join("bad.xdelta");
            fs::write(&bad_delta, bad).expect("write bad delta");
            assert!(stage_update_package(
                &bad_delta,
                &v1_dir,
                &root.join("stage-bad"),
                None,
                Some(&p1.sha256),
                Some(&p2.sha256),
            )
            .is_err());
        }

        // Real ruzstd test when zstd CLI is installed.
        let zst_path = root.join("POS-Desktop-AppPayload-0.1.0-beta.5-x64.tar.zst");
        if let Ok(status) = Command::new("zstd")
            .args(["-q", "-f"])
            .arg(&v2_tar)
            .arg("-o")
            .arg(&zst_path)
            .status()
        {
            if status.success() {
                let staged = stage_update_package(
                    &zst_path,
                    &v1_dir,
                    &root.join("stage-zst"),
                    None,
                    None,
                    Some(&p2.sha256),
                )
                .expect("stage tar.zst with ruzstd");
                assert_eq!(staged.kind, LocalUpdateKind::TarZst);
                assert_eq!(staged.files_extracted, 5);
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_swap_preserves_postgres_and_rolls_back_on_missing_exe() {
        let root = make_temp("swap-rollback");
        let install = root.join("install");
        let staged = root.join("staged");
        let rollback = root.join("rollback");
        seed_fake_app(&install, "old");
        seed_fake_app(&staged, "new");

        apply_staged_directory_with_rollback(&install, &staged, &rollback).expect("swap ok");
        assert!(fs::read_to_string(install.join("frontend/index.html"))
            .expect("html")
            .contains("new"));
        assert_eq!(
            fs::read_to_string(install.join("runtime/postgres/keep.txt")).expect("pg"),
            "KEEP_PG"
        );

        // Broken staged payload missing pos-desktop.exe MUST be rejected with existing install untouched.
        let bad_staged = root.join("bad-staged");
        seed_fake_app(&bad_staged, "broken");
        fs::remove_file(bad_staged.join("pos-desktop.exe")).expect("rm exe");
        let res = apply_staged_directory_with_rollback(&install, &bad_staged, &rollback);
        assert!(res.is_err());
        assert!(fs::read_to_string(install.join("frontend/index.html"))
            .expect("html")
            .contains("new"));
        assert_eq!(
            fs::read_to_string(install.join("runtime/postgres/keep.txt")).expect("pg"),
            "KEEP_PG"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
