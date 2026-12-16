//! Device settings (not synced): look, terminal, sync server and updates.

use serde::{Deserialize, Serialize};

use crate::model::{DEFAULT_KEEPALIVE_SECS, DEFAULT_TERM_TYPE};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Settings written by this version; older files are brought up to date in
/// `Settings::load`.
const SETTINGS_VERSION: u32 = 4;

/// Terminal fonts to choose from: the bundled Source Code Pro (the default)
/// or a monospace font Windows ships.
pub const TERMINAL_FONTS: &[&str] = &["Source Code Pro", "Cascadia Mono", "Consolas"];

/// What an AI agent may do on a host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentLevel {
    /// Only reading: status, logs, files; commands only when they only read.
    ReadOnly,
    /// Commands and changes, with confirmation when that is on.
    #[default]
    Normal,
    /// Commands and changes without asking (sudo is still asked every time).
    Full,
}

impl AgentLevel {
    pub fn label(self) -> &'static str {
        match self {
            AgentLevel::ReadOnly => "Read only",
            AgentLevel::Normal => "Normal",
            AgentLevel::Full => "Full",
        }
    }

}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0 for files written before version 2 (field missing).
    #[serde(default)]
    pub settings_version: u32,
    // terminal
    pub font_size: f32,
    pub terminal_font: String,
    pub color_scheme: String,
    pub scrollback_lines: usize,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Ctrl+A selects all terminal text; off, it reaches the shell as ^A.
    /// Ctrl+Shift+A selects all either way.
    #[serde(alias = "select_all_ctrl_a")]
    pub ctrl_a_selects_all: bool,
    /// Ask before pasting several lines a shell would run one by one.
    #[serde(alias = "confirm_paste")]
    pub warn_multiline_paste: bool,
    pub bell_flash: bool,
    /// Connect again by itself when the connection to a host breaks.
    pub auto_reconnect: bool,
    pub keepalive_secs: u32,
    pub term_type: String,
    pub detect_os: bool,
    pub session_logs: bool,
    pub local_shell: String,
    // serial defaults
    pub serial_port: String,
    pub serial_baud: u32,
    // sync
    pub sync_server: String,
    pub sync_secrets: bool,
    /// Plugins travel to the person's other devices with the sync.
    pub sync_plugins: bool,
    pub auto_sync: bool,
    pub allow_invalid_certs: bool,
    pub device_name: String,
    /// "system", "en" or "de".
    pub language: String,
    // updates
    pub check_updates: bool,
    /// Install a found update by itself right after start (when no session
    /// is open yet); later finds only show the Update button.
    pub auto_install_updates: bool,
    pub update_channel: String,
    /// Empty = use the sync server.
    pub update_server: String,
    /// Base64 Ed25519 public key; when set, updates must carry a valid signature.
    pub update_public_key: String,
    // AI assistant: provider (a preset's name), its address and the model;
    // the API key is kept apart (assistant::save_key)
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_model: String,
    // AI access to the hosts (the assistant and MCP agents)
    pub agent_access: bool,
    pub agent_confirm: bool,
    pub agent_all_hosts: bool,
    pub agent_hosts: Vec<String>,
    pub agent_files: bool,
    /// Agents may ask to run a command with sudo (the person is asked for every single one).
    pub agent_sudo: bool,
    /// With an app password: agents may go on working after Shellport is closed, once it was
    /// unlocked since the PC started (until the PC restarts or Shellport is locked on purpose).
    pub agent_after_close: bool,
    /// What agents may do, by host id or group id (a host's own entry wins
    /// over its groups'; nothing set = normal).
    pub agent_levels: std::collections::HashMap<String, AgentLevel>,
    // Claude in the terminal panel
    /// The Claude model the terminal panel asks.
    pub claude_model: String,
    /// How the assistant signs in: "key" (an API key) or "claude" (the Claude
    /// account signed in on this PC through Claude Code, no key).
    pub ai_login: String,
    /// Claude may run commands in the terminal by itself, and see their
    /// output, when the person ticks it in the panel (off until allowed here).
    pub ai_autorun: bool,
    /// Send the terminal's last lines along with a question.
    pub ai_send_screen: bool,
    // keyboard and mouse in the terminal
    /// Hosts marked as favourites on this device (not synced).
    pub favorite_hosts: Vec<String>,
    /// Show on the host cards whether the host answers on its SSH port.
    pub host_status_dots: bool,
    /// Offer the tabs of the last session again at start.
    pub restore_tabs: bool,
    /// The MAC addresses for Wake-on-LAN, by host (kept on this device).
    pub wol_macs: std::collections::HashMap<String, String>,
    /// Hosts where tmux is attached (or started) as soon as the shell is up.
    pub tmux_hosts: Vec<String>,
    /// Ctrl+Shift+T / W / F, Ctrl+Tab and Alt+1..9 work on tabs and search.
    pub tab_shortcuts: bool,
    /// The middle mouse button pastes.
    pub middle_click_paste: bool,
    /// Ask before closing a tab whose session is still running.
    pub confirm_close_tab: bool,
    /// Mouse wheel speed in the terminal (1.0 = normal).
    pub scroll_speed: f32,
    /// Text that is selected is removed from the selection after copying.
    pub clear_selection_on_copy: bool,
    // security
    /// Lock the app after this many idle minutes (0 = never); needs an app password.
    pub auto_lock_minutes: u32,
    /// When the app password is asked: "always" (at every start) or "restart"
    /// (only after the PC was restarted).
    pub unlock_mode: String,
    // layout
    pub hosts_as_list: bool,
    /// Shelly, the little crab on the Hosts page, and the other playful touches.
    pub mascot: bool,
    /// Shelly only does quiet things, with long pauses.
    pub mascot_calm: bool,
    pub ui_scale: f32,
    /// Short transitions for pages, panels, dialogs and hover colours.
    pub animations: bool,
    // features that can be switched off one by one (all on by default)
    /// Sharing a session with a helper: code, link, browser page.
    pub feature_share: bool,
    pub feature_plugins: bool,
    /// The AI assistant in the window and the terminal panel, and "explain what is on screen".
    pub feature_assistant: bool,
    /// The Docker view of a host and its menu entries.
    pub feature_docker: bool,
    /// Wake-on-LAN: waking a host that is switched off.
    pub feature_wol: bool,
    /// Several sessions side by side in one window.
    pub feature_split: bool,
    /// tmux: the host menu entry, the offer after a lost line and attaching it at login.
    pub feature_tmux: bool,
    /// The quick switcher (Ctrl+K, Ctrl+Shift+P).
    pub feature_palette: bool,
    /// Typing into several tabs at once.
    pub feature_broadcast: bool,
    /// The note in the terminal's corner when typed text gets no answer for a few seconds.
    pub line_hint: bool,
    /// The row of the hosts connected to last, at the top of the Hosts page.
    pub show_recent_hosts: bool,
    /// The row of favourite hosts on the Hosts page.
    pub show_favorite_hosts: bool,
    /// The hosts listed inside the group cards.
    pub show_group_previews: bool,
    /// Where SFTP downloads go; empty: the system's Downloads folder.
    pub download_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            settings_version: SETTINGS_VERSION,
            font_size: 14.0,
            terminal_font: TERMINAL_FONTS[0].into(),
            color_scheme: DEFAULT_SCHEME.into(),
            scrollback_lines: 40_000,
            cursor_style: CursorStyle::Block,
            cursor_blink: true,
            copy_on_select: false,
            right_click_paste: false,
            ctrl_a_selects_all: false,
            warn_multiline_paste: true,
            bell_flash: false,
            auto_reconnect: true,
            keepalive_secs: DEFAULT_KEEPALIVE_SECS,
            term_type: DEFAULT_TERM_TYPE.into(),
            detect_os: true,
            session_logs: false,
            local_shell: String::new(),
            serial_port: String::new(),
            serial_baud: 115_200,
            sync_server: String::new(),
            sync_secrets: true,
            sync_plugins: true,
            auto_sync: true,
            allow_invalid_certs: false,
            device_name: default_device_name(),
            language: "system".into(),
            check_updates: true,
            auto_install_updates: true,
            update_channel: "stable".into(),
            update_server: String::new(),
            update_public_key: String::new(),
            ai_provider: "Ollama".into(),
            ai_base_url: "http://localhost:11434/v1".into(),
            ai_model: String::new(),
            agent_access: false,
            agent_confirm: true,
            agent_all_hosts: false,
            agent_hosts: Vec::new(),
            agent_files: false,
            agent_sudo: true,
            agent_after_close: false,
            agent_levels: std::collections::HashMap::new(),
            claude_model: crate::ai::MODELS[0].into(),
            ai_login: "key".into(),
            ai_autorun: false,
            ai_send_screen: false,
            favorite_hosts: Vec::new(),
            host_status_dots: true,
            restore_tabs: true,
            wol_macs: std::collections::HashMap::new(),
            tmux_hosts: Vec::new(),
            tab_shortcuts: true,
            middle_click_paste: false,
            confirm_close_tab: true,
            scroll_speed: 1.0,
            clear_selection_on_copy: true,
            auto_lock_minutes: 0,
            unlock_mode: "always".into(),
            hosts_as_list: false,
            mascot: true,
            mascot_calm: false,
            ui_scale: 1.0,
            animations: true,
            feature_share: true,
            feature_plugins: true,
            feature_assistant: true,
            feature_docker: true,
            feature_wol: true,
            feature_split: true,
            feature_tmux: true,
            feature_palette: true,
            feature_broadcast: true,
            line_hint: true,
            show_recent_hosts: true,
            show_favorite_hosts: true,
            show_group_previews: true,
            download_dir: String::new(),
        }
    }
}

pub fn default_device_name() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "this computer".into());
    format!("Shellport on {host}")
}

impl Settings {
    /// The folder SFTP downloads go to: the chosen one, or the system's
    /// Downloads folder (on Windows and Linux alike), or the home folder.
    pub fn download_folder(&self) -> std::path::PathBuf {
        let chosen = self.download_dir.trim();
        if !chosen.is_empty() {
            if let (Some(rest), Some(home)) = (chosen.strip_prefix("~/"), dirs::home_dir()) {
                return home.join(rest);
            }
            return std::path::PathBuf::from(chosen);
        }
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(std::env::temp_dir)
    }

    pub fn load() -> Settings {
        let text = std::fs::read_to_string(crate::paths::settings_file()).ok();
        let mut s = text.as_deref().and_then(Settings::parse).unwrap_or_default();
        if s.settings_version < SETTINGS_VERSION {
            // version 2: Kanagawa Wave replaces the old default scheme (a
            // scheme picked on purpose stays)
            if s.color_scheme == "Shellport Night" {
                s.color_scheme = DEFAULT_SCHEME.into();
            }
            if s.terminal_font.trim().is_empty() {
                s.terminal_font = TERMINAL_FONTS[0].into();
            }
            // version 3: the screen no longer flashes on the bell (a shell rings
            // it when the cursor is at the end of a line and Right is pressed,
            // which looked like flickering); it can be switched on again
            if s.settings_version < 3 {
                s.bell_flash = false;
            }
            s.settings_version = SETTINGS_VERSION;
        }
        s
    }

    /// A settings file's text as settings, files of older versions brought along: before
    /// version 4 (Shellport 2) `ai_model` was the Claude model of the terminal panel; the
    /// assistant of the window has its own model now.
    fn parse(text: &str) -> Option<Settings> {
        let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
        if let Some(obj) = value.as_object_mut() {
            let version = obj.get("settings_version").and_then(|v| v.as_u64()).unwrap_or(0);
            if version < 4 {
                if let Some(model) = obj.remove("ai_model") {
                    obj.entry("claude_model").or_insert(model);
                }
            }
        }
        serde_json::from_value(value).ok()
    }

    pub fn save(&self) {
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let _ = crate::paths::write_atomic(&crate::paths::settings_file(), t.as_bytes());
        }
    }

    /// Server consulted for updates (explicit setting, else the sync server).
    pub fn effective_update_server(&self) -> Option<String> {
        let s = if self.update_server.trim().is_empty() {
            self.sync_server.trim()
        } else {
            self.update_server.trim()
        };
        if s.is_empty() {
            None
        } else {
            Some(normalize_server_url(s))
        }
    }
}

/// "sync.example.org" -> "https://sync.example.org" (no trailing slash).
pub fn normalize_server_url(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.starts_with("http://") || s.starts_with("https://") {
        s.to_string()
    } else {
        format!("https://{s}")
    }
}

/// The scheme new terminals use.
pub const DEFAULT_SCHEME: &str = "Kanagawa Wave";

/// A terminal colour scheme: background, foreground, cursor, selection, the
/// colour the window chrome uses next to the terminal, and the 16 ANSI
/// colours. The list itself is in the themes module.
pub struct ColorScheme {
    pub name: &'static str,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub cursor: [u8; 3],
    /// Already blended over the background.
    pub selection: [u8; 3],
    /// Tabs and controls drawn on the terminal's background.
    pub ui: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

pub use crate::themes::COLOR_SCHEMES;

/// The scheme with this name; the default one for a name that isn't known.
pub fn scheme(name: &str) -> &'static ColorScheme {
    let find = |n: &str| COLOR_SCHEMES.iter().find(|s| s.name.eq_ignore_ascii_case(n));
    find(name).or_else(|| find(DEFAULT_SCHEME)).unwrap_or(&COLOR_SCHEMES[0])
}

#[cfg(test)]
mod scheme_tests {
    #[test]
    fn plenty_of_themes() {
        use super::*;
        assert!(COLOR_SCHEMES.len() >= 30, "{} themes", COLOR_SCHEMES.len());
        // every name is there once
        let mut names: Vec<String> = COLOR_SCHEMES.iter().map(|s| s.name.to_lowercase()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COLOR_SCHEMES.len());
        // the default and the schemes picked before stay
        for n in ["Kanagawa Wave", "Kanagawa Dragon", "Kanagawa Lotus", "Shellport Night", "Graphite", "Daylight", "Ocean Deep", "Dracula", "Nord Dark"] {
            assert!(COLOR_SCHEMES.iter().any(|s| s.name == n), "{n} missing");
        }
        assert_eq!(scheme("no such theme").name, DEFAULT_SCHEME);
        assert_eq!(scheme("kanagawa wave").selection, [0x7b, 0x6c, 0x54]);
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    /// A settings file as Shellport 1.8 wrote it: it must open in version 2 with everything the
    /// person chose, the renamed switches included.
    #[test]
    fn a_settings_file_of_version_one_opens_in_version_two() {
        let old = r#"{
          "settings_version": 3, "font_size": 15.0, "color_scheme": "Kanagawa Wave", "language": "en",
          "agent_access": true, "agent_confirm": false, "agent_all_hosts": true,
          "ai_model": "claude-haiku-5-5", "ai_login": "claude", "ai_autorun": true,
          "select_all_ctrl_a": true, "confirm_paste": false, "auto_reconnect": false,
          "favorite_hosts": ["a"], "mascot": false, "unlock_mode": "restart"
        }"#;
        let s = Settings::parse(old).expect("opens");
        assert_eq!(s.claude_model, "claude-haiku-5-5", "the Claude model of the panel is kept");
        assert!(s.ai_model.is_empty(), "the window's assistant starts with no model chosen");
        assert!(s.ctrl_a_selects_all && !s.warn_multiline_paste && !s.auto_reconnect, "renamed switches keep their value");
        assert!(s.agent_access && !s.agent_confirm && s.agent_all_hosts && s.ai_autorun);
        assert_eq!((s.font_size, s.favorite_hosts.len(), s.mascot, s.unlock_mode.as_str()), (15.0, 1, false, "restart"));
        // what the new version adds is on
        assert!(s.feature_share && s.feature_assistant && s.feature_docker && s.feature_wol && s.feature_split);
        assert!(s.feature_tmux && s.feature_palette && s.feature_broadcast && s.line_hint && s.feature_plugins);
        assert!(s.show_recent_hosts && s.show_favorite_hosts && s.show_group_previews);
        // a file of version 4 keeps its own ai_model
        let new = Settings::parse(r#"{"settings_version": 4, "ai_model": "qwen2.5:7b", "claude_model": "claude-sonnet-5-5"}"#).unwrap();
        assert_eq!((new.ai_model.as_str(), new.claude_model.as_str()), ("qwen2.5:7b", "claude-sonnet-5-5"));
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;

    #[test]
    fn downloads_go_to_the_chosen_folder_or_the_systems_downloads() {
        let mut s = Settings::default();
        let default = s.download_folder();
        if let Some(d) = dirs::download_dir() {
            assert_eq!(default, d);
        }
        s.download_dir = "/srv/files".into();
        assert_eq!(s.download_folder(), std::path::PathBuf::from("/srv/files"));
        if let Some(home) = dirs::home_dir() {
            s.download_dir = "~/Transfers".into();
            assert_eq!(s.download_folder(), home.join("Transfers"));
        }
    }
}

