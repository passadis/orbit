//! Administrator endpoints. Same signed requests as everything else; the
//! caller must hold the admin permission.

use crate::app::{ApiErr, Caller, Shared};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use orbit_core::api::*;

pub async fn list_users(State(app): State<Shared>, Extension(c): Extension<Caller>) -> Result<Json<Vec<UserView>>, ApiErr> {
    c.require_admin()?;
    let users = app.users.read().await;
    Ok(Json(users.users.values().map(|u| u.view(users.pending_invites(&u.email))).collect()))
}

pub async fn create_user(State(app): State<Shared>, Extension(c): Extension<Caller>, Json(req): Json<CreateUser>) -> Result<(StatusCode, Json<InviteResponse>), ApiErr> {
    c.require_admin()?;
    let mut users = app.users.write().await;
    users.create_user(&req.email, req.permissions, req.repositories).map_err(ApiErr::conflict)?;
    let email = req.email.trim().to_ascii_lowercase();
    let (invite, expires) = users.issue_invite(&email).map_err(ApiErr::internal)?;
    app.save_users(&users).await?;
    println!("👤 {} created user {}", c.user.email, email);
    Ok((StatusCode::CREATED, Json(InviteResponse { email, invite, expires_at: expires.to_rfc3339() })))
}

fn admins_after(users: &crate::users::UserStore, removing: &str, still_admin: bool) -> usize {
    users.users.values().filter(|u| u.permissions.admin && (u.email != removing || still_admin)).count()
}

pub async fn delete_user(State(app): State<Shared>, Extension(c): Extension<Caller>, Path(email): Path<String>) -> Result<StatusCode, ApiErr> {
    c.require_admin()?;
    let email = email.to_ascii_lowercase();
    let mut users = app.users.write().await;
    if !users.users.contains_key(&email) {
        return Err(ApiErr::not_found("no such user"));
    }
    if admins_after(&users, &email, false) == 0 {
        return Err(ApiErr::conflict("cannot remove the last administrator"));
    }
    users.users.remove(&email);
    users.invites.retain(|i| i.email != email);
    app.save_users(&users).await?;
    println!("👤 {} deleted user {}", c.user.email, email);
    Ok(StatusCode::NO_CONTENT)
}

/// New one-time invite. Admins for anyone; users for themselves, so a device
/// that is already enrolled can vouch for a new one (another laptop, a browser).
pub async fn invite(State(app): State<Shared>, Extension(c): Extension<Caller>, Path(email): Path<String>) -> Result<Json<InviteResponse>, ApiErr> {
    let email = email.to_ascii_lowercase();
    if c.user.email != email {
        c.require_admin()?;
    }
    let mut users = app.users.write().await;
    let (invite, expires) = users.issue_invite(&email).map_err(ApiErr::not_found)?;
    app.save_users(&users).await?;
    Ok(Json(InviteResponse { email, invite, expires_at: expires.to_rfc3339() }))
}

pub async fn revoke_key(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((email, key)): Path<(String, String)>) -> Result<StatusCode, ApiErr> {
    // Users may revoke their own keys; admins any key.
    let email = email.to_ascii_lowercase();
    if c.user.email != email {
        c.require_admin()?;
    }
    let mut users = app.users.write().await;
    let u = users.users.get_mut(&email).ok_or_else(|| ApiErr::not_found("no such user"))?;
    let before = u.keys.len();
    u.keys.retain(|k| k.id != key);
    if u.keys.len() == before {
        return Err(ApiErr::not_found("no such key"));
    }
    app.save_users(&users).await?;
    println!("🔒 {} revoked key {} of {}", c.user.email, key, email);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_grants(State(app): State<Shared>, Extension(c): Extension<Caller>, Path(email): Path<String>, Json(g): Json<Grants>) -> Result<Json<UserView>, ApiErr> {
    c.require_admin()?;
    for r in &g.repositories {
        let ok = orbit_core::names::is_valid_repo_name(r) || r.strip_suffix("/*").map_or(false, |o| orbit_core::names::is_valid_repo_name(&format!("{}/x", o)));
        if !ok {
            return Err(ApiErr::bad(format!("invalid grant '{}'", r)));
        }
    }
    let mut users = app.users.write().await;
    let email = email.to_ascii_lowercase();
    let pending = users.pending_invites(&email);
    let u = users.users.get_mut(&email).ok_or_else(|| ApiErr::not_found("no such user"))?;
    u.repositories = g.repositories;
    let view = u.view(pending);
    app.save_users(&users).await?;
    Ok(Json(view))
}

pub async fn set_permissions(State(app): State<Shared>, Extension(c): Extension<Caller>, Path(email): Path<String>, Json(p): Json<Permissions>) -> Result<Json<UserView>, ApiErr> {
    c.require_admin()?;
    let mut users = app.users.write().await;
    let email = email.to_ascii_lowercase();
    if !users.users.contains_key(&email) {
        return Err(ApiErr::not_found("no such user"));
    }
    if !p.admin && admins_after(&users, &email, false) == 0 {
        return Err(ApiErr::conflict("cannot remove the last administrator"));
    }
    let pending = users.pending_invites(&email);
    let u = users.users.get_mut(&email).unwrap();
    u.permissions = p;
    let view = u.view(pending);
    app.save_users(&users).await?;
    Ok(Json(view))
}

pub async fn all_repos(State(app): State<Shared>, Extension(c): Extension<Caller>) -> Result<Json<RepoList>, ApiErr> {
    c.require_admin()?;
    let repositories = app.store.list_repos().into_iter().map(|name| RepoInfo { branches: app.store.branches(&name), name }).collect();
    Ok(Json(RepoList { repositories }))
}

pub async fn list_trusts(State(app): State<Shared>, Extension(c): Extension<Caller>) -> Result<Json<Vec<TrustRule>>, ApiErr> {
    c.require_admin()?;
    Ok(Json(app.users.read().await.trusts.clone()))
}

pub async fn add_trust(State(app): State<Shared>, Extension(c): Extension<Caller>, Json(mut t): Json<TrustRule>) -> Result<(StatusCode, Json<TrustRule>), ApiErr> {
    c.require_admin()?;
    if !t.issuer.starts_with("https://") {
        return Err(ApiErr::bad("issuer must be an https URL"));
    }
    if t.audience.is_empty() || t.subject.is_empty() || t.subject == "*" {
        return Err(ApiErr::bad("audience and a specific subject (pattern) are required"));
    }
    t.max_ttl_secs = t.max_ttl_secs.clamp(60, 24 * 3600);
    let mut users = app.users.write().await;
    if !users.users.contains_key(&t.email.to_ascii_lowercase()) {
        return Err(ApiErr::bad("the identity (email) must be an existing user"));
    }
    t.email = t.email.to_ascii_lowercase();
    let mut r = [0u8; 6];
    getrandom::getrandom(&mut r).map_err(|e| ApiErr::internal(e.to_string()))?;
    t.id = format!("t-{}", r.iter().map(|b| format!("{:02x}", b)).collect::<String>());
    users.trusts.push(t.clone());
    app.save_users(&users).await?;
    println!("🤝 {} added trust {} ({} {})", c.user.email, t.id, t.issuer, t.subject);
    Ok((StatusCode::CREATED, Json(t)))
}

pub async fn delete_trust(State(app): State<Shared>, Extension(c): Extension<Caller>, Path(id): Path<String>) -> Result<StatusCode, ApiErr> {
    c.require_admin()?;
    let mut users = app.users.write().await;
    let before = users.trusts.len();
    users.trusts.retain(|t| t.id != id);
    if users.trusts.len() == before {
        return Err(ApiErr::not_found("no such trust rule"));
    }
    app.save_users(&users).await?;
    Ok(StatusCode::NO_CONTENT)
}
