//! Talking to an Orbit server: URLs, device-key credentials, signed requests,
//! and `orb login` / `orb logout` / `orb whoami`.
//!
//! A device holds one Ed25519 key per server, in the user config directory
//! (`orbit/keys/<server>.json`, mode 0600). Every API call is signed with it
//! (see `orbit_core::sig`); no token is ever stored or sent.

use crate::client_tls;
use orbit_core::api::*;
use orbit_core::sig::{self, DeviceKey};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::PathBuf;

type R<T> = Result<T, Box<dyn std::error::Error>>;

/// `https://host[:port][/owner/repo]`. `orbits://` is accepted as an alias.
/// Plain `http://` only to this machine (or with ORBIT_ALLOW_PLAINTEXT=1).
#[derive(Debug, Clone)]
pub struct RepoUrl {
    pub origin: String,
    pub host: String,
    pub port: u16,
    pub repo: Option<String>,
}

impl RepoUrl {
    pub fn parse(url: &str) -> R<Self> {
        let url = url.trim().trim_end_matches('/');
        let (scheme, rest) = if let Some(r) = url.strip_prefix("https://").or_else(|| url.strip_prefix("orbits://")) {
            ("https", r)
        } else if let Some(r) = url.strip_prefix("http://") {
            ("http", r)
        } else if !url.contains("://") {
            ("https", url)
        } else {
            return Err(format!("unsupported URL scheme in {} (use https://)", url).into());
        };
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && !h.contains(']') || h.ends_with(']') => (h.to_string(), p.parse::<u16>().map_err(|_| format!("invalid port in {}", url))?),
            _ => (authority.to_string(), if scheme == "https" { 443 } else { 80 }),
        };
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host.contains(['@', ' ', '?', '#']) {
            return Err(format!("invalid host in {}", url).into());
        }
        if scheme == "http" {
            let loopback = host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().map_or(false, |ip| ip.is_loopback());
            if !loopback && std::env::var("ORBIT_ALLOW_PLAINTEXT").as_deref() != Ok("1") {
                return Err(format!("refusing plain http to {}; use https:// (or set ORBIT_ALLOW_PLAINTEXT=1 on a trusted network)", host).into());
            }
        }
        let default = (scheme == "https" && port == 443) || (scheme == "http" && port == 80);
        let origin = if default { format!("{}://{}", scheme, host) } else { format!("{}://{}:{}", scheme, host, port) };
        let repo = match path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().as_slice() {
            [] => None,
            [o, n] => {
                let r = format!("{}/{}", o, n);
                if !orbit_core::names::is_valid_repo_name(&r) {
                    return Err(format!("invalid repository name {}", r).into());
                }
                Some(r)
            }
            _ => return Err(format!("expected https://host[:port]/<namespace>/<repo>, got {}", url).into()),
        };
        Ok(RepoUrl { origin, host, port, repo })
    }

    pub fn require_repo(&self) -> R<&str> {
        self.repo.as_deref().ok_or_else(|| format!("URL must name a repository: {}/<namespace>/<repo>", self.origin).into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credential {
    pub server: String,
    pub email: String,
    pub key_id: String,
    pub secret_key: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

fn keys_dir() -> R<PathBuf> {
    if let Some(d) = std::env::var_os("ORBIT_CONFIG_DIR") {
        return Ok(PathBuf::from(d).join("keys"));
    }
    Ok(dirs::config_dir().ok_or("no user config directory")?.join("orbit").join("keys"))
}

fn cred_path(origin: &str) -> R<PathBuf> {
    let safe: String = origin.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    Ok(keys_dir()?.join(format!("{}.json", safe)))
}

pub fn load_credential(origin: &str) -> Option<Credential> {
    let p = cred_path(origin).ok()?;
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn save_credential(c: &Credential) -> R<PathBuf> {
    let p = cred_path(&c.server)?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(c)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, &p)?;
    Ok(p)
}

pub fn all_credentials() -> Vec<Credential> {
    let Ok(dir) = keys_dir() else { return vec![] };
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.flatten().filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()).collect()
}

pub struct Client {
    http: reqwest::Client,
    pub origin: String,
    cred: Option<(Credential, DeviceKey)>,
}

fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Client {
    pub fn new(origin: &str, insecure: bool) -> R<Self> {
        let mut b = reqwest::Client::builder()
            .user_agent(concat!("orb/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(15))
            .timeout(std::time::Duration::from_secs(300));
        for pem in client_tls::extra_trusted_pems()? {
            for cert in reqwest::Certificate::from_pem_bundle(&pem)? {
                b = b.add_root_certificate(cert);
            }
        }
        if insecure {
            eprintln!("⚠️  TLS certificate verification is DISABLED (--insecure)");
            b = b.danger_accept_invalid_certs(true);
        }
        let cred = match load_credential(origin) {
            Some(c) => Some((c.clone(), DeviceKey::from_secret_b64(&c.secret_key)?)),
            None => None,
        };
        Ok(Client { http: b.build()?, origin: origin.to_string(), cred })
    }

    pub fn email(&self) -> Option<&str> {
        self.cred.as_ref().map(|(c, _)| c.email.as_str())
    }

    pub fn key_id(&self) -> Option<&str> {
        self.cred.as_ref().map(|(c, _)| c.key_id.as_str())
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Vec<u8>, content_type: &str, signed: bool) -> R<reqwest::Response> {
        let url = format!("{}{}", self.origin, path);
        let mut req = self.http.request(method.clone(), &url).header("content-type", content_type);
        if signed {
            let (c, k) = self.cred.as_ref().ok_or_else(|| format!("not logged in to {}; run: orb login {}", self.origin, self.origin))?;
            let (p, q) = path.split_once('?').map_or((path, None), |(p, q)| (p, Some(q)));
            for (h, v) in sig::sign_request(k, &c.key_id, method.as_str(), p, q, &body, now_unix()) {
                req = req.header(h, v);
            }
        }
        let resp = req.body(body).send().await.map_err(|e| connect_error(&self.origin, e))?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let msg = resp.json::<ApiError>().await.map(|e| e.error).unwrap_or_else(|_| status.to_string());
        let hint = if status == reqwest::StatusCode::UNAUTHORIZED { format!("\n💡 Enroll this device: orb login {}", self.origin) } else { String::new() };
        Err(ApiFailure { status: status.as_u16(), message: format!("{} ({}){}", msg, status.as_u16(), hint) }.into())
    }

    pub async fn json<B: Serialize, T: DeserializeOwned>(&self, method: reqwest::Method, path: &str, body: Option<&B>) -> R<T> {
        let bytes = match body {
            Some(b) => serde_json::to_vec(b)?,
            None => Vec::new(),
        };
        let signed = !matches!(path, "/v1/info" | "/v1/enroll");
        Ok(self.send(method, path, bytes, "application/json", signed).await?.json().await?)
    }

    pub async fn json_no_content<B: Serialize>(&self, method: reqwest::Method, path: &str, body: Option<&B>) -> R<()> {
        let bytes = match body {
            Some(b) => serde_json::to_vec(b)?,
            None => Vec::new(),
        };
        self.send(method, path, bytes, "application/json", true).await?;
        Ok(())
    }

    pub async fn bytes(&self, method: reqwest::Method, path: &str, body: Vec<u8>, content_type: &str) -> R<Vec<u8>> {
        Ok(self.send(method, path, body, content_type, true).await?.bytes().await?.to_vec())
    }
}

#[derive(Debug)]
pub struct ApiFailure {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ApiFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiFailure {}

pub fn status_of(e: &Box<dyn std::error::Error>) -> Option<u16> {
    e.downcast_ref::<ApiFailure>().map(|f| f.status)
}

fn connect_error(origin: &str, e: reqwest::Error) -> Box<dyn std::error::Error> {
    let mut msg = format!("cannot reach {}: {}", origin, e);
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        msg.push_str(&format!(": {}", s));
        src = s.source();
    }
    if msg.contains("certificate") || msg.contains("UnknownIssuer") {
        msg.push_str(&format!("\n💡 Self-signed server? Compare its fingerprint and pin it: orb trust {}", origin));
    }
    msg.into()
}

// ---------- login ----------

pub struct LoginArgs {
    pub server: String,
    pub invite: Option<String>,
    pub device: Option<String>,
    pub github_actions: bool,
    pub ttl: Option<u64>,
    pub insecure: bool,
}

fn default_device_name() -> String {
    let host = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "device".into());
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    if user.is_empty() { host } else { format!("{}@{}", user, host) }
}

pub async fn login(a: LoginArgs) -> R<()> {
    let url = RepoUrl::parse(&a.server)?;
    let client = Client::new(&url.origin, a.insecure)?;
    let key = DeviceKey::generate()?;
    let mut req = EnrollRequest {
        public_key: key.public_b64(),
        device_name: a.device.clone().unwrap_or_else(default_device_name),
        invite: None,
        id_token: None,
        ttl_secs: a.ttl,
    };

    if let Some(code) = a.invite.clone().or_else(|| std::env::var("ORBIT_INVITE").ok()) {
        req.invite = Some(code);
    } else if a.github_actions {
        req.id_token = Some(github_actions_token(&url.origin).await?);
        req.ttl_secs = Some(a.ttl.unwrap_or(3600));
        req.device_name = a.device.clone().unwrap_or_else(|| format!("github-actions:{}", std::env::var("GITHUB_REPOSITORY").unwrap_or_default()));
    } else if let Ok(t) = std::env::var("ORBIT_ID_TOKEN") {
        req.id_token = Some(t);
        req.ttl_secs = Some(a.ttl.unwrap_or(3600));
    } else {
        let info: Info = client.json::<(), _>(reqwest::Method::GET, "/v1/info", None).await?;
        let Some(oidc) = info.oidc else {
            return Err(format!("{} accepts invite codes only; ask an administrator for one and run: orb login {} --invite <CODE>", url.origin, url.origin).into());
        };
        req.id_token = Some(device_code_flow(&oidc).await?);
    }

    let resp: EnrollResponse = client.json(reqwest::Method::POST, "/v1/enroll", Some(&req)).await?;
    let path = save_credential(&Credential {
        server: url.origin.clone(),
        email: resp.email.clone(),
        key_id: resp.key_id.clone(),
        secret_key: key.secret_b64(),
        expires_at: resp.expires_at.clone(),
    })?;
    println!("✅ Logged in to {} as {}{}", url.origin, resp.email, if resp.admin { " (admin)" } else { "" });
    println!("   Device key {} saved to {}", resp.key_id, path.display());
    if let Some(e) = resp.expires_at {
        println!("   Key expires {}", e);
    }
    println!("   Your namespace: {}/{}/<repo>", url.origin, resp.namespace);
    Ok(())
}

/// GitHub Actions OIDC token for this server (needs `permissions: id-token: write`).
async fn github_actions_token(audience: &str) -> R<String> {
    let url = std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL").map_err(|_| "ACTIONS_ID_TOKEN_REQUEST_URL is not set; add `permissions: id-token: write` to the workflow")?;
    let bearer = std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN").map_err(|_| "ACTIONS_ID_TOKEN_REQUEST_TOKEN is not set")?;
    #[derive(Deserialize)]
    struct T {
        value: String,
    }
    let t: T = reqwest::Client::new()
        .get(&url)
        .query(&[("audience", audience)])
        .bearer_auth(bearer)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(t.value)
}

/// OAuth 2.0 device authorization grant (RFC 8628) for an ID token.
async fn device_code_flow(oidc: &OidcInfo) -> R<String> {
    let http = reqwest::Client::new();
    let conf: serde_json::Value = http
        .get(format!("{}/.well-known/openid-configuration", oidc.issuer.trim_end_matches('/')))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let dev_ep = conf["device_authorization_endpoint"].as_str().ok_or("identity provider does not support the device-code flow")?;
    let tok_ep = conf["token_endpoint"].as_str().ok_or("identity provider has no token endpoint")?;
    let d: serde_json::Value = http
        .post(dev_ep)
        .form(&[("client_id", oidc.client_id.as_str()), ("scope", "openid email profile")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let device_code = d["device_code"].as_str().ok_or("no device_code")?.to_string();
    let uri = d["verification_uri_complete"].as_str().or(d["verification_uri"].as_str()).or(d["verification_url"].as_str()).unwrap_or("");
    println!("🔐 Sign in at {} with code {}", uri, d["user_code"].as_str().unwrap_or("?"));
    let mut interval = d["interval"].as_u64().unwrap_or(5);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(d["expires_in"].as_u64().unwrap_or(900));
    while std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        let r: serde_json::Value = http
            .post(tok_ep)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", oidc.client_id.as_str()),
                ("device_code", device_code.as_str()),
            ])
            .send()
            .await?
            .json()
            .await?;
        if let Some(t) = r["id_token"].as_str() {
            return Ok(t.to_string());
        }
        match r["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some(e) => return Err(format!("sign-in failed: {}", e).into()),
            None => return Err("identity provider returned no id_token (is the `openid` scope allowed?)".into()),
        }
    }
    Err("sign-in timed out".into())
}

pub async fn logout(server: &str, insecure: bool) -> R<()> {
    let url = RepoUrl::parse(server)?;
    let client = Client::new(&url.origin, insecure)?;
    let (Some(email), Some(kid)) = (client.email().map(str::to_string), client.key_id().map(str::to_string)) else {
        println!("ℹ️  Not logged in to {}", url.origin);
        return Ok(());
    };
    match client.json_no_content::<()>(reqwest::Method::DELETE, &format!("/v1/admin/users/{}/keys/{}", email, kid), None).await {
        Ok(()) => println!("🔒 Revoked device key {} on the server", kid),
        Err(e) => eprintln!("⚠️  Could not revoke the key on the server ({}); removing it locally anyway", e),
    }
    std::fs::remove_file(cred_path(&url.origin)?)?;
    println!("✅ Logged out of {}", url.origin);
    Ok(())
}

pub async fn whoami(server: Option<&str>, insecure: bool) -> R<()> {
    let servers: Vec<String> = match server {
        Some(s) => vec![RepoUrl::parse(s)?.origin],
        None => all_credentials().into_iter().map(|c| c.server).collect(),
    };
    if servers.is_empty() {
        println!("ℹ️  Not logged in anywhere. Run: orb login https://<server> --invite <CODE>");
        return Ok(());
    }
    for origin in servers {
        let client = Client::new(&origin, insecure)?;
        match client.json::<(), Me>(reqwest::Method::GET, "/v1/me", None).await {
            Ok(me) => println!(
                "✅ {}  {}  namespace {}/*  {}{}  key {}",
                origin,
                me.email,
                me.namespace,
                if me.permissions.write { "read-write" } else { "read-only" },
                if me.permissions.admin { " admin" } else { "" },
                me.key_id
            ),
            Err(e) => println!("❌ {}  {}", origin, e),
        }
    }
    Ok(())
}

/// The server to use when a command has no URL: the repository's remote,
/// else the only server this device is logged in to.
pub fn default_origin(explicit: Option<&str>) -> R<String> {
    if let Some(s) = explicit {
        return Ok(RepoUrl::parse(s)?.origin);
    }
    if let Some(r) = crate::sync::saved_remote() {
        return Ok(RepoUrl::parse(&r)?.origin);
    }
    let creds = all_credentials();
    match creds.as_slice() {
        [one] => Ok(one.server.clone()),
        [] => Err("not logged in to any server; run: orb login https://<server> --invite <CODE>".into()),
        _ => Err("logged in to several servers; pass --server https://<server>".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = RepoUrl::parse("https://Orbit.Example.com/alice/app").unwrap();
        assert_eq!(u.origin, "https://orbit.example.com");
        assert_eq!(u.repo.as_deref(), Some("alice/app"));
        let u = RepoUrl::parse("orbits://localhost:8443").unwrap();
        assert_eq!(u.origin, "https://localhost:8443");
        assert!(u.repo.is_none());
        assert!(RepoUrl::parse("http://example.com/a/b").is_err());
        assert!(RepoUrl::parse("http://127.0.0.1:8080/a/b").is_ok());
        assert!(RepoUrl::parse("https://h/a/../b").is_err());
        assert!(RepoUrl::parse("https://h/a").is_err());
        assert!(RepoUrl::parse("ftp://h").is_err());
    }
}
