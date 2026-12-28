use std::fs;
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "windows"))]
use hmac::{Hmac, Mac};
use pos_db::generate_random_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SERVER_SECRET_FILE: &str = "server_secret.dat";
const DESKTOP_SESSION_FILE: &str = "desktop_session.dat";

#[cfg(target_os = "windows")]
const SECRET_ENTROPY: &[u8] = b"POS-Desktop-ServerSecret-v1";
#[cfg(target_os = "windows")]
const SESSION_ENTROPY: &[u8] = b"POS-Desktop-Session-v1";

#[cfg(not(target_os = "windows"))]
const SESSION_FILE_MAGIC: &[u8] = b"POSSESS1";

#[cfg(not(target_os = "windows"))]
type HmacSha256 = Hmac<Sha256>;

/// Desktop authentication tokens persisted securely across app restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedDesktopSession {
    pub access_token: String,
    pub refresh_token: String,
}

fn secret_path(config_dir: &Path) -> PathBuf {
    config_dir.join(SERVER_SECRET_FILE)
}

fn session_path(config_dir: &Path) -> PathBuf {
    config_dir.join(DESKTOP_SESSION_FILE)
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("تعذر إنشاء مجلد الإعدادات: {err}"))?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "state".to_string());
    let tmp_name = format!(".{file_name}.{}.tmp", generate_random_hex(6));
    let tmp_path = path
        .parent()
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    fs::write(&tmp_path, bytes).map_err(|err| format!("تعذر كتابة ملف مؤقت: {err}"))?;
    set_owner_only_permissions(&tmp_path);

    if let Err(err) = fs::rename(&tmp_path, path) {
        #[cfg(target_os = "windows")]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&tmp_path, path).is_ok() {
                    set_owner_only_permissions(path);
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("تعذر استبدال الملف بأمان: {err}"));
    }

    set_owner_only_permissions(path);
    Ok(())
}

#[cfg(unix)]
fn set_owner_only_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_owner_only_permissions(_path: &Path) {}

#[cfg(target_os = "windows")]
mod dpapi {
    use std::ffi::c_void;
    use std::ptr;
    use std::slice;

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            data_descr: *const u16,
            optional_entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt_struct: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            data_in: *const DataBlob,
            data_descr: *mut *mut u16,
            optional_entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt_struct: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    pub fn protect(plain: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        let len_in =
            u32::try_from(plain.len()).map_err(|_| "البيانات أكبر من الحد المسموح".to_string())?;
        let len_ent = u32::try_from(entropy.len())
            .map_err(|_| "مفتاح الحماية أكبر من الحد المسموح".to_string())?;

        let blob_in = DataBlob {
            cb_data: len_in,
            pb_data: plain.as_ptr() as *mut u8,
        };
        let blob_ent = DataBlob {
            cb_data: len_ent,
            pb_data: entropy.as_ptr() as *mut u8,
        };
        let mut blob_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &blob_in,
                ptr::null(),
                &blob_ent,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut blob_out,
            )
        };
        if ok == 0 || blob_out.pb_data.is_null() {
            return Err("تعذر تشفير بيانات الجلسة عبر حماية النظام (DPAPI)".to_string());
        }
        let out = unsafe {
            let bytes = slice::from_raw_parts(blob_out.pb_data, blob_out.cb_data as usize).to_vec();
            let _ = LocalFree(blob_out.pb_data as *mut c_void);
            bytes
        };
        Ok(out)
    }

    pub fn unprotect(cipher: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        let len_in =
            u32::try_from(cipher.len()).map_err(|_| "البيانات أكبر من الحد المسموح".to_string())?;
        let len_ent = u32::try_from(entropy.len())
            .map_err(|_| "مفتاح الحماية أكبر من الحد المسموح".to_string())?;

        let blob_in = DataBlob {
            cb_data: len_in,
            pb_data: cipher.as_ptr() as *mut u8,
        };
        let blob_ent = DataBlob {
            cb_data: len_ent,
            pb_data: entropy.as_ptr() as *mut u8,
        };
        let mut blob_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &blob_in,
                ptr::null_mut(),
                &blob_ent,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut blob_out,
            )
        };
        if ok == 0 || blob_out.pb_data.is_null() {
            return Err("تعذر فك تشفير بيانات الجلسة".to_string());
        }
        let out = unsafe {
            let bytes = slice::from_raw_parts(blob_out.pb_data, blob_out.cb_data as usize).to_vec();
            let _ = LocalFree(blob_out.pb_data as *mut c_void);
            bytes
        };
        Ok(out)
    }
}

#[cfg(not(target_os = "windows"))]
fn derive_keystream(secret: &str, nonce: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut counter: u32 = 0;
    while out.len() < len {
        let mut hasher = Sha256::new();
        hasher.update(b"POS-SESSION-STREAM-v1");
        hasher.update(secret.as_bytes());
        hasher.update(nonce);
        hasher.update(counter.to_le_bytes());
        let block = hasher.finalize();
        out.extend_from_slice(&block);
        counter = counter.wrapping_add(1);
    }
    out.truncate(len);
    out
}

#[cfg(not(target_os = "windows"))]
fn compute_session_mac(secret: &str, nonce: &[u8], ciphertext: &[u8]) -> Result<[u8; 32], String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|err| format!("تعذر تهيئة توقيع الجلسة: {err}"))?;
    mac.update(SESSION_FILE_MAGIC);
    mac.update(nonce);
    mac.update(ciphertext);
    let bytes = mac.finalize().into_bytes();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

#[cfg(not(target_os = "windows"))]
fn seal_with_secret(secret: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    let nonce_hex = generate_random_hex(16);
    let nonce = hex::decode(nonce_hex).map_err(|err| format!("nonce error: {err}"))?;
    let stream = derive_keystream(secret, &nonce, plain.len());
    let ciphertext: Vec<u8> = plain
        .iter()
        .zip(stream.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    let tag = compute_session_mac(secret, &nonce, &ciphertext)?;

    let mut blob = Vec::with_capacity(SESSION_FILE_MAGIC.len() + 16 + 32 + ciphertext.len());
    blob.extend_from_slice(SESSION_FILE_MAGIC);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&tag);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

#[cfg(not(target_os = "windows"))]
fn open_with_secret(secret: &str, blob: &[u8]) -> Option<Vec<u8>> {
    use subtle::ConstantTimeEq;

    let min_len = SESSION_FILE_MAGIC.len() + 16 + 32;
    if blob.len() < min_len || !blob.starts_with(SESSION_FILE_MAGIC) {
        return None;
    }
    let rest = &blob[SESSION_FILE_MAGIC.len()..];
    let (nonce, rest) = rest.split_at(16);
    let (stored_tag, ciphertext) = rest.split_at(32);
    let expected_tag = compute_session_mac(secret, nonce, ciphertext).ok()?;
    let valid: bool = expected_tag.ct_eq(stored_tag).into();
    if !valid {
        return None;
    }
    let stream = derive_keystream(secret, nonce, ciphertext.len());
    let plain: Vec<u8> = ciphertext
        .iter()
        .zip(stream.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    Some(plain)
}

/// Loads the persistent per-device server secret (used for CSRF & catalog sync HMACs)
/// or generates and stores one safely inside `config_dir`.
/// Respects the `CSRF_SECRET` environment variable when set (>= 32 chars).
pub fn load_or_create_server_secret(config_dir: &Path) -> Result<String, String> {
    if let Ok(env_secret) = std::env::var("CSRF_SECRET") {
        let trimmed = env_secret.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_string());
        }
    }

    let path = secret_path(config_dir);
    if let Ok(raw) = fs::read(&path) {
        #[cfg(target_os = "windows")]
        let decoded = dpapi::unprotect(&raw, SECRET_ENTROPY).ok();
        #[cfg(not(target_os = "windows"))]
        let decoded = Some(raw);

        if let Some(bytes) = decoded {
            if let Ok(text) = String::from_utf8(bytes) {
                let trimmed = text.trim();
                if trimmed.len() >= 32 && trimmed.is_ascii() {
                    return Ok(trimmed.to_string());
                }
            }
        }
    }

    let secret = generate_random_hex(32);
    #[cfg(target_os = "windows")]
    let stored = dpapi::protect(secret.as_bytes(), SECRET_ENTROPY)?;
    #[cfg(not(target_os = "windows"))]
    let stored = secret.as_bytes().to_vec();

    write_file_atomic(&path, &stored)?;
    Ok(secret)
}

/// Persists desktop authentication tokens encrypted on disk inside `config_dir`.
pub fn save_desktop_session(
    config_dir: &Path,
    session: &PersistedDesktopSession,
) -> Result<(), String> {
    if session.access_token.trim().is_empty() {
        return Err("Invalid desktop access token".to_string());
    }
    let json_bytes = serde_json::to_vec(session)
        .map_err(|err| format!("تعذر تجهيز بيانات الجلسة للحفظ: {err}"))?;

    #[cfg(target_os = "windows")]
    let sealed = dpapi::protect(&json_bytes, SESSION_ENTROPY)?;
    #[cfg(not(target_os = "windows"))]
    let sealed = {
        let secret = load_or_create_server_secret(config_dir)?;
        seal_with_secret(&secret, &json_bytes)?
    };

    write_file_atomic(&session_path(config_dir), &sealed)
}

/// Loads previously saved desktop authentication tokens, or `None` if absent/corrupt.
pub fn load_desktop_session(config_dir: &Path) -> Option<PersistedDesktopSession> {
    let raw = fs::read(session_path(config_dir)).ok()?;

    #[cfg(target_os = "windows")]
    let plain = dpapi::unprotect(&raw, SESSION_ENTROPY).ok()?;
    #[cfg(not(target_os = "windows"))]
    let plain = {
        let secret = load_or_create_server_secret(config_dir).ok()?;
        open_with_secret(&secret, &raw)?
    };

    let session: PersistedDesktopSession = serde_json::from_slice(&plain).ok()?;
    if session.access_token.trim().is_empty() {
        return None;
    }
    Some(session)
}

/// Removes the persisted desktop authentication session file from disk.
pub fn clear_desktop_session(config_dir: &Path) {
    let path = session_path(config_dir);
    if path.exists() {
        let _ = fs::remove_file(path);
    }
}

/// Computes a stable short device fingerprint hash (safe to display or log).
pub fn secret_fingerprint(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    hex::encode(&digest[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pos-session-test-{name}-{}-{}",
            std::process::id(),
            generate_random_hex(4)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn server_secret_persists_across_reloads() {
        let dir = temp_dir("secret");
        let s1 = load_or_create_server_secret(&dir).expect("create secret");
        let s2 = load_or_create_server_secret(&dir).expect("reload secret");
        assert!(s1.len() >= 64);
        assert_eq!(s1, s2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn desktop_session_round_trips_and_clears() {
        let dir = temp_dir("roundtrip");
        assert!(load_desktop_session(&dir).is_none());

        let session = PersistedDesktopSession {
            access_token: "acc_token_123456".to_string(),
            refresh_token: "ref_token_abcdef".to_string(),
        };
        save_desktop_session(&dir, &session).expect("save session");
        let loaded = load_desktop_session(&dir).expect("load session");
        assert_eq!(loaded, session);

        clear_desktop_session(&dir);
        assert!(load_desktop_session(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_session_file_is_rejected_cleanly() {
        let dir = temp_dir("tamper");
        let session = PersistedDesktopSession {
            access_token: "acc_valid".to_string(),
            refresh_token: "ref_valid".to_string(),
        };
        save_desktop_session(&dir, &session).expect("save session");

        let path = session_path(&dir);
        let mut bytes = fs::read(&path).expect("read encrypted session");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, bytes).expect("write tampered session");

        assert!(load_desktop_session(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
