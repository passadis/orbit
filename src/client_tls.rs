//! Certificate trust for servers with a private or self-signed certificate.
//!
//! Every request goes through reqwest with the public web PKI. On top of it
//! the client trusts certificates pinned with `orb trust` and ORBIT_CA_CERT.
//! `--insecure` disables verification and says so on stderr.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::sync::{Arc, Mutex};

type R<T> = Result<T, Box<dyn std::error::Error>>;

/// ring explicitly, as on the server: it builds for every release target
/// without cmake or nasm. rustls 0.23.48 deprecates it only for lacking
/// post-quantum key exchange.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Records the server's leaf certificate and accepts it; used only by
/// `orb trust`, which sends nothing over the connection.
#[derive(Debug)]
struct Capture(Arc<Mutex<Option<Vec<u8>>>>);

impl ServerCertVerifier for Capture {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().unwrap() = Some(end_entity.as_ref().to_vec());
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider().signature_verification_algorithms.supported_schemes()
    }
}

/// Directory of certificates pinned with `orb trust` (one PEM per server).
pub fn trusted_dir() -> Option<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("ORBIT_CONFIG_DIR") {
        return Some(std::path::PathBuf::from(d).join("trusted"));
    }
    dirs::config_dir().map(|d| d.join("orbit").join("trusted"))
}

/// PEM bundles to trust in addition to the web PKI: every file pinned with
/// `orb trust`, then ORBIT_CA_CERT.
pub fn extra_trusted_pems() -> R<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    if let Some(dir) = trusted_dir() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                if e.path().extension().map_or(false, |x| x == "pem") {
                    out.push(std::fs::read(e.path())?);
                }
            }
        }
    }
    if let Ok(ca_path) = std::env::var("ORBIT_CA_CERT") {
        let pem = std::fs::read(&ca_path).map_err(|e| format!("ORBIT_CA_CERT={}: {}", ca_path, e))?;
        if CertificateDer::pem_slice_iter(&pem).next().is_none() {
            return Err(format!("ORBIT_CA_CERT={} contains no PEM certificates", ca_path).into());
        }
        out.push(pem);
    }
    Ok(out)
}

/// "AB:CD:..." SHA-256 fingerprint, the format `openssl x509 -fingerprint -sha256` prints.
pub fn fingerprint(der: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(der).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":")
}

fn normalize_fp(s: &str) -> String {
    s.trim_start_matches("SHA256:").chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_ascii_uppercase()
}

fn pem_encode(der: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// Fetch the leaf certificate a TLS server presents, without sending anything.
pub async fn peek_certificate(host: &str, port: u16) -> R<Vec<u8>> {
    let slot = Arc::new(Mutex::new(None));
    let config = ClientConfig::builder_with_provider(Arc::new(provider())).with_safe_default_protocol_versions()?.dangerous().with_custom_certificate_verifier(Arc::new(Capture(slot.clone()))).with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tcp = tokio::time::timeout(std::time::Duration::from_secs(15), tokio::net::TcpStream::connect((host.trim_matches(['[', ']']), port))).await??;
    let name = ServerName::try_from(host.trim_matches(['[', ']']).to_string())?;
    let mut stream = connector.connect(name, tcp).await?;
    let _ = tokio::io::AsyncWriteExt::shutdown(&mut stream).await;
    let der = slot.lock().unwrap().take().ok_or("server presented no certificate")?;
    Ok(der)
}

/// Save a certificate as trusted for `host:port`.
pub fn pin(host: &str, port: u16, der: &[u8]) -> R<std::path::PathBuf> {
    let dir = trusted_dir().ok_or("no user config directory")?;
    std::fs::create_dir_all(&dir)?;
    let safe_host: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let path = dir.join(format!("{}_{}.pem", safe_host, port));
    std::fs::write(&path, pem_encode(der))?;
    Ok(path)
}

/// `orb trust <url>`: trust-on-first-use for a server with a self-signed
/// certificate. Shows the certificate's SHA-256 fingerprint and pins it once
/// the user confirms it matches the one the server printed (or `--fingerprint`
/// matches).
pub async fn trust(url: &str, expected: Option<&str>, yes: bool) -> R<()> {
    let u = crate::remote::RepoUrl::parse(url)?;
    if !u.origin.starts_with("https://") {
        return Err("only https:// servers have certificates to trust".into());
    }
    let der = peek_certificate(&u.host, u.port).await?;
    let fp = fingerprint(&der);
    println!("🔐 {}:{} presented a certificate with SHA-256 fingerprint:", u.host, u.port);
    println!("   {}", fp);
    match expected {
        Some(want) if normalize_fp(want) == normalize_fp(&fp) => println!("✅ Matches the expected fingerprint"),
        Some(_) => return Err("fingerprint does NOT match the expected value; not trusting this server".into()),
        None if yes => {}
        None => {
            println!("   Compare it with the fingerprint in the server's startup log (orb server status).");
            print!("Trust this certificate for {}? [y/N] ", u.host);
            std::io::Write::flush(&mut std::io::stdout())?;
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer)?;
            if !matches!(answer.trim(), "y" | "Y" | "yes") {
                return Err("not trusted".into());
            }
        }
    }
    let path = pin(&u.host, u.port, &der)?;
    println!("📌 Pinned to {}", path.display());
    Ok(())
}
