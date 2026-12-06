//! Users, device keys, invites and federation trust rules.
//!
//! There are no bearer secrets in here. Users are identified by email; each
//! enrolled device contributes an Ed25519 public key. Invites are single-use,
//! expiring codes stored only as SHA-256 hashes. Persisted as one JSON file,
//! written atomically with mode 0600.

use crate::store::atomic_write;
use chrono::{DateTime, Duration, Utc};
use orbit_core::api::{KeyView, Permissions, TrustRule, UserView};
use orbit_core::names::{is_valid_email, is_valid_repo_name, namespace_of, SHARED_NAMESPACE};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const INVITE_TTL_HOURS: i64 = 72;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceKey {
    pub id: String,
    pub public_key: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub email: String,
    pub permissions: Permissions,
    /// Explicit grants beyond the user's own namespace (`owner/repo` or `owner/*`).
    #[serde(default)]
    pub repositories: Vec<String>,
    #[serde(default)]
    pub keys: Vec<DeviceKey>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invite {
    pub code_sha256: String,
    pub email: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStore {
    #[serde(default)]
    pub users: BTreeMap<String, User>,
    #[serde(default)]
    pub invites: Vec<Invite>,
    #[serde(default)]
    pub trusts: Vec<TrustRule>,
    /// Hashes of bootstrap invites already used, so a deployment that keeps
    /// ORB_BOOTSTRAP_INVITE set does not re-arm it on every restart.
    #[serde(default)]
    pub consumed_bootstrap: Vec<String>,
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect()
}

/// 20 random base32 characters (100 bits), grouped for reading aloud.
pub fn new_invite_code() -> String {
    const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 20];
    getrandom::getrandom(&mut b).expect("OS randomness");
    let s: String = b.iter().map(|x| A[(*x as usize) % 32] as char).collect();
    format!("{}-{}-{}-{}-{}", &s[0..4], &s[4..8], &s[8..12], &s[12..16], &s[16..20])
}

fn normalize_code(code: &str) -> String {
    code.trim().to_ascii_uppercase()
}

impl User {
    pub fn namespace(&self) -> String {
        namespace_of(&self.email)
    }

    /// Read access: own namespace, or an explicit grant.
    pub fn can_access(&self, repo: &str) -> bool {
        if !is_valid_repo_name(repo) {
            return false;
        }
        if let Some((owner, _)) = repo.split_once('/') {
            if owner == self.namespace() {
                return true;
            }
        }
        self.repositories.iter().any(|g| {
            g == repo || g.strip_suffix("/*").map_or(false, |ns| repo.starts_with(&format!("{}/", ns)))
        })
    }

    pub fn view(&self, pending: usize) -> UserView {
        UserView {
            email: self.email.clone(),
            namespace: self.namespace(),
            permissions: self.permissions.clone(),
            repositories: self.repositories.clone(),
            keys: self
                .keys
                .iter()
                .map(|k| KeyView {
                    id: k.id.clone(),
                    name: k.name.clone(),
                    created_at: k.created_at.to_rfc3339(),
                    expires_at: k.expires_at.map(|t| t.to_rfc3339()),
                    last_used_at: k.last_used_at.map(|t| t.to_rfc3339()),
                })
                .collect(),
            pending_invites: pending,
            created_at: self.created_at.to_rfc3339(),
        }
    }
}

impl UserStore {
    pub fn load(path: &str) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {}", path, e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {}", path, e)),
        }
    }

    pub fn save(&self, path: &str) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        atomic_write(std::path::Path::new(path), &json).map_err(|e| format!("cannot save {}: {}", path, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Import users from a v0.5/v0.6 `tokens.json`. Bearer tokens cannot be
    /// converted into keys, so imported users must enroll with an invite.
    pub fn import_legacy(&mut self, legacy_path: &str) -> Result<usize, String> {
        let raw = std::fs::read_to_string(legacy_path).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let mut n = 0;
        if let Some(users) = v.get("users").and_then(|u| u.as_object()) {
            for (name, u) in users {
                let email = name.to_ascii_lowercase();
                if !is_valid_email(&email) || self.users.contains_key(&email) {
                    continue;
                }
                let p = u.get("permissions");
                let flag = |k: &str| p.and_then(|p| p.get(k)).and_then(|b| b.as_bool()).unwrap_or(false);
                let ns = format!("{}/*", namespace_of(&email));
                let repositories = u
                    .get("repositories")
                    .and_then(|r| r.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).filter(|g| *g != ns).collect())
                    .unwrap_or_default();
                if self.create_user(&email, Permissions { read: flag("read"), write: flag("write"), admin: flag("admin") }, repositories).is_ok() {
                    n += 1;
                }
            }
        }
        Ok(n)
    }

    pub fn create_user(&mut self, email: &str, permissions: Permissions, repositories: Vec<String>) -> Result<(), String> {
        let email = email.trim().to_ascii_lowercase();
        if !is_valid_email(&email) {
            return Err("email must be a plain address like alice@company.com".into());
        }
        if self.users.contains_key(&email) {
            return Err(format!("user {} already exists", email));
        }
        let ns = namespace_of(&email);
        if ns == SHARED_NAMESPACE {
            return Err(format!("namespace '{}' is reserved", ns));
        }
        if let Some(owner) = self.users.values().find(|u| u.namespace() == ns) {
            return Err(format!("namespace '{}' already belongs to {}; choose a different address", ns, owner.email));
        }
        for g in &repositories {
            let ok = is_valid_repo_name(g) || g.strip_suffix("/*").map_or(false, |o| is_valid_repo_name(&format!("{}/x", o)));
            if !ok {
                return Err(format!("invalid grant '{}'", g));
            }
        }
        self.users.insert(email.clone(), User { email, permissions, repositories, keys: Vec::new(), created_at: Utc::now() });
        Ok(())
    }

    pub fn issue_invite(&mut self, email: &str) -> Result<(String, DateTime<Utc>), String> {
        let email = email.to_ascii_lowercase();
        if !self.users.contains_key(&email) {
            return Err("no such user".into());
        }
        self.prune();
        let code = new_invite_code();
        let expires = Utc::now() + Duration::hours(INVITE_TTL_HOURS);
        self.invites.push(Invite { code_sha256: sha256_hex(&normalize_code(&code)), email, expires_at: expires });
        Ok((code, expires))
    }

    /// Arm a bootstrap invite for `email` (creating an admin user) unless that
    /// code was already used.
    pub fn arm_bootstrap(&mut self, email: &str, code: &str) -> Result<bool, String> {
        let h = sha256_hex(&normalize_code(code));
        if self.consumed_bootstrap.contains(&h) || self.invites.iter().any(|i| i.code_sha256 == h) {
            return Ok(false);
        }
        let email = email.to_ascii_lowercase();
        if !self.users.contains_key(&email) {
            self.create_user(&email, Permissions { read: true, write: true, admin: true }, vec![])?;
        } else if let Some(u) = self.users.get_mut(&email) {
            u.permissions.admin = true;
        }
        self.invites.push(Invite { code_sha256: h.clone(), email, expires_at: Utc::now() + Duration::days(7) });
        self.consumed_bootstrap.push(h);
        Ok(true)
    }

    /// Consume an invite; returns the user's email.
    pub fn redeem_invite(&mut self, code: &str) -> Option<String> {
        self.prune();
        let h = sha256_hex(&normalize_code(code));
        let pos = self.invites.iter().position(|i| i.code_sha256 == h)?;
        let inv = self.invites.remove(pos);
        self.users.contains_key(&inv.email).then_some(inv.email)
    }

    pub fn add_key(&mut self, email: &str, key: DeviceKey) -> Result<(), String> {
        if self.key_owner(&key.id).is_some() {
            return Err("this key is already enrolled".into());
        }
        let u = self.users.get_mut(email).ok_or("no such user")?;
        u.keys.push(key);
        Ok(())
    }

    /// The user holding a key id, if the key is valid now.
    pub fn key_owner(&self, key_id: &str) -> Option<(&User, &DeviceKey)> {
        let now = Utc::now();
        self.users.values().find_map(|u| {
            u.keys.iter().find(|k| k.id == key_id && k.expires_at.map_or(true, |e| e > now)).map(|k| (u, k))
        })
    }

    pub fn touch_key(&mut self, key_id: &str) {
        let now = Utc::now();
        for u in self.users.values_mut() {
            for k in u.keys.iter_mut().filter(|k| k.id == key_id) {
                k.last_used_at = Some(now);
            }
        }
    }

    pub fn pending_invites(&self, email: &str) -> usize {
        let now = Utc::now();
        self.invites.iter().filter(|i| i.email == email && i.expires_at > now).count()
    }

    /// Drop expired invites and expired (CI) keys.
    pub fn prune(&mut self) {
        let now = Utc::now();
        self.invites.retain(|i| i.expires_at > now);
        for u in self.users.values_mut() {
            u.keys.retain(|k| k.expires_at.map_or(true, |e| e > now - Duration::days(1)));
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn rw() -> Permissions {
        Permissions { read: true, write: true, admin: false }
    }

    #[test]
    fn namespaces_and_invites() {
        let mut s = UserStore::default();
        s.create_user("alice@corp.com", rw(), vec![]).unwrap();
        assert!(s.create_user("alice@evil.com", rw(), vec![]).unwrap_err().contains("already belongs"));
        assert!(s.create_user("shared@x.com", rw(), vec![]).is_err());
        let (code, _) = s.issue_invite("alice@corp.com").unwrap();
        assert_eq!(s.redeem_invite(&code.to_lowercase()).as_deref(), Some("alice@corp.com"));
        assert!(s.redeem_invite(&code).is_none(), "single use");
        let u = &s.users["alice@corp.com"];
        assert!(u.can_access("alice/x"));
        assert!(!u.can_access("bob/x"));
        assert!(!u.can_access("alice/../bob"));
    }

    #[test]
    fn bootstrap_is_one_shot() {
        let mut s = UserStore::default();
        assert!(s.arm_bootstrap("root@corp.com", "AAAA-BBBB").unwrap());
        assert!(s.users["root@corp.com"].permissions.admin);
        assert!(s.redeem_invite("aaaa-bbbb").is_some());
        assert!(!s.arm_bootstrap("root@corp.com", "AAAA-BBBB").unwrap(), "not re-armed after use");
        assert!(s.redeem_invite("AAAA-BBBB").is_none());
    }
}
