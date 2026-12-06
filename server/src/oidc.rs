//! OIDC token validation for enrollment: human sign-in (device-code flow at
//! Entra ID, Okta, Google, ...) and workload identity federation (GitHub
//! Actions, Azure managed identity, ...). Tokens are used once, to enroll a
//! device key; they are never accepted as request credentials.

use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const JWKS_TTL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct Claims {
    pub subject: String,
    pub email: Option<String>,
}

pub struct Oidc {
    http: reqwest::Client,
    jwks: Mutex<HashMap<String, (Instant, JwkSet)>>,
}

fn issuer_allowed(issuer: &str) -> bool {
    issuer.starts_with("https://") || issuer.starts_with("http://localhost") || issuer.starts_with("http://127.0.0.1")
}

impl Oidc {
    pub fn new() -> Self {
        Oidc {
            http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http client"),
            jwks: Mutex::new(HashMap::new()),
        }
    }

    async fn fetch_jwks(&self, issuer: &str) -> Result<JwkSet, String> {
        let base = issuer.trim_end_matches('/');
        let conf: serde_json::Value = self
            .http
            .get(format!("{}/.well-known/openid-configuration", base))
            .send()
            .await
            .map_err(|e| format!("issuer discovery failed: {}", e))?
            .json()
            .await
            .map_err(|e| format!("issuer discovery failed: {}", e))?;
        let jwks_uri = conf.get("jwks_uri").and_then(|v| v.as_str()).ok_or("issuer has no jwks_uri")?;
        self.http
            .get(jwks_uri)
            .send()
            .await
            .map_err(|e| format!("JWKS fetch failed: {}", e))?
            .json::<JwkSet>()
            .await
            .map_err(|e| format!("JWKS fetch failed: {}", e))
    }

    async fn key_for(&self, issuer: &str, kid: Option<&str>) -> Result<DecodingKey, String> {
        for refresh in [false, true] {
            let mut cache = self.jwks.lock().await;
            let stale = cache.get(issuer).map_or(true, |(t, _)| t.elapsed() > JWKS_TTL);
            if stale || refresh {
                let set = self.fetch_jwks(issuer).await?;
                cache.insert(issuer.to_string(), (Instant::now(), set));
            }
            let (_, set) = cache.get(issuer).expect("just inserted");
            let jwk = match kid {
                Some(k) => set.find(k),
                None if set.keys.len() == 1 => set.keys.first(),
                None => None,
            };
            if let Some(jwk) = jwk {
                return DecodingKey::from_jwk(jwk).map_err(|e| format!("unusable signing key: {}", e));
            }
        }
        Err("token signed with an unknown key".into())
    }

    /// Validate signature, issuer, audience, expiry. Only asymmetric
    /// algorithms are accepted.
    pub async fn verify(&self, token: &str, issuer: &str, audience: &str) -> Result<Claims, String> {
        if !issuer_allowed(issuer) {
            return Err("issuer must use https".into());
        }
        let header = decode_header(token).map_err(|_| "malformed token")?;
        if matches!(header.alg, Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512) {
            return Err("symmetric token algorithms are not accepted".into());
        }
        let key = self.key_for(issuer, header.kid.as_deref()).await?;
        let mut v = Validation::new(header.alg);
        v.set_issuer(&[issuer]);
        v.set_audience(&[audience]);
        v.leeway = 60;
        v.validate_nbf = true;
        let data = decode::<serde_json::Value>(token, &key, &v).map_err(|e| format!("token rejected: {}", e))?;
        let c = data.claims;
        let s = |k: &str| c.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let verified = c.get("email_verified").map_or(true, |v| v.as_bool().unwrap_or(v.as_str() == Some("true")));
        let email = s("email")
            .filter(|_| verified)
            .or_else(|| s("preferred_username").filter(|u| u.contains('@')))
            .or_else(|| s("upn"))
            .map(|e| e.to_ascii_lowercase());
        Ok(Claims { subject: s("sub").unwrap_or_default(), email })
    }

    /// Issuer of an unverified token, used only to choose which issuer to
    /// verify against.
    pub fn peek_issuer(token: &str) -> Option<String> {
        use base64::Engine;
        let payload = token.split('.').nth(1)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        v.get("iss")?.as_str().map(str::to_string)
    }
}
