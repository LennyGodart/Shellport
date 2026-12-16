//! Protective layers for a server that is reachable from the internet:
//! a request budget per address, time limits, a cap on requests handled at
//! once and security headers on every answer.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::api::{client_ip, Shared};

/// Requests being handled at this moment, all together. Long polls are held
/// open for up to 40 s, so this is generous but not endless.
const MAX_IN_FLIGHT: usize = 600;
/// Normal requests must be answered within this time (long polls wait 25-40 s).
const REQUEST_TIME: Duration = Duration::from_secs(75);
/// Installer downloads may take much longer.
const DOWNLOAD_TIME: Duration = Duration::from_secs(30 * 60);

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

struct Slot;

impl Slot {
    fn take() -> Option<Slot> {
        if IN_FLIGHT.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
            None
        } else {
            Some(Slot)
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

fn refuse(code: StatusCode, msg: &str) -> Response {
    let mut r = (code, Json(serde_json::json!({ "error": "refused", "message": msg }))).into_response();
    if code == StatusCode::TOO_MANY_REQUESTS {
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
    }
    r
}

/// Every request passes here before it reaches a handler.
pub async fn guard(
    State(s): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let ip = client_ip(&s, req.headers(), &peer);
    let path = req.uri().path().to_string();
    let download = path.starts_with("/releases/");
    let keyed = s.cfg.access_key.as_deref();

    // a budget for each kind of request per address
    let allowed = if download {
        s.download_limiter.check(&format!("dl:{ip}"))
    } else if path.starts_with("/api/v1/share") {
        // a shared terminal sends many small messages
        s.share_limiter.check(&format!("sh:{ip}"))
    } else {
        s.global_limiter.check(&format!("all:{ip}"))
    };
    if !allowed {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "Too many requests, wait a moment.");
    }
    // with an access key set, a request without it gets what an empty server
    // would give: nothing (the health check of the container is the exception)
    if let Some(key) = keyed {
        let given = req.headers().get("x-shellport-key").and_then(|v| v.to_str().ok()).unwrap_or("");
        let ok: bool = subtle::ConstantTimeEq::ct_eq(key.as_bytes(), given.as_bytes()).into();
        if !ok && path != "/healthz" {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    let Some(_slot) = Slot::take() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "The server is busy, try again in a moment.");
    };

    let limit = if download { DOWNLOAD_TIME } else { REQUEST_TIME };
    let mut resp = match tokio::time::timeout(limit, next.run(req)).await {
        Ok(r) => r,
        Err(_) => refuse(StatusCode::REQUEST_TIMEOUT, "The request took too long."),
    };

    let h = resp.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, name: HeaderName, value: &'static str| {
        h.insert(name, HeaderValue::from_static(value));
    };
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::X_FRAME_OPTIONS, "DENY");
    set(h, header::REFERRER_POLICY, "no-referrer");
    // the page that shows a shared session in a browser brings its own, slightly wider policy
    // (its own scripts and styles, and talking to this server); everything else gets the strict one
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        set(
            h,
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        );
    }
    set(h, HeaderName::from_static("permissions-policy"), "camera=(), microphone=(), geolocation=(), payment=()");
    set(h, HeaderName::from_static("cross-origin-resource-policy"), "same-origin");
    if !download {
        // answers are about one account: never keep them in a cache
        set(h, header::CACHE_CONTROL, "no-store");
    }
    if s.cfg.trust_proxy {
        // behind the HTTPS proxy: browsers must keep using HTTPS here
        set(h, header::STRICT_TRANSPORT_SECURITY, "max-age=31536000; includeSubDomains");
    }
    resp
}
