use std::net::IpAddr;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose, SanType};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use rsa::RsaPrivateKey;
use sha2::Sha512;

/// Validates that the QZ Tray signing payload is strictly a 64-character hex SHA-256 digest.
pub fn normalize_qz_digest(to_sign: &str) -> Option<String> {
    let digest = to_sign.trim().to_ascii_lowercase();
    if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(digest)
    } else {
        None
    }
}

/// Manages an RSA-2048 keypair and 20-year self-signed CA certificate used by QZ Tray.
#[derive(Debug)]
pub struct QzSigner {
    cert_pem: String,
    private_key: RsaPrivateKey,
}

impl QzSigner {
    /// Loads existing QZ certificates from `<config_dir>/qz-certs` or generates new ones.
    pub fn load_or_generate(config_dir: &Path) -> Result<Self, String> {
        let dir = config_dir.join("qz-certs");
        if !dir.exists() {
            std::fs::create_dir_all(&dir)
                .map_err(|err| format!("تعذر إنشاء مجلد شهادات QZ Tray: {err}"))?;
        }

        let cert_path = dir.join("digital-certificate.pem");
        let key_path = dir.join("private-key.pem");

        if cert_path.exists() && key_path.exists() {
            let cert_pem = std::fs::read_to_string(&cert_path)
                .map_err(|err| format!("تعذر قراءة شهادة QZ: {err}"))?;
            let key_pem = std::fs::read_to_string(&key_path)
                .map_err(|err| format!("تعذر قراءة مفتاح QZ الخاص: {err}"))?;
            let private_key = RsaPrivateKey::from_pkcs8_pem(&key_pem)
                .map_err(|err| format!("تعذر تحليل مفتاح QZ الخاص: {err}"))?;
            return Ok(Self {
                cert_pem,
                private_key,
            });
        }

        let mut rng = rand::rngs::OsRng;
        let private_key = RsaPrivateKey::new(&mut rng, 2048)
            .map_err(|err| format!("فشل توليد مفتاح RSA-2048: {err}"))?;
        let key_pem = private_key
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|err| format!("فشل ترميز مفتاح RSA بصيغة PKCS#8: {err}"))?;

        let key_pair = KeyPair::from_pem(key_pem.as_str())
            .map_err(|err| format!("فشل تحميل مفتاح RSA داخل rcgen: {err}"))?;

        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(1));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.subject_alt_names = vec![
            SanType::DnsName("localhost".try_into().map_err(|e| format!("{e}"))?),
            SanType::IpAddress(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        ];
        params.not_before = rcgen::date_time_ymd(2025, 1, 1);
        params.not_after = rcgen::date_time_ymd(2046, 1, 1);
        params.distinguished_name.push(DnType::CommonName, "localhost");
        params
            .distinguished_name
            .push(DnType::CountryName, "US");
        params
            .distinguished_name
            .push(DnType::StateOrProvinceName, "NY");
        params
            .distinguished_name
            .push(DnType::LocalityName, "Canastota");
        params
            .distinguished_name
            .push(DnType::OrganizationName, "QZ Industries, LLC");
        params
            .distinguished_name
            .push(DnType::OrganizationalUnitName, "QZ Industries, LLC");

        let cert = params
            .self_signed(&key_pair)
            .map_err(|err| format!("فشل إصدار شهادة QZ الموقعة ذاتياً: {err}"))?;
        let cert_pem = cert.pem();

        std::fs::write(&cert_path, &cert_pem)
            .map_err(|err| format!("تعذر حفظ شهادة QZ: {err}"))?;
        std::fs::write(&key_path, key_pem.as_bytes())
            .map_err(|err| format!("تعذر حفظ مفتاح QZ الخاص: {err}"))?;

        Ok(Self {
            cert_pem,
            private_key,
        })
    }

    pub fn certificate_pem(&self) -> &str {
        &self.cert_pem
    }

    /// Signs a strict 64-char hex digest using RSASSA-PKCS1-v1_5 + SHA-512 and returns Base64.
    pub fn sign_digest(&self, to_sign: &str) -> Result<String, String> {
        let digest = normalize_qz_digest(to_sign)
            .ok_or_else(|| "قيمة التوقيع غير صالحة (يجب أن تكون بصمة SHA-256 سداسية)".to_string())?;
        let signing_key = SigningKey::<Sha512>::new(self.private_key.clone());
        let mut rng = rand::rngs::OsRng;
        let signature = signing_key.sign_with_rng(&mut rng, digest.as_bytes());
        Ok(BASE64.encode(signature.to_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pos_db::generate_random_hex;

    #[test]
    fn validates_strict_64_char_hex_digest() {
        let valid = "a".repeat(64);
        assert_eq!(normalize_qz_digest(&valid).as_deref(), Some(valid.as_str()));
        assert!(normalize_qz_digest("not-a-digest").is_none());
        assert!(normalize_qz_digest(&"a".repeat(63)).is_none());
        assert!(normalize_qz_digest(&"g".repeat(64)).is_none());
    }

    #[test]
    fn generates_rsa_cert_and_signs_valid_digest() {
        let dir = std::env::temp_dir().join(format!("pos_qz_test_{}", generate_random_hex(6)));
        let signer = QzSigner::load_or_generate(&dir).expect("generate qz signer");
        assert!(signer.certificate_pem().contains("BEGIN CERTIFICATE"));

        let digest = "0123456789abcdef".repeat(4);
        let sig = signer.sign_digest(&digest).expect("sign digest");
        assert!(!sig.is_empty());
        assert!(signer.sign_digest("arbitrary payload").is_err());

        let reloaded = QzSigner::load_or_generate(&dir).expect("reload qz signer");
        assert_eq!(signer.certificate_pem(), reloaded.certificate_pem());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
