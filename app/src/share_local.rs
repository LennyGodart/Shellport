//! Sharing a terminal without a Shellport server. The PC that shares passes the messages on
//! itself: a very small web server, which answers exactly what the relay on a Shellport server
//! answers (see `server/src/share.rs`), so the helper joins the same way and the same code
//! and encryption apply. It only runs while a session is shared, holds one room, and only
//! ever sees messages the code's key has sealed.
//!
//! The helper reaches it by the address in the link (this PC's network address and the port),
//! so both PCs must be able to reach each other, for example over a VPN into the same network.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use rand::RngCore;

const MAX_MESSAGE: usize = 256 * 1024;
const KEEP: usize = 2000;
const KEEP_BYTES: usize = 4 * 1024 * 1024;
/// How long a poll waits for something new.
const WAIT: Duration = Duration::from_secs(25);
/// Many helpers are not expected; this keeps a stranger from using up the PC's threads.
const MAX_CONNECTIONS: usize = 24;
const MAX_HEAD: usize = 16 * 1024;
/// After sharing ends the answer "ended" stays available a little while, so the helper learns of it.
const GRACE: Duration = Duration::from_secs(60);

struct Lane {
    items: VecDeque<(u64, Vec<u8>)>,
    bytes: usize,
    seq: u64,
}

impl Lane {
    fn new() -> Lane {
        Lane { items: VecDeque::new(), bytes: 0, seq: 0 }
    }

    fn push(&mut self, data: Vec<u8>) -> u64 {
        self.seq += 1;
        self.bytes += data.len();
        self.items.push_back((self.seq, data));
        while self.items.len() > KEEP || (self.bytes > KEEP_BYTES && self.items.len() > 1) {
            if let Some((_, old)) = self.items.pop_front() {
                self.bytes -= old.len();
            }
        }
        self.seq
    }

    fn since(&self, n: u64) -> Vec<(u64, Vec<u8>)> {
        self.items.iter().filter(|(s, _)| *s > n).cloned().collect()
    }
}

struct Room {
    out: Lane,
    input: Lane,
    closed: bool,
}

struct Shared {
    room: String,
    token: String,
    state: Mutex<Room>,
    changed: Condvar,
}

/// The relay of this PC, while a session is shared.
pub struct LocalRelay {
    pub port: u16,
    pub room: String,
    pub token: String,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode_upper(b)
}

impl LocalRelay {

    /// The same on one address (the checks use the loopback address, so no firewall asks).
    pub fn start_on(address: &str) -> std::io::Result<LocalRelay> {
        let listener = TcpListener::bind((address, 0))?;
        let port = listener.local_addr()?.port();
        let (room, token) = (random_hex(4), random_hex(16));
        let shared = Arc::new(Shared {
            room: room.clone(),
            token: token.clone(),
            state: Mutex::new(Room { out: Lane::new(), input: Lane::new(), closed: false }),
            changed: Condvar::new(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (shared, stop) = (shared.clone(), stop.clone());
            let active = Arc::new(AtomicUsize::new(0));
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(conn) = conn else { continue };
                    if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        active.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let (shared, active) = (shared.clone(), active.clone());
                    std::thread::spawn(move || {
                        handle(conn, &shared);
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            });
        }
        Ok(LocalRelay { port, room, token, shared, stop })
    }

    /// Marks the session as ended (helpers see it at once).
    pub fn close(&self) {
        close(&self.shared);
    }
}

impl Drop for LocalRelay {
    fn drop(&mut self) {
        self.close();
        // the door stays open for a minute so the helper still hears that it ended
        let (stop, port) = (self.stop.clone(), self.port);
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            stop.store(true, Ordering::SeqCst);
            // wakes the waiting accept so the thread ends
            let _ = TcpStream::connect(("127.0.0.1", port));
        });
    }
}

fn close(s: &Shared) {
    s.state.lock().unwrap().closed = true;
    s.changed.notify_all();
}

/// This PC's address on the network it reaches others by (the way out to the world, or to a
/// VPN), for the link. `None` when there is no network.
pub fn lan_address() -> Option<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    // nothing is sent: connecting a UDP socket only picks the route
    sock.connect("192.0.2.1:9").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

struct Request {
    method: String,
    path: String,
    query: String,
    token: Option<String>,
    body: Vec<u8>,
    /// The body was larger than a message may be (it was not kept).
    too_large: bool,
}

fn read_request(s: &mut TcpStream) -> Option<Request> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let (mut length, mut token) = (0usize, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().ok()?,
            "x-share-token" => token = Some(value.trim().to_string()),
            _ => {}
        }
    }
    let too_large = length > MAX_MESSAGE + 1024;
    let mut body = buf[head_end + 4..].to_vec();
    // a body that is too large is read and thrown away (up to a limit), so the sender gets the
    // answer instead of a broken connection
    let want = if too_large { length.min(4 * 1024 * 1024) } else { length };
    let mut got = body.len();
    while got < want {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        got += n;
        if !too_large {
            body.extend_from_slice(&chunk[..n]);
        }
    }
    if too_large {
        body.clear();
    } else {
        body.truncate(length);
    }
    Some(Request { method, path, query, token, body, too_large })
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        403 => "Forbidden",
        404 => "Not Found",
        410 => "Gone",
        413 => "Payload Too Large",
        _ => "Bad Request",
    }
}

fn error(code: u16, msg: &str) -> (u16, String) {
    (code, serde_json::json!({ "error": msg }).to_string())
}

fn handle(mut s: TcpStream, shared: &Shared) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(30)));
    let Some(req) = read_request(&mut s) else { return };
    // the page that shows the session in a browser (see the proto crate's `web`), for a helper
    // whose Shellport cannot join by the link
    if req.method == "GET" {
        if let Some(a) = shellport_proto::web::asset(&req.path) {
            let mut head = format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n", a.content_type, a.body.len());
            for (k, v) in shellport_proto::web::SECURITY_HEADERS {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("\r\n");
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(a.body);
            let _ = s.flush();
            return;
        }
    }
    let (code, body) = route(shared, req);
    let text = format!("HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", reason(code), body.len());
    let _ = s.write_all(text.as_bytes());
    let _ = s.flush();
}

fn token_ok(shared: &Shared, req: &Request) -> bool {
    req.token.as_deref() == Some(shared.token.as_str())
}

fn route(shared: &Shared, req: Request) -> (u16, String) {
    if req.too_large {
        return error(413, "message too large");
    }
    if req.method == "GET" && req.path == "/api/v1/info" {
        return (200, serde_json::json!({ "features": [shellport_proto::FEATURE_SHARE, shellport_proto::FEATURE_SHARE_WEB] }).to_string());
    }
    let Some(rest) = req.path.strip_prefix("/api/v1/share/") else {
        return error(404, "not found");
    };
    let mut parts = rest.split('/');
    let room = parts.next().unwrap_or_default();
    let lane = parts.next();
    if !room.eq_ignore_ascii_case(&shared.room) {
        return error(404, "no such shared session");
    }
    match (req.method.as_str(), lane) {
        ("DELETE", None) => {
            if !token_ok(shared, &req) {
                return error(403, "not the sharing side");
            }
            close(shared);
            (204, String::new())
        }
        ("POST", Some(l @ ("out" | "in"))) => {
            // the sharing side sends on "out" and has to show the token; the helper sends on "in"
            if l == "out" && !token_ok(shared, &req) {
                return error(403, "not the sharing side");
            }
            if req.body.is_empty() || req.body.len() > MAX_MESSAGE {
                return error(413, "message too large");
            }
            let mut st = shared.state.lock().unwrap();
            if st.closed {
                return error(410, "the shared session has ended");
            }
            let seq = if l == "out" { st.out.push(req.body) } else { st.input.push(req.body) };
            drop(st);
            shared.changed.notify_all();
            (200, serde_json::json!({ "seq": seq }).to_string())
        }
        ("GET", Some(l @ ("out" | "in"))) => {
            // the sharing side reads "in" and has to show the token; the helper reads "out"
            if l == "in" && !token_ok(shared, &req) {
                return error(403, "not the sharing side");
            }
            let since: u64 = req.query.split('&').find_map(|p| p.strip_prefix("since=")).and_then(|v| v.parse().ok()).unwrap_or(0);
            poll(shared, l == "out", since)
        }
        _ => error(404, "not found"),
    }
}

/// Answers at once when there is something after `since` (or the session ended), otherwise waits
/// up to `WAIT` for it.
fn poll(shared: &Shared, out: bool, since: u64) -> (u16, String) {
    let deadline = Instant::now() + WAIT;
    let mut st = shared.state.lock().unwrap();
    loop {
        let items = if out { st.out.since(since) } else { st.input.since(since) };
        if !items.is_empty() || st.closed {
            let b64 = base64::engine::general_purpose::STANDARD;
            let list: Vec<serde_json::Value> = items.into_iter().map(|(seq, d)| serde_json::json!({ "seq": seq, "data": b64.encode(d) })).collect();
            return (200, serde_json::json!({ "items": list, "closed": st.closed }).to_string());
        }
        let now = Instant::now();
        if now >= deadline {
            return (200, serde_json::json!({ "items": [], "closed": false }).to_string());
        }
        st = shared.changed.wait_timeout(st, deadline - now).unwrap().0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(port: u16, method: &str, path: &str, token: Option<&str>, body: &[u8]) -> (u16, String) {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
        let url = format!("http://127.0.0.1:{port}{path}");
        let mut req = agent.request(method, &url);
        if let Some(t) = token {
            req = req.set("x-share-token", t);
        }
        let r = if body.is_empty() && method != "POST" { req.call() } else { req.send_bytes(body) };
        match r {
            Ok(r) => {
                let code = r.status();
                (code, r.into_string().unwrap_or_default())
            }
            Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn the_relay_passes_messages_both_ways_and_guards_its_sides() {
        let relay = LocalRelay::start_on("127.0.0.1").unwrap();
        let (port, room, token) = (relay.port, relay.room.clone(), relay.token.clone());
        assert_eq!(room.len(), 8);
        // it says it can pass sessions on
        let (code, body) = call(port, "GET", "/api/v1/info", None, b"");
        assert_eq!(code, 200);
        assert!(body.contains("share"));
        // the helper reads "out" without a token; the sharing side needs it to write there
        assert_eq!(call(port, "POST", &format!("/api/v1/share/{room}/out"), None, b"x").0, 403);
        assert_eq!(call(port, "POST", &format!("/api/v1/share/{room}/out"), Some(&token), b"screen").0, 200);
        let (code, body) = call(port, "GET", &format!("/api/v1/share/{}/out?since=0", room.to_lowercase()), None, b"");
        assert_eq!(code, 200);
        assert!(body.contains("\"seq\":1") && body.contains("\"closed\":false"));
        // the helper writes "in" without a token; only the sharing side reads it
        assert_eq!(call(port, "POST", &format!("/api/v1/share/{room}/in"), None, b"keys").0, 200);
        assert_eq!(call(port, "GET", &format!("/api/v1/share/{room}/in?since=0"), None, b"").0, 403);
        assert_eq!(call(port, "GET", &format!("/api/v1/share/{room}/in?since=0"), Some(&token), b"").0, 200);
        // another room is not here, and too much is refused
        assert_eq!(call(port, "GET", "/api/v1/share/00000000/out?since=0", None, b"").0, 404);
        assert_eq!(call(port, "POST", &format!("/api/v1/share/{room}/in"), None, &vec![1u8; MAX_MESSAGE + 1]).0, 413);
        // only the sharing side ends it; then nothing is accepted and readers are told
        assert_eq!(call(port, "DELETE", &format!("/api/v1/share/{room}"), None, b"").0, 403);
        assert_eq!(call(port, "DELETE", &format!("/api/v1/share/{room}"), Some(&token), b"").0, 204);
        assert_eq!(call(port, "POST", &format!("/api/v1/share/{room}/in"), None, b"late").0, 410);
        let (_, body) = call(port, "GET", &format!("/api/v1/share/{room}/out?since=1"), None, b"");
        assert!(body.contains("\"closed\":true"), "{body}");
    }

    /// The page for browsers is served, with files that match, a policy that forbids inline script,
    /// and nothing else is served.
    #[test]
    fn the_browser_page_is_served() {
        let relay = LocalRelay::start_on("127.0.0.1").unwrap();
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
        let get = |p: &str| agent.get(&format!("http://127.0.0.1:{}{p}", relay.port)).call();
        let page = get("/join").unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.header("content-type").unwrap().starts_with("text/html"));
        assert!(page.header("content-security-policy").unwrap().contains("script-src 'self'"));
        assert_eq!(page.header("cache-control"), Some("no-store"));
        let html = page.into_string().unwrap();
        assert!(html.contains("/join/viewer.js"));
        for (path, kind) in [("/join/xterm.js", "javascript"), ("/join/share-core.js", "javascript"), ("/join/viewer.js", "javascript"), ("/join/viewer.css", "css"), ("/join/xterm.css", "css")] {
            let r = get(path).unwrap();
            assert!(r.header("content-type").unwrap().contains(kind), "{path}");
            let want = shellport_proto::web::asset(path).unwrap().body.len();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            assert_eq!(body.len(), want, "{path} arrives whole");
        }
        assert!(matches!(get("/join/secret.txt"), Err(ureq::Error::Status(404, _))));
        assert!(matches!(get("/"), Err(ureq::Error::Status(404, _))));
        // it says it can show the session in a browser
        let info = get("/api/v1/info").unwrap().into_string().unwrap();
        assert!(info.contains("share-web"));
    }

    #[test]
    fn a_waiting_poll_wakes_when_something_arrives() {
        let relay = LocalRelay::start_on("127.0.0.1").unwrap();
        let (port, room, token) = (relay.port, relay.room.clone(), relay.token.clone());
        let r = room.clone();
        let waiter = std::thread::spawn(move || call(port, "GET", &format!("/api/v1/share/{r}/out?since=0"), None, b""));
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        call(port, "POST", &format!("/api/v1/share/{room}/out"), Some(&token), b"now");
        let (code, body) = waiter.join().unwrap();
        assert_eq!(code, 200);
        assert!(body.contains("\"seq\":1"));
        assert!(started.elapsed() < Duration::from_secs(5), "it did not wait out the full time");
    }
}
