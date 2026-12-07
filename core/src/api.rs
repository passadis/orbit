//! JSON bodies of the Orbit HTTP API (v1). Packs travel as
//! `application/x-orbit-pack` (see `pack`).
//!
//! Unauthenticated: GET /health, GET /v1/info, POST /v1/enroll
//! Signed (device key): everything else.
//!
//!   GET    /v1/me
//!   GET    /v1/repos                                   -> RepoList
//!   POST   /v1/repos                 CreateRepo        -> RepoInfo
//!   GET    /v1/repos/{o}/{r}/refs                      -> Refs
//!   POST   /v1/repos/{o}/{r}/commits CommitsRequest    -> CommitsResponse
//!   POST   /v1/repos/{o}/{r}/objects/get   IdList      -> pack
//!   POST   /v1/repos/{o}/{r}/objects/missing IdList    -> IdList
//!   POST   /v1/repos/{o}/{r}/objects  pack             -> StoreResponse
//!   PUT    /v1/repos/{o}/{r}/refs/{branch} UpdateRef   -> RefResponse
//!   admin: /v1/admin/users[/{email}[/keys/{id}|/invite|/grants]], /v1/admin/repos, /v1/admin/trusts[/{id}]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OidcInfo {
    pub issuer: String,
    pub client_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub name: String,
    pub version: String,
    /// "invite", and "oidc" when an identity provider is configured.
    pub enroll_methods: Vec<String>,
    pub oidc: Option<OidcInfo>,
    pub max_request_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollRequest {
    /// Base64 Ed25519 public key (32 bytes).
    pub public_key: String,
    pub device_name: String,
    /// One-time invite code issued by an administrator.
    #[serde(default)]
    pub invite: Option<String>,
    /// OIDC ID token (human sign-in) or workload token (CI federation).
    #[serde(default)]
    pub id_token: Option<String>,
    /// Requested key lifetime; servers cap it (CI keys are short-lived).
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollResponse {
    pub email: String,
    pub namespace: String,
    pub key_id: String,
    pub admin: bool,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    pub admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Me {
    pub email: String,
    pub namespace: String,
    pub permissions: Permissions,
    pub repositories: Vec<String>,
    pub key_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInfo {
    pub name: String,
    pub branches: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoList {
    pub repositories: Vec<RepoInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRepo {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Refs {
    pub branches: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitsRequest {
    pub branch: String,
    /// Commits the client already has; the walk stops there.
    pub haves: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitsResponse {
    pub tip: Option<String>,
    /// Commits reachable from the tip that the client lacks, oldest first.
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdList {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreResponse {
    pub stored: usize,
    pub already_present: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRef {
    /// Expected current tip (compare-and-swap); None when creating the branch.
    pub old: Option<String>,
    pub new: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefResponse {
    pub branch: String,
    pub tip: String,
}

// ---- admin ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyView {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserView {
    pub email: String,
    pub namespace: String,
    pub permissions: Permissions,
    pub repositories: Vec<String>,
    pub keys: Vec<KeyView>,
    pub pending_invites: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUser {
    pub email: String,
    pub permissions: Permissions,
    #[serde(default)]
    pub repositories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteResponse {
    pub email: String,
    /// Shown once. Single use; expires.
    pub invite: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grants {
    pub repositories: Vec<String>,
}

/// Workload identity federation: tokens from `issuer` with this audience and
/// a subject matching `subject` (exact, or prefix when it ends with `*`) may
/// enroll short-lived keys acting as `email`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustRule {
    #[serde(default)]
    pub id: String,
    pub issuer: String,
    pub audience: String,
    pub subject: String,
    pub email: String,
    #[serde(default = "default_ci_ttl")]
    pub max_ttl_secs: u64,
}

fn default_ci_ttl() -> u64 {
    3600
}
