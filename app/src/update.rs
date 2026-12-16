//! Update check, download with checksum/signature verification, and the
//! self-replacing install step.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use sha2::{Digest, Sha256};
use shellport_proto::UpdateManifest;

use crate::sync::Api;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A Linux package manager that installed this program.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Package {
    Rpm,
    Deb,
}

/// The package this program belongs to, when a package manager put it in
/// place (the Linux .rpm or .deb). Asked once per run.
pub fn package() -> Option<Package> {
    #[cfg(target_os = "linux")]
    {
        static KIND: std::sync::OnceLock<Option<Package>> = std::sync::OnceLock::new();
        *KIND.get_or_init(|| {
            let me = crate::paths::exe_path();
            if !me.starts_with("/usr") {
                return None;
            }
            let owns = |tool: &str, flag: &str| {
                std::process::Command::new(tool)
                    .arg(flag)
                    .arg(&me)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            };
            if owns("rpm", "-qf") {
                Some(Package::Rpm)
            } else if owns("dpkg", "-S") {
                Some(Package::Deb)
            } else {
                None
            }
        })
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// The releases folder on the update server this copy takes updates from:
/// the Windows installer, the Linux program itself, or the Linux package
/// matching how it was installed.
pub fn platform() -> &'static str {
    if cfg!(windows) {
        return "windows-x86_64";
    }
    match package() {
        Some(Package::Rpm) => "linux-x86_64-rpm",
        Some(Package::Deb) => "linux-x86_64-deb",
        None => "linux-x86_64",
    }
}

/// Whether this program may replace its own file (not when a package
/// manager put it in a system folder, as the Linux .deb does).
pub fn can_replace_self() -> bool {
    // Windows: the program renames itself aside while it runs and puts the
    // new one in its place; that works wherever the person may write
    #[cfg(not(unix))]
    {
        true
    }
    // Linux: not when a package manager owns the file (/usr/bin), so try
    // writing next to it
    #[cfg(unix)]
    {
        let me = crate::paths::exe_path();
        let probe = me.with_extension("update-probe");
        let ok = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }
}

pub fn is_newer(candidate: &str) -> bool {
    match (semver::Version::parse(candidate), semver::Version::parse(CURRENT_VERSION)) {
        (Ok(c), Ok(cur)) => c > cur,
        _ => false,
    }
}

pub fn check(server: &str, allow_invalid_certs: bool, channel: &str) -> anyhow::Result<Option<UpdateManifest>> {
    let api = Api::new(server, allow_invalid_certs)?;
    Ok(api.latest_update(channel)?.filter(|m| is_newer(&m.version)))
}

/// Verifies an Ed25519 signature (base64) over the hex SHA-256 string.
pub fn verify_signature(public_key_b64: &str, sha256_hex: &str, signature_b64: &str) -> anyhow::Result<()> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let pk = base64::engine::general_purpose::STANDARD.decode(public_key_b64.trim())?;
    let pk: [u8; 32] = pk.try_into().map_err(|_| anyhow::anyhow!("the update key must be 32 bytes"))?;
    let vk = VerifyingKey::from_bytes(&pk)?;
    let sig = base64::engine::general_purpose::STANDARD.decode(signature_b64.trim())?;
    let sig: [u8; 64] = sig.try_into().map_err(|_| anyhow::anyhow!("bad signature length"))?;
    vk.verify(sha256_hex.trim().as_bytes(), &Signature::from_bytes(&sig))
        .map_err(|_| anyhow::anyhow!("the update signature is not valid"))
}

/// Downloads the installer, checking size, SHA-256 and (optionally) the
/// signature. `progress` gets (done, total).
pub fn download(
    server: &str,
    allow_invalid_certs: bool,
    manifest: &UpdateManifest,
    public_key: &str,
    progress: &dyn Fn(u64, u64),
) -> anyhow::Result<PathBuf> {
    if !public_key.trim().is_empty() {
        let sig = manifest
            .signature
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("the update is not signed, but this device requires signed updates"))?;
        verify_signature(public_key, &manifest.sha256, sig)?;
    }
    let api = Api::new(server, allow_invalid_certs)?;
    let url = api.absolute(&manifest.url);
    let resp = api
        .agent()
        .get(&url)
        .timeout(Duration::from_secs(60 * 30))
        .call()
        .map_err(|e| anyhow::anyhow!("download failed: {e}"))?;
    // every download gets a folder of its own: an installer from an earlier try may still be
    // running from its file (Windows then refuses to write it again, "os error 32")
    let base = std::env::temp_dir().join("shellport-update");
    clear_old_downloads(&base, Duration::from_secs(600));
    let dir = new_download_dir(&base)?;
    let name = match (cfg!(windows), package()) {
        (true, _) => format!("Shellport-Setup-{}.exe", manifest.version),
        (false, Some(Package::Rpm)) => format!("shellport-{}.x86_64.rpm", manifest.version),
        (false, Some(Package::Deb)) => format!("shellport_{}_amd64.deb", manifest.version),
        (false, None) => format!("shellport-{}", manifest.version),
    };
    let target = dir.join(name);
    let mut file = std::fs::File::create(&target)?;
    let mut reader = resp.into_reader().take(2 * 1024 * 1024 * 1024);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, manifest.size);
    }
    file.flush()?;
    drop(file);
    let got = hex::encode(hasher.finalize());
    if !got.eq_ignore_ascii_case(manifest.sha256.trim()) {
        let _ = std::fs::remove_file(&target);
        anyhow::bail!("the download is damaged (checksum mismatch)");
    }
    if manifest.size != 0 && done != manifest.size {
        let _ = std::fs::remove_file(&target);
        anyhow::bail!("the download is incomplete");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(target)
}

/// A fresh folder under `base` for one download; no two calls ever share one.
fn new_download_dir(base: &Path) -> std::io::Result<PathBuf> {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = base.join(format!("{}-{millis}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Removes what earlier downloads left in `base` (also the loose files older versions of Shellport
/// put there). What is younger than `keep_younger` stays, and so does anything still in use, such as an
/// installer that is running: failures are ignored.
fn clear_old_downloads(base: &Path, keep_younger: Duration) {
    let Ok(entries) = std::fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= keep_younger);
        if !old {
            continue;
        }
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Starts the downloaded installer so it replaces this program once it quit.
pub fn launch_replacement(downloaded: &Path) -> anyhow::Result<()> {
    let me = crate::paths::exe_path();
    let pid = std::process::id();
    let mut cmd = std::process::Command::new(downloaded);
    cmd.arg("--apply-update").arg(&me).arg("--wait-pid").arg(pid.to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(DETACHED_PROCESS);
    }
    cmd.spawn()?;
    Ok(())
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

/// Installs a downloaded Linux package with the package manager. The
/// system asks for the password in its own dialog (pkexec / polkit); this
/// waits until it is done.
pub fn install_package(file: &Path) -> anyhow::Result<()> {
    let (tool, args): (&str, &[&str]) = match package() {
        Some(Package::Rpm) => ("rpm", &["-U"]),
        Some(Package::Deb) => ("dpkg", &["-i"]),
        None => anyhow::bail!("this copy was not installed as a package"),
    };
    let by_hand = match package() {
        Some(Package::Deb) => format!("sudo apt install {}", file.display()),
        _ => format!("sudo dnf install {}", file.display()),
    };
    let pkexec = find_tool("pkexec").ok_or_else(|| anyhow::anyhow!("the system has no pkexec to ask for the password. Install it by hand: {by_hand}"))?;
    let tool = find_tool(tool).ok_or_else(|| anyhow::anyhow!("{tool} is missing. Install it by hand: {by_hand}"))?;
    let out = std::process::Command::new(pkexec)
        .arg(tool)
        .args(args)
        .arg(file)
        .stdin(std::process::Stdio::null())
        .output()?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126) => anyhow::bail!("Installing was cancelled: the password dialog was closed."),
        Some(127) => anyhow::bail!("Installing was not allowed (wrong password, or the system could not show a password dialog)."),
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error");
            anyhow::bail!("Installing the package failed: {last}")
        }
    }
}

/// Starts the program at `exe` (just updated in place by the package
/// manager) once this process `pid` has ended.
pub fn restart(exe: &Path, pid: u32) -> anyhow::Result<()> {
    // a running program whose file was replaced reads as "… (deleted)"
    let s = exe.to_string_lossy();
    let exe = PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(&s));
    std::process::Command::new(exe).arg("--wait-pid").arg(pid.to_string()).spawn()?;
    Ok(())
}

/// Waits (at most `limit`) until the process `pid` has ended, so a
/// restarted copy does not start while the old one still saves.
pub fn wait_for_exit(pid: u32, limit: Duration) {
    #[cfg(target_os = "linux")]
    {
        let deadline = std::time::Instant::now() + limit;
        while std::time::Instant::now() < deadline {
            // gone, or ended and only waiting to be collected (zombie)
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.trim_start().chars().next());
            if matches!(state, None | Some('Z') | Some('X')) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // no cheap check here: a short pause lets the old copy finish saving
        let _ = (pid, limit);
        std::thread::sleep(Duration::from_millis(800));
    }
}

/// Runs inside the new version: waits for the old one to exit, copies itself
/// over it, updates the installed version and starts it again.
pub fn apply_update(target: &Path, wait_pid: Option<u32>) -> anyhow::Result<()> {
    let me = crate::paths::exe_path();
    let _ = wait_pid;
    replace_file(target, &me)?;
    crate::install::update_registered_version(CURRENT_VERSION);
    std::process::Command::new(target).spawn()?;
    // the backup is removed on the next start (it may still be locked now)
    Ok(())
}

/// Puts `new` in the place of `target` (which may be running): the old file is
/// renamed aside first and put back when copying fails.
pub fn replace_file(target: &Path, new: &Path) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut backup = None;
    // the old program may still be running for a moment
    loop {
        if !target.exists() {
            break;
        }
        match move_aside(target) {
            Ok(b) => {
                backup = Some(b);
                break;
            }
            Err(e) => {
                if std::time::Instant::now() > deadline {
                    anyhow::bail!("the old version is still running ({e})");
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
    if let Err(e) = std::fs::copy(new, target) {
        // put the old version back
        if let Some(b) = backup {
            let _ = std::fs::rename(b, target);
        }
        anyhow::bail!("could not install the update: {e}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

/// Renames the program to a backup name, so a new file can take its place. The usual backup name
/// can be taken by a copy of the program that still runs (the AI agent program that Claude keeps
/// running for hours is one): such a file can be neither deleted nor replaced, so the next free
/// name is used instead.
fn move_aside(target: &Path) -> std::io::Result<PathBuf> {
    let mut last = None;
    for n in 0..20 {
        let backup = if n == 0 { target.with_extension("old.exe") } else { target.with_extension(format!("old{n}.exe")) };
        if backup.exists() && std::fs::remove_file(&backup).is_err() {
            // still in use: try the next name
            last = Some(std::io::Error::other(format!("{} is in use", backup.display())));
            continue;
        }
        match std::fs::rename(target, &backup) {
            Ok(()) => return Ok(backup),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free backup name")))
}

/// Removes leftovers of a previous update (those still in use stay until a later start).
pub fn cleanup_after_update() {
    let me = crate::paths::exe_path();
    let (Some(dir), Some(stem)) = (me.parent(), me.file_stem().map(|s| s.to_string_lossy().to_string())) else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&format!("{stem}.old")) && name.ends_with(".exe") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ----- release signing (for whoever publishes updates) -------------------------

/// Where the public key of a signing key file is kept: `release.key` →
/// `release.pub` (safe to share; devices are given it).
pub fn public_key_path(key_file: &Path) -> PathBuf {
    key_file.with_extension("pub")
}

/// Writes a new signing key file and returns the public key (base64), which
/// also goes into a `.pub` file next to it, so it can be looked up later.
pub fn generate_release_key(path: &Path) -> anyhow::Result<String> {
    use ed25519_dalek::SigningKey;
    if path.exists() {
        anyhow::bail!("{} already exists", path.display());
    }
    let mut seed = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut seed);
    let sk = SigningKey::from_bytes(&seed);
    std::fs::write(path, base64::engine::general_purpose::STANDARD.encode(seed))?;
    let public = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
    std::fs::write(public_key_path(path), format!("{public}\n"))?;
    Ok(public)
}

/// Signs an installer: writes `<file>.sig` next to it; returns the hash.
pub fn sign_release(installer: &Path, key_file: &Path) -> anyhow::Result<String> {
    use ed25519_dalek::{Signer, SigningKey};
    let seed = base64::engine::general_purpose::STANDARD.decode(std::fs::read_to_string(key_file)?.trim())?;
    let seed: [u8; 32] = seed.try_into().map_err(|_| anyhow::anyhow!("bad key file"))?;
    let sk = SigningKey::from_bytes(&seed);
    let mut f = std::fs::File::open(installer)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher)?;
    let sha = hex::encode(hasher.finalize());
    let sig = sk.sign(sha.as_bytes());
    let sig_path = PathBuf::from(format!("{}.sig", installer.display()));
    std::fs::write(&sig_path, base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()))?;
    Ok(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("99.0.0"));
        assert!(!is_newer("0.0.1"));
        assert!(!is_newer("garbage"));
    }

    /// An installer from an earlier try still runs from its file: the next download must not need
    /// that file (Windows says "os error 32" when it is written while it is in use).
    #[test]
    fn a_running_installer_does_not_block_the_next_download() {
        let base = std::env::temp_dir().join(format!("shellport-dl-test-{}", std::process::id()));
        let first = new_download_dir(&base).unwrap();
        let installer = first.join("Shellport-Setup-9.9.9.exe");
        std::fs::write(&installer, b"installer").unwrap();
        // held the way a running program is held: nobody else may write or delete it
        let mut held = std::fs::OpenOptions::new();
        held.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            held.share_mode(1); // reading only
        }
        let _running = held.open(&installer).unwrap();
        #[cfg(windows)]
        assert_eq!(std::fs::File::create(&installer).err().and_then(|e| e.raw_os_error()), Some(32), "the old way fails");

        let second = new_download_dir(&base).unwrap();
        assert_ne!(first, second, "each download has its own folder");
        std::fs::write(second.join("Shellport-Setup-9.9.9.exe"), b"installer").unwrap();

        // cleaning up must not trip over what is still in use
        clear_old_downloads(&base, Duration::ZERO);
        #[cfg(windows)]
        assert!(installer.exists(), "the running installer stays");
        assert!(!second.exists(), "what nobody uses is removed");
        // what is younger than the limit is left alone
        let third = new_download_dir(&base).unwrap();
        std::fs::write(third.join("x"), b"x").unwrap();
        clear_old_downloads(&base, Duration::from_secs(3600));
        assert!(third.join("x").exists());
    }

    /// The program is replaced even when the usual backup name is taken by a copy that still runs
    /// (this made the update to 1.6.1 fail after 60 seconds on a PC where Claude kept the agent program running).
    #[test]
    fn replacing_works_while_an_old_backup_is_still_running() {
        let dir = std::env::temp_dir().join(format!("shellport-replace-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("Shellport.exe");
        let new = dir.join("new.bin");
        std::fs::write(&target, b"version one").unwrap();
        std::fs::write(&new, b"version two").unwrap();
        // the backup of an earlier update, held the way a running program is held
        let old = dir.join("Shellport.old.exe");
        std::fs::write(&old, b"version zero").unwrap();
        let mut held = std::fs::OpenOptions::new();
        held.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            held.share_mode(1);
        }
        let _running = held.open(&old).unwrap();

        replace_file(&target, &new).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"version two");
        #[cfg(windows)]
        {
            assert_eq!(std::fs::read(&old).unwrap(), b"version zero", "the running copy was left alone");
            assert_eq!(std::fs::read(dir.join("Shellport.old1.exe")).unwrap(), b"version one", "the old version went to the next name");
        }

        // and again, a second update in a row
        std::fs::write(&new, b"version three").unwrap();
        replace_file(&target, &new).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"version three");
    }

    /// A real release's signature, made before ed25519-dalek 3: installed
    /// copies keep checking updates the same way, whichever version signs.
    #[test]
    fn a_signature_from_an_earlier_release_still_checks() {
        // Shellport-Setup-2.1.0.exe, the release key's public half and its .sig
        let public = "+5qx0DOpEtQjkzUdJBLXwZ/+1hGQ/O1x13vCxpOeASA=";
        let sha = "4b2321925532424beac600cdf6290176f57e4cafa08ace1e1c92c4587aa1817e";
        let sig = "OWVhJrVmwR2NhnpByFi8YXUsCDdMkKBE9ND0UHWfrYQP8kJGxOfTIA+tfKk8kr4VCB0yyfapDS4/X1bPbjsGAQ==";
        verify_signature(public, sha, sig).unwrap();
        // one digit of the hash changed: not valid
        assert!(verify_signature(public, &sha.replace('4', "5"), sig).is_err());
    }

    #[test]
    fn sign_and_verify() {
        let dir = std::env::temp_dir().join(format!("shellport-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("release.key");
        let _ = std::fs::remove_file(&key);
        let public = generate_release_key(&key).unwrap();
        assert_eq!(std::fs::read_to_string(public_key_path(&key)).unwrap().trim(), public);
        let file = dir.join("Shellport-Setup-9.9.9.exe");
        std::fs::write(&file, b"installer").unwrap();
        let sha = sign_release(&file, &key).unwrap();
        let sig = std::fs::read_to_string(format!("{}.sig", file.display())).unwrap();
        verify_signature(&public, &sha, &sig).unwrap();
        assert!(verify_signature(&public, "0000", &sig).is_err());
    }
}
