//! The app password. With one set, the key that encrypts the local vault is
//! kept only wrapped by the password (stretched with Argon2id), never next to
//! the vault: without the password nothing on this computer can be read, not
//! even by someone with access to the files or this Windows/Linux user.
//! The app asks for it at start and after the chosen idle time.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shellport_proto::KdfParams;

use crate::crypto::{self, KEY_LEN};

/// Mutex locking that survives a panic elsewhere (`locked()`).
pub use crate::mutex_ext::LockExt;

const AAD: &[u8] = b"shellport-app-lock";
/// The shortest app password.
pub const MIN_LENGTH: usize = 8;

#[derive(Serialize, Deserialize)]
struct LockFile {
    version: u32,
    kdf: KdfParams,
    /// The vault's key, sealed with a key from the password.
    sealed_key: String,
}

#[derive(Debug)]
pub enum Failure {
    Wrong,
    Other(String),
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("lock.json")
}

fn key_path(dir: &Path) -> PathBuf {
    dir.join("local.key")
}

fn write(dir: &Path, password: &str, key: &[u8; KEY_LEN]) -> anyhow::Result<()> {
    let kdf = crypto::default_kdf();
    let keys = crypto::derive_password_keys(password, &kdf)?;
    let file = LockFile { version: 1, sealed_key: crypto::seal(&keys.wrap_key, key, AAD)?, kdf };
    crate::paths::write_atomic(&lock_path(dir), serde_json::to_string(&file)?.as_bytes())?;
    Ok(())
}

fn unlock_in(dir: &Path, password: &str) -> Result<[u8; KEY_LEN], Failure> {
    let other = |e: &dyn std::fmt::Display| Failure::Other(e.to_string());
    let text = std::fs::read_to_string(lock_path(dir)).map_err(|e| other(&e))?;
    let file: LockFile = serde_json::from_str(&text).map_err(|e| other(&e))?;
    let keys = crypto::derive_password_keys(password, &file.kdf).map_err(|e| other(&e))?;
    let plain = crypto::open(&keys.wrap_key, &file.sealed_key, AAD).map_err(|_| Failure::Wrong)?;
    if plain.len() != KEY_LEN {
        return Err(Failure::Other("the lock file is damaged".into()));
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&plain);
    Ok(key)
}

fn enable_in(dir: &Path, password: &str, key: &[u8; KEY_LEN]) -> anyhow::Result<()> {
    write(dir, password, key)?;
    // only now the plain copy goes away
    let _ = std::fs::remove_file(key_path(dir));
    Ok(())
}

fn disable_in(dir: &Path, password: &str) -> Result<[u8; KEY_LEN], Failure> {
    let key = unlock_in(dir, password)?;
    crate::secure::save(&key_path(dir), &key).map_err(|e| Failure::Other(e.to_string()))?;
    let _ = std::fs::remove_file(lock_path(dir));
    Ok(key)
}

fn change_in(dir: &Path, old: &str, new: &str) -> Result<(), Failure> {
    let key = unlock_in(dir, old)?;
    write(dir, new, &key).map_err(|e| Failure::Other(e.to_string()))
}

// ----- not asking again until the PC was restarted --------------------------------

/// When the PC was started (seconds since 1970), from its uptime.
fn boot_time() -> Option<u64> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    #[cfg(windows)]
    let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    #[cfg(not(windows))]
    let up = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse::<f64>().ok()? as u64;
    now.checked_sub(up)
}

/// Where the remembered session lives: in the data folder (protected by
/// Windows) or, on Linux, in the runtime folder that is emptied at every restart.
fn session_path(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(dir.join("session.dat"))
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        let rt = std::env::var_os("XDG_RUNTIME_DIR")?;
        Some(PathBuf::from(rt).join("shellport-session"))
    }
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    boot: u64,
    key: String,
}

/// How far two boot times may differ and still be the same start of the PC.
const BOOT_TOLERANCE: u64 = 180;

fn remember_session_in(path: &Path, boot: u64, key: &[u8; KEY_LEN]) -> std::io::Result<()> {
    let text = serde_json::to_vec(&SessionFile { boot, key: crypto::b64(key) }).map_err(std::io::Error::other)?;
    crate::secure::save(path, &text)
}

fn session_key_in(path: &Path, boot_now: u64) -> Option<[u8; KEY_LEN]> {
    let raw = crate::secure::load(path)?;
    let f: SessionFile = serde_json::from_slice(&raw).ok()?;
    if f.boot.abs_diff(boot_now) > BOOT_TOLERANCE {
        // the PC was restarted since: ask again
        let _ = std::fs::remove_file(path);
        return None;
    }
    let k = crypto::unb64(&f.key).ok()?;
    (k.len() == KEY_LEN).then(|| {
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&k);
        key
    })
}

/// Remembers the unlocked vault key until the PC is restarted.
pub fn remember_session(key: &[u8; KEY_LEN]) {
    if let (Some(path), Some(boot)) = (session_path(&crate::paths::data_dir()), boot_time()) {
        let _ = remember_session_in(&path, boot, key);
    }
}

/// The key of this PC session, when the app was unlocked since the PC started.
pub fn session_key() -> Option<[u8; KEY_LEN]> {
    session_key_in(&session_path(&crate::paths::data_dir())?, boot_time()?)
}

/// Makes the next start ask again (a manual lock, or the password changed or went away).
pub fn forget_session() {
    forget_session_only();
    // an agent that was allowed to go on after the app closed loses the key, too
    stop_sharing_with_agent();
}

/// The same, but an agent that was allowed to go on keeps its access (the lock after the idle time).
pub fn forget_session_only() {
    if let Some(path) = session_path(&crate::paths::data_dir()) {
        let _ = std::fs::remove_file(path);
    }
}

// ----- Windows Hello -----------------------------------------------------------------

fn hello_path() -> PathBuf {
    crate::paths::data_dir().join("hello.dat")
}

/// Lets Windows Hello unlock: the key is kept in a file Windows protects for this user.
pub fn enable_hello(key: &[u8; KEY_LEN]) -> std::io::Result<()> {
    crate::secure::save(&hello_path(), key)
}

pub fn disable_hello() {
    let _ = std::fs::remove_file(hello_path());
}

pub fn hello_enabled() -> bool {
    hello_path().exists()
}

/// The key, once Windows Hello said yes.
pub fn hello_key() -> Option<[u8; KEY_LEN]> {
    let k = crate::secure::load(&hello_path())?;
    (k.len() == KEY_LEN).then(|| {
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&k);
        key
    })
}

// ----- the AI agent, while the app is open and unlocked ---------------------------------

/// How old a sign of life of the unlocked app may be (it renews itself every
/// few seconds; after a crash the agent is locked out again after this long).
const AGENT_FRESH_SECS: u64 = 90;

#[derive(Serialize, Deserialize)]
struct AgentFile {
    /// When the app last said "I am open and unlocked" (seconds since 1970).
    at: u64,
    key: String,
    /// Set when the person allowed agents to go on after the app is closed: the key then holds
    /// until the PC is restarted (this is that start of the PC), not only while the app renews it.
    #[serde(default)]
    boot: Option<u64>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Where the unlocked app hands the key to the AI agent program: in the data
/// folder (Windows protects it for this user) or, on Linux, in the runtime
/// folder that only this user can enter and that is emptied at logout.
fn agent_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(crate::paths::data_dir().join("agent-access.dat"))
    }
    #[cfg(not(windows))]
    {
        let rt = std::env::var_os("XDG_RUNTIME_DIR")?;
        Some(PathBuf::from(rt).join("shellport-agent"))
    }
}

fn share_with_agent_in(path: &Path, now: u64, key: &[u8; KEY_LEN], boot: Option<u64>) -> std::io::Result<()> {
    let text = serde_json::to_vec(&AgentFile { at: now, key: crypto::b64(key), boot }).map_err(std::io::Error::other)?;
    #[cfg(windows)]
    {
        crate::secure::save(path, &text)
    }
    #[cfg(not(windows))]
    {
        // not sealed with the app password's key: the agent program has to read it
        crate::paths::write_atomic(path, &text)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
}

fn agent_key_in(path: &Path, now: u64, boot_now: Option<u64>) -> Option<[u8; KEY_LEN]> {
    #[cfg(windows)]
    let raw = crate::secure::load(path)?;
    #[cfg(not(windows))]
    let raw = std::fs::read(path).ok()?;
    let f: AgentFile = serde_json::from_slice(&raw).ok()?;
    let valid = match (f.boot, boot_now) {
        // allowed beyond the app: valid for the rest of this start of the PC
        (Some(b), Some(now_boot)) => b.abs_diff(now_boot) <= BOOT_TOLERANCE,
        (Some(_), None) => false,
        // otherwise only while the open app keeps renewing it
        (None, _) => f.at.abs_diff(now) <= AGENT_FRESH_SECS,
    };
    if !valid {
        // the app is closed or did not answer for a while (or the PC was restarted): locked again
        let _ = std::fs::remove_file(path);
        return None;
    }
    let k = crypto::unb64(&f.key).ok()?;
    (k.len() == KEY_LEN).then(|| {
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&k);
        key
    })
}

/// The open, unlocked app lets the AI agent program use the vault. Called
/// again every few seconds; stops when the app locks, closes, or agents are
/// switched off.
///
/// With `beyond_app` (the person allowed it) the key stays valid after the app is closed, until
/// the PC is restarted or the person locks Shellport on purpose.
pub fn share_with_agent(key: &[u8; KEY_LEN], beyond_app: bool) -> std::io::Result<()> {
    let Some(path) = agent_path() else { return Ok(()) };
    let boot = if beyond_app { boot_time() } else { None };
    share_with_agent_in(&path, now_secs(), key, boot)
}

/// The key, when the app is open and unlocked right now and allows agents, or when the person let
/// agents go on after closing it and the PC has not been restarted since.
pub fn agent_key() -> Option<[u8; KEY_LEN]> {
    agent_key_in(&agent_path()?, now_secs(), boot_time())
}

/// Takes the key away from the AI agent program again.
pub fn stop_sharing_with_agent() {
    if let Some(path) = agent_path() {
        let _ = std::fs::remove_file(path);
    }
}

// ----- for the app, in its data folder ------------------------------------------

/// Whether an app password is set.
pub fn is_set() -> bool {
    lock_path(&crate::paths::data_dir()).exists()
}

/// The vault's key for this password; `Err(Wrong)` for a wrong one.
pub fn unlock(password: &str) -> Result<[u8; KEY_LEN], Failure> {
    let key = unlock_in(&crate::paths::data_dir(), password)?;
    crate::secure::set_master(Some(key));
    Ok(key)
}

pub fn check_new_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_LENGTH {
        return Err(format!("Use at least {MIN_LENGTH} characters."));
    }
    Ok(())
}

/// Sets the app password: the key moves from its file into the lock file.
pub fn enable(password: &str, key: &[u8; KEY_LEN]) -> anyhow::Result<()> {
    enable_in(&crate::paths::data_dir(), password, key)?;
    crate::secure::set_master(Some(*key));
    Ok(())
}

/// Takes the app password away (needs the current one): the key returns to
/// the protected key file.
pub fn disable(password: &str) -> Result<[u8; KEY_LEN], Failure> {
    let key = disable_in(&crate::paths::data_dir(), password)?;
    crate::secure::set_master(None);
    forget_session();
    disable_hello();
    Ok(key)
}

/// A new app password in place of the current one.
pub fn change(old: &str, new: &str) -> Result<(), Failure> {
    change_in(&crate::paths::data_dir(), old, new)?;
    // the password changed: everything remembered under the old one is dropped
    forget_session();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_protects_the_key() {
        // a folder of its own: never the real data folder
        let dir = std::env::temp_dir().join(format!("shellport-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crypto::random_key();
        crate::secure::save(&key_path(&dir), &key).unwrap();
        assert!(!lock_path(&dir).exists());

        assert!(check_new_password("short").is_err());
        enable_in(&dir, "correct horse battery", &key).unwrap();
        assert!(!key_path(&dir).exists(), "the key is no longer stored plainly");
        let file = std::fs::read_to_string(lock_path(&dir)).unwrap();
        assert!(!file.contains(&crypto::b64(&key)), "the key is not in the lock file as it is");

        assert_eq!(unlock_in(&dir, "correct horse battery").ok(), Some(key));
        assert!(matches!(unlock_in(&dir, "wrong password!!"), Err(Failure::Wrong)));
        assert!(matches!(change_in(&dir, "not the password", "another long one"), Err(Failure::Wrong)));
        change_in(&dir, "correct horse battery", "another long one").unwrap();
        assert!(matches!(unlock_in(&dir, "correct horse battery"), Err(Failure::Wrong)));
        assert_eq!(unlock_in(&dir, "another long one").ok(), Some(key));

        // the remembered session holds only for the PC start it was made in
        let session = dir.join("session-test");
        remember_session_in(&session, 1_000_000, &key).unwrap();
        assert_eq!(session_key_in(&session, 1_000_060), Some(key), "same start of the PC");
        assert_eq!(session_key_in(&session, 1_005_000), None, "after a restart it asks again");
        assert!(!session.exists(), "and the remembered key is gone");

        // the agent gets the key only while the app keeps saying it is open
        let agent = dir.join("agent-test");
        assert_eq!(agent_key_in(&agent, 5_000, Some(7)), None, "nothing shared yet");
        share_with_agent_in(&agent, 5_000, &key, None).unwrap();
        assert_eq!(agent_key_in(&agent, 5_030, Some(7)), Some(key), "fresh sign of life");
        assert_eq!(agent_key_in(&agent, 5_000 + AGENT_FRESH_SECS, Some(7)), Some(key), "still fresh at the edge");
        assert_eq!(agent_key_in(&agent, 5_000 + AGENT_FRESH_SECS + 1, Some(7)), None, "the app went quiet: locked again");
        assert!(!agent.exists(), "and the shared key is gone");
        share_with_agent_in(&agent, 9_000, &key, None).unwrap();
        assert_eq!(agent_key_in(&agent, 4_000, Some(7)), None, "a time far from now is not trusted either");

        // allowed beyond the app: the key holds for this start of the PC, however long the app stays closed
        share_with_agent_in(&agent, 5_000, &key, Some(1_000_000)).unwrap();
        assert_eq!(agent_key_in(&agent, 5_000 + 86_400, Some(1_000_060)), Some(key), "a day later, same start of the PC");
        assert_eq!(agent_key_in(&agent, 5_000 + 86_400, Some(1_000_000 + BOOT_TOLERANCE + 1)), None, "after a restart it is gone");
        assert!(!agent.exists(), "and the shared key is gone");
        share_with_agent_in(&agent, 5_000, &key, Some(1_000_000)).unwrap();
        assert_eq!(agent_key_in(&agent, 5_000, None), None, "without a known start of the PC it is not trusted");

        assert!(matches!(disable_in(&dir, "nope nope nope"), Err(Failure::Wrong)));
        assert!(lock_path(&dir).exists());
        assert_eq!(disable_in(&dir, "another long one").ok(), Some(key));
        assert!(!lock_path(&dir).exists());
        assert!(key_path(&dir).exists(), "the key is back in its file");
        assert_eq!(crate::secure::load(&key_path(&dir)), Some(key.to_vec()));
    }
}
