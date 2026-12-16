//! Tokens, password-proof hashing and a small in-memory rate limiter.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

/// Server-side Argon2id settings for hashing the client's auth key.
/// The auth key is already stretched on the client, so moderate settings
/// keep logins fast while still protecting a leaked database.
fn hasher() -> Argon2<'static> {
    let params = Params::new(19 * 1024, 2, 1, None).expect("valid argon2 params");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

pub fn hash_auth_key(auth_key: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    let hash = hasher()
        .hash_password(auth_key.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hashing failed: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_auth_key(auth_key: &str, phc: &str) -> bool {
    match PasswordHash::new(phc) {
        Ok(parsed) => hasher().verify_password(auth_key.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}

/// A new random session token (URL-safe base64, 256 bits).
pub fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// Tokens are stored only as their SHA-256.
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Deterministic fake salt for unknown emails, so prelogin does not reveal
/// which accounts exist.
pub fn fake_salt(secret: &[u8], email: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("hmac key");
    mac.update(b"shellport-prelogin:");
    mac.update(email.as_bytes());
    let out = mac.finalize().into_bytes();
    base64::engine::general_purpose::STANDARD.encode(&out[..16])
}

/// Normalises an email address for lookups.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn valid_email(email: &str) -> bool {
    let e = email.trim();
    e.len() <= 254
        && e.contains('@')
        && !e.starts_with('@')
        && !e.ends_with('@')
        && !e.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Fixed-window limiter: at most `max` hits per key per `window`.
pub struct RateLimiter {
    max: u32,
    window: Duration,
    hits: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(max: u32, window: Duration) -> Self {
        RateLimiter {
            max,
            window,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Whether the key still has budget, without recording a hit.
    pub fn has_budget(&self, key: &str) -> bool {
        let now = Instant::now();
        let hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        match hits.get(key) {
            Some((start, n)) if now.duration_since(*start) < self.window => *n < self.max,
            _ => true,
        }
    }

    /// Records a hit; returns false when the key is over its budget.
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        if hits.len() > 50_000 {
            let window = self.window;
            hits.retain(|_, (start, _)| now.duration_since(*start) < window);
        }
        let entry = hits.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_roundtrip() {
        let h = hash_auth_key("abc").unwrap();
        assert!(verify_auth_key("abc", &h));
        assert!(!verify_auth_key("abd", &h));
    }

    #[test]
    fn limiter() {
        let l = RateLimiter::new(2, Duration::from_secs(60));
        assert!(l.check("x"));
        assert!(l.check("x"));
        assert!(!l.check("x"));
        assert!(l.check("y"));
        // looking does not count
        let m = RateLimiter::new(1, Duration::from_secs(60));
        assert!(m.has_budget("k") && m.has_budget("k"));
        assert!(m.check("k"));
        assert!(!m.has_budget("k"));
    }

    #[test]
    fn emails() {
        assert!(valid_email("me@example.org"));
        assert!(!valid_email("me example@org"));
        assert_eq!(normalize_email(" Me@Example.org "), "me@example.org");
    }
}
