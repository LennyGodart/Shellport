//! The main window: tab bar, sidebar, pages, terminals, prompts and the
//! glue between the vault, connections, sync and updates.

use crate::lock::LockExt;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense};

use crate::history::{History, HistoryEntry};
use crate::model::*;
use crate::settings::Settings;
use crate::ssh::forward::{RuleStatus, RunningRule};
use crate::ssh::terminal::{ShellOptions, TermHandle, TermState, TermStatus};
use crate::ssh::{self, ConnectPlan, HopTarget, KeyMaterial, UiBridge};
use crate::store::Vault;
use crate::sync::{Account, Job, Outcome, SyncWorker};
use crate::ui::icons::{self, Icon};
use crate::ui::terminal_view::{self, TermAction, TermView};
use crate::ui::anim::{self, mix};
use crate::ui::{theme, widgets};

/// Terminals shown side by side at most (split view).
pub const MAX_PANES: usize = 6;

/// A terminal tab dragged out of the tab bar: which one, and where the
/// drag began.
#[derive(Clone, Copy, Debug)]
pub struct TabDrag {
    pub id: u64,
    pub origin: egui::Pos2,
}

/// A tab drag going on, once the pointer has left the place where it began
/// (a long press that does not move drops nothing).
#[derive(Clone, Copy, Debug)]
pub struct TabDragNow {
    pub id: u64,
    pub pos: egui::Pos2,
    /// The button was let go this frame: the tab is dropped.
    pub released: bool,
}

mod background;
mod chrome;
mod connect;
mod dialogs;
mod screens;
mod screenshot;
mod sharing;
mod upload;

pub use connect::{looks_like_address, parse_quick};
// shared between the window's files (they all `use super::*`)
use chrome::edge_resize;
use sharing::{share_bar, BarAction};


#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Section {
    Hosts,
    Keychain,
    PortForwarding,
    Snippets,
    KnownHosts,
    Logs,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Vault,
    Sftp,
    Tab(u64),
}

/// How a terminal tab was opened (to reconnect it).
#[derive(Clone, Debug)]
pub enum TabSource {
    Host { host_id: Id, extra_script: Option<String> },
    Quick(HopTarget),
    Local,
    Telnet { address: String, port: u16, host_id: Option<Id> },
    Serial { port: String, baud: u32 },
    /// Someone else's terminal, joined with a sharing code.
    Shared { code: String, server: String },
}

/// Sharing this tab's terminal with a helper.
pub enum ShareUi {
    /// Asking the server for a session.
    Starting(Receiver<Result<crate::share::HostShare, String>>),
    Active(crate::share::HostShare),
}

pub struct TermTab {
    pub id: u64,
    pub title: String,
    pub source: TabSource,
    pub handle: TermHandle,
    pub view: TermView,
    pub history_id: Option<u64>,
    pub scheme: String,
    pub backspace: BackspaceMode,
    /// This terminal is being shared (the code and switches show above it).
    pub share: Option<ShareUi>,
    /// This tab shows someone else's shared terminal.
    pub joined: Option<crate::share::JoinInfo>,
    /// Connecting again by itself after the connection broke.
    pub auto: AutoReconnect,
    /// New output arrived while the tab was in the background, after a quiet spell.
    pub activity: bool,
    /// The time of the last output this check has seen.
    pub seen_output: Option<std::time::Instant>,
}

/// Reconnecting a terminal whose connection broke (not one whose shell
/// exited): after a short pause, then longer ones, until it works, the
/// person stops it or enough attempts failed.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct AutoReconnect {
    /// Attempts made since the connection broke.
    pub attempts: u32,
    /// When the next attempt starts (seconds on the window's clock).
    pub next_at: Option<f64>,
    /// The person stopped it.
    pub stopped: bool,
    /// Since when the session has been connected (a connection that breaks
    /// again at once does not count as working).
    pub connected_since: Option<f64>,
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    fn lost() -> TermStatus {
        TermStatus::Closed("Connection lost".into())
    }

    #[test]
    fn waits_longer_after_every_attempt() {
        let mut a = AutoReconnect::default();
        // the connection broke at 100 s: the first attempt comes 2 s later
        assert!(!a.step(&lost(), true, true, 100.0));
        assert_eq!(a.next_at, Some(102.0));
        assert!(!a.step(&lost(), true, true, 101.9));
        assert!(a.step(&lost(), true, true, 102.0));
        // the reconnected tab counts one attempt; it fails: 5 s
        let mut b = AutoReconnect { attempts: 1, ..Default::default() };
        assert!(!b.step(&TermStatus::Connecting("…".into()), false, true, 103.0));
        assert!(!b.step(&TermStatus::Failed("refused".into()), false, true, 104.0));
        assert_eq!(b.next_at, Some(109.0));
        // later attempts wait a minute at most
        let mut c = AutoReconnect { attempts: 9, ..Default::default() };
        c.step(&TermStatus::Failed("refused".into()), false, true, 0.0);
        assert_eq!(c.next_at, Some(60.0));
    }

    #[test]
    fn only_a_broken_connection_reconnects() {
        // the shell exited, or the first connection failed: nothing happens
        let mut a = AutoReconnect::default();
        assert!(!a.step(&TermStatus::Closed("Connection closed".into()), false, true, 0.0));
        assert!(!a.step(&TermStatus::Failed("wrong password".into()), false, true, 0.0));
        assert_eq!(a.next_at, None);
        // switched off, stopped, or too many attempts
        assert!(!a.step(&lost(), true, false, 0.0));
        assert_eq!(a.next_at, None);
        let mut s = AutoReconnect { stopped: true, ..Default::default() };
        assert!(!s.step(&lost(), true, true, 10.0));
        let mut m = AutoReconnect { attempts: RECONNECT_MAX_ATTEMPTS, ..Default::default() };
        assert!(!m.step(&TermStatus::Failed("refused".into()), false, true, 10.0));
        assert_eq!(m.next_at, None);
    }

    #[test]
    fn a_connection_that_holds_starts_counting_afresh() {
        let mut a = AutoReconnect { attempts: 3, ..Default::default() };
        a.step(&TermStatus::Connected, false, true, 0.0);
        assert_eq!(a.attempts, 3, "not yet");
        a.step(&TermStatus::Connected, false, true, RECONNECT_STABLE_SECS);
        assert_eq!(a.attempts, 0);
    }
}

/// Pause before each automatic attempt, in seconds; the last one repeats.
pub const RECONNECT_DELAYS: [f64; 5] = [2.0, 5.0, 10.0, 30.0, 60.0];
/// Attempts before giving up (about a quarter of an hour).
pub const RECONNECT_MAX_ATTEMPTS: u32 = 20;
/// A connection that has worked this long counts as working again.
pub const RECONNECT_STABLE_SECS: f64 = 30.0;

impl AutoReconnect {
    /// Looks at the session once a frame and says whether an attempt is due
    /// now. `lost`: the last session ended because the connection broke.
    pub fn step(&mut self, status: &TermStatus, lost: bool, enabled: bool, now: f64) -> bool {
        match status {
            TermStatus::Connected => {
                self.next_at = None;
                let since = *self.connected_since.get_or_insert(now);
                if now - since >= RECONNECT_STABLE_SECS {
                    self.attempts = 0;
                }
                false
            }
            TermStatus::Connecting(_) => false,
            TermStatus::Closed(_) | TermStatus::Failed(_) => {
                self.connected_since = None;
                // a broken connection, or an attempt of ours that failed
                let retry = lost || (self.attempts > 0 && matches!(status, TermStatus::Failed(_)));
                if !enabled || !retry || self.stopped || self.attempts >= RECONNECT_MAX_ATTEMPTS {
                    self.next_at = None;
                    return false;
                }
                let delay = RECONNECT_DELAYS[(self.attempts as usize).min(RECONNECT_DELAYS.len() - 1)];
                now >= *self.next_at.get_or_insert(now + delay)
            }
        }
    }
}

/// A key being generated in the background: the result arrives here.
pub type KeyJob = Arc<Mutex<Option<Result<SshKey, String>>>>;

// one editor is open at a time, so the size of the largest kind costs
// nothing worth boxing it for
#[allow(clippy::large_enum_variant)]
pub enum Editor {
    Host { id: Option<Id>, draft: Host, show_pw: bool, env_name: String, env_value: String },
    Group { id: Option<Id>, draft: Group, show_pw: bool },
    Key { id: Option<Id>, draft: SshKey, show_pw: bool, error: Option<String> },
    GenerateKey { label: String, kind: crate::keys::KeyKind, passphrase: String, job: Option<KeyJob>, error: Option<String> },
    Identity { id: Option<Id>, draft: Identity, show_pw: bool },
    Rule { id: Option<Id>, draft: PortForward },
    Snippet { id: Option<Id>, draft: Snippet },
    Package { id: Option<Id>, draft: SnippetPackage },
}

pub enum Dialog {
    ConfirmDelete { id: Id, what: String },
    Serial { port: String, baud: String, ports: Vec<String> },
    RunSnippet { snippet_id: Id, hosts: Vec<Id> },
    SnippetPicker { tab: u64 },
    QuickTelnet { address: String, port: String },
    InstallPublicKey { key_id: Id, host_id: Option<Id> },
    Message { title: String, text: String },
    /// Enter a code to see (and help in) someone else's terminal.
    JoinShare { code: String, server: String, error: Option<String> },
    /// The account's server is too old for something; offers the update.
    ServerUpdate { text: String },
    /// Trust a certificate authority for the host keys of some hosts.
    CertAuthority { hosts: String, key: String, error: Option<String> },
    /// Where on the host files dropped onto its terminal go.
    Upload { tab: u64, files: Vec<PathBuf>, dir: String },
    /// What to show beside a terminal: an open tab or a new connection.
    SplitWith { tab: u64, filter: String },
    /// A session that is still connected is about to be closed.
    ConfirmClose { tab: u64, title: String },
    /// Sending a Wake-on-LAN signal: the host and the MAC address of its network card.
    Wake { host_id: Id, label: String, address: String, mac: String, error: Option<String> },
    /// The tabs of the last session, offered again at start.
    RestoreTabs { hosts: Vec<(Id, String)> },
    /// A snippet with {{placeholders}}: their values are asked for before it runs (in a tab, or on hosts).
    SnippetVars { tab: Option<u64>, hosts: Vec<Id>, script: String, run: bool, values: Vec<(String, String)> },
}

pub struct PromptUi {
    pub prompt: ssh::Prompt,
    pub inputs: Vec<String>,
}

pub struct Toast {
    pub text: String,
    pub color: Color32,
    pub until: f64,
    /// When it appeared (it slides in from there).
    pub born: f64,
    /// Tells toasts apart (their place in the stack glides).
    pub seq: u64,
}

static TOAST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub struct RuleRuntime {
    pub running: Option<RunningRule>,
    pub status: RuleStatus,
}

pub struct SyncUi {
    pub worker: SyncWorker,
    pub account: Option<Account>,
    pub in_flight: bool,
    pub last_ok: Option<i64>,
    pub last_error: Option<String>,
    pub want_sync: bool,
    pub next_periodic: f64,
    pub last_seen_revision: u64,
    pub change_seen_at: f64,
    /// What the running sync round uploads of the plugins, and whether it asked for everything.
    pub plugins_sent: Vec<crate::plugins::sync::Change>,
    pub full_round: bool,
    /// When the plugins folder is looked at again for changes.
    pub next_plugin_look: f64,
    pub info: Option<shellport_proto::AccountInfo>,
    pub form_server: String,
    /// The access key some servers ask for.
    pub form_key: String,
    pub form_email: String,
    pub form_password: String,
    pub form_password2: String,
    pub form_invite: String,
    pub register_mode: bool,
    pub busy: bool,
    pub form_error: Option<String>,
    pub server_check: Option<String>,
    pub show_pw: bool,
    pub pw_current: String,
    pub pw_new: String,
    pub pw_new2: String,
    pub revoke_others: bool,
    pub delete_pw: String,
    pub message: Option<String>,
}

pub enum UpdateMsg {
    Checked(Result<Option<shellport_proto::UpdateManifest>, String>, bool),
    Downloaded(Result<PathBuf, String>),
    /// A Linux package is downloaded; the system now asks for the password.
    Installing,
    /// The package manager finished: the program to start again, or why not.
    Installed(Result<PathBuf, String>),
}

pub struct UpdateUi {
    pub available: Option<shellport_proto::UpdateManifest>,
    pub checking: bool,
    pub status: String,
    pub progress: Arc<Mutex<(u64, u64)>>,
    pub downloading: bool,
    /// The package manager is installing a downloaded update.
    pub installing: bool,
    pub next_check: f64,
    /// An automatic install was tried already in this run.
    pub auto_tried: bool,
    pub tx: Sender<UpdateMsg>,
    pub rx: Receiver<UpdateMsg>,
}

pub struct ScreenshotJob {
    pub path: PathBuf,
    pub frames: u32,
    pub requested: bool,
    /// The picture, once the window has handed it over.
    pub image: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

pub struct ShellportApp {
    pub rt: tokio::runtime::Runtime,
    pub vault: Vault,
    pub vault_error: Option<String>,
    pub settings: Settings,
    pub saved_settings: Settings,
    pub history: History,
    pub section: Section,
    /// The open category of the settings, and their search.
    pub screen: Screen,
    pub tabs: Vec<TermTab>,
    pub next_tab_id: u64,
    pub editor: Option<Editor>,
    /// The terminal's side panel (themes, font, snippets, history).
    pub term_panel: bool,
    /// The assistant's panel and its conversation.
    pub assistant: crate::ui::assistant_panel::AssistantUi,
    pub term_panel_tab: crate::ui::term_panel::PanelTab,
    /// The one-click sync server setup in Settings.
    pub server_setup: crate::server_setup::SetupUi,
    /// Settings → Backup: encrypted export / import.
    pub backup: crate::ui::pages::backup::BackupUi,
    pub dialog: Option<Dialog>,
    pub prompts: VecDeque<PromptUi>,
    pub events: Receiver<ssh::Event>,
    pub bridge: UiBridge,
    pub rules: HashMap<Id, RuleRuntime>,
    pub sftp: crate::ui::sftp_view::SftpUi,
    /// Files on their way to a host, dropped onto its terminal.
    pub uploads: Vec<upload::Upload>,
    pub uploads_started: u64,
    pub sync: SyncUi,
    pub update: UpdateUi,
    pub search: String,
    /// Put the keyboard focus into the hosts page's search field next frame.
    pub focus_search: bool,
    pub open_group: Option<Id>,
    pub tag_filter: Option<String>,
    pub snippet_package_filter: Option<Id>,
    pub toasts: Vec<Toast>,
    pub screenshot: Option<ScreenshotJob>,
    /// Screenshot mode: a tab drag to show (there is no pointer).
    pub demo_drag: Option<TabDragNow>,
    /// Screenshot mode: a host dragged in a list, to land before this place.
    pub demo_host_drag: Option<(Id, crate::ui::pages::host_order::DragList, usize)>,
    /// Screenshot mode: the dropdown menu to show open ("vault", "newhost",
    /// "newtab").
    pub demo_menu: Option<String>,
    /// The open dialog of the settings (what a button on a settings page opens).
    pub settings_dialog: Option<crate::ui::pages::settings_dialogs::SettingsDialog>,
    pub plugins_ui: crate::ui::pages::settings_plugins::PluginsUi,
    pub last_save_check: f64,
    pub started: bool,
    /// The lock screen is up (an app password is set and the app is locked).
    pub lock: Option<crate::ui::lock_screen::LockUi>,
    /// When the person last used the app (for the idle lock).
    pub last_activity: f64,
    /// Since when the page shown last is there (for the fade-in).
    pub page_since: f64,
    /// An app password is set (so the lock button shows).
    pub app_password_set: bool,
    /// The AI agent program may use the unlocked vault (a sign of life was written, and when).
    pub agent_shared: bool,
    /// Whether the key handed over last time was the kind that lasts beyond the app.
    pub agent_shared_beyond: bool,
    /// Locked by the idle time while agents may go on: the key stays until the PC is restarted.
    pub agent_keep_locked: bool,
    /// Shelly, the little crab at the bottom of the Hosts page.
    pub mascot: crate::ui::mascot::Mascot,
    /// The quick switcher (Ctrl+K), while it is open.
    pub palette: Option<crate::ui::palette::PaletteState>,
    /// Which hosts answered on their SSH port the last time they were tried (Hosts page).
    pub reach: Arc<Mutex<std::collections::HashMap<String, crate::ui::pages::hosts::Reach>>>,
    pub reach_started: f64,
    pub reach_busy: Arc<std::sync::atomic::AtomicBool>,
    /// The host tabs of the last session (kept in a file to offer them again), and whether that was asked yet.
    pub saved_tabs: Vec<String>,
    pub session_prompted: bool,
    /// Several terminals in one window (side by side and stacked): the layout, while there is one.
    pub tiles: Option<crate::ui::tiling::Node>,
    /// Where each terminal of the window was drawn at the last frame (what a dragged tab can land on).
    pub pane_rects: Vec<(u64, Rect)>,
    /// The Docker window of a host, while it is open.
    pub docker: Option<crate::docker::DockerPanel>,
    /// What the log search found in the session recordings: for which query, and which entries.
    pub log_hits_query: String,
    pub log_hits: std::collections::HashSet<u64>,
    pub agent_shared_at: f64,
    /// The AI assistant in the terminal panel.
    pub ai: crate::ai::AiState,
    pub ctx: egui::Context,
}

impl ShellportApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::apply(&ctx);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .thread_name("shellport-io")
            .build()
            .expect("tokio runtime");
        let (tx, events) = std::sync::mpsc::channel();
        let bridge = UiBridge::new(tx, ctx.clone());
        let demo = screenshot.is_some();

        let settings = if demo { Settings::default() } else { Settings::load() };
        // with an app password the vault stays closed until it is entered, unless
        // the person chose to be asked only after a PC restart and was not yet
        let password_set = !demo && crate::lock::is_set();
        let remembered = if password_set && settings.unlock_mode == "restart" { crate::lock::session_key() } else { None };
        let reopened = remembered.and_then(|key| {
            crate::secure::set_master(Some(key));
            Vault::open_with_key(key).ok()
        });
        let locked_at_start = password_set && reopened.is_none();
        let (vault, vault_error) = if demo {
            (crate::demo::vault(), None)
        } else if let Some(v) = reopened {
            (v, None)
        } else if locked_at_start {
            let mut v = Vault::empty();
            v.ephemeral = true;
            (v, None)
        } else {
            match Vault::open() {
                Ok(v) => (v, None),
                Err(e) => {
                    let mut v = Vault::empty();
                    v.ephemeral = true;
                    (v, Some(e.to_string()))
                }
            }
        };
        let settings = if demo { Settings::default() } else { Settings::load() };
        // the window's language: the setting, or the system's
        // (SHELLPORT_SHOT_LANG=de|en for the check pictures)
        let lang = if demo { std::env::var("SHELLPORT_SHOT_LANG").unwrap_or_else(|_| "en".into()) } else { settings.language.clone() };
        crate::i18n::set(crate::i18n::resolve(&lang));
        theme::install_fonts(&ctx, &settings.terminal_font);
        let mut history = if demo { crate::demo::history(&vault) } else { History::load() };
        history.ephemeral = demo;
        let account = if demo { None } else { Account::load() };
        let worker = SyncWorker::start(account.clone(), settings.allow_invalid_certs, settings.device_name.clone(), ctx.clone());
        let (utx, urx) = std::sync::mpsc::channel();
        let mut app = ShellportApp {
            rt,
            vault,
            vault_error,
            saved_settings: settings.clone(),
            sync: SyncUi {
                worker,
                in_flight: false,
                last_ok: None,
                last_error: None,
                want_sync: account.is_some(),
                next_periodic: 0.0,
                last_seen_revision: 0,
                change_seen_at: 0.0,
                plugins_sent: Vec::new(),
                full_round: false,
                next_plugin_look: 0.0,
                info: None,
                form_server: settings.sync_server.clone(),
                form_key: String::new(),
                form_email: account.as_ref().map(|a| a.email.clone()).unwrap_or_default(),
                form_password: String::new(),
                form_password2: String::new(),
                form_invite: String::new(),
                register_mode: false,
                busy: false,
                form_error: None,
                server_check: None,
                show_pw: false,
                pw_current: String::new(),
                pw_new: String::new(),
                pw_new2: String::new(),
                revoke_others: true,
                delete_pw: String::new(),
                message: None,
                account,
            },
            settings,
            history,
            section: Section::Hosts,
            screen: Screen::Vault,
            tabs: Vec::new(),
            next_tab_id: 1,
            editor: None,
            term_panel: false,
            assistant: Default::default(),
            term_panel_tab: Default::default(),
            server_setup: Default::default(),
            backup: Default::default(),
            dialog: None,
            prompts: VecDeque::new(),
            events,
            bridge,
            rules: HashMap::new(),
            sftp: Default::default(),
            uploads: Vec::new(),
            uploads_started: 0,
            update: UpdateUi {
                available: None,
                checking: false,
                status: String::new(),
                progress: Arc::new(Mutex::new((0, 0))),
                downloading: false,
                installing: false,
                next_check: 4.0,
                auto_tried: false,
                tx: utx,
                rx: urx,
            },
            search: String::new(),
            focus_search: false,
            open_group: None,
            tag_filter: None,
            snippet_package_filter: None,
            toasts: Vec::new(),
            screenshot: screenshot.map(|path| ScreenshotJob { path, frames: 0, requested: false, image: Default::default() }),
            demo_drag: None,
            demo_host_drag: None,
            demo_menu: if demo { std::env::var("SHELLPORT_SHOT_MENU").ok() } else { None },
            settings_dialog: None,
            plugins_ui: Default::default(),
            last_save_check: 0.0,
            started: false,
            lock: locked_at_start.then(|| crate::ui::lock_screen::LockUi::new(true)),
            last_activity: 0.0,
            page_since: 0.0,
            app_password_set: password_set,
            agent_shared: false,
            agent_shared_beyond: false,
            agent_keep_locked: false,
            mascot: Default::default(),
            palette: None,
            reach: Default::default(),
            reach_started: -1000.0,
            reach_busy: Default::default(),
            saved_tabs: Vec::new(),
            session_prompted: false,
            tiles: None,
            pane_rects: Vec::new(),
            docker: None,
            log_hits_query: String::new(),
            log_hits: Default::default(),
            agent_shared_at: 0.0,
            ai: Default::default(),
            ctx,
        };
        if demo {
            app.update.next_check = f64::INFINITY;
        }
        if let Some(e) = app.vault_error.clone() {
            app.toast_err(&format!("Vault could not be opened: {e}"));
        }
        app
    }

    // ----- small helpers ---------------------------------------------------

    pub fn now(&self) -> f64 {
        self.ctx.input(|i| i.time)
    }

    pub fn toast(&mut self, text: &str) {
        self.push_toast(text, theme::OK, 4.0);
    }

    pub fn toast_err(&mut self, text: &str) {
        self.push_toast(text, theme::ERROR, 7.0);
    }

    fn push_toast(&mut self, text: &str, color: Color32, secs: f64) {
        let born = self.now();
        let seq = TOAST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.toasts.push(Toast { text: text.into(), color, until: born + secs, born, seq });
    }

    fn rt_handle(&self) -> tokio::runtime::Handle {
        self.rt.handle().clone()
    }

    /// Opens the settings on one of their topics (0 General, 1 Terminal, 2 Keyboard, 3 Sync,
    /// 4 Security, 5 Claude, 6 AI agents, 7 Updates, 8 About, 9 Features, 10 AI assistant, 11 Server).
    pub fn open_settings_tab(&mut self, tab: usize) {
        self.screen = Screen::Vault;
        self.section = Section::Settings;
        self.ctx.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), tab));
    }

    pub fn is_demo(&self) -> bool {
        self.screenshot.is_some()
    }

    // ----- connection planning -------------------------------------------------

    pub fn save_all(&mut self) {
        if self.is_demo() {
            return;
        }
        if self.vault.needs_save() {
            if let Err(e) = self.vault.save() {
                crate::paths::log(&format!("saving vault failed: {e}"));
            }
        }
        self.history.save();
        if self.settings != self.saved_settings {
            self.settings.save();
            if self.settings.allow_invalid_certs != self.saved_settings.allow_invalid_certs
                || self.settings.device_name != self.saved_settings.device_name
            {
                self.sync.worker.send(Job::SetOptions {
                    allow_invalid_certs: self.settings.allow_invalid_certs,
                    device_name: self.settings.device_name.clone(),
                });
            }
            self.saved_settings = self.settings.clone();
        }
    }

    fn startup(&mut self) {
        // not before the app password was entered (the vault is closed)
        if self.started || self.lock.is_some() {
            return;
        }
        self.started = true;
        crate::update::cleanup_after_update();
        if self.is_demo() {
            self.demo_view();
            return;
        }
        if let Some(report) = crate::crash::take_new_report() {
            self.toast_err(&format!("Shellport stopped unexpectedly last time. What happened is in {}", report.display()));
        }
        let auto: Vec<Id> = self
            .vault
            .rules()
            .into_iter()
            .filter(|(_, r)| r.auto_start)
            .map(|(id, _)| id)
            .collect();
        for id in auto {
            self.start_rule(&id);
        }
        if self.sync.account.is_some() {
            self.sync.worker.send(Job::AccountInfo);
        }
        self.offer_restore();
    }

    // ----- top bar ----------------------------------------------------------------------
}

impl eframe::App for ShellportApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // animations (off for the check pictures, so they never catch one halfway)
        let anim_on = self.settings.animations && self.screenshot.is_none();
        anim::set_enabled(ctx, anim_on);
        let anim_time = if anim_on { anim::EGUI_ANIMATION_TIME } else { 0.0 };
        if ctx.global_style().animation_time != anim_time {
            ctx.global_style_mut(|s| s.animation_time = anim_time);
        }
        self.track_activity(ctx);
        self.startup();
        self.process_events();
        self.process_sync();
        self.process_updates();
        self.drive_sync();
        self.poll_shares();
        self.poll_server_setup();
        self.poll_backup();
        self.drive_reconnects(ctx);
        self.poll_assistant();
        self.poll_reachability();
        self.poll_activity();
        self.poll_docker();
        self.poll_edits();
        self.poll_ai();
        self.serve_agent_access();

        if self.screenshot.is_none() {
            edge_resize(ctx);
        }
        // locked: nothing but the lock screen is drawn
        if self.lock.is_some() {
            self.lock_screen(ui);
            self.show_toasts(ctx);
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            self.handle_screenshot(ctx);
            return;
        }
        // Shellport was started by a click on a shared-session link: join it
        if let Some(link) = crate::share::take_launch_link() {
            self.quick_connect(&link);
        }
        // before the terminal could see the keys
        self.palette_shortcut(ctx);
        self.handle_shortcuts(ctx);
        self.tab_bar(ui);
        // beside every screen, at the right edge
        if self.assistant.open && self.settings.feature_assistant {
            self.assistant_panel(ui);
        }
        if !matches!(self.screen, Screen::Tab(_)) {
            self.pane_rects.clear();
        }
        match self.screen {
            Screen::Vault => self.vault_screen(ui),
            Screen::Sftp => self.sftp_screen(ui),
            Screen::Tab(id) => {
                if self.tabs.iter().any(|t| t.id == id) {
                    self.terminal_screen(ui, id);
                } else {
                    self.screen = Screen::Vault;
                    self.vault_screen(ui);
                }
            }
        }
        self.show_prompt(ctx);
        self.show_dialog(ctx);
        self.show_backup(ctx);
        self.show_settings_dialog(ctx);
        self.show_plugin_dialog(ctx);
        self.show_palette(ctx);
        self.show_docker(ctx);
        self.show_toasts(ctx);

        let busy = self.tabs.iter().any(|t| matches!(t.handle.status(), TermStatus::Connecting(_)))
            || self.rules.values().any(|r| matches!(r.status, RuleStatus::Connecting(_)))
            || self.sftp.busy()
            || self.sync.in_flight
            || self.update.downloading
            || self.backup.busy;
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }

        let now = self.now();
        if now - self.last_save_check > 1.0 {
            self.last_save_check = now;
            self.save_all();
            self.track_session();
        }
        self.handle_screenshot(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // closed: the AI agent program loses the vault at once (unless the person let it go on)
        self.hand_over_on_exit();
        for t in &mut self.tabs {
            // a shared session ends with the app, so the helper sees it end
            if let Some(ShareUi::Active(s)) = t.share.take() {
                s.end_now();
            }
            t.handle.close();
        }
        for r in self.rules.values_mut() {
            if let Some(x) = r.running.take() {
                x.cancel.cancel();
            }
        }
        self.save_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_parse() {
        assert_eq!(parse_quick("root@10.0.0.1"), Some(("root".into(), "10.0.0.1".into(), 22)));
        assert_eq!(parse_quick("me@example.org:2222"), Some(("me".into(), "example.org".into(), 2222)));
        assert_eq!(parse_quick("ssh -p 2200 admin@srv"), Some(("admin".into(), "srv".into(), 2200)));
        assert_eq!(parse_quick("u@[::1]:2022"), Some(("u".into(), "::1".into(), 2022)));
        assert_eq!(parse_quick("   "), None);
    }
}
