//! A minimal SSH agent answering over a forwarded agent channel with keys
//! from the keychain (list identities, sign). Everything else is refused.

use std::sync::Arc;

use russh::client::Msg;
use russh::keys::ssh_encoding::Encode;
use russh::keys::{HashAlg, PrivateKey};
use russh::Channel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const FLAG_RSA_SHA2_256: u32 = 2;
const FLAG_RSA_SHA2_512: u32 = 4;

fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

fn read_string<'a>(buf: &mut &'a [u8]) -> Option<&'a [u8]> {
    if buf.len() < 4 {
        return None;
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if buf.len() < 4 + len {
        return None;
    }
    let s = &buf[4..4 + len];
    *buf = &buf[4 + len..];
    Some(s)
}

fn read_u32(buf: &mut &[u8]) -> Option<u32> {
    if buf.len() < 4 {
        return None;
    }
    let v = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    *buf = &buf[4..];
    Some(v)
}

fn sign(key: &PrivateKey, data: &[u8], flags: u32) -> Option<Vec<u8>> {
    use russh::keys::signature::Signer;
    let sig: russh::keys::ssh_key::Signature = if let Some(rsa) = key.key_data().rsa() {
        let hash = if flags & FLAG_RSA_SHA2_512 != 0 {
            Some(HashAlg::Sha512)
        } else if flags & FLAG_RSA_SHA2_256 != 0 {
            Some(HashAlg::Sha256)
        } else {
            None
        };
        Signer::try_sign(&(rsa, hash), data).ok()?
    } else {
        Signer::try_sign(key.key_data(), data).ok()?
    };
    let mut out = Vec::new();
    sig.encode(&mut out).ok()?;
    Some(out)
}

/// Builds the reply for one request.
pub fn respond(keys: &[PrivateKey], request: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let Some((&kind, mut rest)) = request.split_first() else {
        out.push(FAILURE);
        return out;
    };
    match kind {
        REQUEST_IDENTITIES => {
            out.push(IDENTITIES_ANSWER);
            out.extend_from_slice(&(keys.len() as u32).to_be_bytes());
            for k in keys {
                let blob = k.public_key().to_bytes().unwrap_or_default();
                put_string(&mut out, &blob);
                put_string(&mut out, k.comment().as_bytes());
            }
        }
        SIGN_REQUEST => {
            let parsed = (|| {
                let blob = read_string(&mut rest)?;
                let data = read_string(&mut rest)?;
                let flags = read_u32(&mut rest).unwrap_or(0);
                let key = keys
                    .iter()
                    .find(|k| k.public_key().to_bytes().map(|b| b == blob).unwrap_or(false))?;
                sign(key, data, flags)
            })();
            match parsed {
                Some(sig) => {
                    out.push(SIGN_RESPONSE);
                    put_string(&mut out, &sig);
                }
                None => out.push(FAILURE),
            }
        }
        _ => out.push(FAILURE),
    }
    out
}

/// Serves agent requests on a forwarded channel until it closes.
pub async fn serve(channel: Channel<Msg>, keys: Arc<Vec<PrivateKey>>) {
    let mut stream = channel.into_stream();
    loop {
        let mut len = [0u8; 4];
        if stream.read_exact(&mut len).await.is_err() {
            break;
        }
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > 256 * 1024 {
            break;
        }
        let mut req = vec![0u8; len];
        if stream.read_exact(&mut req).await.is_err() {
            break;
        }
        let reply = respond(&keys, &req);
        let mut framed = (reply.len() as u32).to_be_bytes().to_vec();
        framed.extend_from_slice(&reply);
        if stream.write_all(&framed).await.is_err() {
            break;
        }
        let _ = stream.flush().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_signs() {
        let k = crate::keys::generate(crate::keys::KeyKind::Ed25519, "agent", None).unwrap();
        let key = crate::keys::parse_private(&k.private_key, None).unwrap();
        let keys = vec![key.clone()];
        let ids = respond(&keys, &[REQUEST_IDENTITIES]);
        assert_eq!(ids[0], IDENTITIES_ANSWER);
        assert_eq!(u32::from_be_bytes([ids[1], ids[2], ids[3], ids[4]]), 1);

        let mut req = vec![SIGN_REQUEST];
        put_string(&mut req, &key.public_key().to_bytes().unwrap());
        put_string(&mut req, b"challenge");
        req.extend_from_slice(&0u32.to_be_bytes());
        let resp = respond(&keys, &req);
        assert_eq!(resp[0], SIGN_RESPONSE);

        let resp = respond(&keys, &[99]);
        assert_eq!(resp, vec![FAILURE]);
    }
}
