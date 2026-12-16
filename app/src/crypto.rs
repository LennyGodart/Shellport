//! End-to-end encryption for account sync.
//!
//! password --Argon2id(salt)--> master key --HKDF--> auth key (sent to the
//! server, which only stores a hash of it) and wrap key (never leaves this
//! device). A random vault key encrypts every item with XChaCha20-Poly1305;
//! the server stores the vault key only wrapped with the wrap key.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;
use shellport_proto::KdfParams;
use zeroize::{Zeroize, Zeroizing};

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;

/// Default password-stretching cost for new accounts.
pub fn default_kdf() -> KdfParams {
    let mut salt = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    KdfParams {
        algorithm: "argon2id".into(),
        salt: b64(&salt),
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    }
}

pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn unb64(s: &str) -> anyhow::Result<Vec<u8>> {
    Ok(base64::engine::general_purpose::STANDARD.decode(s.trim())?)
}

/// Keys derived from the account password.
pub struct PasswordKeys {
    pub auth_key: [u8; KEY_LEN],
    pub wrap_key: [u8; KEY_LEN],
}

impl Drop for PasswordKeys {
    fn drop(&mut self) {
        self.auth_key.zeroize();
        self.wrap_key.zeroize();
    }
}

impl PasswordKeys {
    pub fn auth_b64(&self) -> String {
        b64(&self.auth_key)
    }
}

/// Stretches a password with Argon2id into a master key.
fn stretch(password: &str, kdf: &KdfParams) -> anyhow::Result<[u8; KEY_LEN]> {
    if kdf.algorithm != "argon2id" {
        anyhow::bail!("unsupported key derivation '{}'", kdf.algorithm);
    }
    let salt = unb64(&kdf.salt)?;
    let params = Params::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, Some(KEY_LEN))
        .map_err(|e| anyhow::anyhow!("bad key derivation settings: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut master = [0u8; KEY_LEN];
    argon
        .hash_password_into(password.as_bytes(), &salt, &mut master)
        .map_err(|e| anyhow::anyhow!("key derivation failed: {e}"))?;
    Ok(master)
}

/// Key for an encrypted export file: Argon2id(password, salt), then HKDF
/// with its own label, so it never equals an account key.
pub fn derive_file_key(password: &str, kdf: &KdfParams) -> anyhow::Result<Zeroizing<[u8; KEY_LEN]>> {
    let mut master = stretch(password, kdf)?;
    let hk = Hkdf::<Sha256>::new(Some(b"shellport-export-v1"), &master);
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    let res = hk.expand(b"export", key.as_mut());
    master.zeroize();
    res.map_err(|_| anyhow::anyhow!("hkdf"))?;
    Ok(key)
}

pub fn derive_password_keys(password: &str, kdf: &KdfParams) -> anyhow::Result<PasswordKeys> {
    let mut master = stretch(password, kdf)?;
    let hk = Hkdf::<Sha256>::new(Some(b"shellport-v1"), &master);
    let mut keys = PasswordKeys {
        auth_key: [0u8; KEY_LEN],
        wrap_key: [0u8; KEY_LEN],
    };
    hk.expand(b"auth", &mut keys.auth_key)
        .map_err(|_| anyhow::anyhow!("hkdf"))?;
    hk.expand(b"wrap", &mut keys.wrap_key)
        .map_err(|_| anyhow::anyhow!("hkdf"))?;
    master.zeroize();
    Ok(keys)
}

pub fn random_key() -> [u8; KEY_LEN] {
    let mut k = [0u8; KEY_LEN];
    rand::rngs::OsRng.fill_bytes(&mut k);
    k
}

/// Encrypts `plain` → base64(nonce || ciphertext || tag).
pub fn seal(key: &[u8; KEY_LEN], plain: &[u8], aad: &[u8]) -> anyhow::Result<String> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad })
        .map_err(|_| anyhow::anyhow!("encryption failed"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(b64(&out))
}

/// Reverses [`seal`]; fails on a wrong key or tampered data.
pub fn open(key: &[u8; KEY_LEN], sealed: &str, aad: &[u8]) -> anyhow::Result<Vec<u8>> {
    let raw = unb64(sealed)?;
    if raw.len() < NONCE_LEN + 16 {
        anyhow::bail!("ciphertext too short");
    }
    let (nonce, ct) = raw.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map_err(|_| anyhow::anyhow!("could not decrypt (wrong password or damaged data)"))
}

const VAULT_KEY_AAD: &[u8] = b"shellport-vault-key";

pub fn wrap_vault_key(wrap_key: &[u8; KEY_LEN], vault_key: &[u8; KEY_LEN]) -> anyhow::Result<String> {
    seal(wrap_key, vault_key, VAULT_KEY_AAD)
}

pub fn unwrap_vault_key(wrap_key: &[u8; KEY_LEN], wrapped: &str) -> anyhow::Result<[u8; KEY_LEN]> {
    let plain = open(wrap_key, wrapped, VAULT_KEY_AAD)?;
    if plain.len() != KEY_LEN {
        anyhow::bail!("vault key has the wrong size");
    }
    let mut k = [0u8; KEY_LEN];
    k.copy_from_slice(&plain);
    Ok(k)
}

/// Associated data binding a ciphertext to its item id and kind.
pub fn item_aad(id: &str, kind: &str) -> Vec<u8> {
    format!("shellport-item:{id}:{kind}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheap_kdf() -> KdfParams {
        KdfParams {
            algorithm: "argon2id".into(),
            salt: b64(b"0123456789abcdef"),
            memory_kib: 8 * 1024,
            iterations: 1,
            parallelism: 1,
        }
    }

    #[test]
    fn password_keys_are_stable_and_distinct() {
        let a = derive_password_keys("secret", &cheap_kdf()).unwrap();
        let b = derive_password_keys("secret", &cheap_kdf()).unwrap();
        let c = derive_password_keys("other", &cheap_kdf()).unwrap();
        assert_eq!(a.auth_key, b.auth_key);
        assert_ne!(a.auth_key, a.wrap_key);
        assert_ne!(a.auth_key, c.auth_key);
    }

    #[test]
    fn file_key_differs_from_account_keys() {
        let acc = derive_password_keys("secret", &cheap_kdf()).unwrap();
        let file = derive_file_key("secret", &cheap_kdf()).unwrap();
        let again = derive_file_key("secret", &cheap_kdf()).unwrap();
        assert_eq!(*file, *again);
        assert_ne!(*file, acc.auth_key);
        assert_ne!(*file, acc.wrap_key);
        assert_ne!(*file, *derive_file_key("other", &cheap_kdf()).unwrap());
    }

    #[test]
    fn seal_open_and_wrap() {
        let keys = derive_password_keys("pw", &cheap_kdf()).unwrap();
        let vk = random_key();
        let wrapped = wrap_vault_key(&keys.wrap_key, &vk).unwrap();
        assert_eq!(unwrap_vault_key(&keys.wrap_key, &wrapped).unwrap(), vk);
        let sealed = seal(&vk, b"{\"a\":1}", &item_aad("id", "host")).unwrap();
        assert_eq!(open(&vk, &sealed, &item_aad("id", "host")).unwrap(), b"{\"a\":1}");
        assert!(open(&vk, &sealed, &item_aad("other", "host")).is_err());
        let wrong = derive_password_keys("nope", &cheap_kdf()).unwrap();
        assert!(unwrap_vault_key(&wrong.wrap_key, &wrapped).is_err());
    }
}
