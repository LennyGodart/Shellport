//! Console sharing. Someone who needs help shares an open terminal and gets
//! a code; the helper enters the code and sees that terminal live, and can
//! type into it while the sharing side allows it. Everything passes through
//! the person's own server, encrypted with a key that is part of the code
//! and never sent to the server.

use crate::lock::LockExt;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;

use crate::ssh::terminal::{TermHandle, TermInput, TermState, TermStatus};

/// Letters for the secret part of a code (no 0/O or 1/I to mix up).
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const SECRET_BYTES: usize = 10;

/// What the two sides say to each other (first byte of each message).
const OUTPUT: u8 = b'O';
const INPUT: u8 = b'I';
const HELLO: u8 = b'H';
const TYPING: u8 = b'W';

/// What sharing says when the server is from before console sharing (the
/// app offers to update it).
pub const SERVER_TOO_OLD: &str =
    "Your Shellport server is an older version that cannot pass shared sessions on yet. Update it in Settings → Account & sync → Update server; your accounts and data stay.";

/// How a message about a server that did not answer starts (sharing then falls back to this PC).
pub const UNREACHABLE: &str = "The server could not be reached";

/// Whether the helper may type: not known yet, yes, or watching only.
pub const TYPING_UNKNOWN: u8 = 0;
pub const TYPING_ALLOWED: u8 = 1;
pub const TYPING_DENIED: u8 = 2;

fn encode_secret(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn decode_secret(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The room (8 characters) and the secret, shown in groups of four:
/// "1A2B-3C4D-EFGH-JKLM-NPQR-STUV".
pub fn make_code(room: &str, secret: &[u8]) -> String {
    let raw = format!("{}{}", room.to_uppercase(), encode_secret(secret));
    raw.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join("-")
}

/// Splits a typed code into the room and the secret (any case, any dashes
/// or spaces).
pub fn parse_code(code: &str) -> Option<(String, Vec<u8>)> {
    let clean: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    if clean.len() != 8 + 16 {
        return None;
    }
    let (room, secret) = clean.split_at(8);
    if !room.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let s = decode_secret(secret)?;
    (s.len() == SECRET_BYTES).then(|| (room.to_string(), s))
}

/// Whether typed text is a sharing code (only letters, digits, dashes and
/// spaces, and a valid code) rather than an address.
pub fn looks_like_code(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ' ') && parse_code(t).is_some()
}

/// What a link starts with. Windows opens Shellport for it once Shellport is installed.
pub const LINK_PREFIX: &str = "shellport://join";

/// A link that carries the code together with the server the session runs on, like
/// `shellport://join?server=http://192.168.1.20:18080&code=1A2B-3C4D-…`. A helper whose own
/// Shellport is signed in to another server (or to none) joins with it, as long as the server
/// can be reached from where the helper is (a VPN into that network, for example).
pub fn make_link(server: &str, code: &str) -> String {
    let mut s = String::new();
    for b in server.trim().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/@".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    format!("{LINK_PREFIX}?server={s}&code={}", code.trim().to_uppercase())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// The link that opens in any browser: the page the relay serves at `/join`, with the code after
/// the `#`, like `http://192.168.1.20:18080/join#1A2B-3C4D-…`. A Shellport app takes it, too
/// (pasted into the search field). The browser never sends what follows the `#` to a server.
pub fn make_web_link(server: &str, code: &str) -> String {
    format!("{}/join#{}", server.trim().trim_end_matches('/'), code.trim().to_uppercase())
}

fn parse_web_link(t: &str) -> Option<(String, String)> {
    let (before, code) = t.split_once('#')?;
    let origin = before.trim_end_matches('/').strip_suffix("/join")?;
    let lower = origin.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || origin.contains(['?', '#']) || origin.chars().any(char::is_whitespace) || origin.len() <= 8 {
        return None;
    }
    let (room, secret) = parse_code(&percent_decode(code))?;
    Some((origin.to_string(), make_code(&room, &secret)))
}

/// The server and the code of a link made by `make_link` or `make_web_link` (the code as
/// `make_code` writes it).
pub fn parse_link(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    if let Some(found) = parse_web_link(t) {
        return Some(found);
    }
    if t.len() < LINK_PREFIX.len() || !t.is_char_boundary(LINK_PREFIX.len()) || !t[..LINK_PREFIX.len()].eq_ignore_ascii_case(LINK_PREFIX) {
        return None;
    }
    let rest = t[LINK_PREFIX.len()..].trim_start_matches('/');
    let query = rest.strip_prefix('?')?;
    let (mut server, mut code) = (None, None);
    for part in query.split('&') {
        if let Some(v) = part.strip_prefix("server=") {
            server = Some(percent_decode(v).trim().to_string());
        } else if let Some(v) = part.strip_prefix("code=") {
            code = Some(percent_decode(v));
        }
    }
    let server = server.filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))?;
    let (room, secret) = parse_code(&code?)?;
    Some((server, make_code(&room, &secret)))
}

/// Whether typed text is a link made by `make_link`.
pub fn looks_like_link(text: &str) -> bool {
    parse_link(text).is_some()
}

/// A link Shellport was started with (Windows passes it when a `shellport://` link is clicked):
/// the app joins it once it is open and unlocked.
static LAUNCH_LINK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_launch_link(link: String) {
    if let Ok(mut l) = LAUNCH_LINK.lock() {
        *l = Some(link);
    }
}

pub fn take_launch_link() -> Option<String> {
    LAUNCH_LINK.lock().ok().and_then(|mut l| l.take())
}

fn cipher(room: &str, secret: &[u8]) -> XChaCha20Poly1305 {
    let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(room.as_bytes()), secret);
    let mut key = [0u8; 32];
    hk.expand(b"shellport-share-v1", &mut key).expect("32 bytes");
    XChaCha20Poly1305::new((&key).into())
}

fn seal(c: &XChaCha20Poly1305, plain: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut out = nonce.to_vec();
    out.extend(c.encrypt(XNonce::from_slice(&nonce), plain).unwrap_or_default());
    out
}

fn open(c: &XChaCha20Poly1305, data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 24 {
        return None;
    }
    c.decrypt(XNonce::from_slice(&data[..24]), &data[24..]).ok()
}

/// A small HTTP client for the relay on the person's server.
struct Relay {
    base: String,
    agent: ureq::Agent,
    room: String,
    token: Option<String>,
    /// Polls that failed one after the other (the other side is gone, or the network is).
    fails: std::sync::atomic::AtomicU32,
    /// The relay also serves the page that shows the session in a browser (see `make_web_link`).
    web: bool,
}

enum Poll {
    Items(Vec<(u64, Vec<u8>)>),
    Closed,
    Gone,
}

impl Relay {
    fn new(server: &str, allow_invalid: bool) -> Result<Relay, String> {
        let tls = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(allow_invalid)
            .danger_accept_invalid_hostnames(allow_invalid)
            .build()
            .map_err(|e| e.to_string())?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(45))
            .user_agent(&format!("Shellport/{}", env!("CARGO_PKG_VERSION")))
            .middleware(crate::sync::with_access_key)
            .build();
        Ok(Relay { base: crate::settings::normalize_server_url(server), agent, room: String::new(), token: None, fails: std::sync::atomic::AtomicU32::new(0), web: false })
    }

    /// Whether the server can pass shared sessions on (servers from before
    /// 1.1 don't say so and can't).
    fn can_share(&self) -> Result<bool, String> {
        self.features().map(|f| f.0)
    }

    /// What the server can do: pass shared sessions on, and show them in a browser (its page).
    fn features(&self) -> Result<(bool, bool), String> {
        match self.agent.get(&format!("{}/api/v1/info", self.base)).timeout(Duration::from_secs(20)).call() {
            Ok(r) => {
                let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
                let has = |name: &str| v["features"].as_array().is_some_and(|f| f.iter().any(|x| x.as_str() == Some(name)));
                Ok((has(shellport_proto::FEATURE_SHARE), has(shellport_proto::FEATURE_SHARE_WEB)))
            }
            Err(ureq::Error::Status(code, _)) => Err(format!("The server answered with error {code}.")),
            Err(e) => Err(format!("{UNREACHABLE} ({}). Check the network (or VPN) and the address.", short(&e.to_string()))),
        }
    }

    fn create(&mut self, account_token: &str) -> Result<(), String> {
        let (share, web) = self.features()?;
        if !share {
            return Err(SERVER_TOO_OLD.into());
        }
        self.web = web;
        let resp = match self.agent.post(&format!("{}/api/v1/share", self.base)).set("Authorization", &format!("Bearer {account_token}")).timeout(Duration::from_secs(20)).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(401, _)) => return Err("Sharing needs you to be signed in to your server. Sign in again under Settings → Account & sync.".into()),
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(405, _)) => return Err(SERVER_TOO_OLD.into()),
            Err(ureq::Error::Status(429, _)) => return Err("Too many shared sessions were started just now. Wait a minute and try again.".into()),
            Err(ureq::Error::Status(503, _)) => return Err("Your server is busy with other shared sessions. Try again later.".into()),
            Err(ureq::Error::Status(code, _)) => return Err(format!("Your server refused to start a shared session (error {code}).")),
            Err(e) => return Err(format!("{UNREACHABLE} ({}).", short(&e.to_string()))),
        };
        let v: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
        self.room = v["room"].as_str().unwrap_or_default().to_string();
        self.token = v["token"].as_str().map(str::to_string);
        if self.room.is_empty() {
            return Err("Your server did not start a shared session.".into());
        }
        Ok(())
    }

    fn send(&self, lane: &str, data: &[u8]) -> Result<(), u16> {
        let mut req = self.agent.post(&format!("{}/api/v1/share/{}/{lane}", self.base, self.room));
        if let Some(t) = &self.token {
            req = req.set("x-share-token", t);
        }
        match req.send_bytes(data) {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(code, _)) => Err(code),
            Err(_) => Err(0),
        }
    }

    fn poll(&self, lane: &str, since: u64) -> Poll {
        let mut req = self.agent.get(&format!("{}/api/v1/share/{}/{lane}", self.base, self.room)).query("since", &since.to_string());
        if let Some(t) = &self.token {
            req = req.set("x-share-token", t);
        }
        match req.call() {
            Ok(r) => {
                self.fails.store(0, Ordering::SeqCst);
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                if v["closed"].as_bool() == Some(true) {
                    return Poll::Closed;
                }
                let b64 = base64::engine::general_purpose::STANDARD;
                let items = v["items"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|i| Some((i["seq"].as_u64()?, b64.decode(i["data"].as_str()?).ok()?))).collect())
                    .unwrap_or_default();
                Poll::Items(items)
            }
            Err(ureq::Error::Status(404, _)) | Err(ureq::Error::Status(410, _)) | Err(ureq::Error::Status(403, _)) => Poll::Gone,
            Err(_) => {
                // the network hiccupped: try again shortly, but not forever (the other Shellport
                // may have been closed)
                if self.fails.fetch_add(1, Ordering::SeqCst) >= 30 {
                    return Poll::Gone;
                }
                std::thread::sleep(Duration::from_secs(2));
                Poll::Items(Vec::new())
            }
        }
    }

    fn close(&self) {
        let mut req = self.agent.delete(&format!("{}/api/v1/share/{}", self.base, self.room));
        if let Some(t) = &self.token {
            req = req.set("x-share-token", t);
        }
        let _ = req.call();
    }
}

fn short(s: &str) -> String {
    let s = s.lines().next().unwrap_or_default();
    if s.chars().count() > 120 {
        format!("{}…", s.chars().take(120).collect::<String>())
    } else {
        s.to_string()
    }
}

fn output_message(rows: u16, cols: u16, data: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(data.len() + 5);
    m.push(OUTPUT);
    m.extend_from_slice(&cols.to_be_bytes());
    m.extend_from_slice(&rows.to_be_bytes());
    m.extend_from_slice(data);
    m
}

/// Everything needed to draw the screen as it is now on another terminal:
/// contents, cursor, modes and the right screen buffer.
fn screen_snapshot(st: &TermState) -> Vec<u8> {
    let screen = st.parser.screen();
    let mut data = if screen.alternate_screen() { b"\x1b[?1049h".to_vec() } else { b"\x1b[?1049l".to_vec() };
    data.extend(screen.state_formatted());
    data
}

/// The sharing side of a session.
pub struct HostShare {
    pub code: String,
    /// The same, as a link that also names the server (see `make_link`, and `make_web_link` for the
    /// one that opens in any browser).
    pub link: String,
    /// The link opens in a browser (the relay serves the page for it).
    pub web: bool,
    /// Shared without a Shellport server: this PC is the relay, so the link is what the helper needs
    /// (the code alone would not say where to go).
    pub standalone: bool,
    /// Keeps this PC's own relay running while the session is shared.
    _local: Option<crate::share_local::LocalRelay>,
    pub allow_typing: Arc<AtomicBool>,
    pub helper_joined: Arc<AtomicBool>,
    /// Set when the server ended the session or could not be reached.
    pub ended: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    relay: Arc<Relay>,
    cipher: XChaCha20Poly1305,
    typing: Arc<Typing>,
}

/// Tells the helper whether they may type. Sends one at a time and reads the
/// switch while sending, so the last word the helper gets is the current one.
struct Typing {
    allow: Arc<AtomicBool>,
    lock: Mutex<()>,
}

impl Typing {
    fn tell(&self, relay: &Relay, c: &XChaCha20Poly1305) {
        let _one_at_a_time = self.lock.locked();
        let now = self.allow.load(Ordering::SeqCst);
        let _ = relay.send("out", &seal(c, &[TYPING, now as u8]));
    }
}

impl HostShare {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Lets the helper type, or makes them watch only; they hear of it at once.
    pub fn set_allow_typing(&self, on: bool) {
        self.allow_typing.store(on, Ordering::SeqCst);
        if self.helper_joined.load(Ordering::SeqCst) {
            let (relay, typing, c) = (self.relay.clone(), self.typing.clone(), self.cipher.clone());
            std::thread::spawn(move || typing.tell(&relay, &c));
        }
    }

    /// A sharing state that talks to nobody, for the screenshot checks.
    pub fn demo(code: &str) -> HostShare {
        let allow = Arc::new(AtomicBool::new(true));
        HostShare {
            code: code.to_string(),
            link: make_web_link("http://127.0.0.1:9", code),
            web: true,
            standalone: false,
            _local: None,
            allow_typing: allow.clone(),
            helper_joined: Arc::new(AtomicBool::new(false)),
            ended: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(true)),
            relay: Arc::new(Relay::new("http://127.0.0.1:9", false).expect("relay")),
            cipher: cipher("00000000", &[0; SECRET_BYTES]),
            typing: Arc::new(Typing { allow, lock: Mutex::new(()) }),
        }
    }

    /// Stops and tells the server right away (waits a moment at most), for
    /// when the app closes.
    pub fn end_now(&self) {
        self.stop();
        let relay = self.relay.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            relay.close();
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_millis(1500));
    }
}

impl Drop for HostShare {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts sharing `handle`'s terminal through `server` (talks to the server,
/// so call it off the UI thread).
pub fn start_host(server: &str, allow_invalid: bool, account_token: &str, handle: &TermHandle, ctx: egui::Context) -> Result<HostShare, String> {
    let mut relay = Relay::new(server, allow_invalid)?;
    relay.create(account_token)?;
    run_host(relay, crate::settings::normalize_server_url(server), None, handle, ctx)
}

/// Starts sharing the way that works from here: through the signed-in server when there is one and
/// it answers, otherwise from this PC (away from home, without the VPN, or without any server).
pub fn start_host_auto(via_server: Option<(String, String)>, allow_invalid: bool, handle: &TermHandle, ctx: egui::Context) -> Result<HostShare, String> {
    start_host_auto_with(via_server, allow_invalid, handle, ctx.clone(), || start_host_local(handle, ctx.clone()))
}

/// `start_host_auto` with the way of sharing from this PC given (the checks use the loopback address).
fn start_host_auto_with(via_server: Option<(String, String)>, allow_invalid: bool, handle: &TermHandle, ctx: egui::Context, local: impl FnOnce() -> Result<HostShare, String>) -> Result<HostShare, String> {
    match via_server {
        Some((server, token)) => match start_host(&server, allow_invalid, &token, handle, ctx) {
            Err(e) if e.starts_with(UNREACHABLE) => {
                crate::paths::log(&format!("share: the server did not answer ({e}), sharing from this PC instead"));
                local()
            }
            other => other,
        },
        None => local(),
    }
}

/// Starts sharing without any Shellport server: this PC passes the messages on itself while the
/// session is shared (see `share_local`). The link names this PC's address, so the helper must
/// be able to reach it, for example over a VPN into this network.
pub fn start_host_local(handle: &TermHandle, ctx: egui::Context) -> Result<HostShare, String> {
    let ip = crate::share_local::lan_address().ok_or("Shellport could not find this PC's network address. Connect to the network (or the VPN) and try again.")?;
    start_host_on("0.0.0.0", ip, handle, ctx)
}

/// `start_host_local` on a given address, with the address the link names.
fn start_host_on(bind: &str, ip: std::net::IpAddr, handle: &TermHandle, ctx: egui::Context) -> Result<HostShare, String> {
    let local = crate::share_local::LocalRelay::start_on(bind).map_err(|e| format!("Shellport could not open a port for sharing ({e})."))?;
    let mut relay = Relay::new(&format!("http://127.0.0.1:{}", local.port), false)?;
    relay.room = local.room.clone();
    relay.token = Some(local.token.clone());
    relay.web = true;
    let link_server = format!("http://{ip}:{}", local.port);
    run_host(relay, link_server, Some(local), handle, ctx)
}

/// The sharing itself, once there is a relay to pass messages through. `link_server` is the
/// address the helper reaches it by.
fn run_host(relay: Relay, link_server: String, local: Option<crate::share_local::LocalRelay>, handle: &TermHandle, ctx: egui::Context) -> Result<HostShare, String> {
    let web_link = relay.web;
    let mut secret = [0u8; SECRET_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let code = make_code(&relay.room, &secret);
    let c = cipher(&relay.room, &secret);
    let relay = Arc::new(relay);
    let stop = Arc::new(AtomicBool::new(false));
    let allow_typing = Arc::new(AtomicBool::new(true));
    let helper_joined = Arc::new(AtomicBool::new(false));
    let ended = Arc::new(Mutex::new(None));

    // everything the terminal shows from now on also goes to the helper
    let (tap_tx, tap_rx) = mpsc::channel::<Vec<u8>>();
    handle.state.locked().tap = Some(tap_tx);

    {
        let (relay, c, stop, state, ended, ctx) = (relay.clone(), c.clone(), stop.clone(), handle.state.clone(), ended.clone(), ctx.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok(first) = tap_rx.recv_timeout(Duration::from_millis(200)) else { continue };
                // gather what arrives together into one message
                let mut batch = first;
                std::thread::sleep(Duration::from_millis(30));
                while let Ok(more) = tap_rx.try_recv() {
                    batch.extend(more);
                    if batch.len() > 128 * 1024 {
                        break;
                    }
                }
                let (rows, cols) = state.locked().parser.screen().size();
                if let Err(code) = relay.send("out", &seal(&c, &output_message(rows, cols, &batch))) {
                    if matches!(code, 403 | 404 | 410) {
                        *ended.locked() = Some("Your server ended the shared session.".into());
                        ctx.request_repaint();
                        break;
                    }
                }
            }
            state.locked().tap = None;
            relay.close();
        });
    }
    let typing = Arc::new(Typing { allow: allow_typing.clone(), lock: Mutex::new(()) });
    {
        let (relay, c, stop, allow, joined, ended) = (relay.clone(), c.clone(), stop.clone(), allow_typing.clone(), helper_joined.clone(), ended.clone());
        let (handle, typing) = (handle.clone(), typing.clone());
        std::thread::spawn(move || {
            let mut since = 0;
            while !stop.load(Ordering::SeqCst) {
                match relay.poll("in", since) {
                    Poll::Gone | Poll::Closed => {
                        if !stop.load(Ordering::SeqCst) {
                            *ended.locked() = Some("Your server ended the shared session.".into());
                            ctx.request_repaint();
                        }
                        break;
                    }
                    Poll::Items(items) => {
                        for (seq, data) in items {
                            since = since.max(seq);
                            let Some(m) = open(&c, &data) else { continue };
                            match m.first() {
                                Some(&HELLO) => {
                                    joined.store(true, Ordering::SeqCst);
                                    // the helper starts from the screen as it is now; it goes
                                    // the same way as the output so nothing overtakes it
                                    let st = handle.state.locked();
                                    if let Some(tap) = &st.tap {
                                        let _ = tap.send(screen_snapshot(&st));
                                    }
                                    drop(st);
                                    typing.tell(&relay, &c);
                                    ctx.request_repaint();
                                }
                                Some(&INPUT) if allow.load(Ordering::SeqCst) && m.len() > 1 => handle.send(m[1..].to_vec()),
                                _ => {}
                            }
                        }
                    }
                }
            }
        });
    }
    // a link that opens in any browser when the relay has the page for it, otherwise one for the app
    let web = web_link;
    let link = if web { make_web_link(&link_server, &code) } else { make_link(&link_server, &code) };
    Ok(HostShare { code, link, web, standalone: local.is_some(), _local: local, allow_typing, helper_joined, ended, stop, relay, cipher: c, typing })
}

/// What the helper's side knows about a joined session.
#[derive(Clone)]
pub struct JoinInfo {
    pub code: String,
    /// TYPING_UNKNOWN, TYPING_ALLOWED or TYPING_DENIED.
    pub typing: Arc<AtomicU8>,
}

/// Joins a shared session: a terminal whose screen comes from the sharing
/// side and whose keys go back to it. Returns at once; connecting happens in
/// the background and shows in the terminal's status.
pub fn join(server: &str, allow_invalid: bool, code: &str, scrollback: usize, ctx: egui::Context) -> Result<(TermHandle, JoinInfo), String> {
    let (room, secret) = parse_code(code).ok_or("This is not a valid code. A code has 24 letters and digits, like 1A2B-3C4D-EFGH-JKLM-NPQR-STUV.")?;
    let mut relay = Relay::new(server, allow_invalid)?;
    relay.room = room.clone();
    let relay = Arc::new(relay);
    let c = cipher(&room, &secret);
    let mut st = TermState::new(24, 80, scrollback, None);
    st.status = TermStatus::Connecting("Joining the shared session…".into());
    st.fixed_size = true;
    let state = Arc::new(Mutex::new(st));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
    let handle = TermHandle { state: state.clone(), input: tx };
    let info = JoinInfo { code: make_code(&room, &secret), typing: Arc::new(AtomicU8::new(TYPING_UNKNOWN)) };
    let stop = Arc::new(AtomicBool::new(false));

    // keys typed here go to the sharing side
    {
        let (relay, c, stop, typing) = (relay.clone(), c.clone(), stop.clone(), info.typing.clone());
        std::thread::spawn(move || {
            while let Some(msg) = rx.blocking_recv() {
                match msg {
                    TermInput::Data(d) => {
                        if typing.load(Ordering::SeqCst) == TYPING_DENIED {
                            continue;
                        }
                        let mut m = vec![INPUT];
                        m.extend(d);
                        let _ = relay.send("in", &seal(&c, &m));
                    }
                    TermInput::Resize { .. } => {}
                    TermInput::Close => break,
                }
            }
            stop.store(true, Ordering::SeqCst);
        });
    }
    // the shared screen
    {
        let typing = info.typing.clone();
        std::thread::spawn(move || {
            let fail = |text: &str| {
                crate::paths::log(&format!("share: joining failed: {text}"));
                state.locked().status = TermStatus::Failed(text.into());
                ctx.request_repaint();
            };
            match relay.can_share() {
                Ok(true) => {}
                Ok(false) => return fail(SERVER_TOO_OLD),
                Err(e) => return fail(&e),
            }
            match relay.send("in", &seal(&c, &[HELLO])) {
                Ok(()) => {}
                Err(404) | Err(410) => return fail("No shared session has this code. It may have ended, or it was started on another server."),
                Err(0) => return fail("The shared session could not be reached. Check the network (or VPN), the address, and that the other Shellport is still sharing."),
                Err(code) => return fail(&format!("Your server refused to join the shared session (error {code}).")),
            }
            let mut since = 0;
            while !stop.load(Ordering::SeqCst) {
                match relay.poll("out", since) {
                    Poll::Gone => {
                        state.locked().status = TermStatus::Closed("The shared session has ended.".into());
                        break;
                    }
                    Poll::Closed => {
                        state.locked().status = TermStatus::Closed("The other side stopped sharing.".into());
                        break;
                    }
                    Poll::Items(items) => {
                        for (seq, data) in items {
                            since = since.max(seq);
                            let Some(m) = open(&c, &data) else { continue };
                            match m.first() {
                                Some(&OUTPUT) if m.len() >= 5 => {
                                    let cols = u16::from_be_bytes([m[1], m[2]]);
                                    let rows = u16::from_be_bytes([m[3], m[4]]);
                                    let mut st = state.locked();
                                    if (rows, cols) != st.parser.screen().size() && rows > 1 && cols > 1 {
                                        st.parser.set_size(rows, cols);
                                    }
                                    st.feed(&m[5..]);
                                    st.status = TermStatus::Connected;
                                }
                                Some(&TYPING) if m.len() >= 2 => {
                                    typing.store(if m[1] == 1 { TYPING_ALLOWED } else { TYPING_DENIED }, Ordering::SeqCst);
                                }
                                _ => {}
                            }
                        }
                        ctx.request_repaint();
                    }
                }
            }
            ctx.request_repaint();
        });
    }
    Ok((handle, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_messages() {
        let secret = [7u8, 1, 200, 3, 99, 250, 0, 17, 42, 128];
        let code = make_code("1A2B3C4D", &secret);
        assert_eq!(code.len(), 24 + 5);
        let (room, s) = parse_code(&code.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(room, "1A2B3C4D");
        assert_eq!(s, secret);
        assert!(parse_code("1A2B-3C4D").is_none());
        assert!(parse_code("ZZZZ-ZZZZ-AAAA-AAAA-AAAA-AAAA").is_none());
        // the search field tells codes from addresses
        assert!(looks_like_code(&code));
        assert!(looks_like_code(&format!("  {}  ", code.to_lowercase())));
        assert!(!looks_like_code("root@192.168.1.10"));
        assert!(!looks_like_code("ssh admin@nas.local -p 2222"));
        assert!(!looks_like_code("server.example.org"));
        // the link carries the server along with the code
        let link = make_link("http://192.168.1.20:18080", &code);
        assert_eq!(link, format!("shellport://join?server=http://192.168.1.20:18080&code={code}"));
        assert_eq!(parse_link(&link), Some(("http://192.168.1.20:18080".to_string(), code.clone())));
        assert_eq!(parse_link(&format!("  SHELLPORT://join/?code={}&server=https%3A%2F%2Fsync.example.org ", code.to_lowercase())), Some(("https://sync.example.org".to_string(), code.clone())));
        assert!(looks_like_link(&link));
        // the link that opens in a browser, too
        let web = make_web_link("http://192.168.1.20:18080/", &code);
        assert_eq!(web, format!("http://192.168.1.20:18080/join#{code}"));
        assert_eq!(parse_link(&web), Some(("http://192.168.1.20:18080".to_string(), code.clone())));
        assert_eq!(parse_link(&format!(" HTTPS://sync.example.org/join/#{} ", code.to_lowercase())), Some(("HTTPS://sync.example.org".to_string(), code.clone())));
        assert!(parse_link(&format!("http://h.example/other#{code}")).is_none());
        assert!(parse_link("http://h.example/join#1234").is_none());
        assert!(parse_link(&format!("ftp://h.example/join#{code}")).is_none());
        assert!(!looks_like_code(&web));
        assert!(!looks_like_link("shellport://join?server=http://x:1&code=1234"));
        assert!(!looks_like_link(&format!("shellport://join?code={code}")));
        assert!(!looks_like_link(&code));
        assert!(!looks_like_code(&link));
        assert!(parse_link("shellport://join?server=a b&code=x").is_none());
        let c = cipher(&room, &s);
        let sealed = seal(&c, b"Ohello");
        assert_eq!(open(&c, &sealed).unwrap(), b"Ohello");
        // another code cannot read it, and changed bytes are refused
        let other = cipher(&room, &[0u8; 10]);
        assert!(open(&other, &sealed).is_none());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open(&c, &bent).is_none());
    }

    /// A check by hand against the real account and server of this PC (needs Shellport unlocked):
    /// `cargo test live_share_probe -- --ignored --nocapture`. It starts a shared session, watches
    /// it for a while and stops it again.
    #[test]
    #[ignore]
    fn live_share_probe() {
        let _vault = crate::store::Vault::open_for_agent().expect("the vault (unlock Shellport first)");
        let acc = crate::sync::Account::load().expect("a signed-in account");
        println!("server: {}", acc.server);
        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
        let (tx, _typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        let started = std::time::Instant::now();
        match start_host(&acc.server, false, &acc.token, &host, ctx.clone()) {
            Ok(share) => {
                println!("started after {:?}", started.elapsed());
                state.lock().unwrap().feed(b"probe line\r\n");
                // a helper joins by the link, as another Shellport would
                let (server, code) = parse_link(&share.link).expect("a link");
                println!("link names {server}");
                let t = std::time::Instant::now();
                let (guest, _info) = join(&server, false, &code, 100, ctx.clone()).expect("join");
                for _ in 0..200 {
                    if guest.state.lock().unwrap().parser.screen().contents().contains("probe line") {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                println!("helper status {:?} after {:?}, sees the line: {}", guest.status(), t.elapsed(), guest.state.lock().unwrap().parser.screen().contents().contains("probe line"));
                for i in 0..5 {
                    std::thread::sleep(Duration::from_secs(3));
                    let ended = share.ended.lock().unwrap().clone();
                    println!("{}s: ended = {:?}", (i + 1) * 3, ended);
                    if ended.is_some() {
                        break;
                    }
                }
                share.stop();
            }
            Err(e) => println!("failed after {:?}: {e}", started.elapsed()),
        }
    }

    /// The same check as `live_share_probe`, but with the real account's server not answering (as
    /// away from home): sharing must fall back to this PC and still work.
    #[test]
    #[ignore]
    fn live_share_falls_back_when_the_server_does_not_answer() {
        let _vault = crate::store::Vault::open_for_agent().expect("the vault (unlock Shellport first)");
        let acc = crate::sync::Account::load().expect("a signed-in account");
        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
        let (tx, _typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        state.lock().unwrap().feed(b"fallback line\r\n");
        let started = std::time::Instant::now();
        let share = start_host_auto_with(Some((acc.server.clone(), acc.token.clone())), false, &host, ctx.clone(), || start_host_on("127.0.0.1", std::net::Ipv4Addr::LOCALHOST.into(), &host, ctx.clone())).expect("sharing");
        println!("started after {:?}, standalone: {}", started.elapsed(), share.standalone);
        let (server, code) = parse_link(&share.link).expect("a link");
        println!("link names {server}");
        let (guest, _) = join(&server, false, &code, 100, ctx.clone()).expect("join");
        for _ in 0..100 {
            if guest.state.lock().unwrap().parser.screen().contents().contains("fallback line") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("helper sees the line: {}", guest.state.lock().unwrap().parser.screen().contents().contains("fallback line"));
        share.stop();
    }

    /// With a server that does not answer, sharing falls back to this PC, within seconds.
    #[test]
    fn an_unreachable_server_makes_sharing_fall_back_to_this_pc() {
        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
        let (tx, _typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        // a port nobody listens on: the connection is refused at once
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let started = std::time::Instant::now();
        let share = start_host_auto_with(Some((format!("http://127.0.0.1:{dead}"), "token".into())), false, &host, ctx.clone(), || start_host_on("127.0.0.1", std::net::Ipv4Addr::LOCALHOST.into(), &host, ctx.clone())).expect("falls back");
        assert!(share.standalone, "it is shared from this PC");
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    /// For looking at the page in a real browser: shares a terminal with some colourful output on
    /// the loopback address for two minutes and prints the link. `cargo test serve_a_session_for_the_browser -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn serve_a_session_for_the_browser() {
        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(18, 70, 100, None)));
        let (tx, mut typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        state.lock().unwrap().feed(b"\x1b[1;32mdemo@server\x1b[0m:\x1b[1;34m~\x1b[0m$ docker ps\r\nCONTAINER ID   IMAGE         STATUS\r\n4d36bf73e6f0   nodejs_22     \x1b[32mUp 5 hours\x1b[0m\r\n18d2bc6b8b9a   mariadb_10    \x1b[31mExited (1)\x1b[0m\r\n\x1b[1;32mdemo@server\x1b[0m:\x1b[1;34m~\x1b[0m$ ");
        let share = start_host_on("127.0.0.1", std::net::Ipv4Addr::LOCALHOST.into(), &host, ctx).expect("start sharing");
        println!("LINK {}", share.link);
        if let Ok(path) = std::env::var("SHELLPORT_DEMO_LINK_FILE") {
            let _ = std::fs::write(path, &share.link);
        }
        for _ in 0..180 {
            std::thread::sleep(Duration::from_secs(1));
            while let Ok(TermInput::Data(d)) = typed.try_recv() {
                println!("TYPED {:?}", String::from_utf8_lossy(&d));
                state.lock().unwrap().feed(&d);
            }
        }
        share.stop();
    }

    /// What the page in the browser does, with the same crypto and protocol (share-core.js, run
    /// in Node): it joins by the link, sees the screen, and types into the shared terminal. Skipped
    /// where Node is not installed.
    #[test]
    fn the_browser_side_joins_by_the_link_and_types() {
        if std::process::Command::new("node").arg("--version").output().is_err() {
            eprintln!("node is not installed, skipping");
            return;
        }
        let web = concat!(env!("CARGO_MANIFEST_DIR"), "/crates/proto/web");
        // the scripts of the page are valid JavaScript, and the crypto matches the published test values
        for file in ["share-core.js", "viewer.js", "selftest.js"] {
            let ok = std::process::Command::new("node").args(["--check", &format!("{web}/{file}")]).status().unwrap().success();
            assert!(ok, "{file} has a syntax error");
        }
        assert!(std::process::Command::new("node").arg(format!("{web}/selftest.js")).status().unwrap().success(), "the crypto self-test failed");

        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
        let (tx, mut typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        state.lock().unwrap().feed(b"line for the browser\r\n");
        let share = start_host_on("127.0.0.1", std::net::Ipv4Addr::LOCALHOST.into(), &host, ctx.clone()).expect("start sharing");
        assert!(share.web && share.link.starts_with("http://127.0.0.1:") && share.link.contains("/join#"), "{}", share.link);
        let (server, code) = parse_link(&share.link).expect("a link");

        let out = std::process::Command::new("node").args([&format!("{web}/viewer-e2e.js"), &server, &code, "uname\r", "4"]).output().expect("node ran");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
        assert!(v["screen"].as_str().unwrap().contains("line for the browser"), "the browser saw the screen: {v}");
        assert_eq!(v["state"], "live");
        assert_eq!(v["typingAllowed"], true);
        assert_eq!(v["size"], serde_json::json!([12, 50]), "the browser takes the shared size");
        let mut got = Vec::new();
        while let Ok(TermInput::Data(d)) = typed.try_recv() {
            got.extend(d);
        }
        assert_eq!(got, b"uname\r", "what the browser typed reached the shared terminal");
        share.stop();
    }

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        for _ in 0..100 {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("timed out waiting: {what}");
    }

    /// Sharing needs no Shellport server: this PC passes the messages on, and the helper joins by
    /// the link.
    #[test]
    fn sharing_without_a_server() {
        let ctx = egui::Context::default();
        let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
        let (tx, mut typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
        let host = TermHandle { state: state.clone(), input: tx };
        state.lock().unwrap().status = TermStatus::Connected;
        state.lock().unwrap().feed(b"before sharing\r\n");
        let share = start_host_on("127.0.0.1", std::net::Ipv4Addr::LOCALHOST.into(), &host, ctx.clone()).expect("start sharing");
        assert!(share.standalone);

        // the link names this PC and carries the code
        let (server, code) = parse_link(&share.link).expect("a link");
        assert!(server.starts_with("http://127.0.0.1:"), "{server}");
        assert_eq!(code, share.code);

        let (guest, info) = join(&server, false, &code, 100, ctx.clone()).expect("join");
        let screen = |h: &TermHandle| h.state.lock().unwrap().parser.screen().contents();
        wait_for("helper sees the screen", || screen(&guest).contains("before sharing"));
        assert_eq!(guest.status(), TermStatus::Connected);
        assert!(share.helper_joined.load(Ordering::SeqCst));

        // live output goes over, and the helper's keys come back
        state.lock().unwrap().feed(b"$ ls\r\nfile-a  file-b\r\n");
        wait_for("live output", || screen(&guest).contains("file-b"));
        wait_for("helper told they may type", || info.typing.load(Ordering::SeqCst) == TYPING_ALLOWED);
        guest.send(b"whoami\r".to_vec());
        let mut got = Vec::new();
        for _ in 0..100 {
            while let Ok(TermInput::Data(d)) = typed.try_recv() {
                got.extend(d);
            }
            if got == b"whoami\r" {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(got, b"whoami\r");

        // a wrong code reads nothing
        let mut wrong = code.clone();
        let last = if wrong.ends_with('A') { "B" } else { "A" };
        wrong.replace_range(wrong.len() - 1.., last);
        let (outsider, _) = join(&server, false, &wrong, 100, ctx.clone()).expect("join call");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!screen(&outsider).contains("file-b"));
        outsider.close();

        // stopping ends it for the helper
        share.stop();
        drop(share);
        wait_for("helper sees the end", || matches!(guest.status(), TermStatus::Closed(_)));
        wait_for("the terminal is no longer copied", || state.lock().unwrap().tap.is_none());
    }

    #[test]
    fn snapshot_redraws_the_screen() {
        let mut a = TermState::new(10, 40, 100, None);
        a.feed(b"hello \x1b[1;31mred\x1b[0m\r\n\x1b[?1hsecond line");
        let mut b = TermState::new(10, 40, 100, None);
        b.feed(b"old junk everywhere\r\nmore junk");
        b.feed(&screen_snapshot(&a));
        assert_eq!(a.parser.screen().contents(), b.parser.screen().contents());
        assert_eq!(a.parser.screen().cursor_position(), b.parser.screen().cursor_position());
        assert!(b.parser.screen().application_cursor());
        // full-screen programs too
        a.feed(b"\x1b[?1049h\x1b[2J\x1b[Htop view");
        b.feed(&screen_snapshot(&a));
        assert!(b.parser.screen().alternate_screen());
        assert_eq!(b.parser.screen().contents(), "top view");
    }
}
