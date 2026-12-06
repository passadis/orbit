//! Public and signed (non-admin) endpoints.

use crate::app::{ApiErr, Caller, Shared};
use crate::users::DeviceKey;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use orbit_core::api::*;
use orbit_core::names::{is_valid_branch, is_valid_repo_name, namespace_of};
use orbit_core::object::is_valid_object_id;
use orbit_core::pack::{self, PackObject};
use std::collections::HashSet;
use std::net::SocketAddr;

const MAX_IDS_PER_REQUEST: usize = 20_000;
const MAX_PACK_RESPONSE_BYTES: usize = 48 * 1024 * 1024;

pub async fn health() -> &'static str {
    "ok"
}

pub async fn info(State(app): State<Shared>) -> Json<Info> {
    let s = &app.settings;
    let oidc = match (&s.oidc_issuer, &s.oidc_client_id) {
        (Some(i), Some(c)) => Some(OidcInfo { issuer: i.clone(), client_id: c.clone() }),
        _ => None,
    };
    let mut methods = vec!["invite".to_string()];
    if oidc.is_some() {
        methods.push("oidc".into());
    }
    Json(Info { name: "orbit".into(), version: env!("CARGO_PKG_VERSION").into(), enroll_methods: methods, oidc, max_request_bytes: s.max_request_bytes })
}

fn clean_device_name(n: &str) -> String {
    let s: String = n.chars().filter(|c| !c.is_control()).take(64).collect();
    if s.trim().is_empty() { "device".into() } else { s.trim().to_string() }
}

pub async fn enroll(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<EnrollRequest>,
) -> Result<Json<EnrollResponse>, ApiErr> {
    if app.rate_limited(app.client_ip(&headers, Some(peer)), 10).await {
        return Err(ApiErr(StatusCode::TOO_MANY_REQUESTS, "too many enrollment attempts; wait a minute".into()));
    }
    let key_id = orbit_core::sig::key_id(&req.public_key).map_err(ApiErr::bad)?;
    let now = chrono::Utc::now();
    let device_name = clean_device_name(&req.device_name);

    let (email, ttl) = if let Some(code) = &req.invite {
        let mut users = app.users.write().await;
        let email = users.redeem_invite(code).ok_or_else(|| ApiErr::unauth("invite code is invalid, used or expired"))?;
        app.save_users(&users).await?;
        (email, req.ttl_secs)
    } else if let Some(token) = &req.id_token {
        enroll_identity(&app, token, req.ttl_secs).await?
    } else {
        return Err(ApiErr::bad("provide an invite code or an id_token"));
    };

    let expires_at = ttl.map(|t| now + chrono::Duration::seconds(t.min(365 * 24 * 3600) as i64));
    let mut users = app.users.write().await;
    users
        .add_key(&email, DeviceKey { id: key_id.clone(), public_key: req.public_key.clone(), name: device_name.clone(), created_at: now, expires_at, last_used_at: None })
        .map_err(ApiErr::conflict)?;
    app.save_users(&users).await?;
    let u = &users.users[&email];
    println!("🔑 enrolled key {} ({}) for {}", key_id, device_name, email);
    Ok(Json(EnrollResponse { email: email.clone(), namespace: u.namespace(), key_id, admin: u.permissions.admin, expires_at: expires_at.map(|t| t.to_rfc3339()) }))
}

/// OIDC sign-in (configured issuer) or workload federation (trust rules).
async fn enroll_identity(app: &Shared, token: &str, ttl: Option<u64>) -> Result<(String, Option<u64>), ApiErr> {
    let issuer = crate::oidc::Oidc::peek_issuer(token).ok_or_else(|| ApiErr::bad("malformed id_token"))?;
    let s = &app.settings;

    // Human sign-in through the configured identity provider.
    if s.oidc_issuer.as_deref().map(|i| i.trim_end_matches('/')) == Some(issuer.trim_end_matches('/')) {
        let client_id = s.oidc_client_id.as_deref().ok_or_else(|| ApiErr::bad("OIDC is not configured"))?;
        let claims = app.oidc.verify(token, &issuer, client_id).await.map_err(ApiErr::unauth)?;
        let email = claims.email.ok_or_else(|| ApiErr::unauth("the identity provider did not supply a verified email"))?;
        let mut users = app.users.write().await;
        if !users.users.contains_key(&email) {
            let admin = s.oidc_admin_list().contains(&email);
            if !(admin || s.oidc_auto_provision) {
                return Err(ApiErr::forbidden(format!("{} has no Orbit account; ask an administrator to create it", email)));
            }
            users
                .create_user(&email, Permissions { read: true, write: true, admin }, vec![])
                .map_err(ApiErr::conflict)?;
            app.save_users(&users).await?;
        }
        return Ok((email, ttl));
    }

    // Workload identity federation: verify against each rule for this issuer;
    // the first whose audience validates and whose subject matches wins.
    let candidates: Vec<_> = app.users.read().await.trusts.iter().filter(|t| t.issuer.trim_end_matches('/') == issuer.trim_end_matches('/')).cloned().collect();
    if candidates.is_empty() {
        return Err(ApiErr::unauth("tokens from this issuer are not trusted by this server"));
    }
    for rule in candidates {
        if let Ok(claims) = app.oidc.verify(token, &issuer, &rule.audience).await {
            let ok = match rule.subject.strip_suffix('*') {
                Some(p) => claims.subject.starts_with(p),
                None => claims.subject == rule.subject,
            };
            if ok {
                let ttl = ttl.unwrap_or(rule.max_ttl_secs).min(rule.max_ttl_secs);
                return Ok((rule.email.clone(), Some(ttl)));
            }
        }
    }
    Err(ApiErr::unauth("no trust rule matches this token's audience and subject"))
}

pub async fn me(Extension(c): Extension<Caller>) -> Json<Me> {
    Json(Me { email: c.user.email.clone(), namespace: c.user.namespace(), permissions: c.user.permissions.clone(), repositories: c.user.repositories.clone(), key_id: c.key_id })
}

/// 404 for both "does not exist" and "not yours", so names cannot be probed.
fn readable(app: &Shared, c: &Caller, repo: &str) -> Result<(), ApiErr> {
    if c.user.permissions.read && c.user.can_access(repo) && app.store.repo_exists(repo) {
        Ok(())
    } else {
        Err(ApiErr::not_found(format!("repository {} not found", repo)))
    }
}

fn writable(app: &Shared, c: &Caller, repo: &str) -> Result<(), ApiErr> {
    readable(app, c, repo)?;
    if c.user.permissions.write {
        Ok(())
    } else {
        Err(ApiErr::forbidden("your account is read-only"))
    }
}

pub async fn list_repos(State(app): State<Shared>, Extension(c): Extension<Caller>) -> Json<RepoList> {
    let repos = app
        .store
        .list_repos()
        .into_iter()
        .filter(|r| c.user.permissions.read && c.user.can_access(r))
        .map(|name| RepoInfo { branches: app.store.branches(&name), name })
        .collect();
    Json(RepoList { repositories: repos })
}

pub async fn create_repo(State(app): State<Shared>, Extension(c): Extension<Caller>, Json(req): Json<CreateRepo>) -> Result<(StatusCode, Json<RepoInfo>), ApiErr> {
    let name = req.name;
    if !is_valid_repo_name(&name) || !name.contains('/') {
        return Err(ApiErr::bad("repository names look like <namespace>/<name>"));
    }
    if !c.user.can_access(&name) {
        return Err(ApiErr::not_found(format!("repository {} not found", name)));
    }
    if !c.user.permissions.write {
        return Err(ApiErr::forbidden("your account is read-only"));
    }
    let own = name.split('/').next() == Some(namespace_of(&c.user.email).as_str());
    if !own && !c.user.permissions.admin {
        return Err(ApiErr::forbidden("you can create repositories only in your own namespace"));
    }
    match app.store.create_repo(&name) {
        Ok(()) => {
            println!("📁 {} created {}", c.user.email, name);
            Ok((StatusCode::CREATED, Json(RepoInfo { name, branches: Default::default() })))
        }
        Err(e) if e == "exists" => Err(ApiErr::conflict(format!("repository {} already exists", name))),
        Err(e) => Err(ApiErr::internal(e)),
    }
}

fn repo_name(owner: &str, name: &str) -> Result<String, ApiErr> {
    let r = format!("{}/{}", owner, name);
    if is_valid_repo_name(&r) { Ok(r) } else { Err(ApiErr::not_found("repository not found")) }
}

pub async fn refs(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((o, n)): Path<(String, String)>) -> Result<Json<Refs>, ApiErr> {
    let repo = repo_name(&o, &n)?;
    readable(&app, &c, &repo)?;
    Ok(Json(Refs { branches: app.store.branches(&repo) }))
}

pub async fn commits(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((o, n)): Path<(String, String)>, Json(req): Json<CommitsRequest>) -> Result<Json<CommitsResponse>, ApiErr> {
    let repo = repo_name(&o, &n)?;
    readable(&app, &c, &repo)?;
    if !is_valid_branch(&req.branch) {
        return Err(ApiErr::bad("invalid branch name"));
    }
    if req.haves.len() > MAX_IDS_PER_REQUEST * 5 {
        return Err(ApiErr::bad("too many ids"));
    }
    let Some(tip) = app.store.read_tip(&repo, &req.branch) else {
        return Ok(Json(CommitsResponse { tip: None, commits: vec![] }));
    };
    let haves: HashSet<String> = req.haves.into_iter().filter(|h| is_valid_object_id(h)).collect();
    let store = app.store.clone();
    let (r, t) = (repo.clone(), tip.clone());
    let commits = tokio::task::spawn_blocking(move || store.missing_commits(&r, &t, &haves)).await.map_err(|e| ApiErr::internal(e.to_string()))?;
    Ok(Json(CommitsResponse { tip: Some(tip), commits }))
}

fn check_ids(ids: &[String]) -> Result<(), ApiErr> {
    if ids.len() > MAX_IDS_PER_REQUEST {
        return Err(ApiErr::bad(format!("at most {} ids per request", MAX_IDS_PER_REQUEST)));
    }
    if let Some(bad) = ids.iter().find(|i| !is_valid_object_id(i)) {
        return Err(ApiErr::bad(format!("invalid object id: {:.80}", bad)));
    }
    Ok(())
}

/// Objects by id, as a pack. Stops before the response would exceed
/// MAX_PACK_RESPONSE_BYTES; the client requests the rest again.
pub async fn get_objects(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((o, n)): Path<(String, String)>, Json(req): Json<IdList>) -> Result<Response, ApiErr> {
    let repo = repo_name(&o, &n)?;
    readable(&app, &c, &repo)?;
    check_ids(&req.ids)?;
    let store = app.store.clone();
    let body = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiErr> {
        let mut objs = Vec::new();
        let mut total = 0;
        for id in req.ids {
            let Some((kind, data)) = store.read_object(&repo, &id).map_err(|e| ApiErr::internal(e.to_string()))? else {
                return Err(ApiErr::not_found(format!("object {} not found", id)));
            };
            if total + data.len() > MAX_PACK_RESPONSE_BYTES && !objs.is_empty() {
                break;
            }
            total += data.len();
            objs.push(PackObject { kind, id, data });
        }
        pack::encode(&objs).map_err(|e| ApiErr::internal(e.to_string()))
    })
    .await
    .map_err(|e| ApiErr::internal(e.to_string()))??;
    Ok(([(header::CONTENT_TYPE, pack::CONTENT_TYPE)], body).into_response())
}

pub async fn missing_objects(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((o, n)): Path<(String, String)>, Json(req): Json<IdList>) -> Result<Json<IdList>, ApiErr> {
    let repo = repo_name(&o, &n)?;
    writable(&app, &c, &repo)?;
    check_ids(&req.ids)?;
    let ids = req.ids.into_iter().filter(|id| !app.store.has_object(&repo, id)).collect();
    Ok(Json(IdList { ids }))
}

pub async fn put_objects(State(app): State<Shared>, Extension(c): Extension<Caller>, Path((o, n)): Path<(String, String)>, body: Bytes) -> Result<Json<StoreResponse>, ApiErr> {
    let repo = repo_name(&o, &n)?;
    writable(&app, &c, &repo)?;
    let max = app.settings.max_request_bytes * 4;
    let store = app.store.clone();
    let r = repo.clone();
    let (stored, present) = tokio::task::spawn_blocking(move || -> Result<(usize, usize), ApiErr> {
        let objs = pack::decode(&body, max).map_err(ApiErr::bad)?;
        store.store_pack(&r, objs).map_err(|e| ApiErr(StatusCode::UNPROCESSABLE_ENTITY, e))
    })
    .await
    .map_err(|e| ApiErr::internal(e.to_string()))??;
    if stored > 0 {
        println!("📤 {} stored {} objects in {}", c.user.email, stored, repo);
    }
    Ok(Json(StoreResponse { stored, already_present: present }))
}

/// Compare-and-swap branch update; fast-forward only unless `force`.
pub async fn update_ref(
    State(app): State<Shared>,
    Extension(c): Extension<Caller>,
    Path((o, n, branch)): Path<(String, String, String)>,
    Json(req): Json<UpdateRef>,
) -> Result<Json<RefResponse>, ApiErr> {
    let repo = repo_name(&o, &n)?;
    writable(&app, &c, &repo)?;
    if !is_valid_branch(&branch) {
        return Err(ApiErr::bad("invalid branch name"));
    }
    if !is_valid_object_id(&req.new) || !app.store.is_commit(&repo, &req.new) {
        return Err(ApiErr(StatusCode::UNPROCESSABLE_ENTITY, "the new tip is not a commit on the server; upload objects first".into()));
    }
    let lock = app.repo_lock(&repo).await;
    let _g = lock.lock().await;
    let current = app.store.read_tip(&repo, &branch);
    if current != req.old {
        return Err(ApiErr::conflict(format!(
            "{} moved (now {}); fetch and retry",
            branch,
            current.as_deref().map(|c| &c[..12]).unwrap_or("absent")
        )));
    }
    if let Some(cur) = &current {
        if !req.force && cur != &req.new {
            let store = app.store.clone();
            let (r, a, d) = (repo.clone(), cur.clone(), req.new.clone());
            let ff = tokio::task::spawn_blocking(move || store.is_ancestor(&r, &a, &d)).await.map_err(|e| ApiErr::internal(e.to_string()))?;
            if !ff {
                return Err(ApiErr::conflict("not a fast-forward; merge first (or force)".to_string()));
            }
        }
    }
    app.store.write_tip(&repo, &branch, &req.new).map_err(|e| ApiErr::internal(e.to_string()))?;
    println!("🌿 {} {}:{} -> {}", c.user.email, repo, branch, &req.new[..12]);
    Ok(Json(RefResponse { branch, tip: req.new }))
}
