//! Console sharing relay. Someone who needs help shares a terminal; the
//! helper joins with a code. The server only passes encrypted messages
//! between the two (the key is part of the code and never reaches it) and
//! forgets rooms that are closed, idle or old.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use tokio::sync::watch;

use crate::api::Shared;

const MAX_ROOMS: usize = 32;
const MAX_MESSAGE: usize = 256 * 1024;
/// Messages and bytes kept per direction (late readers get what is still
/// there; the sharing side sends a fresh screen when a helper joins).
const KEEP: usize = 2000;
const KEEP_BYTES: usize = 4 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(20 * 60);
const MAX_AGE: Duration = Duration::from_secs(12 * 3600);
/// How long a poll waits for something new.
const WAIT: Duration = Duration::from_secs(25);
const TOKEN_HEADER: &str = "x-share-token";

struct Lane {
    items: VecDeque<(u64, Vec<u8>)>,
    bytes: usize,
    seq: watch::Sender<u64>,
}

impl Lane {
    fn new() -> Lane {
        Lane { items: VecDeque::new(), bytes: 0, seq: watch::channel(0).0 }
    }

    fn push(&mut self, data: Vec<u8>) -> u64 {
        let next = *self.seq.borrow() + 1;
        self.bytes += data.len();
        self.items.push_back((next, data));
        while self.items.len() > KEEP || (self.bytes > KEEP_BYTES && self.items.len() > 1) {
            if let Some((_, old)) = self.items.pop_front() {
                self.bytes -= old.len();
            }
        }
        self.seq.send_replace(next);
        next
    }

    fn since(&self, n: u64) -> Vec<(u64, Vec<u8>)> {
        self.items.iter().filter(|(s, _)| *s > n).cloned().collect()
    }
}

struct Room {
    token: String,
    /// host -> helper (terminal output)
    out: Lane,
    /// helper -> host (keys, requests)
    input: Lane,
    created: Instant,
    last: Instant,
    closed: bool,
}

#[derive(Default)]
pub struct Shares {
    rooms: Mutex<HashMap<String, Room>>,
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode_upper(b)
}

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(serde_json::json!({ "error": msg }))).into_response()
}

/// The page that shows a shared session in any browser, and the files it loads. The browser opens
/// it by the link of the session (`/join#code`); the code after the `#` never reaches the server.
/// Behind an access key it is not offered: a browser cannot send the key.
async fn web(State(s): State<Shared>, uri: axum::http::Uri) -> Response {
    if s.cfg.access_key.is_some() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(asset) = shellport_proto::web::asset(uri.path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut r = (StatusCode::OK, asset.body).into_response();
    let h = r.headers_mut();
    h.insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static(asset.content_type));
    for (k, v) in shellport_proto::web::SECURITY_HEADERS {
        h.insert(axum::http::HeaderName::from_static(k), axum::http::HeaderValue::from_static(v));
    }
    r
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/join", get(web))
        .route("/join/", get(web))
        .route("/join/:file", get(web))
        .route("/api/v1/share", post(create))
        .route("/api/v1/share/:room", axum::routing::delete(close))
        .route(
            "/api/v1/share/:room/out",
            post(post_out).layer(DefaultBodyLimit::max(MAX_MESSAGE + 1024)).get(get_out),
        )
        .route(
            "/api/v1/share/:room/in",
            post(post_in).layer(DefaultBodyLimit::max(MAX_MESSAGE + 1024)).get(get_in),
        )
}

async fn create(State(s): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    // only someone signed in to this server can start a shared session, so
    // strangers cannot use it as a relay; helpers joining need no account
    // (they hold the code)
    if crate::api::authenticate(&s, &headers).await.is_err() {
        return err(StatusCode::UNAUTHORIZED, "sign in to your server to share a session");
    }
    let ip = crate::api::client_ip(&s, &headers, &peer);
    if !s.auth_limiter.check(&format!("share:{ip}")) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many shared sessions started, wait a minute");
    }
    let mut rooms = s.shares.rooms.lock().unwrap();
    rooms.retain(|_, r| !(r.closed && r.last.elapsed() > Duration::from_secs(60)) && r.last.elapsed() < IDLE && r.created.elapsed() < MAX_AGE);
    if rooms.len() >= MAX_ROOMS {
        return err(StatusCode::SERVICE_UNAVAILABLE, "too many shared sessions at once");
    }
    let mut id = random_hex(4);
    while rooms.contains_key(&id) {
        id = random_hex(4);
    }
    let token = random_hex(16);
    let now = Instant::now();
    rooms.insert(id.clone(), Room { token: token.clone(), out: Lane::new(), input: Lane::new(), created: now, last: now, closed: false });
    Json(serde_json::json!({ "room": id, "token": token })).into_response()
}

fn token_ok(room: &Room, headers: &HeaderMap) -> bool {
    headers.get(TOKEN_HEADER).and_then(|v| v.to_str().ok()).map(|t| t == room.token).unwrap_or(false)
}

#[derive(Deserialize)]
struct Since {
    #[serde(default)]
    since: u64,
}

async fn post_out(State(s): State<Shared>, Path(room): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    push(&s, &room, Some(&headers), body, true)
}

async fn post_in(State(s): State<Shared>, Path(room): Path<String>, body: Bytes) -> Response {
    push(&s, &room, None, body, false)
}

fn push(s: &Shared, room: &str, headers: Option<&HeaderMap>, body: Bytes, out: bool) -> Response {
    if body.is_empty() || body.len() > MAX_MESSAGE {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "message too large");
    }
    let mut rooms = s.shares.rooms.lock().unwrap();
    let Some(r) = rooms.get_mut(&room.to_uppercase()) else {
        return err(StatusCode::NOT_FOUND, "no such shared session");
    };
    if r.closed {
        return err(StatusCode::GONE, "the shared session has ended");
    }
    if let Some(h) = headers {
        if !token_ok(r, h) {
            return err(StatusCode::FORBIDDEN, "not the sharing side");
        }
    }
    r.last = Instant::now();
    let seq = if out { r.out.push(body.to_vec()) } else { r.input.push(body.to_vec()) };
    Json(serde_json::json!({ "seq": seq })).into_response()
}

async fn get_out(State(s): State<Shared>, Path(room): Path<String>, Query(q): Query<Since>) -> Response {
    poll(&s, &room, None, q.since, true).await
}

async fn get_in(State(s): State<Shared>, Path(room): Path<String>, headers: HeaderMap, Query(q): Query<Since>) -> Response {
    poll(&s, &room, Some(&headers), q.since, false).await
}

/// Answers at once when there is something after `since`, otherwise waits
/// up to `WAIT` for it.
async fn poll(s: &Shared, room: &str, headers: Option<&HeaderMap>, since: u64, out: bool) -> Response {
    let room = room.to_uppercase();
    let mut rx = {
        let mut rooms = s.shares.rooms.lock().unwrap();
        let Some(r) = rooms.get_mut(&room) else {
            return err(StatusCode::NOT_FOUND, "no such shared session");
        };
        if let Some(h) = headers {
            if !token_ok(r, h) {
                return err(StatusCode::FORBIDDEN, "not the sharing side");
            }
        }
        r.last = Instant::now();
        let lane = if out { &r.out } else { &r.input };
        let items = lane.since(since);
        if !items.is_empty() || r.closed {
            return answer(items, r.closed);
        }
        lane.seq.subscribe()
    };
    let _ = tokio::time::timeout(WAIT, rx.changed()).await;
    let rooms = s.shares.rooms.lock().unwrap();
    match rooms.get(&room) {
        Some(r) => answer(if out { r.out.since(since) } else { r.input.since(since) }, r.closed),
        None => answer(Vec::new(), true),
    }
}

fn answer(items: Vec<(u64, Vec<u8>)>, closed: bool) -> Response {
    let b64 = base64::engine::general_purpose::STANDARD;
    let list: Vec<serde_json::Value> = items.into_iter().map(|(seq, d)| serde_json::json!({ "seq": seq, "data": b64.encode(d) })).collect();
    Json(serde_json::json!({ "items": list, "closed": closed })).into_response()
}

async fn close(State(s): State<Shared>, Path(room): Path<String>, headers: HeaderMap) -> Response {
    let mut rooms = s.shares.rooms.lock().unwrap();
    let Some(r) = rooms.get_mut(&room.to_uppercase()) else {
        return err(StatusCode::NOT_FOUND, "no such shared session");
    };
    if !token_ok(r, &headers) {
        return err(StatusCode::FORBIDDEN, "not the sharing side");
    }
    r.closed = true;
    r.last = Instant::now();
    // wake everyone waiting so they see the end at once
    let (o, i) = (*r.out.seq.borrow(), *r.input.seq.borrow());
    r.out.seq.send_replace(o);
    r.input.seq.send_replace(i);
    StatusCode::NO_CONTENT.into_response()
}
