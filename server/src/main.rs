//! orb-server: one HTTPS API for sync and administration.
//!
//! Authentication is by device key: every request after enrollment is signed
//! (RFC 9421, Ed25519). There are no bearer tokens or shared secrets; the
//! server stores public keys and single-use invite hashes only.

mod admin;
mod api;
mod app;
mod oidc;
mod settings;
mod store;
mod tls;
mod users;
mod web;

use app::{App, Shared};
use axum::extract::ConnectInfo;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::from_fn_with_state;
use axum::routing::{delete, get, post, put};
use axum::Router;
use clap::Parser;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use settings::{Settings, TlsMode};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, Semaphore};
use tower::ServiceExt;
use tower_http::set_header::SetResponseHeaderLayer;

const MAX_CONNECTIONS: usize = 1024;

fn routes(app: Shared) -> Router {
    let signed = Router::new()
        .route("/v1/me", get(api::me))
        .route("/v1/repos", get(api::list_repos).post(api::create_repo))
        .route("/v1/repos/{owner}/{name}/refs", get(api::refs))
        .route("/v1/repos/{owner}/{name}/refs/{branch}", put(api::update_ref))
        .route("/v1/repos/{owner}/{name}/commits", post(api::commits))
        .route("/v1/repos/{owner}/{name}/objects", post(api::put_objects))
        .route("/v1/repos/{owner}/{name}/objects/get", post(api::get_objects))
        .route("/v1/repos/{owner}/{name}/objects/missing", post(api::missing_objects))
        .route("/v1/admin/users", get(admin::list_users).post(admin::create_user))
        .route("/v1/admin/users/{email}", delete(admin::delete_user))
        .route("/v1/admin/users/{email}/invite", post(admin::invite))
        .route("/v1/admin/users/{email}/keys/{key}", delete(admin::revoke_key))
        .route("/v1/admin/users/{email}/grants", put(admin::set_grants))
        .route("/v1/admin/users/{email}/permissions", put(admin::set_permissions))
        .route("/v1/admin/repos", get(admin::all_repos))
        .route("/v1/admin/trusts", get(admin::list_trusts).post(admin::add_trust))
        .route("/v1/admin/trusts/{id}", delete(admin::delete_trust))
        .route_layer(from_fn_with_state(app.clone(), app::require_signature))
        // The signature middleware already bounds the body; lift axum's 2 MiB
        // extractor default to the same limit so packs fit.
        .layer(axum::extract::DefaultBodyLimit::max(app.settings.max_request_bytes));

    let public = Router::new()
        .route("/health", get(api::health))
        .route("/v1/info", get(api::info))
        .route("/v1/enroll", post(api::enroll));

    let mut router = public.merge(signed).with_state(app.clone());
    if let Some(root) = &app.settings.web_root {
        match web::router(root) {
            Some(ui) => {
                router = router.fallback_service(ui);
                println!("🖥️  Web admin UI served from {}", root);
            }
            None => eprintln!("⚠️  ORB_WEB_ROOT={} has no index.html; web UI disabled", root),
        }
    }
    router
        .layer(SetResponseHeaderLayer::if_not_present(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff")))
        .layer(SetResponseHeaderLayer::if_not_present(HeaderName::from_static("cache-control"), HeaderValue::from_static("no-store")))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("strict-transport-security"),
            HeaderValue::from_static("max-age=31536000"),
        ))
}

fn load_users(s: &Settings) -> Result<users::UserStore, String> {
    let path = s.users_file();
    let mut u = users::UserStore::load(&path)?;
    let mut dirty = false;
    if !std::path::Path::new(&path).exists() {
        let legacy = std::path::Path::new(&s.data_dir).join("tokens.json");
        if legacy.is_file() {
            let n = u.import_legacy(&legacy.to_string_lossy())?;
            println!("📥 Imported {} users from legacy tokens.json; they enroll with new invites (orb admin invite <email>)", n);
            dirty = true;
        }
    }
    match (&s.bootstrap_admin, &s.bootstrap_invite) {
        (Some(email), Some(code)) if !code.trim().is_empty() => {
            if u.arm_bootstrap(email, code)? {
                println!("🔑 Bootstrap invite armed for {} (single use)", email);
                dirty = true;
            }
        }
        (Some(_), None) | (None, Some(_)) => eprintln!("⚠️  ORB_BOOTSTRAP_ADMIN and ORB_BOOTSTRAP_INVITE must be set together"),
        _ => {}
    }
    u.prune();
    if dirty {
        u.save(&path)?;
    }
    if u.users.values().all(|x| !x.permissions.admin) && s.oidc_admin_list().is_empty() {
        eprintln!("⚠️  No administrator exists. Set ORB_BOOTSTRAP_ADMIN + ORB_BOOTSTRAP_INVITE (or ORB_OIDC_ADMINS) and restart.");
    }
    Ok(u)
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("❌ {}", e);
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let s = Settings::parse();
    println!("🚀 Orbit server v{}", env!("CARGO_PKG_VERSION"));
    std::fs::create_dir_all(&s.data_dir).map_err(|e| format!("data dir {}: {}", s.data_dir, e))?;
    let store = store::Store::new(s.repos_dir())?;
    println!("🗄️  Data: {}", s.data_dir);
    let users = load_users(&s)?;
    if s.oidc_issuer.is_some() != s.oidc_client_id.is_some() {
        return Err("ORB_OIDC_ISSUER and ORB_OIDC_CLIENT_ID must be set together".into());
    }

    let acceptor = match s.tls {
        TlsMode::Off => {
            println!("⚠️  TLS off: run this only behind a TLS-terminating ingress (requests stay signed, but content is not encrypted on this hop)");
            None
        }
        mode => {
            let (cert, key) = s.cert_paths();
            if mode == TlsMode::SelfSigned && tls::ensure_self_signed(&cert, &key, &s.domain).map_err(|e| format!("self-signed certificate: {}", e))? {
                println!("🔏 Generated a self-signed certificate for {}", s.domain);
            }
            let a = tls::acceptor(&cert, &key).map_err(|e| format!("TLS from {} / {}: {}", cert, key, e))?;
            if let Some(fp) = tls::fingerprint(&cert) {
                println!("🔏 Certificate SHA-256 fingerprint: {}", fp);
            }
            Some(a)
        }
    };

    let app = Arc::new(App {
        settings: s.clone(),
        store,
        users: RwLock::new(users),
        nonces: Mutex::new(HashMap::new()),
        ref_locks: Mutex::new(HashMap::new()),
        limiter: Mutex::new(HashMap::new()),
        oidc: oidc::Oidc::new(),
    });
    let router = routes(app);

    let listener = TcpListener::bind(&s.listen).await.map_err(|e| format!("listen on {}: {}", s.listen, e))?;
    println!("✅ Listening on {}://{}", if acceptor.is_some() { "https" } else { "http" }, s.listen);
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));

    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            r = listener.accept() => r?,
            _ = &mut shutdown => { println!("🛑 Shutting down"); return Ok(()); }
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let router = router.clone();
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let svc = router.map_request(move |mut req: axum::http::Request<hyper::body::Incoming>| {
                req.extensions_mut().insert(ConnectInfo::<SocketAddr>(peer));
                req
            });
            let svc = TowerToHyperService::new(svc);
            let mut builder = Builder::new(TokioExecutor::new());
            builder.http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(30));
            builder.http2().timer(TokioTimer::new()).keep_alive_interval(Duration::from_secs(30));
            let result = match acceptor {
                Some(a) => match tokio::time::timeout(Duration::from_secs(30), a.accept(stream)).await {
                    Ok(Ok(tls)) => builder.serve_connection(TokioIo::new(tls), svc).await,
                    _ => return,
                },
                None => builder.serve_connection(TokioIo::new(stream), svc).await,
            };
            if let Err(e) = result {
                if std::env::var("ORB_LOG").as_deref() == Ok("debug") {
                    eprintln!("connection {}: {}", peer, e);
                }
            }
        });
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
