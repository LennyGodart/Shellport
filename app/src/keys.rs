//! SSH key generation, import and inspection.

use russh::keys::ssh_key::{self, LineEnding};
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey};

use crate::model::SshKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Ed25519,
    Rsa(usize),
    EcdsaP256,
    EcdsaP384,
}

impl KeyKind {
    pub fn label(self) -> String {
        match self {
            KeyKind::Ed25519 => "ED25519".into(),
            KeyKind::Rsa(bits) => format!("RSA {bits}"),
            KeyKind::EcdsaP256 => "ECDSA P-256".into(),
            KeyKind::EcdsaP384 => "ECDSA P-384".into(),
        }
    }

    pub const ALL: [KeyKind; 5] = [
        KeyKind::Ed25519,
        KeyKind::Rsa(4096),
        KeyKind::Rsa(2048),
        KeyKind::EcdsaP256,
        KeyKind::EcdsaP384,
    ];
}

/// A short description such as "ED25519" or "RSA 4096".
pub fn describe_algorithm(key: &PrivateKey) -> String {
    describe_public(key.public_key())
}

pub fn describe_public(key: &PublicKey) -> String {
    match key.algorithm() {
        Algorithm::Ed25519 => "ED25519".into(),
        Algorithm::Rsa { .. } => {
            let bits = key
                .key_data()
                .rsa()
                .map(|r| r.n().as_positive_bytes().map(|b| b.len() * 8).unwrap_or(0))
                .unwrap_or(0);
            if bits > 0 {
                format!("RSA {bits}")
            } else {
                "RSA".into()
            }
        }
        Algorithm::Ecdsa { curve } => match curve {
            EcdsaCurve::NistP256 => "ECDSA P-256".into(),
            EcdsaCurve::NistP384 => "ECDSA P-384".into(),
            EcdsaCurve::NistP521 => "ECDSA P-521".into(),
        },
        Algorithm::SkEd25519 => "ED25519-SK".into(),
        Algorithm::SkEcdsaSha2NistP256 => "ECDSA-SK".into(),
        other => other.as_str().to_uppercase(),
    }
}

/// Creates a new key pair.
pub fn generate(kind: KeyKind, label: &str, passphrase: Option<&str>) -> anyhow::Result<SshKey> {
    // the operating system's random source, in the form ssh-key takes it
    let mut rng = ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let mut key = match kind {
        KeyKind::Ed25519 => PrivateKey::random(&mut rng, Algorithm::Ed25519)?,
        KeyKind::Rsa(bits) => {
            let kp = ssh_key::private::RsaKeypair::random(&mut rng, bits)?;
            PrivateKey::from(kp)
        }
        KeyKind::EcdsaP256 => PrivateKey::random(&mut rng, Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 })?,
        KeyKind::EcdsaP384 => PrivateKey::random(&mut rng, Algorithm::Ecdsa { curve: EcdsaCurve::NistP384 })?,
    };
    let comment = if label.trim().is_empty() { "shellport".to_string() } else { label.trim().to_string() };
    key.set_comment(comment);
    let public = key.public_key().to_openssh()?;
    let key_type = describe_algorithm(&key);
    let private = match passphrase.filter(|p| !p.is_empty()) {
        Some(p) => key.encrypt(&mut rng, p)?.to_openssh(LineEnding::LF)?.to_string(),
        None => key.to_openssh(LineEnding::LF)?.to_string(),
    };
    Ok(SshKey {
        label: label.trim().to_string(),
        private_key: private,
        passphrase: passphrase.filter(|p| !p.is_empty()).map(str::to_string),
        public_key: public,
        certificate: None,
        key_type,
    })
}

/// Parses a private key in OpenSSH, PKCS#8, PKCS#1 or PuTTY format.
pub fn parse_private(text: &str, passphrase: Option<&str>) -> anyhow::Result<PrivateKey> {
    let pass = passphrase.filter(|p| !p.is_empty());
    russh::keys::decode_secret_key(text.trim(), pass).map_err(|e| {
        let msg = e.to_string();
        if msg.to_lowercase().contains("encrypt") || msg.to_lowercase().contains("passphrase") {
            anyhow::anyhow!("The key is protected by a passphrase (or the passphrase is wrong).")
        } else {
            anyhow::anyhow!("Unrecognised private key: {msg}")
        }
    })
}

/// Fills public key and type from the private key text.
pub fn complete(mut k: SshKey) -> anyhow::Result<SshKey> {
    let parsed = parse_private(&k.private_key, k.passphrase.as_deref())?;
    k.public_key = parsed.public_key().to_openssh()?;
    k.key_type = describe_algorithm(&parsed);
    if let Some(c) = &k.certificate {
        if c.trim().is_empty() {
            k.certificate = None;
        } else {
            ssh_key::Certificate::from_openssh(c.trim())
                .map_err(|e| anyhow::anyhow!("The certificate cannot be read: {e}"))?;
            k.key_type = format!("{} certificate", k.key_type);
        }
    }
    Ok(k)
}

/// SHA256 fingerprint of an OpenSSH public key line.
pub fn fingerprint_of_line(line: &str) -> Option<String> {
    let pk = PublicKey::from_openssh(line.trim()).ok()?;
    Some(pk.fingerprint(HashAlg::Sha256).to_string())
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// "<type> <base64>" without comment, for known-host entries.
pub fn public_key_line(key: &PublicKey) -> String {
    let mut k = key.clone();
    k.set_comment("");
    k.to_openssh().unwrap_or_default().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_reparse() {
        let k = generate(KeyKind::Ed25519, "test", None).unwrap();
        assert!(k.public_key.starts_with("ssh-ed25519 "));
        assert_eq!(k.key_type, "ED25519");
        let parsed = parse_private(&k.private_key, None).unwrap();
        assert_eq!(parsed.public_key().to_openssh().unwrap(), k.public_key);
        assert!(fingerprint_of_line(&k.public_key).unwrap().starts_with("SHA256:"));
    }

    #[test]
    fn passphrase_protected() {
        let k = generate(KeyKind::EcdsaP256, "p", Some("hunter2")).unwrap();
        assert!(parse_private(&k.private_key, None).is_err());
        assert!(parse_private(&k.private_key, Some("hunter2")).is_ok());
    }
}
