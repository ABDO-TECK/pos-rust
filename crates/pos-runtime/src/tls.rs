use std::io::BufReader;
use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rcgen::{CertificateParams, DnType, KeyPair, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

/// Self-signed TLS certificate and private key persisted for opt-in LAN HTTPS.
#[derive(Debug, Clone)]
pub struct LanTlsMaterial {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
    pub cert_pem: String,
    pub key_pem: String,
}

fn detect_lan_ipv4_addrs() -> Vec<IpAddr> {
    let mut addrs = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                let ip = local.ip();
                if ip.is_ipv4() && !ip.is_loopback() {
                    addrs.push(ip);
                }
            }
        }
    }
    addrs
}

impl LanTlsMaterial {
    /// Loads existing LAN TLS PEM files or generates a new ECDSA P-256 self-signed pair.
    pub fn load_or_generate(config_dir: &Path) -> Result<Self, String> {
        let dir = config_dir.join("lan-tls");
        if !dir.exists() {
            std::fs::create_dir_all(&dir)
                .map_err(|err| format!("تعذر إنشاء مجلد شهادات الشبكة المحلية: {err}"))?;
        }
        let cert_path = dir.join("server.crt");
        let key_path = dir.join("server.key");

        if cert_path.exists() && key_path.exists() {
            let cert_pem = std::fs::read_to_string(&cert_path)
                .map_err(|err| format!("تعذر قراءة شهادة TLS: {err}"))?;
            let key_pem = std::fs::read_to_string(&key_path)
                .map_err(|err| format!("تعذر قراءة مفتاح TLS: {err}"))?;
            return Ok(Self {
                cert_path,
                key_path,
                cert_pem,
                key_pem,
            });
        }

        let mut sans = vec![
            SanType::DnsName("localhost".try_into().map_err(|e| format!("{e}"))?),
            SanType::IpAddress(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        ];
        for ip in detect_lan_ipv4_addrs() {
            sans.push(SanType::IpAddress(ip));
        }

        let mut params = CertificateParams::default();
        params.subject_alt_names = sans;
        params
            .distinguished_name
            .push(DnType::CommonName, "POS Desktop LAN");
        params
            .distinguished_name
            .push(DnType::OrganizationName, "POS Desktop");

        let key_pair = KeyPair::generate().map_err(|err| format!("فشل توليد مفتاح TLS: {err}"))?;
        let cert = params
            .self_signed(&key_pair)
            .map_err(|err| format!("فشل توقيع شهادة TLS: {err}"))?;

        let cert_pem = cert.pem();
        let key_pem = key_pair.serialize_pem();

        std::fs::write(&cert_path, &cert_pem)
            .map_err(|err| format!("تعذر حفظ شهادة TLS: {err}"))?;
        std::fs::write(&key_path, &key_pem).map_err(|err| format!("تعذر حفظ مفتاح TLS: {err}"))?;

        Ok(Self {
            cert_path,
            key_path,
            cert_pem,
            key_pem,
        })
    }

    /// Builds a `tokio_rustls::TlsAcceptor` from this certificate and private key.
    pub fn build_acceptor(&self) -> Result<TlsAcceptor, String> {
        let mut cert_reader = BufReader::new(self.cert_pem.as_bytes());
        let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("فشل تحليل شهادة TLS PEM: {err}"))?;
        if certs.is_empty() {
            return Err("ملف شهادة TLS لا يحتوي على أي شهادة صالحة".to_string());
        }

        let mut key_reader = BufReader::new(self.key_pem.as_bytes());
        let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
            .map_err(|err| format!("فشل تحليل مفتاح TLS PEM: {err}"))?
            .ok_or_else(|| "ملف مفتاح TLS لا يحتوي على مفتاح خاص صالح".to_string())?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut server_config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|err| format!("فشل إعداد بروتوكولات TLS: {err}"))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|err| format!("فشل إعداد rustls ServerConfig: {err}"))?;
        server_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

        Ok(TlsAcceptor::from(Arc::new(server_config)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pos_db::generate_random_hex;

    #[test]
    fn generates_persists_and_reloads_tls_acceptor() {
        let dir = std::env::temp_dir().join(format!("pos_tls_test_{}", generate_random_hex(6)));
        let first = LanTlsMaterial::load_or_generate(&dir).expect("generate tls");
        assert!(first.cert_path.exists());
        assert!(first.key_path.exists());
        let _ = first.build_acceptor().expect("build acceptor first");

        let reloaded = LanTlsMaterial::load_or_generate(&dir).expect("reload tls");
        assert_eq!(first.cert_pem, reloaded.cert_pem);
        let _ = reloaded.build_acceptor().expect("build acceptor reloaded");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
