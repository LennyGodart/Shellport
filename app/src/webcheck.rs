//! Website checks for agents (http_check, and the website part of
//! status_overview): the HTTP status and answer time of an address, how long
//! its TLS certificate is still valid and, through RDAP, when the domain
//! itself runs out. All of it from this computer, nothing on a host.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WebResult {
    pub url: String,
    /// The HTTP status of the first answer (a redirect is not followed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// From connecting to the first line of the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_expires: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_days_left: Option<i64>,
    /// Why the certificate is not accepted (expired, wrong name ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_problem: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain_expires: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain_days_left: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct Target {
    tls: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Target, String> {
    let url = url.trim();
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else if !url.contains("://") {
        (true, url)
    } else {
        return Err("only http:// and https:// addresses can be checked".into());
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.contains('@') || authority.is_empty() {
        return Err("the address has no usable host name".into());
    }
    let default_port = if tls { 443 } else { 80 };
    let bad_port = |_| "the port is not a number".to_string();
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, after) = v6.split_once(']').ok_or_else(|| "the address is not valid".to_string())?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().map_err(bad_port)?,
            None => default_port,
        };
        (h.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p.parse::<u16>().map_err(bad_port)?)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) || path.chars().any(|c| c.is_control()) {
        return Err("the address is not valid".into());
    }
    Ok(Target { tls, host, port, path })
}

/// Checks one address. A certificate that is not accepted is still read, to
/// say when it ends.
pub fn check(url: &str, timeout: Duration) -> WebResult {
    let mut r = WebResult { url: url.to_string(), ..Default::default() };
    let t = match parse_url(url) {
        Ok(t) => t,
        Err(e) => {
            r.error = Some(e);
            return r;
        }
    };
    let started = Instant::now();
    match fetch(&t, timeout, false) {
        Ok(f) => fill(&mut r, f, started),
        Err(FetchError::Tls(why)) if t.tls => {
            r.cert_problem = Some(why);
            match fetch(&t, timeout, true) {
                Ok(f) => fill(&mut r, f, started),
                Err(e) => r.error = Some(e.text()),
            }
        }
        Err(e) => r.error = Some(e.text()),
    }
    r
}

struct Fetched {
    status: Option<u16>,
    location: Option<String>,
    cert_der: Option<Vec<u8>>,
    first_byte: Instant,
}

enum FetchError {
    Tls(String),
    Other(String),
}

impl FetchError {
    fn text(self) -> String {
        match self {
            FetchError::Tls(s) | FetchError::Other(s) => s,
        }
    }
}

fn fill(r: &mut WebResult, f: Fetched, started: Instant) {
    r.status = f.status;
    r.ms = Some(f.first_byte.duration_since(started).as_millis() as u64);
    r.redirect_to = f.location;
    if let Some(end) = f.cert_der.as_deref().and_then(cert_not_after) {
        r.cert_days_left = Some((end - now_secs()).div_euclid(86_400));
        r.cert_expires = Some(format_date(end));
    }
    if r.status.is_none() {
        r.error = Some("the server answered with something other than HTTP".into());
    }
}

fn fetch(t: &Target, timeout: Duration, accept_invalid: bool) -> Result<Fetched, FetchError> {
    let addr = (t.host.as_str(), t.port)
        .to_socket_addrs()
        .map_err(|e| FetchError::Other(format!("name not found: {e}")))?
        .next()
        .ok_or_else(|| FetchError::Other("no address found".into()))?;
    let tcp = TcpStream::connect_timeout(&addr, timeout).map_err(|e| FetchError::Other(if e.kind() == std::io::ErrorKind::TimedOut { "no answer in time".into() } else { e.to_string() }))?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Shellport-check/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        t.path,
        t.host,
        env!("CARGO_PKG_VERSION")
    );
    if t.tls {
        let connector = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(accept_invalid)
            .danger_accept_invalid_hostnames(accept_invalid)
            .build()
            .map_err(|e| FetchError::Other(e.to_string()))?;
        let mut s = connector.connect(&t.host, tcp).map_err(|e| match e {
            native_tls::HandshakeError::Failure(e) => FetchError::Tls(e.to_string()),
            native_tls::HandshakeError::WouldBlock(_) => FetchError::Other("no answer in time".into()),
        })?;
        let cert = s.peer_certificate().ok().flatten().and_then(|c| c.to_der().ok());
        s.write_all(request.as_bytes()).map_err(|e| FetchError::Other(e.to_string()))?;
        let (status, location, first_byte) = read_head(&mut s)?;
        Ok(Fetched { status, location, cert_der: cert, first_byte })
    } else {
        let mut s = tcp;
        s.write_all(request.as_bytes()).map_err(|e| FetchError::Other(e.to_string()))?;
        let (status, location, first_byte) = read_head(&mut s)?;
        Ok(Fetched { status, location, cert_der: None, first_byte })
    }
}

/// The status line and the Location header of the answer.
fn read_head(s: &mut impl Read) -> Result<(Option<u16>, Option<String>, Instant), FetchError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut first = None;
    while buf.len() < 32 * 1024 {
        let n = match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if buf.is_empty() => return Err(FetchError::Other(if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) { "no answer in time".into() } else { e.to_string() })),
            Err(_) => break,
        };
        first.get_or_insert_with(Instant::now);
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|l| {
        let mut p = l.split_whitespace();
        let proto = p.next()?;
        if !proto.starts_with("HTTP/") {
            return None;
        }
        p.next()?.parse::<u16>().ok()
    });
    let location = lines.take_while(|l| !l.is_empty()).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_string())
    });
    Ok((status, location, first.unwrap_or_else(Instant::now)))
}

// ----- the end date of a certificate (DER) -----------------------------------------

/// One DER element: its tag, and where its contents start and end.
fn der_element(d: &[u8], at: usize) -> Option<(u8, usize, usize)> {
    let tag = *d.get(at)?;
    let first = *d.get(at + 1)? as usize;
    let (len, start) = if first < 0x80 {
        (first, at + 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *d.get(at + 2 + i)? as usize;
        }
        (len, at + 2 + n)
    };
    let end = start.checked_add(len)?;
    (end <= d.len()).then_some((tag, start, end))
}

/// When the certificate ends (seconds since 1970), from its "validity".
pub fn cert_not_after(der: &[u8]) -> Option<i64> {
    let (_, cert_start, _) = der_element(der, 0)?; // Certificate
    let (_, tbs_start, tbs_end) = der_element(der, cert_start)?; // TBSCertificate
    let mut at = tbs_start;
    let mut field = 0;
    while at < tbs_end {
        let (tag, start, end) = der_element(der, at)?;
        if tag == 0xa0 {
            // [0] version: not counted
            at = end;
            continue;
        }
        field += 1;
        // serialNumber, signature, issuer, validity
        if field == 4 {
            let (_, _, nb_end) = der_element(der, start)?; // notBefore
            let (t, s, e) = der_element(der, nb_end)?; // notAfter
            return parse_time(t, std::str::from_utf8(&der[s..e]).ok()?);
        }
        at = end;
    }
    None
}

/// UTCTime (YYMMDDHHMMSSZ) or GeneralizedTime (YYYYMMDDHHMMSSZ).
fn parse_time(tag: u8, s: &str) -> Option<i64> {
    let digits = s.trim_end_matches('Z');
    let (year, rest) = match tag {
        0x17 if digits.len() >= 10 => {
            let yy: i64 = digits[..2].parse().ok()?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &digits[2..])
        }
        0x18 if digits.len() >= 12 => (digits[..4].parse().ok()?, &digits[4..]),
        _ => return None,
    };
    let num = |r: std::ops::Range<usize>| -> Option<i64> { rest.get(r)?.parse().ok() };
    let (mo, d, h, mi) = (num(0..2)?, num(2..4)?, num(4..6)?, num(6..8)?);
    let sec = num(8..10).unwrap_or(0);
    Some(days_from_civil(year, mo, d) * 86_400 + h * 3600 + mi * 60 + sec)
}

/// Days since 1970-01-01 for a calendar date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn format_date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    // the inverse of days_from_civil
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// An ISO date ("2027-03-01T00:00:00Z") as seconds since 1970.
fn parse_iso(s: &str) -> Option<i64> {
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    Some(days_from_civil(y, m, d) * 86_400)
}

// ----- when the domain runs out (RDAP) -----------------------------------------------

/// The name registered at the registry: the last two labels, or three under
/// a second level such as co.uk.
pub fn registrable_domain(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let second = ["co", "com", "org", "net", "gov", "ac", "edu", "or", "ne"];
    if n >= 3 && labels[n - 1].len() == 2 && second.contains(&labels[n - 2]) {
        Some(labels[n - 3..].join("."))
    } else {
        Some(labels[n - 2..].join("."))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DomainCacheEntry {
    at: i64,
    expires: Option<String>,
}

fn domain_cache_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("domain-expiry.json")
}

/// When the domain of `host` runs out (date, days left), asked through
/// rdap.org and remembered for a day. None when the registry does not say.
pub fn domain_expiry(host: &str) -> Option<(String, i64)> {
    let domain = registrable_domain(host)?;
    let mut cache: std::collections::HashMap<String, DomainCacheEntry> = std::fs::read_to_string(domain_cache_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let now = now_secs();
    let expires = match cache.get(&domain) {
        Some(e) if now - e.at < 86_400 => e.expires.clone(),
        _ => {
            let found = rdap_expiry(&domain);
            // a failed lookup is not remembered, so it is tried again next time
            if let Ok(exp) = &found {
                cache.insert(domain.clone(), DomainCacheEntry { at: now, expires: exp.clone() });
                if let Ok(t) = serde_json::to_string(&cache) {
                    let _ = std::fs::write(domain_cache_file(), t);
                }
            }
            found.ok().flatten()
        }
    }?;
    let secs = parse_iso(&expires)?;
    Some((expires.chars().take(10).collect(), (secs - now).div_euclid(86_400)))
}

fn rdap_expiry(domain: &str) -> Result<Option<String>, String> {
    let tls = native_tls::TlsConnector::builder().build().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(10))
        .user_agent(&format!("Shellport/{}", env!("CARGO_PKG_VERSION")))
        .build();
    match agent.get(&format!("https://rdap.org/domain/{domain}")).set("Accept", "application/rdap+json").call() {
        Ok(resp) => {
            let v: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
            Ok(v["events"].as_array().and_then(|evs| {
                evs.iter().find(|e| e["eventAction"].as_str() == Some("expiration")).and_then(|e| e["eventDate"].as_str()).map(str::to_string)
            }))
        }
        // the registry has no RDAP, or does not know the name: nothing to say
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

// ----- the names a web server answers for ---------------------------------------------

/// The command that prints the names a host's web servers answer for
/// (nginx, Apache, Caddy, and folders the agent names).
pub fn discover_command(extra_dirs: &[String]) -> String {
    let mut dirs = vec!["/etc/nginx".to_string()];
    dirs.extend(extra_dirs.iter().filter(|d| d.starts_with('/') && !d.chars().any(|c| c.is_control())).cloned());
    let quoted: Vec<String> = dirs.iter().map(|d| format!("'{}'", d.replace('\'', "'\\''"))).collect();
    format!(
        "grep -rhoE '^[[:space:]]*server_name[[:space:]]+[^;]+' {} 2>/dev/null; grep -rhoiE '^[[:space:]]*Server(Name|Alias)[[:space:]]+.+' /etc/apache2 /etc/httpd 2>/dev/null; grep -hoE '^[^#[:space:]][^{{]*\\{{' /etc/caddy/Caddyfile 2>/dev/null; true",
        quoted.join(" ")
    )
}

/// The host names in what discover_command printed, without wildcards,
/// regular expressions, local names and addresses.
pub fn parse_discovered(out: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in out.lines() {
        let line = line.trim().trim_end_matches('{').trim();
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or("").to_ascii_lowercase();
        let rest: Vec<&str> = if matches!(first.as_str(), "server_name" | "servername" | "serveralias") { words.collect() } else { line.split(|c: char| c == ',' || c.is_whitespace()).collect() };
        for w in rest {
            let w = w.trim().trim_end_matches(';').trim_end_matches(',');
            let w = w.strip_prefix("https://").or_else(|| w.strip_prefix("http://")).unwrap_or(w);
            let w = w.split(':').next().unwrap_or("").to_ascii_lowercase();
            let ok = w.contains('.')
                && !w.starts_with('~')
                && !w.contains('*')
                && !w.contains('$')
                && w.parse::<std::net::IpAddr>().is_err()
                && !w.ends_with(".local")
                && !w.ends_with(".lan")
                && !w.ends_with(".internal")
                && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            if ok && !names.contains(&w) {
                names.push(w);
            }
        }
    }
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_understood() {
        let t = parse_url("https://quiz.example.org/path?x=1").unwrap();
        assert!(t.tls && t.host == "quiz.example.org" && t.port == 443 && t.path == "/path?x=1");
        let t = parse_url("http://10.0.0.5:8080").unwrap();
        assert!(!t.tls && t.port == 8080 && t.path == "/");
        assert!(parse_url("example.org").unwrap().tls, "no scheme means https");
        assert!(parse_url("ftp://x").is_err());
        assert!(parse_url("https://user:pw@x").is_err());
    }

    #[test]
    fn certificate_dates_are_read() {
        // a minimal certificate: version, serial, algorithm, issuer, validity
        let mut tbs = vec![0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x01, 0x01, 0x30, 0x00, 0x30, 0x00];
        let nb = b"250101000000Z";
        let na = b"20270315120000Z";
        let mut validity = vec![0x17, nb.len() as u8];
        validity.extend_from_slice(nb);
        validity.extend_from_slice(&[0x18, na.len() as u8]);
        validity.extend_from_slice(na);
        tbs.extend_from_slice(&[0x30, validity.len() as u8]);
        tbs.extend_from_slice(&validity);
        let mut cert = vec![0x30, (tbs.len() + 2) as u8, 0x30, tbs.len() as u8];
        cert.extend_from_slice(&tbs);
        let end = cert_not_after(&cert).unwrap();
        assert_eq!(format_date(end), "2027-03-15");
        assert_eq!(end % 86_400, 12 * 3600);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(format_date(days_from_civil(2024, 2, 29) * 86_400), "2024-02-29");
        assert!(cert_not_after(&[0x30, 0x05, 0x01]).is_none());
    }

    #[test]
    fn domains_and_server_names() {
        assert_eq!(registrable_domain("www.quiz.example.org").as_deref(), Some("example.org"));
        assert_eq!(registrable_domain("shop.example.co.uk").as_deref(), Some("example.co.uk"));
        assert_eq!(registrable_domain("10.0.0.1"), None);
        let out = "    server_name example.org www.example.org;\nserver_name _;\n  server_name ~^(?<x>.+)\\.test$;\nServerAlias Shop.Example.ORG *.example.org\nquiz.example.org, example.net {\nlocalhost:8080 {\nserver_name 192.168.1.5 nas.local;";
        assert_eq!(parse_discovered(out), vec!["example.net", "example.org", "quiz.example.org", "shop.example.org", "www.example.org"]);
    }

    #[test]
    fn a_local_http_server_is_checked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 301 Moved Permanently\r\nLocation: https://example.org/\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let r = check(&format!("http://127.0.0.1:{port}/"), Duration::from_secs(3));
        assert_eq!(r.status, Some(301), "{r:?}");
        assert_eq!(r.redirect_to.as_deref(), Some("https://example.org/"));
        assert!(r.error.is_none() && r.ms.is_some());
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(check(&format!("http://127.0.0.1:{closed}/"), Duration::from_secs(2)).error.is_some());
    }
}
