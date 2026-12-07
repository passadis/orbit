//! TLS for the HTTPS listener. Optional: behind a TLS-terminating ingress
//! (Azure Container Apps, a load balancer) the server runs plain HTTP, and
//! request signatures keep the hop safe from tampering and replay.

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;

pub fn acceptor(cert_path: &str, key_path: &str) -> Result<TlsAcceptor, Box<dyn std::error::Error>> {
    let certs: Vec<CertificateDer> = CertificateDer::pem_file_iter(cert_path)?.collect::<Result<_, _>>()?;
    if certs.is_empty() {
        return Err("no certificates found in cert file".into());
    }
    let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| format!("no usable private key in {}: {}", key_path, e))?;
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// ring explicitly: no dependence on which crypto backends other crates
/// enable, and it builds for every release target without cmake or nasm.
/// rustls 0.23.48 deprecates it only because it lacks post-quantum key
/// exchange; switch to aws-lc-rs when the release targets allow it.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Generate a self-signed certificate for localhost and `domain` unless both
/// files exist. Returns true when a new certificate was written.
pub fn ensure_self_signed(cert_path: &str, key_path: &str, domain: &str) -> Result<bool, Box<dyn std::error::Error>> {
    if std::path::Path::new(cert_path).exists() && std::path::Path::new(key_path).exists() {
        return Ok(false);
    }
    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
    if !domain.is_empty() && !names.iter().any(|n| n == domain) {
        names.push(domain.to_string());
    }
    let cert = rcgen::generate_simple_self_signed(names)?;
    for p in [cert_path, key_path] {
        if let Some(dir) = std::path::Path::new(p).parent() {
            std::fs::create_dir_all(dir)?;
        }
    }
    std::fs::write(cert_path, cert.cert.pem())?;
    std::fs::write(key_path, cert.key_pair.serialize_pem())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(key_path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(true)
}

/// SHA-256 fingerprint of the leaf certificate, "AB:CD:..." (openssl format).
pub fn fingerprint(cert_path: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let pem = std::fs::read(cert_path).ok()?;
    let der = CertificateDer::pem_slice_iter(&pem).next()?.ok()?;
    Some(Sha256::digest(der.as_ref()).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":"))
}
