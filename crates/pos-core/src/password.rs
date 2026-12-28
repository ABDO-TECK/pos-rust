use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

use crate::AppError;

const COMMON_WEAK_PASSWORDS: &[&str] = &[
    "password",
    "password1",
    "password123",
    "12345678",
    "123456789",
    "1234567890",
    "admin123",
    "admin1234",
    "qwerty123",
    "letmein1",
];

fn build_argon2() -> Result<Argon2<'static>, AppError> {
    // Matches the original PHP PasswordHasher Argon2id cost parameters.
    let params = Params::new(65_536, 3, 1, None)
        .map_err(|err| AppError::Internal(format!("Invalid Argon2 params: {err}")))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hashes a plaintext password using Argon2id with a random OS salt.
pub fn hash_password(plain: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = build_argon2()?;
    argon2
        .hash_password(plain.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|err| AppError::Internal(format!("Password hashing failed: {err}")))
}

/// Returns `true` when `encoded_hash` uses a legacy bcrypt prefix (`$2y$`, `$2a$`, `$2b$`).
pub fn is_legacy_bcrypt_hash(encoded_hash: &str) -> bool {
    encoded_hash.starts_with("$2y$")
        || encoded_hash.starts_with("$2a$")
        || encoded_hash.starts_with("$2b$")
}

/// Verifies a plaintext password against a PHC-encoded Argon2 hash or legacy PHP bcrypt hash.
pub fn verify_password(plain: &str, encoded_hash: &str) -> bool {
    if is_legacy_bcrypt_hash(encoded_hash) {
        let normalized = if let Some(rest) = encoded_hash.strip_prefix("$2y$") {
            format!("$2b${rest}")
        } else {
            encoded_hash.to_string()
        };
        return bcrypt::verify(plain, &normalized).unwrap_or(false);
    }
    let Ok(parsed) = PasswordHash::new(encoded_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(plain.as_bytes(), &parsed)
        .is_ok()
}

/// Validates password strength matching the POS security policy:
/// 8..=256 chars, at least one ASCII digit, at least one alphabetic character
/// (supports Latin and Arabic Unicode), and not in the common weak list.
pub fn validate_strong_password(password: &str) -> Result<(), String> {
    let char_len = password.chars().count();
    if char_len < 8 {
        return Err("Password must be at least 8 characters long".to_string());
    }
    if char_len > 256 {
        return Err("Password must not exceed 256 characters".to_string());
    }
    if !password.chars().any(|c| c.is_ascii_digit()) {
        return Err("Password must contain at least one digit".to_string());
    }
    if !password.chars().any(char::is_alphabetic) {
        return Err("Password must contain at least one letter".to_string());
    }
    let lowered = password.trim().to_ascii_lowercase();
    if COMMON_WEAK_PASSWORDS.contains(&lowered.as_str()) {
        return Err("Password is too common".to_string());
    }
    Ok(())
}

/// Generates a 128-bit random temporary administrator password (`Pos-<32hex>`).
pub fn generate_temporary_password() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    format!("Pos-{}", hex::encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_verifies_password_roundtrip() {
        let hash = hash_password("StrongPass123").expect("hash succeeds");
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("StrongPass123", &hash));
        assert!(!verify_password("WrongPass123", &hash));
    }

    #[test]
    fn validates_strong_password_english_and_arabic() {
        assert!(validate_strong_password("Abcd1234").is_ok());
        assert!(validate_strong_password("كلمةسر123").is_ok());
        assert!(validate_strong_password("short1").is_err());
        assert!(validate_strong_password("onlyletters").is_err());
        assert!(validate_strong_password("12345678").is_err());
        assert!(validate_strong_password("Password123").is_err());
    }

    #[test]
    fn generates_unique_temporary_password_with_expected_format() {
        let first = generate_temporary_password();
        let second = generate_temporary_password();
        assert!(first.starts_with("Pos-"));
        assert_eq!(first.len(), 36);
        assert_ne!(first, second);
        assert!(validate_strong_password(&first).is_ok());
    }

    #[test]
    fn verifies_legacy_php_bcrypt_hash() {
        let base_hash = bcrypt::hash("LegacyPass123", 4).expect("bcrypt hash");
        let php_hash = if let Some(rest) = base_hash.strip_prefix("$2b$") {
            format!("$2y${rest}")
        } else {
            base_hash
        };
        assert!(is_legacy_bcrypt_hash(&php_hash));
        assert!(verify_password("LegacyPass123", &php_hash));
        assert!(!verify_password("WrongPass123", &php_hash));
        let argon = hash_password("StrongPass123").expect("argon2 hash");
        assert!(!is_legacy_bcrypt_hash(&argon));
    }
}
