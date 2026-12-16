//! Encrypted export files (`*.shellport`): every vault item, including
//! passwords and private keys, sealed with a password chosen for the export.
//!
//! The file is a small JSON envelope that tells nothing about its contents:
//! format, version, the Argon2id settings with a fresh salt, and the sealed
//! data. password --Argon2id(salt)--> HKDF("export") --> file key; the items
//! are encrypted with XChaCha20-Poly1305, the salt and version bound as
//! associated data, so any change to the file makes opening it fail.

use std::path::Path;

use serde::{Deserialize, Serialize};
use shellport_proto::KdfParams;
use zeroize::Zeroizing;

use crate::crypto;
use crate::model::{Id, ItemData};

pub const FORMAT: &str = "shellport-export";
pub const VERSION: u32 = 1;
/// File name extension, without the dot.
pub const EXTENSION: &str = "shellport";
/// Shortest export password the app accepts.
pub const MIN_PASSWORD_LEN: usize = 8;

/// The outer file, readable without the password.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportEnvelope {
    pub format: String,
    pub version: u32,
    pub kdf: KdfParams,
    /// base64(nonce || ciphertext || tag)
    pub data: String,
}

/// What the sealed part holds.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportPayload {
    pub app_version: String,
    /// ms since epoch
    pub created_at: i64,
    pub items: Vec<ExportedItem>,
}

/// One vault entry as exported (without sync bookkeeping).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportedItem {
    pub id: Id,
    pub modified_at: i64,
    pub data: ItemData,
}

fn aad(version: u32, kdf: &KdfParams) -> Vec<u8> {
    format!("{FORMAT}:v{version}:{}", kdf.salt).into_bytes()
}

/// Encrypts `items` with `password`; returns the file contents.
pub fn encrypt_export(items: Vec<ExportedItem>, password: &str) -> anyhow::Result<Vec<u8>> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        anyhow::bail!("The export password needs at least {MIN_PASSWORD_LEN} characters.");
    }
    encrypt_with(items, password, crypto::default_kdf())
}

fn encrypt_with(items: Vec<ExportedItem>, password: &str, kdf: KdfParams) -> anyhow::Result<Vec<u8>> {
    let payload = ExportPayload {
        app_version: crate::update::CURRENT_VERSION.to_string(),
        created_at: crate::model::now_ms(),
        items,
    };
    let plain = Zeroizing::new(serde_json::to_vec(&payload)?);
    let key = crypto::derive_file_key(password, &kdf)?;
    let data = crypto::seal(&key, &plain, &aad(VERSION, &kdf))?;
    let env = ExportEnvelope { format: FORMAT.into(), version: VERSION, kdf, data };
    Ok(serde_json::to_vec_pretty(&env)?)
}

/// Checks that `bytes` is an export file this version can open (before
/// asking for the password).
pub fn read_envelope(bytes: &[u8]) -> anyhow::Result<ExportEnvelope> {
    let env: ExportEnvelope = serde_json::from_slice(bytes)
        .ok()
        .filter(|e: &ExportEnvelope| e.format == FORMAT)
        .ok_or_else(|| anyhow::anyhow!("This is not a Shellport export file."))?;
    if env.version > VERSION {
        anyhow::bail!("This file was made by a newer Shellport. Update Shellport to import it.");
    }
    // a hostile file must not make us allocate gigabytes or spin for minutes
    let k = &env.kdf;
    if k.algorithm != "argon2id" || k.memory_kib > 1024 * 1024 || k.iterations > 20 || k.parallelism > 8 {
        anyhow::bail!("The file uses key settings this version does not accept.");
    }
    Ok(env)
}

/// Opens an export file; fails on a wrong password or a changed file.
pub fn decrypt_export(bytes: &[u8], password: &str) -> anyhow::Result<ExportPayload> {
    let env = read_envelope(bytes)?;
    let key = crypto::derive_file_key(password, &env.kdf)?;
    let plain = crypto::open(&key, &env.data, &aad(env.version, &env.kdf))
        .map_err(|_| anyhow::anyhow!("Wrong password, or the file is damaged."))?;
    let plain = Zeroizing::new(plain);
    let payload: ExportPayload = serde_json::from_slice(&plain)
        .map_err(|e| anyhow::anyhow!("The file's contents cannot be read: {e}"))?;
    Ok(payload)
}

/// Writes an export file (owner-only on Unix).
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::paths::write_atomic(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Suggested file name for a new export.
pub fn default_file_name() -> String {
    format!("shellport-backup-{}.{EXTENSION}", chrono::Local::now().format("%Y-%m-%d"))
}

/// "3 hosts, 1 group, 2 keys" for messages.
pub fn describe(items: &[ExportedItem]) -> String {
    let names: [(&str, &str, &str); 8] = [
        ("host", "host", "hosts"),
        ("group", "group", "groups"),
        ("identity", "identity", "identities"),
        ("key", "key", "keys"),
        ("pfrule", "port forward", "port forwards"),
        ("snippet", "snippet", "snippets"),
        ("package", "snippet package", "snippet packages"),
        ("knownhost", "known host", "known hosts"),
    ];
    let parts: Vec<String> = names
        .iter()
        .filter_map(|(kind, one, many)| {
            let n = items.iter().filter(|i| i.data.kind() == *kind).count();
            match n {
                0 => None,
                1 => Some(format!("1 {one}")),
                n => Some(format!("{n} {many}")),
            }
        })
        .collect();
    if parts.is_empty() {
        "nothing".into()
    } else {
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, SshKey};

    fn cheap_kdf() -> KdfParams {
        KdfParams {
            algorithm: "argon2id".into(),
            salt: crypto::b64(&crypto::random_key()[..16]),
            memory_kib: 8 * 1024,
            iterations: 1,
            parallelism: 1,
        }
    }

    fn sample() -> Vec<ExportedItem> {
        let mut h = Host { label: "prod-db".into(), address: "db.internal.example".into(), ..Default::default() };
        h.ssh.password = Some("hunter2-very-secret".into());
        vec![
            ExportedItem { id: "h1".into(), modified_at: 5, data: ItemData::Host(h) },
            ExportedItem {
                id: "k1".into(),
                modified_at: 6,
                data: ItemData::Key(SshKey {
                    label: "deploy".into(),
                    private_key: "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAsecretkeymaterial\n".into(),
                    ..Default::default()
                }),
            },
        ]
    }

    #[test]
    fn roundtrip() {
        let file = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        let back = decrypt_export(&file, "correct horse").unwrap();
        assert_eq!(back.items, sample());
        assert_eq!(describe(&back.items), "1 host, 1 key");
    }

    #[test]
    fn nothing_readable_in_the_file() {
        let file = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        let text = String::from_utf8(file).unwrap();
        for secret in ["prod-db", "db.internal.example", "hunter2", "secretkeymaterial", "deploy"] {
            assert!(!text.contains(secret), "{secret} is visible in the export file");
        }
    }

    #[test]
    fn wrong_password_fails() {
        let file = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        let err = decrypt_export(&file, "wrong horse").unwrap_err().to_string();
        assert!(err.contains("Wrong password"));
    }

    #[test]
    fn tampering_fails() {
        let file = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        let mut env: ExportEnvelope = serde_json::from_slice(&file).unwrap();
        // another salt
        let mut other = env.clone();
        other.kdf.salt = crypto::b64(b"0123456789abcdef");
        assert!(decrypt_export(&serde_json::to_vec(&other).unwrap(), "correct horse").is_err());
        // a flipped byte in the data
        let mut raw = crypto::unb64(&env.data).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 1;
        env.data = crypto::b64(&raw);
        assert!(decrypt_export(&serde_json::to_vec(&env).unwrap(), "correct horse").is_err());
    }

    #[test]
    fn rejects_other_files() {
        assert!(read_envelope(b"Host foo\n  HostName bar\n").is_err());
        assert!(read_envelope(br#"{"format":"other","version":1}"#).is_err());
        let file = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        let mut env: ExportEnvelope = serde_json::from_slice(&file).unwrap();
        env.version = 99;
        let err = read_envelope(&serde_json::to_vec(&env).unwrap()).unwrap_err().to_string();
        assert!(err.contains("newer"));
        env.version = 1;
        env.kdf.memory_kib = 64 * 1024 * 1024;
        assert!(read_envelope(&serde_json::to_vec(&env).unwrap()).is_err());
    }

    #[test]
    fn file_on_disk() {
        let dir = std::env::temp_dir().join(format!("shellport-backup-test-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(default_file_name());
        let bytes = encrypt_with(sample(), "correct horse", cheap_kdf()).unwrap();
        write_file(&path, &bytes).unwrap();
        let back = decrypt_export(&std::fs::read(&path).unwrap(), "correct horse").unwrap();
        assert_eq!(back.items.len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn short_password_refused() {
        assert!(encrypt_export(sample(), "short").is_err());
    }
}
