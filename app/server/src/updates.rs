//! Offers the newest installer found in the releases folder as an update.
//!
//! Layout: `<releases>/<platform>/<Name>-<semver>.exe`, for example
//! `releases/windows-x86_64/Shellport-Setup-1.2.0.exe`. Optional files next
//! to an installer: `<file>.sig` (base64 Ed25519 signature over the hex
//! SHA-256) and `<file>.notes.md` (release notes).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use shellport_proto::UpdateManifest;

#[derive(Clone)]
struct CachedHash {
    size: u64,
    modified: SystemTime,
    sha256: String,
}

#[derive(Default)]
pub struct Releases {
    cache: Mutex<HashMap<PathBuf, CachedHash>>,
}

/// Finds the version in a file name such as `Shellport-Setup-1.2.0.exe`.
pub fn version_from_file_name(name: &str) -> Option<semver::Version> {
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".msi"))
        .or_else(|| name.strip_suffix(".zip"))
        .or_else(|| name.strip_suffix(".AppImage"))
        .unwrap_or(name);
    let bytes = stem.as_bytes();
    for i in 0..bytes.len() {
        let starts_token = i == 0 || matches!(bytes[i - 1], b'-' | b'_' | b'v' | b'V' | b' ');
        if starts_token && bytes[i].is_ascii_digit() {
            if let Ok(v) = semver::Version::parse(&stem[i..]) {
                return Some(v);
            }
        }
    }
    None
}

/// Only plain file names are served (no folders, no parent references).
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 200
        && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
        && name != ".."
}

/// Whether a file in a platform's folder is the program itself, which the app
/// replaces itself with: `.exe` for Windows, a file without extension for
/// Linux. Packages (.msi, .deb, .rpm, archives), signatures, notes and files
/// still being copied (.part) are never offered.
pub fn is_installer_name(platform: &str, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if platform.starts_with("windows") {
        lower.ends_with(".exe")
    } else {
        // the version's last dot is part of the name, so look at the last
        // dot after the version: an extension is letters only
        match lower.rsplit_once('.') {
            Some((_, ext)) => !ext.is_empty() && ext.chars().all(|c| c.is_ascii_digit()),
            None => true,
        }
    }
}

pub fn safe_platform(p: &str) -> bool {
    !p.is_empty() && p.len() < 64 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Releases {
    fn sha256_of(&self, path: &Path) -> std::io::Result<(String, u64)> {
        let meta = std::fs::metadata(path)?;
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some(c) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
            if c.size == meta.len() && c.modified == modified {
                return Ok((c.sha256.clone(), c.size));
            }
        }
        let mut file = std::fs::File::open(path)?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher)?;
        let sha = hex::encode(hasher.finalize());
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(
            path.to_path_buf(),
            CachedHash {
                size: meta.len(),
                modified,
                sha256: sha.clone(),
            },
        );
        Ok((sha, meta.len()))
    }

    /// Newest release for a platform; pre-releases only on the beta channel.
    pub fn latest(&self, root: &Path, platform: &str, beta: bool) -> Option<UpdateManifest> {
        if !safe_platform(platform) {
            return None;
        }
        let dir = root.join(platform);
        let mut best: Option<(semver::Version, PathBuf, String)> = None;
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !safe_name(&name) || !is_installer_name(platform, &name) {
                continue;
            }
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let Some(v) = version_from_file_name(&name) else { continue };
            if !v.pre.is_empty() && !beta {
                continue;
            }
            if best.as_ref().map(|(b, _, _)| v > *b).unwrap_or(true) {
                best = Some((v, entry.path(), name));
            }
        }
        let (version, path, name) = best?;
        let (sha256, size) = self.sha256_of(&path).ok()?;
        let signature = std::fs::read_to_string(dir.join(format!("{name}.sig")))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let notes = std::fs::read_to_string(dir.join(format!("{name}.notes.md")))
            .or_else(|_| std::fs::read_to_string(dir.join("notes.md")))
            .unwrap_or_default();
        let published_at = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Some(UpdateManifest {
            version: version.to_string(),
            url: format!("{}/{}/{}", shellport_proto::paths::RELEASES, platform, name),
            sha256,
            size,
            notes,
            signature,
            published_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_in_names() {
        assert_eq!(
            version_from_file_name("Shellport-Setup-1.2.0.exe").unwrap().to_string(),
            "1.2.0"
        );
        assert_eq!(
            version_from_file_name("shellport_v2.0.1-beta.3.exe").unwrap().to_string(),
            "2.0.1-beta.3"
        );
        assert!(version_from_file_name("readme.txt").is_none());
    }

    /// The app offers "Update server" when the server is older than the one it
    /// ships; both numbers are kept the same.
    #[test]
    fn server_version_matches_the_one_the_app_ships() {
        assert_eq!(env!("CARGO_PKG_VERSION"), shellport_proto::CURRENT_SERVER_VERSION);
    }

    #[test]
    fn names() {
        assert!(safe_name("Shellport-1.0.0.exe"));
        assert!(!safe_name("../secret"));
        assert!(!safe_name("a/b.exe"));
        assert!(safe_platform("windows-x86_64"));
        assert!(!safe_platform("../x"));
    }

    #[test]
    fn picks_newest() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("windows-x86_64");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("Shellport-Setup-1.0.0.exe"), b"old").unwrap();
        std::fs::write(p.join("Shellport-Setup-1.1.0.exe"), b"new").unwrap();
        std::fs::write(p.join("Shellport-Setup-1.2.0-beta.1.exe"), b"beta").unwrap();
        let r = Releases::default();
        let m = r.latest(dir.path(), "windows-x86_64", false).unwrap();
        assert_eq!(m.version, "1.1.0");
        assert_eq!(m.size, 3);
        assert_eq!(m.url, "/releases/windows-x86_64/Shellport-Setup-1.1.0.exe");
        let b = r.latest(dir.path(), "windows-x86_64", true).unwrap();
        assert_eq!(b.version, "1.2.0-beta.1");
    }
}
