//! `orb admin ...`: manage users, invites, device keys, grants and CI trust
//! rules on a server. Every call is signed with this device's admin key.

use crate::remote::{default_origin, Client};
use clap::Subcommand;
use orbit_core::api::*;
use reqwest::Method;

type R<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Subcommand, Debug)]
pub enum AdminCmd {
    /// List users, their device keys and pending invites
    Users,
    /// Create a user and print their one-time invite
    Create {
        email: String,
        #[arg(long)]
        read_only: bool,
        #[arg(long)]
        admin: bool,
        /// Extra repositories (owner/repo or owner/*) beyond their own namespace
        #[arg(long = "grant")]
        grants: Vec<String>,
    },
    /// Issue a new one-time invite for an existing user (new device, lost key)
    Invite { email: String },
    /// Revoke one device key (see `orb admin users`)
    Revoke { email: String, key_id: String },
    /// Delete a user and all their keys
    Delete { email: String },
    /// Set the extra repositories a user may access (replaces the list)
    Grant { email: String, repositories: Vec<String> },
    /// Set a user's permissions
    Permissions {
        email: String,
        #[arg(long, value_parser = ["read", "write", "admin"])]
        level: String,
    },
    /// List every repository on the server
    Repos,
    /// Workload identity federation for CI (GitHub Actions, Azure, ...)
    Trust {
        #[command(subcommand)]
        cmd: TrustCmd,
    },
}

#[derive(Subcommand, Debug)]
pub enum TrustCmd {
    /// Let OIDC tokens matching issuer/audience/subject enroll short-lived keys as <email>
    Add {
        #[arg(long, default_value = "https://token.actions.githubusercontent.com")]
        issuer: String,
        /// Expected `aud`; defaults to the server URL (what `orb login --github-actions` requests)
        #[arg(long)]
        audience: Option<String>,
        /// Exact `sub`, or a prefix ending in `*`, e.g. repo:acme/app:ref:refs/heads/main
        #[arg(long)]
        subject: String,
        /// The Orbit user CI acts as (create it first, e.g. ci-app@example.com)
        #[arg(long)]
        email: String,
        #[arg(long, default_value_t = 3600)]
        max_ttl: u64,
    },
    List,
    Rm { id: String },
}

fn print_invite(origin: &str, r: &InviteResponse) {
    println!("✅ Invite for {} (single use, expires {}):", r.email, r.expires_at);
    println!();
    println!("   orb login {} --invite {}", origin, r.invite);
    println!();
    println!("   Send it over a channel you trust; it is shown only once.");
}

pub async fn run(server: Option<&str>, insecure: bool, cmd: AdminCmd) -> R<()> {
    let origin = default_origin(server)?;
    let c = Client::new(&origin, insecure)?;
    match cmd {
        AdminCmd::Users => {
            let users: Vec<UserView> = c.json::<(), _>(Method::GET, "/v1/admin/users", None).await?;
            for u in users {
                let p = &u.permissions;
                println!(
                    "👤 {}  ns {}  {}{}{}",
                    u.email,
                    u.namespace,
                    if p.write { "rw" } else if p.read { "ro" } else { "none" },
                    if p.admin { " admin" } else { "" },
                    if u.pending_invites > 0 { format!("  ({} pending invite)", u.pending_invites) } else { String::new() }
                );
                if !u.repositories.is_empty() {
                    println!("     grants: {}", u.repositories.join(", "));
                }
                for k in u.keys {
                    println!(
                        "     🔑 {}  {}  created {}{}{}",
                        k.id,
                        k.name,
                        &k.created_at[..10.min(k.created_at.len())],
                        k.expires_at.map(|e| format!("  expires {}", e)).unwrap_or_default(),
                        k.last_used_at.map(|e| format!("  last used {}", e)).unwrap_or_default()
                    );
                }
            }
        }
        AdminCmd::Create { email, read_only, admin, grants } => {
            let req = CreateUser { email, permissions: Permissions { read: true, write: !read_only, admin }, repositories: grants };
            let r: InviteResponse = c.json(Method::POST, "/v1/admin/users", Some(&req)).await?;
            print_invite(&origin, &r);
        }
        AdminCmd::Invite { email } => {
            let r: InviteResponse = c.json::<(), _>(Method::POST, &format!("/v1/admin/users/{}/invite", email), None).await?;
            print_invite(&origin, &r);
        }
        AdminCmd::Revoke { email, key_id } => {
            c.json_no_content::<()>(Method::DELETE, &format!("/v1/admin/users/{}/keys/{}", email, key_id), None).await?;
            println!("🔒 Revoked {} for {}", key_id, email);
        }
        AdminCmd::Delete { email } => {
            c.json_no_content::<()>(Method::DELETE, &format!("/v1/admin/users/{}", email), None).await?;
            println!("🗑️  Deleted {}", email);
        }
        AdminCmd::Grant { email, repositories } => {
            let u: UserView = c.json(Method::PUT, &format!("/v1/admin/users/{}/grants", email), Some(&Grants { repositories })).await?;
            println!("✅ {} may access {}/* plus: {}", u.email, u.namespace, if u.repositories.is_empty() { "nothing else".into() } else { u.repositories.join(", ") });
        }
        AdminCmd::Permissions { email, level } => {
            let p = Permissions { read: true, write: level != "read", admin: level == "admin" };
            let u: UserView = c.json(Method::PUT, &format!("/v1/admin/users/{}/permissions", email), Some(&p)).await?;
            println!("✅ {} is now {}", u.email, level);
        }
        AdminCmd::Repos => {
            let list: RepoList = c.json::<(), _>(Method::GET, "/v1/admin/repos", None).await?;
            for r in list.repositories {
                println!("  {}  main {}", r.name, r.branches.get("main").map(|t| &t[..12.min(t.len())]).unwrap_or("empty"));
            }
        }
        AdminCmd::Trust { cmd: TrustCmd::Add { issuer, audience, subject, email, max_ttl } } => {
            let rule = TrustRule { id: String::new(), issuer, audience: audience.unwrap_or_else(|| origin.clone()), subject, email, max_ttl_secs: max_ttl };
            let r: TrustRule = c.json(Method::POST, "/v1/admin/trusts", Some(&rule)).await?;
            println!("✅ Trust rule {}: tokens from {} (aud {}, sub {}) may enroll keys as {} for up to {}s", r.id, r.issuer, r.audience, r.subject, r.email, r.max_ttl_secs);
        }
        AdminCmd::Trust { cmd: TrustCmd::List } => {
            let rules: Vec<TrustRule> = c.json::<(), _>(Method::GET, "/v1/admin/trusts", None).await?;
            if rules.is_empty() {
                println!("No trust rules");
            }
            for r in rules {
                println!("  {}  {}  aud={}  sub={}  -> {}  ttl≤{}s", r.id, r.issuer, r.audience, r.subject, r.email, r.max_ttl_secs);
            }
        }
        AdminCmd::Trust { cmd: TrustCmd::Rm { id } } => {
            c.json_no_content::<()>(Method::DELETE, &format!("/v1/admin/trusts/{}", id), None).await?;
            println!("🗑️  Removed trust rule {}", id);
        }
    }
    Ok(())
}
