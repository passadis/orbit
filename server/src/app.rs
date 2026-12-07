//! Shared state, errors, and the signature-verifying middleware.

use crate::oidc::Oidc;
use crate::settings::Settings;
use crate::store::Store;
use crate::users::{User, UserStore};
use axum::body::{to_bytes, Body};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use orbit_core::api::ApiError;
use orbit_core::sig;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{Mutex, RwLock};

pub struct App {
    pub settings: Settings,
    pub store: Store,
    pub users: RwLock<UserStore>,
    pub nonces: Mutex<HashMap<String, i64>>,
    pub ref_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pub limiter: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    pub oidc: Oidc,
}

pub type Shared = Arc<App>;

impl App {
    pub async fn save_users(&self, users: &UserStore) -> Result<(), ApiErr> {
        users.save(&self.settings.users_file()).map_err(ApiErr::internal)
    }

    pub async fn repo_lock(&self, repo: &str) -> Arc<Mutex<()>> {
        self.ref_locks.lock().await.entry(repo.to_string()).or_default().clone()
    }

    /// Client address for rate limiting; X-Forwarded-For only behind a
    /// trusted proxy, and then its rightmost (proxy-appended) entry.
    pub fn client_ip(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> Option<IpAddr> {
        if self.settings.trust_proxy {
            if let Some(ip) = headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|s| s.trim().parse().ok())
            {
                return Some(ip);
            }
        }
        peer.map(|p| p.ip())
    }

    /// Fixed window: `max` attempts per minute per address.
    pub async fn rate_limited(&self, ip: Option<IpAddr>, max: u32) -> bool {
        let Some(ip) = ip else { return false };
        let mut m = self.limiter.lock().await;
        if m.len() > 50_000 {
            m.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
        }
        let e = m.entry(ip).or_insert((Instant::now(), 0));
        if e.0.elapsed().as_secs() >= 60 {
            *e = (Instant::now(), 0);
        }
        e.1 += 1;
        e.1 > max
    }
}

#[derive(Debug)]
pub struct ApiErr(pub StatusCode, pub String);

impl ApiErr {
    pub fn bad(m: impl Into<String>) -> Self {
        ApiErr(StatusCode::BAD_REQUEST, m.into())
    }
    pub fn unauth(m: impl Into<String>) -> Self {
        ApiErr(StatusCode::UNAUTHORIZED, m.into())
    }
    pub fn forbidden(m: impl Into<String>) -> Self {
        ApiErr(StatusCode::FORBIDDEN, m.into())
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        ApiErr(StatusCode::NOT_FOUND, m.into())
    }
    pub fn conflict(m: impl Into<String>) -> Self {
        ApiErr(StatusCode::CONFLICT, m.into())
    }
    pub fn internal(m: impl Into<String>) -> Self {
        let m = m.into();
        eprintln!("❌ internal error: {}", m);
        ApiErr(StatusCode::INTERNAL_SERVER_ERROR, "internal server error".into())
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(ApiError { error: self.1 })).into_response()
    }
}

/// The authenticated caller, inserted by `require_signature`.
#[derive(Clone)]
pub struct Caller {
    pub user: User,
    pub key_id: String,
}

impl Caller {
    pub fn require_admin(&self) -> Result<(), ApiErr> {
        if self.user.permissions.admin {
            Ok(())
        } else {
            Err(ApiErr::forbidden("administrator permission required"))
        }
    }
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

/// Verify the request signature (see `orbit_core::sig`), then hand the
/// buffered body and the caller to the handler.
pub async fn require_signature(State(app): State<Shared>, req: Request, next: Next) -> Result<Response, ApiErr> {
    let (mut parts, body) = req.into_parts();
    let bytes = to_bytes(body, app.settings.max_request_bytes)
        .await
        .map_err(|_| ApiErr(StatusCode::PAYLOAD_TOO_LARGE, format!("request body exceeds {} bytes", app.settings.max_request_bytes)))?;

    let (Some(input), Some(signature), Some(digest)) = (
        header(&parts.headers, "signature-input"),
        header(&parts.headers, "signature"),
        header(&parts.headers, "content-digest"),
    ) else {
        return Err(ApiErr::unauth("request is not signed; run `orb login <server>` to enroll this device"));
    };
    if digest != sig::content_digest(&bytes) {
        return Err(ApiErr::unauth("Content-Digest does not match the body"));
    }
    let signed = sig::parse(input, signature).map_err(|e| ApiErr::unauth(format!("bad signature: {}", e)))?;
    let now = chrono::Utc::now().timestamp();
    if (now - signed.created).abs() > sig::MAX_SKEW_SECS {
        return Err(ApiErr::unauth("signature timestamp is too old or in the future; check this computer's clock"));
    }

    let (user, key) = {
        let users = app.users.read().await;
        let (u, k) = users.key_owner(&signed.keyid).ok_or_else(|| ApiErr::unauth("unknown or revoked device key; run `orb login` again"))?;
        (u.clone(), k.clone())
    };
    let path = parts.uri.path().to_string();
    let query = parts.uri.query().map(str::to_string);
    if !signed.verify(&key.public_key, parts.method.as_str(), &path, query.as_deref(), digest) {
        return Err(ApiErr::unauth("signature verification failed"));
    }
    {
        // Replay protection: each nonce once within the freshness window.
        let mut nonces = app.nonces.lock().await;
        if nonces.len() > 200_000 {
            nonces.retain(|_, t| now - *t <= 2 * sig::MAX_SKEW_SECS);
        }
        let key = format!("{}:{}", signed.keyid, signed.nonce);
        if nonces.insert(key, now).is_some() {
            return Err(ApiErr::unauth("replayed request"));
        }
    }
    // Record last use at most once a minute per key, without blocking on disk.
    if key.last_used_at.map_or(true, |t| (chrono::Utc::now() - t).num_seconds() > 60) {
        let app2 = app.clone();
        let kid = signed.keyid.clone();
        tokio::spawn(async move {
            let mut u = app2.users.write().await;
            u.touch_key(&kid);
            let _ = u.save(&app2.settings.users_file());
        });
    }

    parts.extensions.insert(Caller { user, key_id: signed.keyid });
    Ok(next.run(Request::from_parts(parts, Body::from(bytes))).await)
}
