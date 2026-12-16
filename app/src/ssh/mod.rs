//! SSH connections: direct, through a proxy, or hop by hop through jump
//! hosts; host-key checks against the vault's known hosts; password, key,
//! certificate and keyboard-interactive authentication; agent forwarding
//! with keys from the keychain; remote port forwarding hand-off.

pub mod agent;
pub mod forward;
pub mod proxy;
pub mod sftp;
pub mod terminal;

#[cfg(test)]
mod e2e_tests;

use crate::lock::LockExt;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, Handle};
use russh::keys::{Algorithm, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{Channel, ChannelMsg, MethodKind};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;

use crate::model::{KnownHost, ProxyConfig};

/// Unanswered keepalives never end a connection by themselves; only a
/// keepalive that cannot be sent does.
const KEEPALIVE_MAX_UNANSWERED: usize = 0;

/// Password and keyboard-interactive sign-in are each given up after this
/// many rejected tries.
const SIGN_IN_TRIES: u32 = 3;

/// Everything needed to reach and log in to one machine.
#[derive(Clone, Debug)]
pub struct HopTarget {
    pub host_id: Option<String>,
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    /// Private keys to try, in order (text, passphrase, optional certificate).
    pub keys: Vec<KeyMaterial>,
    pub proxy: Option<ProxyConfig>,
    pub strict_host_key: bool,
}

#[derive(Clone, Debug)]
pub struct KeyMaterial {
    pub label: String,
    pub private_key: String,
    pub passphrase: Option<String>,
    pub certificate: Option<String>,
}

/// A full connection: the jump hosts (in order) and the final target.
#[derive(Clone, Debug)]
pub struct ConnectPlan {
    pub jumps: Vec<HopTarget>,
    pub target: HopTarget,
    pub keepalive_secs: u32,
    pub timeout_secs: u32,
    pub known_hosts: Vec<KnownHost>,
    /// Keys answered by the forwarded agent.
    pub agent_keys: Vec<KeyMaterial>,
}

/// Questions the connection needs the person to answer.
pub enum Prompt {
    HostKey {
        host: String,
        fingerprint: String,
        key_type: String,
        /// Some(old fingerprint) when the stored key differs.
        changed_from: Option<String>,
        /// Why the host's certificate was not enough, when it offered one
        /// signed for it by an authority you trust.
        certificate_problem: Option<String>,
        strict: bool,
        reply: oneshot::Sender<HostKeyDecision>,
    },
    Secret {
        title: String,
        message: String,
        reply: oneshot::Sender<Option<String>>,
    },
    KeyboardInteractive {
        title: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        reply: oneshot::Sender<Option<Vec<String>>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyDecision {
    /// Trust and remember the key.
    AcceptAndSave,
    /// Trust for this connection only.
    AcceptOnce,
    Reject,
}

/// Notifications from connection tasks to the UI thread.
pub enum Event {
    Prompt(Prompt),
    /// Save (or replace) a trusted host key.
    TrustHostKey { address: String, port: u16, key_line: String },
    OsDetected { host_id: String, os: String },
    ForwardStatus { rule_id: String, status: forward::RuleStatus },
    Notice(String),
    /// The answer of a port test (shown as a message).
    PortTest { text: String, ok: bool },
    Sftp(sftp::SftpEvent),
}

/// Sends events to the UI and wakes it up.
#[derive(Clone)]
pub struct UiBridge {
    tx: std::sync::mpsc::Sender<Event>,
    ctx: egui::Context,
}

impl UiBridge {
    pub fn new(tx: std::sync::mpsc::Sender<Event>, ctx: egui::Context) -> Self {
        UiBridge { tx, ctx }
    }

    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }

    pub fn repaint(&self) {
        self.ctx.request_repaint();
    }

    pub async fn ask_secret(&self, title: &str, message: &str) -> Option<String> {
        let (reply, rx) = oneshot::channel();
        self.send(Event::Prompt(Prompt::Secret {
            title: title.into(),
            message: message.into(),
            reply,
        }));
        rx.await.ok().flatten()
    }
}

/// Handles a remote-forwarded connection: (bind address, port) -> destination.
pub type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

pub struct ClientHandler {
    address: String,
    port: u16,
    strict: bool,
    known: Vec<KnownHost>,
    bridge: UiBridge,
    remote_forwards: RemoteForwards,
    agent_keys: Arc<Vec<PrivateKey>>,
    pub host_key_error: Arc<Mutex<Option<String>>>,
}

#[derive(Debug)]
pub struct SshError(pub String);

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError(friendly_error(&e))
    }
}

impl From<std::io::Error> for SshError {
    fn from(e: std::io::Error) -> Self {
        SshError(e.to_string())
    }
}

fn friendly_error(e: &russh::Error) -> String {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::UnknownKey => "The host key was not accepted.".into(),
        russh::Error::ConnectionTimeout => "The connection timed out.".into(),
        russh::Error::Disconnect => "The server closed the connection.".into(),
        russh::Error::KeepaliveTimeout => "The server stopped answering.".into(),
        russh::Error::InactivityTimeout => "The connection was idle for too long.".into(),
        russh::Error::NoCommonAlgo { kind, .. } => {
            format!("The server and Shellport have no {kind:?} algorithm in common.")
        }
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => {
            "The server does not allow this forwarding (TCP forwarding is switched off there).".into()
        }
        russh::Error::ChannelOpenFailure(F::ConnectFailed) => {
            "Nothing answers at that address and port (wrong address or port, or a firewall).".into()
        }
        russh::Error::ChannelOpenFailure(F::UnknownChannelType) => "The server does not support this kind of connection.".into(),
        russh::Error::ChannelOpenFailure(F::ResourceShortage) => "The server has no resources left for another connection.".into(),
        russh::Error::IO(io) => io_error(io),
        other => other.to_string(),
    }
}

/// Plain words for the network errors people meet most.
fn io_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    let raw = e.raw_os_error();
    match e.kind() {
        K::ConnectionRefused => "The connection was refused: nothing listens on that port (is SSH running, and is the port right?).".into(),
        K::TimedOut => "No answer: the machine is offline, or a firewall blocks the port.".into(),
        K::ConnectionReset | K::ConnectionAborted => "The connection was cut off by the other side.".into(),
        K::HostUnreachable | K::NetworkUnreachable => "The network cannot reach that address.".into(),
        // Windows: WSAHOST_NOT_FOUND / WSANO_DATA; Unix: name resolution
        _ if matches!(raw, Some(11001) | Some(11004)) || e.to_string().contains("failed to lookup") => {
            "This name could not be found (check the spelling, or use the IP address).".into()
        }
        _ => e.to_string(),
    }
}

impl client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(&mut self, server_key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // a host certificate an authority trusted for this host signed is
        // enough; otherwise the key inside it is checked like a plain one
        // (as OpenSSH does)
        let mut certificate_problem = None;
        if let russh::keys::PublicKeyOrCertificate::Certificate(cert) = server_key {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            match host_certificate_check(cert, &self.known, &self.address, self.port, now) {
                Some(Ok(())) => return Ok(true),
                Some(Err(why)) => certificate_problem = Some(why),
                None => {}
            }
        }
        let server_public_key = &server_key.public_key();
        let line = crate::keys::public_key_line(server_public_key);
        let fingerprint = crate::keys::fingerprint(server_public_key);
        let key_type = crate::keys::describe_public(server_public_key);
        let entries: Vec<&KnownHost> = self
            .known
            .iter()
            .filter(|k| k.is_key_of(&self.address, self.port))
            .collect();
        if entries.iter().any(|k| k.key.trim() == line) {
            return Ok(true);
        }
        let changed_from = entries
            .first()
            .and_then(|k| crate::keys::fingerprint_of_line(&k.key))
            .or_else(|| entries.first().map(|_| "unknown".to_string()));
        let host = KnownHost::host_pattern(&self.address, self.port);
        let (reply, rx) = oneshot::channel();
        self.bridge.send(Event::Prompt(Prompt::HostKey {
            host: host.clone(),
            fingerprint: fingerprint.clone(),
            key_type,
            changed_from: changed_from.clone(),
            certificate_problem,
            strict: self.strict,
            reply,
        }));
        let decision = rx.await.unwrap_or(HostKeyDecision::Reject);
        match decision {
            HostKeyDecision::Reject => {
                *self.host_key_error.locked() = Some(if changed_from.is_some() {
                    format!("The host key of {host} changed and was not accepted.")
                } else {
                    format!("The host key of {host} was not accepted.")
                });
                Ok(false)
            }
            HostKeyDecision::AcceptOnce => Ok(true),
            HostKeyDecision::AcceptAndSave => {
                self.bridge.send(Event::TrustHostKey {
                    address: self.address.clone(),
                    port: self.port,
                    key_line: line,
                });
                Ok(true)
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some((host, port)) = self.remote_forwards.locked().get(&connected_port).cloned() else {
            // no rule of ours asked the server to listen on that port
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        // the server hears back once the destination answers (or does not);
        // in a task, so the session goes on meanwhile
        tokio::spawn(async move {
            match tokio::net::TcpStream::connect((host.as_str(), port)).await {
                Ok(mut sock) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let keys = self.agent_keys.clone();
        tokio::spawn(async move {
            reply.accept().await;
            agent::serve(channel, keys).await;
        });
        Ok(())
    }
}

/// A connected, authenticated session plus the jump sessions it runs over.
pub struct Connection {
    pub handle: Handle<ClientHandler>,
    /// Kept alive while the connection is used.
    pub hops: Vec<Handle<ClientHandler>>,
    pub remote_forwards: RemoteForwards,
}

impl Connection {
    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        for h in self.hops.iter().rev() {
            let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        }
    }

    /// Runs a command and returns its standard output (used for OS detection).
    pub async fn exec_capture(&self, command: &str, limit: usize) -> Option<String> {
        let mut ch = self.handle.channel_open_session().await.ok()?;
        ch.exec(true, command).await.ok()?;
        let mut out = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let msg = tokio::time::timeout_at(deadline, ch.wait()).await.ok()?;
            match msg {
                Some(ChannelMsg::Data { data }) => {
                    out.extend_from_slice(&data);
                    if out.len() > limit {
                        break;
                    }
                }
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                _ => {}
            }
        }
        Some(String::from_utf8_lossy(&out).to_string())
    }

    /// Runs a command to its end: Ok when it exits with 0, otherwise what
    /// it wrote to stderr (or its exit status).
    pub async fn exec_status(&self, command: &str, timeout: Duration) -> Result<(), String> {
        let mut ch = self.handle.channel_open_session().await.map_err(|e| e.to_string())?;
        ch.exec(true, command).await.map_err(|e| e.to_string())?;
        let mut err = Vec::new();
        let mut status = None;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let msg = tokio::time::timeout_at(deadline, ch.wait()).await.map_err(|_| "it took too long".to_string())?;
            match msg {
                Some(ChannelMsg::ExtendedData { data, ext: 1 }) if err.len() < 4096 => err.extend_from_slice(&data),
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::Close) | None => break,
                _ => {}
            }
        }
        match status {
            Some(0) => Ok(()),
            other => {
                let text = String::from_utf8_lossy(&err).trim().to_string();
                Err(if !text.is_empty() {
                    text
                } else {
                    match other {
                        Some(code) => format!("exit status {code}"),
                        None => "the server ended the command".into(),
                    }
                })
            }
        }
    }
}

fn client_config(plan: &ConnectPlan, hop: &HopTarget) -> Arc<client::Config> {
    // 0 turns keepalives off; otherwise the first goes out after one interval.
    let keepalive = (plan.keepalive_secs > 0).then(|| Duration::from_secs(plan.keepalive_secs as u64));
    let order = host_key_order(&plan.known_hosts, &hop.address, hop.port);
    // certificates are asked for only where an authority is trusted (a
    // server proves itself with one then, instead of its bare key)
    let with_certificates = plan.known_hosts.iter().any(|k| k.signs_for(&hop.address, hop.port));
    let preferred = russh::Preferred {
        host_key_certificates: Cow::Owned(if with_certificates { order.clone() } else { Vec::new() }),
        key: Cow::Owned(order),
        ..Default::default()
    };
    Arc::new(client::Config {
        client_id: russh::SshId::Standard(format!("SSH-2.0-Shellport_{}", env!("CARGO_PKG_VERSION")).into()),
        keepalive_interval: keepalive,
        keepalive_max: KEEPALIVE_MAX_UNANSWERED,
        nodelay: true,
        preferred,
        ..Default::default()
    })
}

/// Checks a host certificate against the authorities trusted for this host
/// (`@cert-authority` entries). `None` when no authority applies; else
/// whether it holds: a host certificate, signed by one of them, valid now,
/// made out for this host name (or for any), without options Shellport does
/// not know. The reason says why not, to finish "The host offered a
/// certificate, but …".
fn host_certificate_check(cert: &russh::keys::Certificate, known: &[KnownHost], address: &str, port: u16, now: u64) -> Option<Result<(), String>> {
    use russh::keys::ssh_key::certificate::CertType;
    use russh::keys::HashAlg;
    let authorities: Vec<_> = known
        .iter()
        .filter(|k| k.signs_for(address, port))
        .filter_map(|k| PublicKey::from_openssh(k.key.trim()).ok())
        .map(|k| k.fingerprint(HashAlg::Sha256))
        .collect();
    if authorities.is_empty() {
        return None;
    }
    let check = || {
        if cert.cert_type() != CertType::Host {
            return Err(crate::i18n::tr("it is not a host certificate").to_string());
        }
        if !authorities.contains(&cert.signature_key().fingerprint(HashAlg::Sha256)) {
            return Err(crate::i18n::tr("no authority you trust for this host signed it").to_string());
        }
        if cert.validate_at(now, authorities.iter()).is_err() {
            return Err(if now < cert.valid_after() {
                crate::i18n::tr("it is not valid yet").to_string()
            } else if now >= cert.valid_before() {
                crate::i18n::tr("it has expired").to_string()
            } else {
                crate::i18n::tr("its signature is not valid").to_string()
            });
        }
        let principals = cert.valid_principals();
        if !principals.is_empty() && !principals.iter().any(|p| p.eq_ignore_ascii_case(address)) {
            return Err(crate::trf!("it is made out for {names}, not for {address}", names = principals.join(", "), address = address));
        }
        if !cert.critical_options().is_empty() {
            return Err(crate::i18n::tr("it carries options Shellport does not know").to_string());
        }
        Ok(())
    };
    Some(check())
}

/// Host-key algorithms to offer the server. Types of keys already trusted
/// for this address and port go first, so the server proves itself with the
/// key we know instead of a second, unknown one.
fn host_key_order(known: &[KnownHost], address: &str, port: u16) -> Vec<Algorithm> {
    let defaults: Vec<Algorithm> = russh::Preferred::DEFAULT.key.to_vec();
    let same_family = |a: &Algorithm, b: &Algorithm| match (a, b) {
        (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
        _ => a == b,
    };
    let mut order: Vec<Algorithm> = Vec::new();
    for entry in known.iter().filter(|k| k.is_key_of(address, port)) {
        let Ok(key) = PublicKey::from_openssh(entry.key.trim()) else { continue };
        let algo = key.algorithm();
        for d in defaults.iter().filter(|d| same_family(&algo, d)) {
            if !order.contains(d) {
                order.push(d.clone());
            }
        }
    }
    for d in defaults {
        if !order.contains(&d) {
            order.push(d);
        }
    }
    order
}

fn handler_for(hop: &HopTarget, plan: &ConnectPlan, bridge: &UiBridge, agent_keys: Arc<Vec<PrivateKey>>) -> ClientHandler {
    ClientHandler {
        address: hop.address.clone(),
        port: hop.port,
        strict: hop.strict_host_key,
        known: plan.known_hosts.clone(),
        bridge: bridge.clone(),
        remote_forwards: Arc::new(Mutex::new(HashMap::new())),
        agent_keys,
        host_key_error: Arc::new(Mutex::new(None)),
    }
}

/// Progress reporting while connecting.
pub type Progress = Arc<dyn Fn(String) + Send + Sync>;

async fn handshake<S>(
    stream: S,
    hop: &HopTarget,
    plan: &ConnectPlan,
    bridge: &UiBridge,
    agent_keys: Arc<Vec<PrivateKey>>,
    remote_forwards: Option<RemoteForwards>,
) -> Result<Handle<ClientHandler>, SshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut handler = handler_for(hop, plan, bridge, agent_keys);
    if let Some(rf) = remote_forwards {
        handler.remote_forwards = rf;
    }
    let hk_error = handler.host_key_error.clone();
    let cfg = client_config(plan, hop);
    let mut handle = match client::connect_stream(cfg, stream, handler).await {
        Ok(h) => h,
        Err(e) => {
            if let Some(msg) = hk_error.locked().take() {
                return Err(SshError(msg));
            }
            return Err(e);
        }
    };
    authenticate(&mut handle, hop, bridge).await?;
    Ok(handle)
}

/// Opens a TCP connection, through the hop's proxy when it has one.
async fn open_tcp(hop: &HopTarget) -> Result<tokio::net::TcpStream, SshError> {
    match &hop.proxy {
        Some(p) if !p.host.trim().is_empty() => proxy::connect_via(p, &hop.address, hop.port)
            .await
            .map_err(|e| SshError(format!("Proxy {}:{}: {e}", p.host, p.port))),
        _ => {
            let s = tokio::net::TcpStream::connect((hop.address.as_str(), hop.port))
                .await
                .map_err(|e| SshError(format!("{} ({}:{}) cannot be reached. {}", hop.label, hop.address, hop.port, io_error(&e))))?;
            let _ = s.set_nodelay(true);
            Ok(s)
        }
    }
}

fn load_agent_keys(plan: &ConnectPlan) -> Arc<Vec<PrivateKey>> {
    Arc::new(
        plan.agent_keys
            .iter()
            .filter_map(|k| crate::keys::parse_private(&k.private_key, k.passphrase.as_deref()).ok())
            .collect(),
    )
}

/// Connects according to the plan (jump hosts first, then the target).
pub async fn connect(plan: &ConnectPlan, bridge: &UiBridge, progress: Progress) -> Result<Connection, SshError> {
    let timeout = Duration::from_secs(plan.timeout_secs.max(5) as u64);
    let agent_keys = load_agent_keys(plan);
    let remote_forwards: RemoteForwards = Arc::new(Mutex::new(HashMap::new()));
    let mut hops: Vec<Handle<ClientHandler>> = Vec::new();

    let mut chain: Vec<&HopTarget> = plan.jumps.iter().collect();
    chain.push(&plan.target);

    for (i, hop) in chain.iter().enumerate() {
        let is_last = i == chain.len() - 1;
        let rf = if is_last { Some(remote_forwards.clone()) } else { None };
        let handle = if i == 0 {
            progress(format!("Connecting to {}:{}…", hop.address, hop.port));
            let fut = async {
                let tcp = open_tcp(hop).await?;
                progress(format!("Securing connection to {}…", hop.label));
                handshake(tcp, hop, plan, bridge, agent_keys.clone(), rf).await
            };
            tokio::time::timeout(timeout * 4, fut)
                .await
                .map_err(|_| SshError(format!("{} did not answer in time.", hop.label)))??
        } else {
            let prev = hops.last().expect("previous hop");
            progress(format!("Hopping to {} ({}:{})…", hop.label, hop.address, hop.port));
            let ch = tokio::time::timeout(
                timeout,
                prev.channel_open_direct_tcpip(hop.address.clone(), hop.port as u32, "127.0.0.1", 0),
            )
            .await
            .map_err(|_| SshError(format!("Jump to {} timed out.", hop.label)))?
            .map_err(|e| {
                let via = chain[i - 1].label.clone();
                SshError(match &e {
                    russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::AdministrativelyProhibited) => format!(
                        "The jump host {via} does not allow forwarding to {} ({}:{}). On {via}, set \"AllowTcpForwarding yes\" in /etc/ssh/sshd_config and restart its SSH service.",
                        hop.label, hop.address, hop.port
                    ),
                    russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::ConnectFailed) => format!(
                        "The jump host {via} cannot reach {} ({}:{}): nothing answers there (wrong address or port, or a firewall).",
                        hop.label, hop.address, hop.port
                    ),
                    other => format!("The jump host {via} cannot reach {} ({}:{}). {}", hop.label, hop.address, hop.port, friendly_error(other)),
                })
            })?;
            let stream = ch.into_stream();
            tokio::time::timeout(timeout * 4, handshake(stream, hop, plan, bridge, agent_keys.clone(), rf))
                .await
                .map_err(|_| SshError(format!("{} did not answer in time.", hop.label)))??
        };
        hops.push(handle);
    }
    let handle = hops.pop().expect("target handle");
    Ok(Connection {
        handle,
        hops,
        remote_forwards,
    })
}

/// Offers one key (and its certificate first, when it has one). None when
/// the key could not be used at all (unreadable, passphrase not given).
async fn try_key(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    key: &KeyMaterial,
    bridge: &UiBridge,
) -> Result<Option<AuthResult>, SshError> {
    let mut passphrase = key.passphrase.clone();
    let parsed = loop {
        match crate::keys::parse_private(&key.private_key, passphrase.as_deref()) {
            Ok(k) => break k,
            Err(e) => {
                let needs_pass = e.to_string().contains("passphrase");
                if !needs_pass {
                    bridge.send(Event::Notice(format!("Key '{}' skipped: {e}", key.label)));
                    return Ok(None);
                }
                match bridge
                    .ask_secret("Key passphrase", &format!("Passphrase for key '{}'", key.label))
                    .await
                {
                    Some(p) => passphrase = Some(p),
                    None => return Ok(None),
                }
            }
        }
    };
    let parsed = Arc::new(parsed);
    if let Some(cert_text) = key.certificate.as_deref().filter(|c| !c.trim().is_empty()) {
        if let Ok(cert) = russh::keys::Certificate::from_openssh(cert_text.trim()) {
            let r = handle.authenticate_openssh_cert(user, parsed.clone(), cert).await?;
            if r.success() {
                return Ok(Some(r));
            }
        }
    }
    let hash = if parsed.algorithm().is_rsa() {
        handle.best_supported_rsa_hash().await?.flatten()
    } else {
        None
    };
    let r = handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(parsed, hash))
        .await?;
    Ok(Some(r))
}

/// One keyboard-interactive conversation. A single hidden "password" prompt
/// is answered with the saved password once; everything else is asked.
async fn keyboard_interactive(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    hop: &HopTarget,
    bridge: &UiBridge,
    saved_password_used: &mut bool,
) -> Result<AuthResult, SshError> {
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user.to_string(), None::<String>)
        .await?;
    for _round in 0..8 {
        match resp {
            client::KeyboardInteractiveAuthResponse::Success => return Ok(AuthResult::Success),
            client::KeyboardInteractiveAuthResponse::Failure { remaining_methods, partial_success } => {
                return Ok(AuthResult::Failure { remaining_methods, partial_success });
            }
            client::KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                let saved = hop.password.as_deref().filter(|p| !p.is_empty());
                let answers = if prompts.is_empty() {
                    Vec::new()
                } else if prompts.len() == 1
                    && !prompts[0].echo
                    && prompts[0].prompt.to_lowercase().contains("password")
                    && saved.is_some()
                    && !*saved_password_used
                {
                    *saved_password_used = true;
                    vec![saved.unwrap_or_default().to_string()]
                } else {
                    let (reply, rx) = oneshot::channel();
                    bridge.send(Event::Prompt(Prompt::KeyboardInteractive {
                        title: if name.trim().is_empty() {
                            format!("Sign in to {}", hop.label)
                        } else {
                            name.clone()
                        },
                        instructions: instructions.clone(),
                        prompts: prompts.iter().map(|p| (p.prompt.clone(), p.echo)).collect(),
                        reply,
                    }));
                    match rx.await.ok().flatten() {
                        Some(a) => a,
                        None => return Err(SshError("Sign-in cancelled.".into())),
                    }
                };
                resp = handle.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Err(SshError("The server kept asking questions; sign-in stopped.".into()))
}

/// Signs in the way the server asks for it: "none" first to learn which
/// methods can continue, then each method in the server's order, using what
/// is saved (keys one by one, the password, keyboard-interactive). Password
/// and keyboard-interactive get three tries each; the person is asked when
/// nothing is saved. A partial success (one factor of several) makes the keys
/// available again for the next factor.
async fn authenticate(handle: &mut Handle<ClientHandler>, hop: &HopTarget, bridge: &UiBridge) -> Result<(), SshError> {
    let user = if hop.username.trim().is_empty() {
        match bridge
            .ask_secret("Username", &format!("Username for {}", hop.label))
            .await
        {
            Some(u) if !u.trim().is_empty() => u.trim().to_string(),
            _ => return Err(SshError("No username given.".into())),
        }
    } else {
        hop.username.clone()
    };

    let mut server_methods: Vec<MethodKind> = match handle.authenticate_none(user.clone()).await? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure { remaining_methods, .. } => remaining_methods.to_vec(),
    };
    if server_methods.is_empty() {
        server_methods = vec![MethodKind::PublicKey, MethodKind::Password, MethodKind::KeyboardInteractive];
    }

    let mut keys_left: VecDeque<&KeyMaterial> = hop.keys.iter().collect();
    let mut password_tries = 0u32;
    let mut kbd_tries = 0u32;
    let mut saved_password_used = false;

    loop {
        let next = server_methods.iter().copied().find(|m| match m {
            MethodKind::PublicKey => !keys_left.is_empty(),
            MethodKind::Password => password_tries < SIGN_IN_TRIES,
            MethodKind::KeyboardInteractive => kbd_tries < SIGN_IN_TRIES,
            _ => false,
        });
        let Some(method) = next else {
            return Err(SshError(format!(
                "No more authentication methods to try for {user}@{}.",
                hop.label
            )));
        };
        let result = match method {
            MethodKind::PublicKey => {
                let Some(key) = keys_left.pop_front() else { continue };
                match try_key(handle, &user, key, bridge).await? {
                    Some(r) => r,
                    None => continue,
                }
            }
            MethodKind::Password => {
                password_tries += 1;
                let saved = hop.password.as_deref().filter(|p| !p.is_empty());
                let pw = match saved {
                    Some(p) if !saved_password_used => {
                        saved_password_used = true;
                        p.to_string()
                    }
                    _ => {
                        // the first question when nothing is saved; after a
                        // rejected password it says so
                        let msg = if saved.is_none() && password_tries == 1 {
                            format!("Password for {user}@{}", hop.label)
                        } else {
                            format!("Wrong password, try again ({user}@{})", hop.label)
                        };
                        match bridge.ask_secret("Password", &msg).await {
                            Some(p) => p,
                            None => return Err(SshError("Sign-in cancelled.".into())),
                        }
                    }
                };
                handle.authenticate_password(user.clone(), pw).await?
            }
            MethodKind::KeyboardInteractive => {
                kbd_tries += 1;
                keyboard_interactive(handle, &user, hop, bridge, &mut saved_password_used).await?
            }
            _ => continue,
        };
        match result {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure { remaining_methods, partial_success } => {
                if !remaining_methods.is_empty() {
                    server_methods = remaining_methods.to_vec();
                }
                if partial_success {
                    keys_left = hop.keys.iter().collect();
                }
            }
        }
    }
}

/// Maps /etc/os-release style output to a short OS id.
pub fn parse_os(text: &str) -> Option<String> {
    let mut id = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("ID=") {
            id = Some(v.trim().trim_matches('"').to_lowercase());
        }
    }
    if id.is_none() {
        let t = text.trim().to_lowercase();
        if t.starts_with("darwin") {
            id = Some("macos".into());
        } else if t.starts_with("freebsd") {
            id = Some("freebsd".into());
        } else if t.starts_with("openbsd") {
            id = Some("openbsd".into());
        } else if t.starts_with("linux") {
            id = Some("linux".into());
        } else if t.contains("windows") {
            id = Some("windows".into());
        }
    }
    id.filter(|s| !s.is_empty() && s.len() < 32)
}

#[cfg(test)]
mod tests {
    #[test]
    fn os_detection() {
        assert_eq!(super::parse_os("NAME=\"Ubuntu\"\nID=ubuntu\n").as_deref(), Some("ubuntu"));
        assert_eq!(super::parse_os("ID=\"debian\"").as_deref(), Some("debian"));
        assert_eq!(super::parse_os("Darwin\n").as_deref(), Some("macos"));
        assert_eq!(super::parse_os(""), None);
    }
}
