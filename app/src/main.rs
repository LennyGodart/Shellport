//! Shellport: SSH client with SFTP, tunnels, jump hosts, snippets, known
//! hosts and end-to-end encrypted sync through your own server.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod agent;
mod agent_more;
mod plugins;
mod ai;
mod app;
mod assistant;
mod backup;
mod cmdcheck;
mod crash;
mod crypto;
mod docker;
mod demo;
mod history;
mod hostlist;
mod i18n;
mod icon;
mod hello;
mod import;
mod install;
mod keys;
mod lang;
mod lock;
mod model;
mod mutex_ext;
mod paths;
mod redact;
mod secure;
mod server_setup;
mod settings;
mod sftp_edit;
mod status;
mod share;
mod share_local;
mod snippet_vars;
mod themes;
mod ssh;
mod store;
mod sync;
#[cfg(test)]
mod sync_e2e;
mod textpatch;
mod ui;
mod update;
mod webcheck;
mod wol;

use std::path::PathBuf;

const HELP: &str = "Shellport - SSH client

USAGE:
  Shellport.exe                          start the app
  Shellport.exe --install [--quiet]      install for this user (Start menu, Apps list)
  Shellport.exe --uninstall [--quiet]    remove it again
  Shellport.exe --mcp                    run as MCP server for AI agents (stdin/stdout)
  Shellport.exe --plugin-run <plugin> <action> --host <name> [--param name=value] [--raw]
                                         run a plugin you set up, for other programs
  Shellport.exe --hosts-json             the hosts shared with agents, as JSON
  Shellport.exe --screenshot <file.png>  draw the window once, save a picture, exit
  Shellport.exe --gen-release-key <file> create an update signing key (prints the public key)
  Shellport.exe --sign-release <installer.exe> <key file>
  Shellport.exe --write-icon <file.ico>  save the app icon (used when building the MSI)
  Shellport.exe --version
";

/// Shows output when started from a terminal (the program is a GUI app).
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

fn native_options(screenshot: bool, size: [f32; 2]) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Shellport")
        .with_inner_size(size)
        // small enough for Windows' half-screen and quarter snap layouts
        .with_min_inner_size([520.0, 400.0])
        .with_icon(std::sync::Arc::new(icon::icon_data()))
        .with_app_id("shellport");
    if screenshot {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    eframe::NativeOptions {
        viewport,
        persist_window: !screenshot,
        run_and_return: true,
        ..Default::default()
    }
}

fn run_app(screenshot: Option<PathBuf>) -> i32 {
    let shot = screenshot.is_some();
    if shot {
        // the check must not touch the person's data
        let tmp = std::env::temp_dir().join(format!("shellport-shot-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        paths::set_data_dir(tmp);
    }
    // SHELLPORT_SHOT_SIZE=540x900 checks narrow windows in screenshot mode
    let shot_size = std::env::var("SHELLPORT_SHOT_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
    });
    let size = if shot { shot_size.unwrap_or([1433.0, 845.0]) } else { [1280.0, 800.0] };
    let mut options = native_options(shot, size);
    // the tab bar is the title bar (with its own window buttons), as in the
    // original; edges still resize the window
    options.viewport = options.viewport.with_decorations(false).with_resizable(true);
    let r = eframe::run_native(
        "Shellport",
        options,
        Box::new(move |cc| Ok(Box::new(app::ShellportApp::new(cc, screenshot)))),
    );
    match r {
        Ok(()) => 0,
        Err(e) => {
            paths::log(&format!("window error: {e}"));
            eprintln!("Shellport could not open its window: {e}");
            1
        }
    }
}

fn run_setup(mode: ui::setup_view::SetupMode) -> i32 {
    let mut options = native_options(false, [560.0, 380.0]);
    options.persist_window = false;
    options.viewport = options.viewport.with_resizable(false).with_title(match mode {
        ui::setup_view::SetupMode::Install => "Shellport Setup",
        ui::setup_view::SetupMode::Uninstall => "Uninstall Shellport",
    });
    let r = eframe::run_native("Shellport Setup", options, Box::new(move |cc| Ok(Box::new(ui::setup_view::SetupApp::new(cc, mode)))));
    if r.is_ok() {
        0
    } else {
        1
    }
}

fn main() {
    // first of all, so a panic anywhere leaves a report
    crash::install();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let value_after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    // a click on a shared-session link starts Shellport with the link as its argument
    if let Some(link) = args.iter().find(|a| a.to_ascii_lowercase().starts_with("shellport://")) {
        share::set_launch_link(link.clone());
    }

    // started again by an update the package manager installed: let the old
    // copy finish (it saves on the way out) before this one reads anything
    if !has("--apply-update") {
        if let Some(pid) = value_after("--wait-pid").and_then(|p| p.parse::<u32>().ok()) {
            update::wait_for_exit(pid, std::time::Duration::from_secs(15));
        }
    }

    // before "--mcp": the agent program starts the window as
    // "--agent-ask --mcp" (see ui::agent_ask::ask_in_program)
    let code = if has("--agent-ask") {
        ui::agent_ask::run_program()
    } else if has("--plugin-run") {
        attach_console();
        plugins::cli::plugin_run()
    } else if has("--hosts-json") {
        attach_console();
        plugins::cli::hosts_json()
    } else if has("--mcp") {
        agent::run_mcp()
    } else if let Some(file) = value_after("--screenshot") {
        run_app(Some(PathBuf::from(file)))
    } else if has("--help") || has("-h") || has("/?") {
        attach_console();
        print!("{HELP}");
        0
    } else if has("--version") {
        attach_console();
        println!("Shellport {}", update::CURRENT_VERSION);
        0
    } else if let Some(target) = value_after("--apply-update") {
        let pid = value_after("--wait-pid").and_then(|p| p.parse().ok());
        match update::apply_update(&PathBuf::from(target), pid) {
            Ok(()) => 0,
            Err(e) => {
                paths::log(&format!("update failed: {e}"));
                let _ = rfd::MessageDialog::new()
                    .set_title("Shellport update")
                    .set_description(format!("The update could not be installed: {e}"))
                    .set_level(rfd::MessageLevel::Error)
                    .show();
                1
            }
        }
    } else if let Some(path) = value_after("--write-icon") {
        // the app icon for the installers: .ico (Windows) or a 256 px .png (Linux)
        attach_console();
        let bytes = if path.to_lowercase().ends_with(".png") { icon::png_bytes(256) } else { icon::ico_bytes() };
        match std::fs::write(&path, bytes) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        }
    } else if let Some(path) = value_after("--gen-release-key") {
        attach_console();
        match update::generate_release_key(&PathBuf::from(&path)) {
            Ok(public) => {
                let pub_file = update::public_key_path(&PathBuf::from(&path));
                println!("Signing key written to {path}. Keep it secret, and keep a backup:");
                println!("without it, devices that require signed updates get none.");
                println!("Public key (Settings → Updates → Release signing key), also in {}:", pub_file.display());
                println!("{public}");
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        }
    } else if let Some(installer) = value_after("--sign-release") {
        attach_console();
        let key = args.iter().position(|a| a == "--sign-release").and_then(|i| args.get(i + 2)).cloned();
        match key {
            Some(k) => match update::sign_release(&PathBuf::from(&installer), &PathBuf::from(k)) {
                Ok(sha) => {
                    println!("SHA-256 {sha}\nwrote {installer}.sig");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            None => {
                eprintln!("usage: --sign-release <installer.exe> <key file>");
                2
            }
        }
    } else if has("--uninstall") {
        if has("--quiet") {
            match install::uninstall(has("--remove-data")) {
                Ok(()) => 0,
                Err(_) => 1,
            }
        } else {
            run_setup(ui::setup_view::SetupMode::Uninstall)
        }
    } else if has("--install") || (install::is_setup_name() && !install::running_installed()) {
        if has("--quiet") {
            let opts = install::InstallOptions { desktop_shortcut: !has("--no-desktop"), start_menu_shortcut: true };
            match install::install(&opts) {
                Ok(_) => 0,
                Err(e) => {
                    paths::log(&format!("install failed: {e}"));
                    1
                }
            }
        } else {
            run_setup(ui::setup_view::SetupMode::Install)
        }
    } else {
        run_app(None)
    };
    std::process::exit(code);
}
