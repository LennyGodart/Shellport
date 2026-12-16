//! The --screenshot mode: sample views and writing the picture.

use super::*;

impl ShellportApp {
    /// Screenshot mode can show other views for checks:
    /// SHELLPORT_SHOT_VIEW=host (host details) or terminal (sample output),
    /// export / import (the backup windows) and more.
    pub(super) fn demo_view(&mut self) {
        let view = std::env::var("SHELLPORT_SHOT_VIEW").unwrap_or_default();
        // SHELLPORT_SHOT_TAB=0..7 picks the settings topic
        if let Some(n) = std::env::var("SHELLPORT_SHOT_TAB").ok().and_then(|v| v.parse::<usize>().ok()) {
            self.ctx.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), n));
        }
        if let Ok(l) = std::env::var("SHELLPORT_SHOT_LANG") {
            if !l.is_empty() {
                self.settings.language = l;
            }
        }
        if let Ok(v) = std::env::var("SHELLPORT_SHOT_MASCOT") {
            if let Some(s) = crate::ui::mascot::state_from_name(&v) {
                self.mascot.force(s);
            }
        }
        if let Ok(v) = std::env::var("SHELLPORT_SHOT_HAT") {
            self.mascot.force_hat(if v == "santa" { 1 } else { 2 });
        }
        // the quick switcher with a query, favourites, and a few dialogs, for checks
        if let Ok(q) = std::env::var("SHELLPORT_SHOT_PALETTE") {
            if self.palette.is_none() {
                self.palette = Some(crate::ui::palette::PaletteState { query: q, sel: 0, fresh: true });
            }
        }
        // SHELLPORT_SHOT_MENU=vaults, newhost or plus: the picture is taken with that list open
        if let Ok(m) = std::env::var("SHELLPORT_SHOT_MENU") {
            let id = match m.as_str() {
                "newhost" => "new-host-menu",
                "plus" => "new-tab-menu",
                _ => "vault-sections-menu",
            };
            egui::Popup::open_id(&self.ctx, egui::Id::unique(id));
        }
        if std::env::var("SHELLPORT_SHOT_FAV").is_ok() && self.settings.favorite_hosts.is_empty() {
            self.settings.favorite_hosts = self.vault.hosts().into_iter().take(2).map(|(id, _)| id).collect();
        }
        if let Ok(d) = std::env::var("SHELLPORT_SHOT_DIALOG") {
            if self.dialog.is_none() {
                self.dialog = match d.as_str() {
                    "wake" => self.vault.hosts().into_iter().next().map(|(id, h)| Dialog::Wake { host_id: id, label: h.display_label().to_string(), address: h.address.clone(), mac: "aa:bb:cc:01:02:03".into(), error: None }),
                    "vars" => Some(Dialog::SnippetVars { tab: None, hosts: Vec::new(), script: "sudo systemctl restart {{service:nginx}} && journalctl -u {{service:nginx}} -n {{lines:50}}".into(), run: true, values: vec![("service".into(), String::new()), ("lines".into(), "100".into())] }),
                    "restore" => Some(Dialog::RestoreTabs { hosts: self.vault.hosts().into_iter().take(3).map(|(id, h)| (id, h.display_label().to_string())).collect() }),
                    _ => None,
                };
            }
        }
        // SHELLPORT_SHOT_HOSTDRAG=grid|list|card: a host dragged to another place
        // (card: the Production group placed by hand, one of its hosts dragged)
        if let Ok(v) = std::env::var("SHELLPORT_SHOT_HOSTDRAG") {
            use crate::ui::pages::host_order::DragList;
            if v == "card" {
                let group = self.vault.groups().into_iter().find(|(_, g)| g.label == "Production").map(|(id, _)| id);
                if let Some(gid) = group {
                    let mut members = self.vault.hosts_in_group(&gid);
                    members.sort_by(|a, b| b.1.label.cmp(&a.1.label));
                    for (i, (id, mut h)) in members.clone().into_iter().enumerate() {
                        h.position = Some(i as f64 + 1.0);
                        self.vault.put(Some(id), ItemData::Host(h));
                    }
                    if let Some((id, _)) = members.get(1) {
                        self.demo_host_drag = Some((id.clone(), DragList::Card(gid), 0));
                    }
                }
            } else {
                self.settings.hosts_as_list = v == "list";
                let top: Vec<Id> = self.vault.hosts().into_iter().filter(|(_, h)| h.group_id.is_none()).map(|(id, _)| id).collect();
                if let Some(id) = top.get(1) {
                    self.demo_host_drag = Some((id.clone(), DragList::Hosts(None), 4.min(top.len().saturating_sub(1))));
                }
            }
        }
        if std::env::var("SHELLPORT_SHOT_DOCKER").is_ok() && self.docker.is_none() {
            self.docker = Some(crate::docker::DockerPanel::demo());
        }
        if std::env::var("SHELLPORT_SHOT_REACH").is_ok() {
            let hosts = self.vault.hosts();
            if let Ok(mut m) = self.reach.lock() {
                for (i, (id, _)) in hosts.iter().enumerate() {
                    m.insert(id.clone(), crate::ui::pages::hosts::Reach { up: i % 4 != 2, ms: Some(3 + i as u128 * 4) });
                }
            }
        }
        if std::env::var("SHELLPORT_SHOT_AGENTS").is_ok() {
            self.settings.agent_access = true;
        }
        if view == "ai" {
            // a conversation with a command ready to be typed
            self.ai.key = Some("demo".into());
            self.ai.key_loaded = true;
            self.ai.messages = vec![
                crate::ai::Msg { from_user: true, text: "why is the backup so slow?".into(), auto: false },
                crate::ai::Msg { from_user: false, text: "The log shows the mirror 10.0.0.7 is unreachable, so each run waits for a timeout. Check it first:\n```sh\nping -c 3 10.0.0.7\n```".into(), auto: false },
            ];
            self.term_panel_tab = crate::ui::term_panel::PanelTab::Ai;
            self.settings.ai_autorun = true;
            self.settings.ai_send_screen = true;
        }
        if view == "lock" {
            self.lock = Some(crate::ui::lock_screen::LockUi::new(true));
            self.app_password_set = true;
            return;
        }
        match view.as_str() {
            "host" => {
                if let Some((id, _)) = self.vault.hosts().into_iter().next() {
                    self.edit_host(&id);
                }
            }
            "settings" => {
                self.section = Section::Settings;
                // SHELLPORT_SHOT_SETTINGS=terminal|keyboard|ai|account|…: that topic
                let tab: usize = match std::env::var("SHELLPORT_SHOT_SETTINGS").unwrap_or_default().as_str() {
                    "terminal" => 1,
                    "keyboard" | "shortcuts" => 2,
                    "account" | "sync" => 3,
                    "server" => 11,
                    "security" | "backup" => 4,
                    "claude" => 5,
                    "agents" => 6,
                    "updates" => 7,
                    "about" => 8,
                    "features" => 9,
                    "ai" | "assistant" => 10,
                    "plugins" => {
                        self.demo_plugins(&std::env::var("SHELLPORT_SHOT_SDIALOG").unwrap_or_default());
                        12
                    }
                    _ => 0,
                };
                self.ctx.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), tab));
                self.server_setup.host = self.vault.hosts().into_iter().next().map(|(id, _)| id);
                // SHELLPORT_SHOT_SDIALOG=signin|password|setup|update|https|proxy|local|publish|remove|shortcuts|reset: that dialog is open
                use crate::ui::pages::settings_dialogs::SettingsDialog as D;
                let dialog = match std::env::var("SHELLPORT_SHOT_SDIALOG").unwrap_or_default().as_str() {
                    "signin" => Some(D::SignIn),
                    "password" => Some(D::AppPasswordOn),
                    "setup" => Some(D::ServerSetup),
                    "update" => Some(D::ServerUpdate),
                    "https" => Some(D::ServerHttps),
                    "proxy" => Some(D::ServerProxy),
                    "local" => Some(D::ServerLocal),
                    "publish" => Some(D::ServerPublish),
                    "remove" => Some(D::ServerRemove),
                    "shortcuts" => Some(D::Shortcuts),
                    "reset" => Some(D::ResetSettings),
                    _ => None,
                };
                if let Some(d) = dialog {
                    self.open_settings_dialog(d);
                }
            }
            "export" | "import" => {
                self.section = Section::Settings;
                self.ctx.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), 4usize));
                self.demo_backup(view == "import");
            }
            "keychain" => self.section = Section::Keychain,
            "forwarding" => self.section = Section::PortForwarding,
            "snippets" => self.section = Section::Snippets,
            "known" => self.section = Section::KnownHosts,
            "authority" => {
                self.section = Section::KnownHosts;
                self.dialog = Some(Dialog::CertAuthority {
                    hosts: "*.corp.example".into(),
                    key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl corp-ca".into(),
                    error: None,
                });
            }
            "logs" => self.section = Section::Logs,
            "sftp" => {
                self.screen = Screen::Sftp;
                // SHELLPORT_SHOT_TRANSFERS: connected, with transfers going on
                if std::env::var("SHELLPORT_SHOT_TRANSFERS").is_ok() {
                    use crate::ssh::sftp::RemoteEntry;
                    use crate::ui::sftp_view::Transfer;
                    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                    self.sftp.tx = Some(tx);
                    self.sftp.connected = true;
                    self.sftp.host_id = self.vault.hosts().into_iter().next().map(|(id, _)| id);
                    self.sftp.remote_path = "/home/ops".into();
                    let entry = |name: &str, is_dir: bool, size: u64| RemoteEntry { name: name.into(), is_dir, size, modified: Some(1_763_000_000_000) };
                    self.sftp.remote_entries = vec![entry("backups", true, 0), entry("www", true, 0), entry("backup-2026-11.tar.gz", false, 734_003_200), entry("nginx.conf", false, 2_310)];
                    self.sftp.remote_sel.only("backup-2026-11.tar.gz");
                    // the local side shows made-up files too, never the real home folder
                    self.sftp.local_path = Some(std::path::PathBuf::from("/home/me/Projects"));
                    let local = |name: &str, is_dir: bool, size: u64| crate::ui::sftp_view::LocalEntry { name: name.into(), is_dir, size, modified: Some(1_762_900_000_000) };
                    self.sftp.local_entries = vec![
                        local("api", true, 0),
                        local("website", true, 0),
                        local("deploy.sh", false, 4_096),
                        local("notes.md", false, 2_300),
                        local("release-2.0.tar.gz", false, 52_428_800),
                    ];
                    let t = |id: u64, name: &str, upload: bool, done: u64, total: u64, finished: bool, error: Option<&str>, target: &str| Transfer {
                        id,
                        name: name.into(),
                        upload,
                        done,
                        total,
                        finished,
                        error: error.map(str::to_string),
                        open_after: None,
                        target: target.into(),
                        then_delete: None,
                        cancel: (!finished).then(Default::default),
                    };
                    self.sftp.transfers = vec![
                        t(1, "deploy.sh", true, 4_096, 4_096, true, None, "/home/ops"),
                        t(2, "secret.key", false, 0, 0, true, Some("Permission denied"), "/home/me/Downloads"),
                        t(3, "backup-2026-11.tar.gz", false, 308_281_344, 734_003_200, false, None, "/home/me/Downloads"),
                    ];
                    // two files picked on this computer (their boxes, "2 selected")
                    self.sftp.local_sel.toggle("deploy.sh");
                    self.sftp.local_sel.toggle("notes.md");
                    // SHELLPORT_SHOT_SFTPDRAG: those two dragged over the host's side
                    if std::env::var("SHELLPORT_SHOT_SFTPDRAG").is_ok() {
                        use crate::ui::sftp_select::{ClipItem, SftpDrag};
                        let item = |name: &str| ClipItem { name: name.into(), is_dir: false };
                        let from = crate::ui::sftp_view::ClipFrom::Local("/home/me/Projects".into());
                        self.sftp.demo_drag = Some(SftpDrag { from, items: vec![item("deploy.sh"), item("notes.md")], origin: egui::Pos2::ZERO });
                    }
                }
            }
            "connecting" => {
                let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                state.status = TermStatus::Connecting("Securing connection to App node 1…".into());
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                let scheme = self.settings.color_scheme.clone();
                let id = self.push_tab("App node 1".into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None);
                self.screen = Screen::Tab(id);
            }
            "error" | "error2" => {
                let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                state.status = if view == "error2" {
                    // a library message: the card says it in plain words and keeps the original under "Technical details"
                    TermStatus::Failed("Failed to open channel (AdministrativelyProhibited)".into())
                } else {
                    TermStatus::Failed(
                    "The jump host Bastion does not allow forwarding to App node 1 (10.0.0.5:22). On Bastion, set \"AllowTcpForwarding yes\" in /etc/ssh/sshd_config and restart its SSH service.".into(),
                    )
                };
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                let scheme = self.settings.color_scheme.clone();
                let id = self.push_tab("App node 1".into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None);
                self.screen = Screen::Tab(id);
            }
            "reconnect" => {
                // the connection broke: the card counts down to the next attempt
                let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                state.feed(crate::demo::TERMINAL_SAMPLE.as_bytes());
                state.notice("Connection lost");
                state.status = TermStatus::Closed("Connection lost".into());
                state.connection_lost = true;
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                let scheme = self.settings.color_scheme.clone();
                let id = self.push_tab("NAS (Local IP)".into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None);
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.auto = AutoReconnect { attempts: 2, next_at: Some(7.0), ..Default::default() };
                }
                self.screen = Screen::Tab(id);
            }
            "terminal" | "share" | "join" | "ai" => {
                let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                state.status = TermStatus::Connected;
                state.feed(crate::demo::TERMINAL_SAMPLE.as_bytes());
                state.fixed_size = view == "join";
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                // SHELLPORT_SHOT_SCHEME=<theme name>: that terminal theme
                let scheme = std::env::var("SHELLPORT_SHOT_SCHEME").unwrap_or_else(|_| self.settings.color_scheme.clone());
                let title = if view == "join" { "Shared session" } else { "NAS (Local IP)" };
                let id = self.push_tab(title.into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None);
                self.screen = Screen::Tab(id);
                self.term_panel = std::env::var("SHELLPORT_SHOT_PANEL").is_ok() || view == "ai";
                if view == "ai" && std::env::var("SHELLPORT_SHOT_BUSY").is_ok() {
                    // the assistant at work: thinking, and running commands by itself
                    self.ai.auto_tab = Some(id);
                    self.ai.auto_steps = 1;
                    self.ai.busy = true;
                    self.ai.auto = true;
                }
                let code = "7F3A-91C2-K4WP-QX8M-T2ZD-H6NB";
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    // SHELLPORT_SHOT_FIND=<text>: the find bar searching for it
                    if let Ok(query) = std::env::var("SHELLPORT_SHOT_FIND") {
                        let mut find = crate::ui::terminal_view::FindBar::with_query(query);
                        // SHELLPORT_SHOT_FIND_OPTS=case,regex: with those switched on
                        let opts = std::env::var("SHELLPORT_SHOT_FIND_OPTS").unwrap_or_default();
                        find.options.match_case = opts.contains("case");
                        find.options.regex = opts.contains("regex");
                        t.view.find = Some(find);
                    }
                    // SHELLPORT_SHOT_PASTE: the question before pasting several lines
                    if std::env::var("SHELLPORT_SHOT_PASTE").is_ok() {
                        t.view.pending_paste = Some(["cd /srv/app", "git pull", "docker compose up -d --build", "docker compose logs -f"].join("\n"));
                    }
                    match view.as_str() {
                        "share" => t.share = Some(ShareUi::Active(crate::share::HostShare::demo(code))),
                        "join" => {
                            t.joined = Some(crate::share::JoinInfo {
                                code: code.into(),
                                typing: Arc::new(std::sync::atomic::AtomicU8::new(crate::share::TYPING_ALLOWED)),
                            })
                        }
                        _ => {}
                    }
                }
                // SHELLPORT_SHOT_SPLIT: a second terminal to the right
                if std::env::var("SHELLPORT_SHOT_SPLIT").is_ok() {
                    let mut state = crate::ssh::terminal::TermState::new(40, 80, 1000, None);
                    state.status = TermStatus::Connected;
                    state.feed(b"\x1b[1;32mops@web-01\x1b[0m:\x1b[1;34m~\x1b[0m$ tail -f /var/log/nginx/access.log\r\n10.0.0.4 - - \"GET /health HTTP/1.1\" 200 2\r\n10.0.0.9 - - \"GET / HTTP/1.1\" 200 5120\r\n");
                    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                    let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                    let scheme = self.settings.color_scheme.clone();
                    let right = self.push_tab("Web server".into(), TabSource::Local, handle, None, scheme.clone(), BackspaceMode::Del, None);
                    let mut beside = vec![right];
                    // SHELLPORT_SHOT_SPLIT=4: four terminals
                    if std::env::var("SHELLPORT_SHOT_SPLIT").as_deref() == Ok("4") {
                        for (title, out) in [
                            ("Database", "\x1b[1;32mops@db-01\x1b[0m:\x1b[1;34m~\x1b[0m$ psql -c 'select count(*) from orders'\r\n count \r\n-------\r\n 48211\r\n"),
                            ("Cache", "\x1b[1;32mops@cache-01\x1b[0m:\x1b[1;34m~\x1b[0m$ redis-cli info memory | head -3\r\n# Memory\r\nused_memory:1048576\r\n"),
                        ] {
                            let mut state = crate::ssh::terminal::TermState::new(20, 80, 1000, None);
                            state.status = TermStatus::Connected;
                            state.feed(out.as_bytes());
                            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                            let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                            beside.push(self.push_tab(title.into(), TabSource::Local, handle, None, scheme.clone(), BackspaceMode::Del, None));
                        }
                    }
                    // the first one with the others beside it (two side by side, more in a column)
                    let mut tree = crate::ui::tiling::Node::Leaf(id);
                    let mut last = id;
                    for (i, other) in beside.iter().enumerate() {
                        let edge = if i == 0 { crate::ui::tiling::Edge::Right } else { crate::ui::tiling::Edge::Bottom };
                        let target = if i == 0 { id } else { last };
                        tree.insert(target, *other, edge);
                        last = *other;
                    }
                    self.tiles = Some(tree);
                    self.screen = Screen::Tab(id);
                }
                // SHELLPORT_SHOT_DRAG: a third tab dragged over the split
                // view, to its lower right
                if std::env::var("SHELLPORT_SHOT_DRAG").is_ok() {
                    let mut state = crate::ssh::terminal::TermState::new(20, 80, 1000, None);
                    state.status = TermStatus::Connected;
                    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                    let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                    let scheme = self.settings.color_scheme.clone();
                    let db = self.push_tab("Database".into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None);
                    self.screen = Screen::Tab(id);
                    self.demo_drag = Some(TabDragNow { id: db, pos: pos2(1100.0, 600.0), released: false });
                }
                // SHELLPORT_SHOT_SPLITWITH: choosing what to show beside it
                if std::env::var("SHELLPORT_SHOT_SPLITWITH").is_ok() {
                    self.dialog = Some(Dialog::SplitWith { tab: id, filter: String::new() });
                }
                // SHELLPORT_SHOT_BROADCAST: every terminal broadcasts
                if std::env::var("SHELLPORT_SHOT_BROADCAST").is_ok() {
                    for t in &mut self.tabs {
                        t.view.broadcast = true;
                    }
                }
                // SHELLPORT_SHOT_UPLOAD: files dropped onto an SSH session
                if std::env::var("SHELLPORT_SHOT_UPLOAD").is_ok() {
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                        t.view.upload_status = Some(crate::trf!("Uploading {name} · {pct}% ({va} of {vb})", name = "backup-2026-11.tar.gz", pct = 42, va = 2, vb = 3));
                    }
                    let files = ["deploy.sh", "backup-2026-11.tar.gz", "nginx.conf"].iter().map(PathBuf::from).collect();
                    self.dialog = Some(Dialog::Upload { tab: id, files, dir: "~/www".into() });
                }
            }
            "tiles" => {
                // three sessions in one window: one large, two stacked beside it
                let mut ids = Vec::new();
                for title in ["NAS", "Frontend", "GameServer"] {
                    let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                    state.status = TermStatus::Connected;
                    state.feed(crate::demo::TERMINAL_SAMPLE.as_bytes());
                    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                    let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                    let scheme = self.settings.color_scheme.clone();
                    ids.push(self.push_tab(title.into(), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None));
                }
                self.tile_drop(ids[0], ids[1], crate::ui::tiling::Edge::Right);
                self.tile_drop(ids[1], ids[2], crate::ui::tiling::Edge::Bottom);
                self.screen = Screen::Tab(ids[0]);
            }
            "joindialog" => {
                self.dialog = Some(Dialog::JoinShare { code: String::new(), server: "sync.example.org:18080".into(), error: None });
            }
            "serverupdate" => {
                // signed in to an older server, which the settings offer to update
                self.section = Section::Settings;
            self.open_settings_tab(11);
                let address = self.vault.hosts().into_iter().next().map(|(_, h)| h.address.clone()).unwrap_or_else(|| "192.168.1.20".into());
                let server = format!("http://{address}:18080");
                self.sync.account = Some(crate::sync::Account {
                    server: server.clone(),
                    email: "me@example.org".into(),
                    user_id: "demo".into(),
                    token: String::new(),
                    vault_key: String::new(),
                    kdf: crate::crypto::default_kdf(),
                });
                self.sync.last_ok = Some(now_ms() - 120_000);
                self.server_setup.info_for = server;
                self.server_setup.info = Some(Ok(shellport_proto::ServerInfo {
                    name: "Shellport Sync".into(),
                    version: "1.0.0".into(),
                    api_version: 1,
                    signup: shellport_proto::SignupMode::Invite,
                    features: Vec::new(),
                }));
            }
            _ => {}
        }
        // SHELLPORT_SHOT_TABS=<n>: n more terminals with long shell titles, the last one open
        if let Some(n) = std::env::var("SHELLPORT_SHOT_TABS").ok().and_then(|v| v.parse::<usize>().ok()) {
            let mut last = None;
            for i in 0..n {
                let mut state = crate::ssh::terminal::TermState::new(40, 160, 1000, None);
                state.status = TermStatus::Connected;
                state.feed(crate::demo::TERMINAL_SAMPLE.as_bytes());
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
                let scheme = self.settings.color_scheme.clone();
                let title = ["/var/www/html/shop/public", "~", "/etc/nginx/conf.d", "/home/deploy/releases/2026-11", "/var/log/apache2"][i % 5];
                last = Some(self.push_tab(format!("godle972@srv-godle972: {title}"), TabSource::Local, handle, None, scheme, BackspaceMode::Del, None));
            }
            if let Some(id) = last {
                self.screen = Screen::Tab(id);
            }
        }
        // SHELLPORT_SHOT_ASSISTANT: the assistant's panel with a conversation
        if std::env::var("SHELLPORT_SHOT_ASSISTANT").is_ok() {
            self.demo_assistant();
        }
    }

    fn demo_assistant(&mut self) {
        use crate::assistant::{ToolCall, Turn};
        use crate::ui::assistant_panel::Entry;
        self.settings.ai_provider = "Ollama".into();
        self.settings.ai_model = "qwen2.5:7b".into();
        self.settings.agent_access = true;
        self.settings.agent_all_hosts = true;
        let a = &mut self.assistant;
        a.open = true;
        a.entries = vec![
            Entry::Turn(Turn::User("Why is the disk on the web server almost full?".into())),
            Entry::Turn(Turn::Assistant {
                text: "I'll look at the disk first.".into(),
                calls: vec![ToolCall { id: "1".into(), name: "run_command".into(), arguments: serde_json::json!({"host": "Web server", "command": "df -h /"}) }],
            }),
            Entry::Turn(Turn::Tool {
                call_id: "1".into(),
                name: "run_command".into(),
                output: "exit status: 0
--- stdout ---
Filesystem  Size  Used Avail Use% Mounted on
/dev/sda1    40G   37G  3.0G  93% /
--- stderr ---
".into(),
                is_error: false,
            }),
            Entry::Turn(Turn::Assistant {
                text: "The root file system is **93 %** full. Old journal logs are a common cause; this shows how much they take and trims them to 500 MB:

```bash
journalctl --disk-usage
sudo journalctl --vacuum-size=500M
```".into(),
                calls: vec![],
            }),
            Entry::Turn(Turn::User("Clean it up, please.".into())),
            Entry::Turn(Turn::Assistant {
                text: String::new(),
                calls: vec![ToolCall { id: "2".into(), name: "run_command".into(), arguments: serde_json::json!({"host": "Web server", "command": "sudo journalctl --vacuum-size=500M"}) }],
            }),
        ];
        let (reply, _) = std::sync::mpsc::channel();
        a.pending = Some((
            crate::agent::Ask { host: "Web server".into(), address: "10.0.0.12".into(), what: "sudo journalctl --vacuum-size=500M".into(), ..Default::default() },
            reply,
        ));
    }

    pub(super) fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(job) = self.screenshot.as_mut() else { return };
        job.frames += 1;
        ctx.request_repaint();
        // Windows may place a new borderless window narrower than asked (snap
        // layouts and the like); the check picture needs the same size every time
        if job.frames == 3 || job.frames == 30 {
            let size = ctx.content_rect().size();
            // SHELLPORT_SHOT_SIZE=540x900 asks for another size (narrow-window checks)
            let want = std::env::var("SHELLPORT_SHOT_SIZE").ok().and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some(vec2(w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
            }).unwrap_or(vec2(1433.0, 845.0));
            if (size.x - want.x).abs() > 2.0 || (size.y - want.y).abs() > 2.0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(0.0, 0.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
            }
        }
        if job.frames >= 120 && !job.requested {
            job.requested = true;
            let slot = job.image.clone();
            let wake = ctx.clone();
            ctx.request_screenshot(move |img| {
                *slot.locked() = Some(img);
                wake.request_repaint();
            });
        }
        let shot = job.image.locked().take();
        if let Some(img) = shot.as_ref() {
            let path = job.path.clone();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let [w, h] = img.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for p in &img.pixels {
                bytes.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
            }
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                Some(buf) => {
                    if let Err(e) = buf.save_with_format(&path, image::ImageFormat::Png) {
                        eprintln!("could not save screenshot: {e}");
                    }
                }
                None => eprintln!("could not build screenshot image"),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if job.frames > 900 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
