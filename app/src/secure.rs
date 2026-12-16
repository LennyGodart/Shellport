//! Protects small secrets (local vault key, sync session) with the operating
//! system: on Windows the Data Protection API ties them to the signed-in
//! user; elsewhere the file is written with owner-only permissions.

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    const ENTROPY: &[u8] = b"shellport-local-secret-v1";

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: data.len() as u32,
                pbData: data.as_ptr() as *mut u8,
            };
            let entropy = CRYPT_INTEGER_BLOB {
                cbData: ENTROPY.len() as u32,
                pbData: ENTROPY.as_ptr() as *mut u8,
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            );
            if ok == 0 || output.pbData.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData as HLOCAL);
            Some(out)
        }
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: data.len() as u32,
                pbData: data.as_ptr() as *mut u8,
            };
            let entropy = CRYPT_INTEGER_BLOB {
                cbData: ENTROPY.len() as u32,
                pbData: ENTROPY.as_ptr() as *mut u8,
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: std::ptr::null_mut(),
            };
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            );
            if ok == 0 || output.pbData.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData as HLOCAL);
            Some(out)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// Marks data sealed with the app password's key.
    const MAGIC: &[u8] = b"SPK1";

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        match *super::MASTER.lock().ok()? {
            // with an app password set, secrets are sealed with its key
            Some(key) => {
                let sealed = crate::crypto::seal(&key, data, b"shellport-secret").ok()?;
                let mut out = MAGIC.to_vec();
                out.extend_from_slice(sealed.as_bytes());
                Some(out)
            }
            None => Some(data.to_vec()),
        }
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        match data.strip_prefix(MAGIC) {
            Some(sealed) => {
                let key = (*super::MASTER.lock().ok()?)?;
                crate::crypto::open(&key, std::str::from_utf8(sealed).ok()?, b"shellport-secret").ok()
            }
            None => Some(data.to_vec()),
        }
    }
}

pub use imp::{protect, unprotect};

/// The key an app password unlocks. Where the operating system does not
/// protect secrets for the user (Linux), secrets are sealed with it while an
/// app password is set; on Windows the system's own protection is used anyway.
static MASTER: std::sync::Mutex<Option<[u8; crate::crypto::KEY_LEN]>> = std::sync::Mutex::new(None);

pub fn set_master(key: Option<[u8; crate::crypto::KEY_LEN]>) {
    if let Ok(mut m) = MASTER.lock() {
        *m = key;
    }
}

/// Saves a protected secret to a file.
pub fn save(path: &std::path::Path, secret: &[u8]) -> std::io::Result<()> {
    let data = protect(secret)
        .ok_or_else(|| std::io::Error::other("the system refused to protect the secret"))?;
    crate::paths::write_atomic(path, &data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Loads a protected secret; None when missing or not readable by this user.
pub fn load(path: &std::path::Path) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok()?;
    unprotect(&data)
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let p = super::protect(b"hello").unwrap();
        assert_eq!(super::unprotect(&p).unwrap(), b"hello");
    }
}
