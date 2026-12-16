//! Installing Shellport for the current user (no administrator rights):
//! program folder under %LOCALAPPDATA%\Programs, Start-menu and desktop
//! shortcuts, and an entry in "Installed apps" with an uninstaller.

use std::path::PathBuf;

pub const PRODUCT: &str = "Shellport";
#[cfg(windows)]
pub const PUBLISHER: &str = "Shellport";
#[cfg(windows)]
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Shellport";
#[cfg(windows)]
const LINK_KEY: &str = r"Software\Classes\shellport";

pub fn install_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Programs")
        .join(PRODUCT)
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("Shellport.exe")
}

pub fn icon_path() -> PathBuf {
    install_dir().join("Shellport.ico")
}

fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

pub fn running_installed() -> bool {
    same_path(&crate::paths::exe_path(), &installed_exe())
}

pub fn is_installed() -> bool {
    installed_exe().exists() && registered_version().is_some()
}

/// True when this executable is meant to act as the setup program.
pub fn is_setup_name() -> bool {
    crate::paths::exe_path()
        .file_name()
        .map(|n| {
            let n = n.to_string_lossy().to_lowercase();
            n.contains("setup") || n.contains("install")
        })
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn registered_version() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
    key.get_value::<String, _>("DisplayVersion").ok()
}

#[cfg(not(windows))]
pub fn registered_version() -> Option<String> {
    None
}

#[cfg(windows)]
pub fn update_registered_version(version: &str) {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
    use winreg::RegKey;
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(UNINSTALL_KEY, KEY_WRITE) {
        let _ = key.set_value("DisplayVersion", &version.to_string());
    }
    // an installation from before links existed learns to open them with its first update
    register_link_handler(&installed_exe());
}

#[cfg(not(windows))]
pub fn update_registered_version(_version: &str) {}

fn start_menu_shortcut() -> Option<PathBuf> {
    dirs::data_dir().map(|d| {
        d.join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Shellport.lnk")
    })
}

fn desktop_shortcut() -> Option<PathBuf> {
    dirs::desktop_dir().map(|d| d.join("Shellport.lnk"))
}

/// Shortcuts exist on Windows only; elsewhere the choices are ignored.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct InstallOptions {
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
}

/// Copies this program into the install folder and registers it.
pub fn install(opts: &InstallOptions) -> anyhow::Result<PathBuf> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    let target = installed_exe();
    let me = crate::paths::exe_path();
    if !same_path(&me, &target) {
        // replace a running/older copy safely
        if target.exists() {
            let old = target.with_extension("old.exe");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&target, &old)
                .map_err(|e| anyhow::anyhow!("Shellport is still running from the install folder ({e}). Close it and try again."))?;
        }
        std::fs::copy(&me, &target)?;
    }
    let icon = crate::icon::ico_bytes();
    std::fs::write(icon_path(), icon)?;
    #[cfg(windows)]
    {
        if opts.start_menu_shortcut {
            if let Some(p) = start_menu_shortcut() {
                make_shortcut(&target, &p)?;
            }
        }
        if opts.desktop_shortcut {
            if let Some(p) = desktop_shortcut() {
                make_shortcut(&target, &p)?;
            }
        }
        register(&target)?;
    }
    #[cfg(not(windows))]
    let _ = opts;
    Ok(target)
}

#[cfg(windows)]
fn make_shortcut(target: &std::path::Path, lnk: &std::path::Path) -> anyhow::Result<()> {
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut link = mslnk::ShellLink::new(target)?;
    link.set_working_dir(Some(install_dir().to_string_lossy().to_string()));
    link.set_icon_location(Some(icon_path().to_string_lossy().to_string()));
    link.set_name(Some("Shellport - SSH client".into()));
    link.create_lnk(lnk)?;
    Ok(())
}

#[cfg(windows)]
fn register(target: &std::path::Path) -> anyhow::Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY)?;
    let exe = target.to_string_lossy().to_string();
    let size_kb = std::fs::metadata(target).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    key.set_value("DisplayName", &PRODUCT.to_string())?;
    key.set_value("DisplayVersion", &crate::update::CURRENT_VERSION.to_string())?;
    key.set_value("Publisher", &PUBLISHER.to_string())?;
    key.set_value("DisplayIcon", &icon_path().to_string_lossy().to_string())?;
    key.set_value("InstallLocation", &install_dir().to_string_lossy().to_string())?;
    key.set_value("UninstallString", &format!("\"{exe}\" --uninstall"))?;
    key.set_value("QuietUninstallString", &format!("\"{exe}\" --uninstall --quiet"))?;
    key.set_value("InstallDate", &chrono::Local::now().format("%Y%m%d").to_string())?;
    key.set_value("EstimatedSize", &size_kb)?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    register_link_handler(target);
    Ok(())
}

/// Lets Windows open Shellport for `shellport://` links (the link of a shared session). It is
/// written for the current user only, so it needs no administrator rights.
#[cfg(windows)]
pub fn register_link_handler(exe: &std::path::Path) {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let root = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((k, _)) = root.create_subkey(LINK_KEY) {
        let _ = k.set_value("", &"URL:Shellport".to_string());
        let _ = k.set_value("URL Protocol", &String::new());
    }
    if let Ok((k, _)) = root.create_subkey(format!(r"{LINK_KEY}\shell\open\command")) {
        let _ = k.set_value("", &format!("\"{}\" \"%1\"", exe.to_string_lossy()));
    }
}

/// The product code Windows Installer knows this installation by, when it
/// came from the MSI package (which writes it next to DisplayVersion).
#[cfg(windows)]
fn msi_product_code() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
    let code: String = key.get_value("MsiProductCode").ok()?;
    let code = code.trim().to_string();
    // only ever a GUID in braces goes on to msiexec
    let ok = code.len() == 38 && code.starts_with('{') && code.ends_with('}') && code[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    ok.then_some(code)
}

/// Removes shortcuts, the registry entry and (after exit) the program
/// folder. With `remove_data` the vault and settings go too. An installation
/// from the MSI package is removed by Windows Installer instead, so it also
/// leaves "Installed apps".
pub fn uninstall(remove_data: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    let msi = msi_product_code();
    #[cfg(not(windows))]
    let msi: Option<String> = None;
    for p in [start_menu_shortcut(), desktop_shortcut()].into_iter().flatten() {
        let _ = std::fs::remove_file(p);
    }
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(LINK_KEY);
    }
    let mut folders = vec![install_dir()];
    if remove_data && !crate::paths::is_portable() {
        folders.push(crate::paths::data_dir());
    }
    schedule_delete(&folders, msi.map(|code| format!("msiexec /x {code} /qb")).as_deref());
    Ok(())
}

/// Deletes folders a few seconds after this process ended (a running
/// program cannot delete its own file), after running `first` if given.
fn schedule_delete(folders: &[PathBuf], first: Option<&str>) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut script = String::from("ping 127.0.0.1 -n 4 > NUL");
        if let Some(cmd) = first {
            script.push_str(&format!(" & {cmd}"));
        }
        for f in folders {
            let p = f.to_string_lossy();
            if p.len() > 10 && p.to_lowercase().contains("shellport") {
                script.push_str(&format!(" & rmdir /S /Q \"{p}\""));
            }
        }
        let _ = std::process::Command::new("cmd.exe")
            .args(["/C", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(windows))]
    let _ = (folders, first);
}

/// Starts the installed copy and returns.
pub fn launch_installed() {
    let _ = std::process::Command::new(installed_exe()).spawn();
}
