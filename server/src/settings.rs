//! Configuration: flags or environment variables, nothing else.

use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TlsMode {
    /// Generate a self-signed certificate under the data dir (default).
    SelfSigned,
    /// Use ORB_TLS_CERT / ORB_TLS_KEY.
    Files,
    /// Plain HTTP, for running behind a TLS-terminating ingress.
    Off,
}

#[derive(Debug, Clone, Parser)]
#[command(name = "orb-server", version, about = "Orbit server: one HTTPS API for sync and administration")]
pub struct Settings {
    /// Address to listen on
    #[arg(long, env = "ORB_LISTEN", default_value = "127.0.0.1:8443")]
    pub listen: String,

    /// Directory for repositories, users and the generated certificate
    #[arg(long, env = "ORB_DATA_DIR", default_value = "orbit-data")]
    pub data_dir: String,

    #[arg(long, env = "ORB_TLS", value_enum, default_value = "self-signed")]
    pub tls: TlsMode,

    #[arg(long, env = "ORB_TLS_CERT")]
    pub tls_cert: Option<String>,

    #[arg(long, env = "ORB_TLS_KEY")]
    pub tls_key: Option<String>,

    /// Host name to include in the self-signed certificate
    #[arg(long, env = "ORB_DOMAIN", default_value = "localhost")]
    pub domain: String,

    /// Requests arrive through a proxy that appends X-Forwarded-For
    #[arg(long, env = "ORB_TRUST_PROXY", default_value_t = false)]
    pub trust_proxy: bool,

    /// Create this admin user on first start (with --bootstrap-invite)
    #[arg(long, env = "ORB_BOOTSTRAP_ADMIN")]
    pub bootstrap_admin: Option<String>,

    /// One-time invite code for the bootstrap admin; ignored once used
    #[arg(long, env = "ORB_BOOTSTRAP_INVITE", hide_env_values = true)]
    pub bootstrap_invite: Option<String>,

    /// OIDC issuer for human sign-in (e.g. https://login.microsoftonline.com/<tenant>/v2.0)
    #[arg(long, env = "ORB_OIDC_ISSUER")]
    pub oidc_issuer: Option<String>,

    /// OIDC client id (public client, device-code flow enabled)
    #[arg(long, env = "ORB_OIDC_CLIENT_ID")]
    pub oidc_client_id: Option<String>,

    /// Comma-separated emails that become admins when they sign in with OIDC
    #[arg(long, env = "ORB_OIDC_ADMINS", default_value = "")]
    pub oidc_admins: String,

    /// Create a user on first OIDC sign-in (otherwise an admin must create it)
    #[arg(long, env = "ORB_OIDC_AUTO_PROVISION", default_value_t = false)]
    pub oidc_auto_provision: bool,

    /// Largest request body accepted
    #[arg(long, env = "ORB_MAX_REQUEST_BYTES", default_value_t = 64 * 1024 * 1024)]
    pub max_request_bytes: usize,

    /// Directory with the built web admin UI (served at /)
    #[arg(long, env = "ORB_WEB_ROOT")]
    pub web_root: Option<String>,
}

impl Settings {
    pub fn repos_dir(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.data_dir).join("repos")
    }
    pub fn users_file(&self) -> String {
        std::path::Path::new(&self.data_dir).join("users.json").to_string_lossy().into_owned()
    }
    pub fn cert_paths(&self) -> (String, String) {
        match (self.tls, &self.tls_cert, &self.tls_key) {
            (TlsMode::Files, Some(c), Some(k)) => (c.clone(), k.clone()),
            _ => {
                let d = std::path::Path::new(&self.data_dir).join("tls");
                (d.join("server.crt").to_string_lossy().into_owned(), d.join("server.key").to_string_lossy().into_owned())
            }
        }
    }
    pub fn oidc_admin_list(&self) -> Vec<String> {
        self.oidc_admins.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect()
    }
}
