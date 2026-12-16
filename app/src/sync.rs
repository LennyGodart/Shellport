//! Account sync with the self-hosted Shellport server.
//!
//! All network work happens on a background thread; the UI thread owns the
//! vault, prepares push batches and applies results.

use crate::lock::LockExt;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use shellport_proto::*;

use crate::crypto;
use crate::model::ItemData;
use crate::plugins::sync::{Change as PluginChange, Incoming as PluginItem, Payload, WIRE_KIND};
use crate::store::{IncomingItem, OutgoingChange};

/// The signed-in account, stored protected on this device.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub server: String,
    pub email: String,
    pub user_id: String,
    pub token: String,
    pub vault_key: String,
    pub kdf: KdfParams,
}

impl Account {
    pub fn load() -> Option<Account> {
        let raw = crate::secure::load(&crate::paths::account_file())?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let raw = serde_json::to_vec(self)?;
        crate::secure::save(&crate::paths::account_file(), &raw)?;
        Ok(())
    }

    pub fn forget() {
        let _ = std::fs::remove_file(crate::paths::account_file());
    }

    fn key(&self) -> anyhow::Result<[u8; crypto::KEY_LEN]> {
        let raw = crypto::unb64(&self.vault_key)?;
        if raw.len() != crypto::KEY_LEN {
            anyhow::bail!("stored vault key is damaged");
        }
        let mut k = [0u8; crypto::KEY_LEN];
        k.copy_from_slice(&raw);
        Ok(k)
    }
}

/// HTTP access to a Shellport server.
#[derive(Clone)]
pub struct Api {
    base: String,
    agent: ureq::Agent,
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

/// The access key some servers ask for (see the server's SHELLPORT_ACCESS_KEY):
/// it is sent with every request to the Shellport server and nowhere else.
static ACCESS_KEY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn access_key_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("access.key")
}

pub fn access_key() -> Option<String> {
    let mut cached = ACCESS_KEY.lock().ok()?;
    if cached.is_none() {
        // not kept when missing: it may become readable later (after unlocking)
        *cached = crate::secure::load(&access_key_file()).and_then(|b| String::from_utf8(b).ok()).filter(|k| !k.trim().is_empty());
    }
    cached.clone()
}

/// Remembers the access key on this device (empty removes it).
pub fn set_access_key(key: &str) {
    let key = key.trim();
    if let Ok(mut c) = ACCESS_KEY.lock() {
        if key.is_empty() {
            let _ = std::fs::remove_file(access_key_file());
            *c = None;
        } else {
            let _ = crate::secure::save(&access_key_file(), key.as_bytes());
            *c = Some(key.to_string());
        }
    }
}

/// Adds the access key to every request of an agent that talks to the server.
pub fn with_access_key(req: ureq::Request, next: ureq::MiddlewareNext) -> Result<ureq::Response, ureq::Error> {
    let req = match access_key() {
        Some(k) => req.set("x-shellport-key", &k),
        None => req,
    };
    next.handle(req)
}

impl Api {
    pub fn new(server: &str, allow_invalid_certs: bool) -> anyhow::Result<Api> {
        let base = crate::settings::normalize_server_url(server);
        let tls = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(allow_invalid_certs)
            .danger_accept_invalid_hostnames(allow_invalid_certs)
            .build()?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .user_agent(&format!("Shellport/{}", env!("CARGO_PKG_VERSION")))
            .middleware(with_access_key)
            .build();
        Ok(Api { base, agent })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn map_err(e: ureq::Error) -> anyhow::Error {
        match e {
            ureq::Error::Status(code, resp) => {
                let msg = resp
                    .into_json::<ApiError>()
                    .map(|e| e.message)
                    .unwrap_or_else(|_| format!("The server answered with error {code}."));
                anyhow::Error::new(ApiFailure { status: code, message: msg })
            }
            ureq::Error::Transport(t) => {
                let detail = t.to_string();
                let hint = if detail.to_lowercase().contains("certificate") {
                    " (certificate problem: use a valid HTTPS certificate or allow self-signed certificates in the account settings)"
                } else {
                    ""
                };
                anyhow::anyhow!("Cannot reach the server: {detail}{hint}")
            }
        }
    }

    fn post<T: Serialize, R: DeserializeOwned>(&self, path: &str, token: Option<&str>, body: &T) -> anyhow::Result<R> {
        let mut req = self.agent.post(&self.url(path));
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let resp = req.send_json(body).map_err(Self::map_err)?;
        Ok(resp.into_json()?)
    }

    fn post_empty<T: Serialize>(&self, path: &str, token: Option<&str>, body: &T) -> anyhow::Result<()> {
        let mut req = self.agent.post(&self.url(path));
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        req.send_json(body).map_err(Self::map_err)?;
        Ok(())
    }

    fn get<R: DeserializeOwned>(&self, path: &str, token: Option<&str>, timeout: Option<Duration>) -> anyhow::Result<R> {
        let mut req = self.agent.get(&self.url(path));
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        if let Some(t) = timeout {
            req = req.timeout(t);
        }
        let resp = req.call().map_err(Self::map_err)?;
        Ok(resp.into_json()?)
    }

    pub fn info(&self) -> anyhow::Result<ServerInfo> {
        self.get(paths::INFO, None, Some(Duration::from_secs(15))).map_err(|e| match e.downcast_ref::<ApiFailure>() {
            // a server with an access key answers nothing without it
            Some(f) if f.status == 404 => anyhow::anyhow!("No Shellport server answers there. If your server asks for an access key, enter it first (it is shown when the server is set up)."),
            _ => e,
        })
    }

    pub fn register(&self, email: &str, password: &str, invite: Option<String>, device: &str) -> anyhow::Result<Account> {
        let kdf = crypto::default_kdf();
        let keys = crypto::derive_password_keys(password, &kdf)?;
        let vault_key = crypto::random_key();
        let wrapped = crypto::wrap_vault_key(&keys.wrap_key, &vault_key)?;
        let resp: LoginResponse = self.post(
            paths::REGISTER,
            None,
            &RegisterRequest {
                email: email.trim().to_string(),
                auth_key: keys.auth_b64(),
                kdf: kdf.clone(),
                wrapped_vault_key: wrapped,
                invite_code: invite.filter(|s| !s.trim().is_empty()),
                device_name: device.to_string(),
            },
        )?;
        Ok(Account {
            server: self.base.clone(),
            email: resp.email,
            user_id: resp.user_id,
            token: resp.token,
            vault_key: crypto::b64(&vault_key),
            kdf,
        })
    }

    pub fn login(&self, email: &str, password: &str, device: &str) -> anyhow::Result<Account> {
        let pre: PreloginResponse = self.post(paths::PRELOGIN, None, &PreloginRequest { email: email.trim().to_string() })?;
        let keys = crypto::derive_password_keys(password, &pre.kdf)?;
        let resp: LoginResponse = self.post(
            paths::LOGIN,
            None,
            &LoginRequest {
                email: email.trim().to_string(),
                auth_key: keys.auth_b64(),
                device_name: device.to_string(),
            },
        )?;
        let vault_key = crypto::unwrap_vault_key(&keys.wrap_key, &resp.wrapped_vault_key)
            .map_err(|_| anyhow::anyhow!("The password does not unlock this account's vault."))?;
        Ok(Account {
            server: self.base.clone(),
            email: resp.email,
            user_id: resp.user_id,
            token: resp.token,
            vault_key: crypto::b64(&vault_key),
            kdf: resp.kdf,
        })
    }

    pub fn logout(&self, acc: &Account) -> anyhow::Result<()> {
        self.post_empty(paths::LOGOUT, Some(&acc.token), &serde_json::json!({}))
    }

    pub fn account(&self, acc: &Account) -> anyhow::Result<AccountInfo> {
        self.get(paths::ACCOUNT, Some(&acc.token), Some(Duration::from_secs(20)))
    }

    pub fn revoke_device(&self, acc: &Account, id: &str) -> anyhow::Result<()> {
        let mut req = self.agent.delete(&self.url(&format!("{}/{id}", paths::DEVICES)));
        req = req.set("Authorization", &format!("Bearer {}", acc.token));
        req.call().map_err(Self::map_err)?;
        Ok(())
    }

    pub fn change_password(&self, acc: &mut Account, current: &str, new: &str, revoke_others: bool) -> anyhow::Result<()> {
        let old_keys = crypto::derive_password_keys(current, &acc.kdf)?;
        let new_kdf = crypto::default_kdf();
        let new_keys = crypto::derive_password_keys(new, &new_kdf)?;
        let vk = acc.key()?;
        let wrapped = crypto::wrap_vault_key(&new_keys.wrap_key, &vk)?;
        self.post_empty(
            paths::ACCOUNT_PASSWORD,
            Some(&acc.token),
            &ChangePasswordRequest {
                current_auth_key: old_keys.auth_b64(),
                new_auth_key: new_keys.auth_b64(),
                new_kdf: new_kdf.clone(),
                new_wrapped_vault_key: wrapped,
                revoke_other_devices: revoke_others,
            },
        )?;
        acc.kdf = new_kdf;
        Ok(())
    }

    pub fn delete_account(&self, acc: &Account, password: &str) -> anyhow::Result<()> {
        let keys = crypto::derive_password_keys(password, &acc.kdf)?;
        self.post_empty(paths::ACCOUNT_DELETE, Some(&acc.token), &DeleteAccountRequest { auth_key: keys.auth_b64() })
    }

    /// One push/pull round of the vault alone.
    #[cfg(test)]
    pub fn sync(&self, acc: &Account, since: u64, changes: &[OutgoingChange]) -> anyhow::Result<SyncResult> {
        self.sync_with_plugins(acc, since, changes, &[])
    }

    /// One push/pull round. Plugins go along as items of their own (see `plugins::sync`).
    pub fn sync_with_plugins(&self, acc: &Account, since: u64, changes: &[OutgoingChange], plugin_changes: &[PluginChange]) -> anyhow::Result<SyncResult> {
        let key = acc.key()?;
        let mut wire = Vec::with_capacity(changes.len() + plugin_changes.len());
        for p in plugin_changes {
            let data = match &p.bundle {
                Some(b) => {
                    let plain = serde_json::to_vec(&Payload::Plugin(b.clone()))?;
                    crypto::seal(&key, &plain, &crypto::item_aad(&p.item, WIRE_KIND))?
                }
                None => String::new(),
            };
            wire.push(SyncChange {
                id: p.item.clone(),
                kind: WIRE_KIND.to_string(),
                base_rev: p.base_rev,
                modified_at: p.modified_at,
                deleted: p.bundle.is_none(),
                data,
            });
        }
        for c in changes {
            let data = match (&c.data, c.deleted) {
                (Some(d), false) => {
                    let plain = serde_json::to_vec(d)?;
                    crypto::seal(&key, &plain, &crypto::item_aad(&c.id, &c.kind))?
                }
                _ => String::new(),
            };
            wire.push(SyncChange {
                id: c.id.clone(),
                kind: c.kind.clone(),
                base_rev: c.base_rev,
                modified_at: c.modified_at,
                deleted: c.deleted,
                data,
            });
        }
        let resp: SyncResponse = self.post(paths::SYNC, Some(&acc.token), &SyncRequest { since, changes: wire })?;
        let mut items = Vec::with_capacity(resp.items.len());
        let mut plugins = Vec::new();
        let mut undecryptable = 0;
        for it in resp.items {
            let data = if it.deleted {
                None
            } else {
                let Ok(plain) = crypto::open(&key, &it.data, &crypto::item_aad(&it.id, &it.kind)) else {
                    undecryptable += 1;
                    continue;
                };
                match serde_json::from_slice::<ItemData>(&plain) {
                    Ok(d) => Some(d),
                    Err(_) => {
                        match serde_json::from_slice::<Payload>(&plain) {
                            Ok(Payload::Plugin(bundle)) => plugins.push(PluginItem { item: it.id, rev: it.rev, bundle }),
                            Err(_) => undecryptable += 1,
                        }
                        continue;
                    }
                }
            };
            items.push(IncomingItem {
                id: it.id,
                rev: it.rev,
                modified_at: it.modified_at,
                deleted: it.deleted,
                data,
            });
        }
        Ok(SyncResult {
            rev: resp.rev,
            items,
            plugins,
            conflicts: resp.conflicts,
            undecryptable,
            pushed: changes.iter().map(|c| (c.id.clone(), c.modified_at)).collect(),
        })
    }

    /// Long-poll: returns when the account changed (or after the timeout).
    pub fn wait_for_change(&self, acc: &Account, since: u64) -> anyhow::Result<WaitResponse> {
        self.get(
            &format!("{}?since={since}&timeout=25", paths::SYNC_WAIT),
            Some(&acc.token),
            Some(Duration::from_secs(40)),
        )
    }

    pub fn latest_update(&self, channel: &str) -> anyhow::Result<Option<UpdateManifest>> {
        let path = format!("{}?platform={}&channel={channel}", paths::UPDATES_LATEST, crate::update::platform());
        match self.get::<UpdateManifest>(&path, None, Some(Duration::from_secs(20))) {
            Ok(m) => Ok(Some(m)),
            Err(e) => match e.downcast_ref::<ApiFailure>() {
                Some(f) if f.status == 404 => Ok(None),
                _ => Err(e),
            },
        }
    }

    /// Absolute URL for a manifest URL that may be relative to the server.
    pub fn absolute(&self, url: &str) -> String {
        if url.starts_with("http://") || url.starts_with("https://") {
            url.to_string()
        } else {
            self.url(url)
        }
    }

    pub fn agent(&self) -> &ureq::Agent {
        &self.agent
    }
}

pub struct SyncResult {
    pub rev: u64,
    pub items: Vec<IncomingItem>,
    /// Plugins in the answer; they do not belong into the vault.
    pub plugins: Vec<PluginItem>,
    pub conflicts: Vec<String>,
    pub undecryptable: usize,
    pub pushed: HashMap<String, i64>,
}

// ----- background worker -----------------------------------------------------

pub enum Job {
    Sync { since: u64, changes: Vec<OutgoingChange>, plugins: Vec<PluginChange> },
    Login { server: String, email: String, password: String, register: bool, invite: Option<String> },
    Logout,
    AccountInfo,
    RevokeDevice(String),
    ChangePassword { current: String, new: String, revoke_others: bool },
    DeleteAccount { password: String },
    TestServer(String),
    SetAccount(Option<Account>),
    SetOptions { allow_invalid_certs: bool, device_name: String },
}

pub enum Outcome {
    Synced(SyncResult),
    SyncFailed(String),
    SignedIn(Account),
    SignInFailed(String),
    SignedOut,
    Info(AccountInfo),
    ServerInfo(Result<ServerInfo, String>),
    Done(String),
    Failed(String),
    /// The server says data changed elsewhere.
    RemoteChanged,
    /// The session token is no longer valid.
    SessionExpired,
}

pub struct SyncWorker {
    pub jobs: Sender<Job>,
    pub results: Receiver<Outcome>,
}

fn is_unauthorized(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<ApiFailure>(), Some(f) if f.status == 401)
}

impl SyncWorker {
    pub fn start(account: Option<Account>, allow_invalid_certs: bool, device_name: String, ctx: egui::Context) -> SyncWorker {
        let (jobs_tx, jobs_rx) = channel::<Job>();
        let (res_tx, res_rx) = channel::<Outcome>();
        let shared = Arc::new(std::sync::Mutex::new((account, allow_invalid_certs, 0u64)));

        // long-poll thread: wakes the UI when another device pushed changes
        {
            let shared = shared.clone();
            let res_tx = res_tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                let (acc, invalid, rev) = shared.locked().clone();
                let Some(acc) = acc else {
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                };
                let Ok(api) = Api::new(&acc.server, invalid) else {
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                };
                match api.wait_for_change(&acc, rev) {
                    Ok(w) if w.changed => {
                        let mut s = shared.locked();
                        if s.2 < w.rev && s.0.as_ref().map(|a| a.token == acc.token).unwrap_or(false) {
                            s.2 = w.rev;
                            let _ = res_tx.send(Outcome::RemoteChanged);
                            ctx.request_repaint();
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if is_unauthorized(&e) {
                            std::thread::sleep(Duration::from_secs(60));
                        } else {
                            std::thread::sleep(Duration::from_secs(15));
                        }
                    }
                }
            });
        }

        std::thread::spawn(move || {
            let mut device = device_name;
            while let Ok(job) = jobs_rx.recv() {
                let (acc, invalid, _) = shared.locked().clone();
                let out = match job {
                    Job::SetAccount(a) => {
                        shared.locked().0 = a;
                        continue;
                    }
                    Job::SetOptions { allow_invalid_certs, device_name } => {
                        shared.locked().1 = allow_invalid_certs;
                        device = device_name;
                        continue;
                    }
                    Job::TestServer(server) => Outcome::ServerInfo(
                        Api::new(&server, invalid)
                            .and_then(|a| a.info())
                            .map_err(|e| e.to_string()),
                    ),
                    Job::Login { server, email, password, register, invite } => {
                        let r = Api::new(&server, invalid).and_then(|api| {
                            if register {
                                api.register(&email, &password, invite, &device)
                            } else {
                                api.login(&email, &password, &device)
                            }
                        });
                        match r.and_then(|a| a.save().map(|_| a)) {
                            Ok(a) => {
                                let mut s = shared.locked();
                                s.0 = Some(a.clone());
                                s.2 = 0;
                                Outcome::SignedIn(a)
                            }
                            Err(e) => Outcome::SignInFailed(e.to_string()),
                        }
                    }
                    Job::Logout => {
                        if let Some(a) = &acc {
                            if let Ok(api) = Api::new(&a.server, invalid) {
                                let _ = api.logout(a);
                            }
                        }
                        Account::forget();
                        shared.locked().0 = None;
                        Outcome::SignedOut
                    }
                    Job::Sync { since, changes, plugins } => match &acc {
                        None => Outcome::SyncFailed("Not signed in.".into()),
                        Some(a) => match Api::new(&a.server, invalid).and_then(|api| api.sync_with_plugins(a, since, &changes, &plugins)) {
                            Ok(r) => {
                                let mut s = shared.locked();
                                if r.rev > s.2 {
                                    s.2 = r.rev;
                                }
                                Outcome::Synced(r)
                            }
                            Err(e) if is_unauthorized(&e) => Outcome::SessionExpired,
                            Err(e) => Outcome::SyncFailed(e.to_string()),
                        },
                    },
                    Job::AccountInfo => match &acc {
                        None => Outcome::Failed("Not signed in.".into()),
                        Some(a) => match Api::new(&a.server, invalid).and_then(|api| api.account(a)) {
                            Ok(i) => Outcome::Info(i),
                            Err(e) if is_unauthorized(&e) => Outcome::SessionExpired,
                            Err(e) => Outcome::Failed(e.to_string()),
                        },
                    },
                    Job::RevokeDevice(id) => match &acc {
                        None => Outcome::Failed("Not signed in.".into()),
                        Some(a) => match Api::new(&a.server, invalid).and_then(|api| {
                            api.revoke_device(a, &id)?;
                            api.account(a)
                        }) {
                            Ok(i) => Outcome::Info(i),
                            Err(e) => Outcome::Failed(e.to_string()),
                        },
                    },
                    Job::ChangePassword { current, new, revoke_others } => match acc.clone() {
                        None => Outcome::Failed("Not signed in.".into()),
                        Some(mut a) => match Api::new(&a.server, invalid)
                            .and_then(|api| api.change_password(&mut a, &current, &new, revoke_others))
                            .and_then(|_| a.save())
                        {
                            Ok(()) => {
                                shared.locked().0 = Some(a);
                                Outcome::Done("Password changed.".into())
                            }
                            Err(e) => Outcome::Failed(e.to_string()),
                        },
                    },
                    Job::DeleteAccount { password } => match &acc {
                        None => Outcome::Failed("Not signed in.".into()),
                        Some(a) => match Api::new(&a.server, invalid).and_then(|api| api.delete_account(a, &password)) {
                            Ok(()) => {
                                Account::forget();
                                shared.locked().0 = None;
                                Outcome::SignedOut
                            }
                            Err(e) => Outcome::Failed(e.to_string()),
                        },
                    },
                };
                let _ = res_tx.send(out);
                ctx.request_repaint();
            }
        });
        SyncWorker { jobs: jobs_tx, results: res_rx }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }
}
