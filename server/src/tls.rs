//! TLS for the HTTPS listener. Optional: behind a TLS-terminating ingress
//! (Azure Container Apps, a load balancer) the server runs plain HTTP, and
//! request signatures keep the hop safe from tampering and replay.

use rustls::{pki_types::CertificateDer, ServerConfig};
use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;

pub fn acceptor(cert_path: &str, key_path: &str) -> Result<TlsAcceptor, Box<dyn std::error::Error>> {
    let certs: Vec<CertificateDer> = rustls_pemfile::certs(&mut BufReader::new(File::open(cert_path)?)).collect::<Result<_, _>>()?;
    if certs.is_empty() {
        return Err("no certificates found in cert file".into());
    }
    let key = rustls_pemfile::private_key(&mut BufReader::new(File::open(key_path)?))?.ok_or("no private key found in key file")?;
    let mut config = ServerConfig::builder().with_no_client_auth().with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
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
    let der = rustls_pemfile::certs(&mut pem.as_slice()).next()?.ok()?;
    Some(Sha256::digest(der.as_ref()).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":"))
}
