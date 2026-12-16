//! HTTP API of the sync server.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use shellport_proto::*;
use tokio::sync::watch;

use crate::auth::{self, RateLimiter};
use crate::config::Config;
use crate::db::{SessionRecord, Store, SyncError, UserRecord};
use crate::updates::{self, Releases};

pub struct AppState {
    pub cfg: Config,
    pub store: Arc<Store>,
    pub secret: Vec<u8>,
    pub auth_limiter: RateLimiter,
    pub login_limiter: RateLimiter,
    /// Wrong passwords for one account (only failures are counted).
    pub fail_limiter: RateLimiter,
    /// Requests per address, all kinds; separate budgets for installer
    /// downloads and for console sharing.
    pub global_limiter: RateLimiter,
    pub download_limiter: RateLimiter,
    pub share_limiter: RateLimiter,
    pub notifier: Notifier,
    pub releases: Releases,
    /// Console sharing rooms (only encrypted messages pass through).
    pub shares: crate::share::Shares,
}

pub type Shared = Arc<AppState>;

/// Wakes long-polling clients when an account's revision changes.
#[derive(Default)]
pub struct Notifier {
    senders: Mutex<HashMap<String, watch::Sender<u64>>>,
}

impl Notifier {
    fn subscribe(&self, user_id: &str, current: u64) -> watch::Receiver<u64> {
        let mut m = self.senders.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(user_id.to_string())
            .or_insert_with(|| watch::channel(current).0)
            .subscribe()
    }

    fn notify(&self, user_id: &str, rev: u64) {
        let m = self.senders.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = m.get(user_id) {
            s.send_replace(rev);
        }
    }
}

pub struct ApiErr(StatusCode, &'static str, String);

impl ApiErr {
    fn bad(msg: impl Into<String>) -> Self {
        ApiErr(StatusCode::BAD_REQUEST, "bad_request", msg.into())
    }
    fn unauthorized() -> Self {
        ApiErr(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in again.".into())
    }
    fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {e}");
        ApiErr(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Server error.".into())
    }
    fn not_found() -> Self {
        ApiErr(StatusCode::NOT_FOUND, "not_found", "Not found.".into())
    }
    fn limited() -> Self {
        ApiErr(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "Too many attempts, wait a minute.".into(),
        )
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(ApiError {
                error: self.1.to_string(),
                message: self.2,
            }),
        )
            .into_response()
    }
}

type ApiResult<T> = Result<T, ApiErr>;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn blocking<T, F>(f: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(ApiErr::internal)?
        .map_err(ApiErr::internal)
}

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/healthz", get(|| async { "ok" }))
        .route(paths::INFO, get(info))
        .route(paths::PRELOGIN, post(prelogin))
        .route(paths::REGISTER, post(register))
        .route(paths::LOGIN, post(login))
        .route(paths::LOGOUT, post(logout))
        // a sync request carries encrypted items, so it may be big; everything
        // else is small (see the default limit below)
        .route(paths::SYNC, post(sync).layer(DefaultBodyLimit::max(32 * 1024 * 1024)))
        .route(paths::SYNC_WAIT, get(sync_wait))
        .route(paths::ACCOUNT, get(account))
        .route(paths::ACCOUNT_PASSWORD, post(change_password))
        .route(paths::ACCOUNT_DELETE, post(delete_account))
        .route(paths::DEVICES, get(devices))
        .route("/api/v1/devices/:id", delete(revoke_device))
        .route(paths::UPDATES_LATEST, get(latest_update))
        .route("/releases/:platform/:file", get(release_file))
        .route("/api/v1/admin/users", get(admin_users))
        .route("/api/v1/admin/users/delete", post(admin_delete_user))
        .merge(crate::share::routes())
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::guard::guard))
        .with_state(state)
}

pub(crate) fn client_ip(state: &AppState, headers: &HeaderMap, peer: &SocketAddr) -> String {
    if state.cfg.trust_proxy {
        if let Some(v) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = v.split(',').next() {
                return first.trim().to_string();
            }
        }
    }
    peer.ip().to_string()
}

pub(crate) struct Authed {
    pub(crate) user_id: String,
    token_hash: String,
}

pub(crate) async fn authenticate(state: &Shared, headers: &HeaderMap) -> ApiResult<Authed> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() < 200)
        .ok_or_else(ApiErr::unauthorized)?;
    let hash = auth::token_hash(token);
    let store = state.store.clone();
    let h = hash.clone();
    let session = blocking(move || store.session(&h)).await?;
    let session = session.ok_or_else(ApiErr::unauthorized)?;
    let now = now_ms();
    if now - session.last_seen > 60_000 {
        let store = state.store.clone();
        let h = hash.clone();
        let _ = blocking(move || store.touch_session(&h, now)).await;
    }
    Ok(Authed {
        user_id: session.user_id,
        token_hash: hash,
    })
}

fn decode_b64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

fn validate_kdf(k: &KdfParams) -> ApiResult<()> {
    let salt_ok = decode_b64(&k.salt).map(|s| (16..=64).contains(&s.len())).unwrap_or(false);
    if k.algorithm != "argon2id"
        || !(8 * 1024..=1024 * 1024).contains(&k.memory_kib)
        || !(1..=20).contains(&k.iterations)
        || !(1..=8).contains(&k.parallelism)
        || !salt_ok
    {
        return Err(ApiErr::bad("Unsupported key-derivation settings."));
    }
    Ok(())
}

fn validate_auth_key(k: &str) -> ApiResult<()> {
    match decode_b64(k) {
        Some(b) if b.len() == 32 => Ok(()),
        _ => Err(ApiErr::bad("Malformed authentication key.")),
    }
}

fn clean_device_name(n: &str) -> String {
    let n: String = n.chars().filter(|c| !c.is_control()).take(100).collect();
    if n.trim().is_empty() {
        "Unnamed device".into()
    } else {
        n.trim().to_string()
    }
}

// ----- pages ---------------------------------------------------------------

async fn index(State(s): State<Shared>) -> Html<String> {
    let latest = s.releases.latest(&s.cfg.releases_dir, "windows-x86_64", false);
    let download = match latest {
        Some(m) => format!(
            "<p><a class=\"btn\" href=\"{}\">Download Shellport {} for Windows</a></p><p class=\"dim\">SHA-256 {}</p>",
            m.url, m.version, m.sha256
        ),
        None => "<p class=\"dim\">No installer published yet. Put one into the releases folder (see README).</p>".into(),
    };
    let signup = match s.cfg.signup {
        SignupMode::Open => "open",
        SignupMode::Invite => "invite code required",
        SignupMode::Closed => "closed",
    };
    Html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{name}</title>\
<style>body{{font-family:system-ui,sans-serif;background:#1d2033;color:#e6e8f0;max-width:640px;margin:60px auto;padding:0 20px}}\
.card{{background:#282b3d;border-radius:12px;padding:24px 28px}}.dim{{color:#898da1;font-size:13px;word-break:break-all}}\
.btn{{display:inline-block;background:#2f7cf6;color:#fff;padding:10px 16px;border-radius:8px;text-decoration:none}}</style></head>\
<body><div class=\"card\"><h2>{name}</h2><p>The Shellport sync server is running (version {ver}, API v{api}).</p>\
<p>Sign-ups: {signup}. Enter this address in Shellport under Settings &rarr; Account.</p>{download}\
<p class=\"dim\">This server stores only end-to-end encrypted vault data.</p></div></body></html>",
        name = html_escape(&s.cfg.server_name),
        ver = env!("CARGO_PKG_VERSION"),
        api = API_VERSION,
    ))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

async fn info(State(s): State<Shared>) -> Json<ServerInfo> {
    Json(ServerInfo {
        name: s.cfg.server_name.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        api_version: API_VERSION,
        signup: s.cfg.signup,
        // the page for browsers is not offered behind an access key (a browser cannot send it)
        features: if s.cfg.access_key.is_some() { vec![FEATURE_SHARE.to_string()] } else { vec![FEATURE_SHARE.to_string(), shellport_proto::FEATURE_SHARE_WEB.to_string()] },
    })
}

// ----- auth ----------------------------------------------------------------

async fn prelogin(
    State(s): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<PreloginRequest>,
) -> ApiResult<Json<PreloginResponse>> {
    let ip = client_ip(&s, &headers, &peer);
    if !s.auth_limiter.check(&format!("auth:{ip}")) {
        return Err(ApiErr::limited());
    }
    let email = auth::normalize_email(&req.email);
    let store = s.store.clone();
    let e = email.clone();
    let user = blocking(move || store.user_by_email(&e)).await?;
    let kdf = match user {
        Some(u) => u.kdf,
        None => KdfParams {
            algorithm: "argon2id".into(),
            salt: auth::fake_salt(&s.secret, &email),
            memory_kib: 64 * 1024,
            iterations: 3,
            parallelism: 1,
        },
    };
    Ok(Json(PreloginResponse { kdf }))
}

async fn register(
    State(s): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<Json<LoginResponse>> {
    let ip = client_ip(&s, &headers, &peer);
    if !s.auth_limiter.check(&format!("auth:{ip}")) {
        return Err(ApiErr::limited());
    }
    match s.cfg.signup {
        SignupMode::Closed => {
            return Err(ApiErr(
                StatusCode::FORBIDDEN,
                "signup_closed",
                "This server does not accept new accounts.".into(),
            ))
        }
        SignupMode::Invite => {
            let expected = s.cfg.invite_code.clone().unwrap_or_default();
            let given = req.invite_code.clone().unwrap_or_default();
            let ok: bool = subtle::ConstantTimeEq::ct_eq(expected.as_bytes(), given.trim().as_bytes()).into();
            if !ok {
                return Err(ApiErr(
                    StatusCode::FORBIDDEN,
                    "invite_required",
                    "A valid invite code is needed to create an account here.".into(),
                ));
            }
        }
        SignupMode::Open => {}
    }
    let email = auth::normalize_email(&req.email);
    if !auth::valid_email(&email) {
        return Err(ApiErr::bad("Enter a valid email address."));
    }
    validate_kdf(&req.kdf)?;
    validate_auth_key(&req.auth_key)?;
    if req.wrapped_vault_key.is_empty() || req.wrapped_vault_key.len() > 1024 {
        return Err(ApiErr::bad("Malformed vault key."));
    }
    let auth_hash = auth::hash_auth_key(&req.auth_key).map_err(ApiErr::internal)?;
    let user = UserRecord {
        id: uuid::Uuid::new_v4().to_string(),
        email: email.clone(),
        kdf: req.kdf.clone(),
        auth_hash,
        wrapped_vault_key: req.wrapped_vault_key.clone(),
        created_at: now_ms(),
        rev: 0,
        item_count: 0,
    };
    let store = s.store.clone();
    let u = user.clone();
    let created = blocking(move || store.create_user(&u)).await?;
    if !created {
        return Err(ApiErr(
            StatusCode::CONFLICT,
            "email_taken",
            "An account with this email already exists.".into(),
        ));
    }
    tracing::info!("new account {}", user.id);
    let token = new_session(&s, &user.id, &req.device_name).await?;
    Ok(Json(LoginResponse {
        token,
        user_id: user.id,
        email: user.email,
        wrapped_vault_key: user.wrapped_vault_key,
        kdf: user.kdf,
    }))
}

async fn new_session(s: &Shared, user_id: &str, device: &str) -> ApiResult<String> {
    let token = auth::new_token();
    let hash = auth::token_hash(&token);
    let rec = SessionRecord {
        user_id: user_id.to_string(),
        device_name: clean_device_name(device),
        created_at: now_ms(),
        last_seen: now_ms(),
    };
    let store = s.store.clone();
    blocking(move || store.create_session(&hash, &rec)).await?;
    Ok(token)
}

async fn login(
    State(s): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Json<LoginResponse>> {
    let ip = client_ip(&s, &headers, &peer);
    let email = auth::normalize_email(&req.email);
    let fail_key = format!("fail:{email}");
    if !s.auth_limiter.check(&format!("auth:{ip}")) || !s.login_limiter.check(&format!("login:{email}")) || !s.fail_limiter.has_budget(&fail_key) {
        return Err(ApiErr::limited());
    }
    validate_auth_key(&req.auth_key)?;
    let store = s.store.clone();
    let e = email.clone();
    let user = blocking(move || store.user_by_email(&e)).await?;
    let wrong = || {
        ApiErr(
            StatusCode::UNAUTHORIZED,
            "wrong_credentials",
            "Email or password is wrong.".into(),
        )
    };
    let Some(user) = user else {
        // Spend comparable time for unknown accounts.
        let key = req.auth_key.clone();
        let _ = blocking(move || auth::hash_auth_key(&key)).await;
        s.fail_limiter.check(&fail_key);
        return Err(wrong());
    };
    let key = req.auth_key.clone();
    let phc = user.auth_hash.clone();
    let ok = blocking(move || Ok(auth::verify_auth_key(&key, &phc))).await?;
    if !ok {
        tracing::info!("failed login for account {}", user.id);
        s.fail_limiter.check(&fail_key);
        return Err(wrong());
    }
    let token = new_session(&s, &user.id, &req.device_name).await?;
    Ok(Json(LoginResponse {
        token,
        user_id: user.id,
        email: user.email,
        wrapped_vault_key: user.wrapped_vault_key,
        kdf: user.kdf,
    }))
}

async fn logout(State(s): State<Shared>, headers: HeaderMap) -> ApiResult<StatusCode> {
    let a = authenticate(&s, &headers).await?;
    let store = s.store.clone();
    blocking(move || store.delete_session(&a.user_id, &a.token_hash)).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ----- sync ----------------------------------------------------------------

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn sync(
    State(s): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<SyncRequest>,
) -> ApiResult<Json<SyncResponse>> {
    let a = authenticate(&s, &headers).await?;
    if req.changes.len() > 5000 {
        return Err(ApiErr::bad("Too many changes in one request (max 5000)."));
    }
    for c in &req.changes {
        if !valid_id(&c.id) {
            return Err(ApiErr::bad(format!("Invalid item id '{}'.", c.id)));
        }
        if !kinds::ALL.contains(&c.kind.as_str()) {
            return Err(ApiErr::bad(format!("Unknown item kind '{}'.", c.kind)));
        }
        if c.data.len() > s.cfg.max_item_bytes {
            return Err(ApiErr(
                StatusCode::PAYLOAD_TOO_LARGE,
                "item_too_large",
                format!("Item {} is larger than the server allows.", c.id),
            ));
        }
        if !c.deleted && c.data.is_empty() {
            return Err(ApiErr::bad(format!("Item {} has no data.", c.id)));
        }
    }
    let store = s.store.clone();
    let uid = a.user_id.clone();
    let max = s.cfg.max_items;
    let since = req.since;
    let outcome = tokio::task::spawn_blocking(move || store.sync(&uid, since, &req.changes, max))
        .await
        .map_err(ApiErr::internal)?;
    let outcome = match outcome {
        Ok(o) => o,
        Err(SyncError::TooManyItems) => {
            return Err(ApiErr(
                StatusCode::INSUFFICIENT_STORAGE,
                "too_many_items",
                "The account reached the server's item limit.".into(),
            ))
        }
        Err(SyncError::Db(e)) => return Err(ApiErr::internal(e)),
    };
    if outcome.changed {
        s.notifier.notify(&a.user_id, outcome.rev);
    }
    Ok(Json(SyncResponse {
        rev: outcome.rev,
        items: outcome.items,
        conflicts: outcome.conflicts,
        server_time: now_ms(),
    }))
}

#[derive(Deserialize)]
struct WaitQuery {
    since: u64,
    #[serde(default)]
    timeout: Option<u64>,
}

async fn sync_wait(
    State(s): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<WaitQuery>,
) -> ApiResult<Json<WaitResponse>> {
    let a = authenticate(&s, &headers).await?;
    let store = s.store.clone();
    let uid = a.user_id.clone();
    let rev = blocking(move || store.current_rev(&uid)).await?;
    if rev > q.since {
        return Ok(Json(WaitResponse { rev, changed: true }));
    }
    let mut rx = s.notifier.subscribe(&a.user_id, rev);
    let wait = Duration::from_secs(q.timeout.unwrap_or(25).clamp(1, 55));
    let since = q.since;
    let woke: Option<u64> = {
        let res = tokio::time::timeout(wait, rx.wait_for(|v| *v > since)).await;
        match res {
            Ok(Ok(v)) => Some(*v),
            _ => None,
        }
    };
    let rev = match woke {
        Some(v) => v,
        None => {
            let store = s.store.clone();
            let uid = a.user_id.clone();
            blocking(move || store.current_rev(&uid)).await?
        }
    };
    Ok(Json(WaitResponse {
        rev,
        changed: rev > since,
    }))
}

// ----- account ---------------------------------------------------------------

async fn load_user(s: &Shared, user_id: &str) -> ApiResult<UserRecord> {
    let store = s.store.clone();
    let uid = user_id.to_string();
    blocking(move || store.user_by_id(&uid))
        .await?
        .ok_or_else(ApiErr::unauthorized)
}

async fn device_list(s: &Shared, a: &Authed) -> ApiResult<Vec<DeviceInfo>> {
    let store = s.store.clone();
    let uid = a.user_id.clone();
    let sessions = blocking(move || store.sessions_of(&uid)).await?;
    Ok(sessions
        .into_iter()
        .map(|(hash, rec)| DeviceInfo {
            current: hash == a.token_hash,
            id: hash,
            name: rec.device_name,
            created_at: rec.created_at,
            last_seen: rec.last_seen,
        })
        .collect())
}

async fn account(State(s): State<Shared>, headers: HeaderMap) -> ApiResult<Json<AccountInfo>> {
    let a = authenticate(&s, &headers).await?;
    let user = load_user(&s, &a.user_id).await?;
    let devices = device_list(&s, &a).await?;
    Ok(Json(AccountInfo {
        user_id: user.id,
        email: user.email,
        created_at: user.created_at,
        item_count: user.item_count,
        rev: user.rev,
        devices,
    }))
}

async fn devices(State(s): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Vec<DeviceInfo>>> {
    let a = authenticate(&s, &headers).await?;
    Ok(Json(device_list(&s, &a).await?))
}

async fn revoke_device(
    State(s): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let a = authenticate(&s, &headers).await?;
    if id.len() != 64 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiErr::not_found());
    }
    let store = s.store.clone();
    let uid = a.user_id.clone();
    let existed = blocking(move || store.delete_session(&uid, &id)).await?;
    if existed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiErr::not_found())
    }
}

async fn change_password(
    State(s): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<StatusCode> {
    let a = authenticate(&s, &headers).await?;
    if !s.login_limiter.check(&format!("pw:{}", a.user_id)) {
        return Err(ApiErr::limited());
    }
    validate_auth_key(&req.current_auth_key)?;
    validate_auth_key(&req.new_auth_key)?;
    validate_kdf(&req.new_kdf)?;
    if req.new_wrapped_vault_key.is_empty() || req.new_wrapped_vault_key.len() > 1024 {
        return Err(ApiErr::bad("Malformed vault key."));
    }
    let mut user = load_user(&s, &a.user_id).await?;
    let key = req.current_auth_key.clone();
    let phc = user.auth_hash.clone();
    if !blocking(move || Ok(auth::verify_auth_key(&key, &phc))).await? {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "wrong_credentials",
            "The current password is wrong.".into(),
        ));
    }
    let new_key = req.new_auth_key.clone();
    user.auth_hash = blocking(move || auth::hash_auth_key(&new_key)).await?;
    user.kdf = req.new_kdf.clone();
    user.wrapped_vault_key = req.new_wrapped_vault_key.clone();
    let store = s.store.clone();
    let u = user.clone();
    blocking(move || store.update_user(&u)).await?;
    if req.revoke_other_devices {
        let store = s.store.clone();
        let uid = a.user_id.clone();
        let keep = a.token_hash.clone();
        blocking(move || {
            for (hash, _) in store.sessions_of(&uid)? {
                if hash != keep {
                    store.delete_session(&uid, &hash)?;
                }
            }
            Ok(())
        })
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_account(
    State(s): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<DeleteAccountRequest>,
) -> ApiResult<StatusCode> {
    let a = authenticate(&s, &headers).await?;
    let user = load_user(&s, &a.user_id).await?;
    let key = req.auth_key.clone();
    let phc = user.auth_hash.clone();
    if !blocking(move || Ok(auth::verify_auth_key(&key, &phc))).await? {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "wrong_credentials",
            "The password is wrong.".into(),
        ));
    }
    let store = s.store.clone();
    let uid = a.user_id.clone();
    blocking(move || store.delete_user(&uid)).await?;
    tracing::info!("account {} deleted by its owner", a.user_id);
    Ok(StatusCode::NO_CONTENT)
}

// ----- updates ---------------------------------------------------------------

#[derive(Deserialize)]
struct UpdateQuery {
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    channel: Option<String>,
}

async fn latest_update(
    State(s): State<Shared>,
    Query(q): Query<UpdateQuery>,
) -> ApiResult<Json<UpdateManifest>> {
    let platform = q.platform.unwrap_or_else(|| "windows-x86_64".into());
    let beta = q.channel.as_deref() == Some("beta");
    let s2 = s.clone();
    let m = tokio::task::spawn_blocking(move || s2.releases.latest(&s2.cfg.releases_dir, &platform, beta))
        .await
        .map_err(ApiErr::internal)?;
    m.map(Json).ok_or_else(ApiErr::not_found)
}

async fn release_file(
    State(s): State<Shared>,
    Path((platform, file)): Path<(String, String)>,
) -> ApiResult<Response> {
    if !updates::safe_platform(&platform) || !updates::safe_name(&file) {
        return Err(ApiErr::not_found());
    }
    let path = s.cfg.releases_dir.join(&platform).join(&file);
    let f = tokio::fs::File::open(&path).await.map_err(|_| ApiErr::not_found())?;
    let meta = f.metadata().await.map_err(ApiErr::internal)?;
    if !meta.is_file() {
        return Err(ApiErr::not_found());
    }
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(f));
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, meta.len())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{file}\""),
        )
        .body(body)
        .map_err(ApiErr::internal)
}

// ----- admin -----------------------------------------------------------------

fn check_admin(s: &Shared, headers: &HeaderMap) -> ApiResult<()> {
    let Some(expected) = s.cfg.admin_token.as_deref() else {
        return Err(ApiErr::not_found());
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let ok: bool = subtle::ConstantTimeEq::ct_eq(expected.as_bytes(), given.as_bytes()).into();
    if ok {
        Ok(())
    } else {
        Err(ApiErr::unauthorized())
    }
}

#[derive(serde::Serialize)]
struct AdminUser {
    id: String,
    email: String,
    created_at: i64,
    items: u64,
    devices: usize,
}

async fn admin_users(State(s): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Vec<AdminUser>>> {
    check_admin(&s, &headers)?;
    let store = s.store.clone();
    let users = blocking(move || {
        let mut out = Vec::new();
        for u in store.list_users()? {
            let devices = store.sessions_of(&u.id)?.len();
            out.push(AdminUser {
                id: u.id,
                email: u.email,
                created_at: u.created_at,
                items: u.item_count,
                devices,
            });
        }
        Ok(out)
    })
    .await?;
    Ok(Json(users))
}

#[derive(Deserialize)]
struct AdminDelete {
    email: String,
}

async fn admin_delete_user(
    State(s): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<AdminDelete>,
) -> ApiResult<StatusCode> {
    check_admin(&s, &headers)?;
    let email = auth::normalize_email(&req.email);
    let store = s.store.clone();
    let deleted = blocking(move || match store.user_by_email(&email)? {
        Some(u) => store.delete_user(&u.id),
        None => Ok(false),
    })
    .await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiErr::not_found())
    }
}
