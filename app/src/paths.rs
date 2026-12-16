//! Where Shellport keeps its files.
//!
//! Installed / normal use: `%APPDATA%\Shellport`. Portable use: a `data`
//! folder next to the program when a file named `portable` sits beside it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_NAME: &str = "Shellport";

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("shellport.exe"))
}

pub fn exe_dir() -> PathBuf {
    exe_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn is_portable() -> bool {
    exe_dir().join("portable").exists()
}

/// Overrides the data folder (used by tests and the screenshot mode).
pub fn set_data_dir(p: PathBuf) {
    let _ = DATA_DIR.set(p);
}

pub fn data_dir() -> PathBuf {
    DATA_DIR
        .get_or_init(|| {
            let dir = if cfg!(test) {
                // tests never touch the person's own data (logs, keys)
                std::env::temp_dir().join(format!("shellport-test-{}", std::process::id()))
            } else if is_portable() {
                exe_dir().join("data")
            } else {
                dirs::config_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(APP_NAME)
            };
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
        .clone()
}

pub fn vault_file() -> PathBuf {
    data_dir().join("vault.dat")
}

pub fn local_key_file() -> PathBuf {
    data_dir().join("local.key")
}

pub fn account_file() -> PathBuf {
    data_dir().join("account.dat")
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn history_file() -> PathBuf {
    data_dir().join("history.json")
}

/// The host tabs that were open last time (offered again at the next start).
pub fn session_file() -> PathBuf {
    data_dir().join("session.json")
}

pub fn logs_dir() -> PathBuf {
    let d = data_dir().join("session-logs");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn app_log_file() -> PathBuf {
    data_dir().join("shellport.log")
}

/// Writes a file atomically (temp file + rename).
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    // on the disk before it takes the old file's place: otherwise a crash or
    // power cut right after can leave an empty file
    f.sync_all()?;
    drop(f);
    // replaces the old file in one step, so there is always one of the two
    std::fs::rename(&tmp, path)?;
    // and the new name is on the disk as well (best effort)
    #[cfg(unix)]
    if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Appends a line to the application log (best effort).
pub fn log(msg: &str) {
    use std::io::Write;
    let line = format!(
        "{} {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        msg
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_log_file())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Opens a file with the program the system uses for it, or a folder in the
/// file manager.
pub fn open_with_system(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    let mut child = cmd.arg(path).spawn()?;
    // collected when it ends, so it leaves no zombie process behind
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Files the system would start as a program instead of showing them: a
/// double-click opens their folder instead.
pub fn starts_as_program(path: &Path) -> bool {
    #[cfg(windows)]
    const PROGRAMS: &[&str] = &["exe", "msi", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "cpl", "lnk", "reg", "jar", "py", "pyw"];
    #[cfg(not(windows))]
    const PROGRAMS: &[&str] = &["desktop", "appimage", "run", "bin", "jar", "app", "command"];
    let by_name = path.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| PROGRAMS.contains(&e.as_str()));
    // on Linux and macOS a file marked executable is a program as well
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    #[cfg(not(unix))]
    let executable = false;
    by_name || executable
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn programs_are_not_started_by_a_double_click() {
        let dir = std::env::temp_dir().join(format!("shellport-open-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.txt");
        std::fs::write(&text, b"hi").unwrap();
        assert!(!starts_as_program(&text));
        #[cfg(windows)]
        assert!(starts_as_program(&dir.join("setup.EXE")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(starts_as_program(&dir.join("tool.AppImage")));
            let script = dir.join("deploy.sh");
            std::fs::write(&script, b"#!/bin/sh").unwrap();
            assert!(!starts_as_program(&script), "a script that is not executable opens in an editor");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(starts_as_program(&script));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

