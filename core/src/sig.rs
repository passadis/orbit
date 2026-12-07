//! Request authentication with device keys: HTTP Message Signatures
//! (RFC 9421) with Ed25519, plus Content-Digest (RFC 9530).
//!
//! Every request carries
//!   Content-Digest:  sha-256=:<base64 sha256(body)>:
//!   Signature-Input: sig1=("@method" "@path" "@query" "content-digest");created=<unix>;nonce="<random>";keyid="<id>";alg="ed25519"
//!   Signature:       sig1=:<base64 ed25519 signature over the signature base>:
//!
//! Nothing secret crosses the wire, a captured request cannot be replayed
//! (the server rejects stale `created` values and repeated nonces) and cannot
//! be altered (method, path, query and body are all covered). The server
//! stores only public keys.
//!
//! Only this exact profile is accepted: fixed covered components, ed25519,
//! one signature labelled `sig1`. A strict subset is easier to get right than
//! a general RFC 9421 implementation.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

pub const COMPONENTS: &str = r#"("@method" "@path" "@query" "content-digest")"#;
/// Accepted clock difference between client and server.
pub const MAX_SKEW_SECS: i64 = 300;

pub struct DeviceKey {
    signing: SigningKey,
}

impl DeviceKey {
    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).map_err(|e| format!("no OS randomness: {}", e))?;
        Ok(DeviceKey { signing: SigningKey::from_bytes(&seed) })
    }

    pub fn from_secret_b64(s: &str) -> Result<Self, String> {
        let bytes = B64.decode(s.trim()).map_err(|_| "invalid key encoding")?;
        let seed: [u8; 32] = bytes.try_into().map_err(|_| "invalid key length")?;
        Ok(DeviceKey { signing: SigningKey::from_bytes(&seed) })
    }

    pub fn secret_b64(&self) -> String {
        B64.encode(self.signing.to_bytes())
    }

    pub fn public_b64(&self) -> String {
        B64.encode(self.signing.verifying_key().to_bytes())
    }

    pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
        self.signing.sign(msg).to_bytes().to_vec()
    }
}

/// Stable id for a public key, derived from it: `k-` + 24 hex chars.
pub fn key_id(public_b64: &str) -> Result<String, String> {
    let raw = B64.decode(public_b64.trim()).map_err(|_| "invalid public key encoding")?;
    if raw.len() != 32 {
        return Err("public key must be 32 bytes (Ed25519)".into());
    }
    VerifyingKey::from_bytes(&raw.clone().try_into().unwrap()).map_err(|_| "not a valid Ed25519 public key")?;
    let h = Sha256::digest(&raw);
    Ok(format!("k-{}", h.iter().take(12).map(|b| format!("{:02x}", b)).collect::<String>()))
}

pub fn content_digest(body: &[u8]) -> String {
    format!("sha-256=:{}:", B64.encode(Sha256::digest(body)))
}

fn random_nonce() -> String {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).expect("OS randomness");
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

/// `@query` per RFC 9421: "?" + query, or "?" when there is none.
fn query_component(query: Option<&str>) -> String {
    format!("?{}", query.unwrap_or(""))
}

fn signature_base(method: &str, path: &str, query: Option<&str>, digest: &str, params: &str) -> String {
    format!(
        "\"@method\": {}\n\"@path\": {}\n\"@query\": {}\n\"content-digest\": {}\n\"@signature-params\": {}",
        method.to_ascii_uppercase(),
        path,
        query_component(query),
        digest,
        params
    )
}

/// Headers to add to a request. `path` excludes the query string.
pub fn sign_request(
    key: &DeviceKey,
    keyid: &str,
    method: &str,
    path: &str,
    query: Option<&str>,
    body: &[u8],
    now_unix: i64,
) -> Vec<(&'static str, String)> {
    let digest = content_digest(body);
    let params = format!(
        "{};created={};nonce=\"{}\";keyid=\"{}\";alg=\"ed25519\"",
        COMPONENTS,
        now_unix,
        random_nonce(),
        keyid
    );
    let base = signature_base(method, path, query, &digest, &params);
    let sig = B64.encode(key.sign(base.as_bytes()));
    vec![
        ("content-digest", digest),
        ("signature-input", format!("sig1={}", params)),
        ("signature", format!("sig1=:{}:", sig)),
    ]
}

/// Parsed, not yet verified, signature parameters.
#[derive(Debug, Clone)]
pub struct SignedRequest {
    pub keyid: String,
    pub created: i64,
    pub nonce: String,
    params: String,
    signature: Vec<u8>,
}

fn quoted<'a>(params: &'a str, name: &str) -> Option<&'a str> {
    let tag = format!(";{}=\"", name);
    let start = params.find(&tag)? + tag.len();
    let rest = &params[start..];
    let end = rest.find('"')?;
    let v = &rest[..end];
    if v.contains('\\') || v.is_empty() {
        return None;
    }
    Some(v)
}

/// Parse `Signature-Input` and `Signature`. Rejects anything outside the
/// profile described in the module docs.
pub fn parse(signature_input: &str, signature: &str) -> Result<SignedRequest, String> {
    let params = signature_input.strip_prefix("sig1=").ok_or("Signature-Input must have exactly one member, sig1")?;
    if !params.starts_with(COMPONENTS) {
        return Err(format!("signature must cover exactly {}", COMPONENTS));
    }
    if params.contains(',') {
        return Err("only one signature is accepted".into());
    }
    let tail = &params[COMPONENTS.len()..];
    // Exactly these parameters, in this order.
    let created_str = tail
        .strip_prefix(";created=")
        .and_then(|r| r.split(';').next())
        .ok_or("missing created")?;
    let created: i64 = created_str.parse().map_err(|_| "invalid created")?;
    let nonce = quoted(tail, "nonce").ok_or("missing nonce")?.to_string();
    let keyid = quoted(tail, "keyid").ok_or("missing keyid")?.to_string();
    let alg = quoted(tail, "alg").ok_or("missing alg")?;
    if alg != "ed25519" {
        return Err("alg must be ed25519".into());
    }
    let expected = format!(";created={};nonce=\"{}\";keyid=\"{}\";alg=\"ed25519\"", created, nonce, keyid);
    if tail != expected {
        return Err("unexpected signature parameters".into());
    }
    if nonce.len() < 16 || nonce.len() > 64 || keyid.len() > 64 {
        return Err("invalid nonce or keyid".into());
    }
    let sig_b64 = signature
        .strip_prefix("sig1=:")
        .and_then(|s| s.strip_suffix(':'))
        .ok_or("Signature must be sig1=:<base64>:")?;
    let signature = B64.decode(sig_b64).map_err(|_| "invalid signature encoding")?;
    Ok(SignedRequest { keyid, created, nonce, params: params.to_string(), signature })
}

impl SignedRequest {
    /// Verify the signature for this request. The caller checks freshness
    /// (`created` within MAX_SKEW_SECS) and nonce reuse, and has already
    /// checked that the Content-Digest header matches the received body.
    pub fn verify(&self, public_b64: &str, method: &str, path: &str, query: Option<&str>, digest: &str) -> bool {
        let Ok(raw) = B64.decode(public_b64) else { return false };
        let Ok(raw): Result<[u8; 32], _> = raw.try_into() else { return false };
        let Ok(vk) = VerifyingKey::from_bytes(&raw) else { return false };
        let Ok(sig_bytes): Result<[u8; 64], _> = self.signature.clone().try_into() else { return false };
        let sig = Signature::from_bytes(&sig_bytes);
        let base = signature_base(method, path, query, digest, &self.params);
        vk.verify_strict(base.as_bytes(), &sig).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h<'a>(hs: &'a [(&str, String)], n: &str) -> &'a str {
        &hs.iter().find(|(k, _)| *k == n).unwrap().1
    }

    #[test]
    fn sign_verify_and_tamper() {
        let k = DeviceKey::generate().unwrap();
        let pubk = k.public_b64();
        let id = key_id(&pubk).unwrap();
        let hs = sign_request(&k, &id, "post", "/v1/repos/a/b/objects", Some("x=1"), b"body", 1_700_000_000);
        let p = parse(h(&hs, "signature-input"), h(&hs, "signature")).unwrap();
        assert_eq!(p.keyid, id);
        assert_eq!(p.created, 1_700_000_000);
        let d = content_digest(b"body");
        assert_eq!(h(&hs, "content-digest"), d);
        assert!(p.verify(&pubk, "POST", "/v1/repos/a/b/objects", Some("x=1"), &d));
        // Any change breaks it.
        assert!(!p.verify(&pubk, "PUT", "/v1/repos/a/b/objects", Some("x=1"), &d));
        assert!(!p.verify(&pubk, "POST", "/v1/repos/a/c/objects", Some("x=1"), &d));
        assert!(!p.verify(&pubk, "POST", "/v1/repos/a/b/objects", None, &d));
        assert!(!p.verify(&pubk, "POST", "/v1/repos/a/b/objects", Some("x=1"), &content_digest(b"evil")));
        let other = DeviceKey::generate().unwrap();
        assert!(!p.verify(&other.public_b64(), "POST", "/v1/repos/a/b/objects", Some("x=1"), &d));
    }

    #[test]
    fn profile_is_strict() {
        assert!(parse(r#"sig1=("@method");created=1;nonce="0123456789abcdef";keyid="k";alg="ed25519""#, "sig1=:AA==:").is_err());
        let ok = format!(r#"sig1={};created=1;nonce="0123456789abcdef";keyid="k";alg="ed25519""#, COMPONENTS);
        assert!(parse(&ok, "sig1=:AA==:").is_ok());
        assert!(parse(&ok.replace("ed25519", "hmac-sha256"), "sig1=:AA==:").is_err());
        assert!(parse(&format!("{};extra=1", ok), "sig1=:AA==:").is_err());
        assert!(parse(&ok, "sig2=:AA==:").is_err());
    }

    #[test]
    fn key_ids_are_stable() {
        let k = DeviceKey::from_secret_b64(&DeviceKey::generate().unwrap().secret_b64()).unwrap();
        assert_eq!(key_id(&k.public_b64()).unwrap(), key_id(&k.public_b64()).unwrap());
        assert!(key_id("AAAA").is_err());
    }
}
