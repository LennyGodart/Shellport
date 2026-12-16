//! Connecting: plans for hosts and jump hosts, terminal tabs for SSH, the local
//! shell, Telnet and serial ports, quick connect, reconnecting and closing.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    pub(super) fn key_material(&self, key_id: &str) -> Option<KeyMaterial> {
        let k = self.vault.key(key_id)?;
        Some(KeyMaterial {
            label: if k.label.is_empty() { k.key_type.clone() } else { k.label.clone() },
            private_key: k.private_key.clone(),
            passphrase: k.passphrase.clone(),
            certificate: k.certificate.clone(),
        })
    }

    /// Login data for one saved host (its own settings plus its groups').
    pub fn hop_for(&self, host_id: &str) -> Option<HopTarget> {
        let host = self.vault.host(host_id)?;
        let cfg = self.vault.effective_ssh(host);
        let mut username = cfg.username.clone().unwrap_or_default();
        let mut password = cfg.password.clone().filter(|p| !p.is_empty());
        let mut keys = Vec::new();
        if let Some(kid) = &cfg.key_id {
            if let Some(k) = self.key_material(kid) {
                keys.push(k);
            }
        }
        if let Some(iid) = &cfg.identity_id {
            if let Some(ident) = self.vault.identity(iid) {
                if username.trim().is_empty() {
                    username = ident.username.clone();
                }
                if password.is_none() {
                    password = ident.password.clone().filter(|p| !p.is_empty());
                }
                if let Some(k) = ident.key_id.as_deref().and_then(|k| self.key_material(k)) {
                    keys.push(k);
                }
            }
        }
        Some(HopTarget {
            host_id: Some(host_id.to_string()),
            label: host.display_label().to_string(),
            address: host.address.trim().to_string(),
            port: cfg.port.unwrap_or(DEFAULT_SSH_PORT),
            username,
            password,
            keys,
            proxy: cfg.proxy.clone().filter(|p| !p.host.trim().is_empty()),
            strict_host_key: cfg.strict_host_key.unwrap_or(false),
        })
    }

    pub(super) fn base_plan(&self, target: HopTarget, cfg: Option<&SshConfig>) -> ConnectPlan {
        let mut jumps = Vec::new();
        if let Some(cfg) = cfg {
            for jid in &cfg.jump_hosts {
                if Some(jid.as_str()) == target.host_id.as_deref() {
                    continue;
                }
                if jumps.iter().any(|j: &HopTarget| j.host_id.as_deref() == Some(jid.as_str())) {
                    continue;
                }
                if let Some(h) = self.hop_for(jid) {
                    jumps.push(h);
                }
            }
        }
        let agent = cfg.and_then(|c| c.agent_forwarding).unwrap_or(false);
        let agent_keys = if agent {
            self.vault
                .keys()
                .iter()
                .filter_map(|(id, _)| self.key_material(id))
                .collect()
        } else {
            Vec::new()
        };
        ConnectPlan {
            jumps,
            target,
            keepalive_secs: cfg.and_then(|c| c.keepalive_secs).unwrap_or(self.settings.keepalive_secs),
            timeout_secs: cfg.and_then(|c| c.timeout_secs).unwrap_or(DEFAULT_TIMEOUT_SECS),
            known_hosts: self.vault.known_hosts().into_iter().map(|(_, k)| k).collect(),
            agent_keys,
        }
    }

    pub fn plan_for_host(&self, host_id: &str) -> Option<ConnectPlan> {
        let host = self.vault.host(host_id)?;
        let cfg = self.vault.effective_ssh(host);
        let target = self.hop_for(host_id)?;
        Some(self.base_plan(target, Some(&cfg)))
    }

    pub(super) fn new_term_state(&self, label: &str) -> Arc<Mutex<TermState>> {
        let transcript = if self.settings.session_logs && !self.is_demo() {
            let name = format!(
                "{}-{}.log",
                chrono::Local::now().format("%Y%m%d-%H%M%S"),
                label.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect::<String>()
            );
            std::fs::File::create(crate::paths::logs_dir().join(name)).ok()
        } else {
            None
        };
        Arc::new(Mutex::new(TermState::new(30, 100, self.settings.scrollback_lines, transcript)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_tab(&mut self, title: String, source: TabSource, handle: TermHandle, history_id: Option<u64>, scheme: String, backspace: BackspaceMode, font_size: Option<f32>) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        // PowerShell / cmd: the local shell on Windows, or a host seen as
        // Windows when it was last connected
        let windows_shell = match &source {
            TabSource::Local => cfg!(windows),
            TabSource::Host { host_id, .. } => self.vault.host(host_id).is_some_and(|h| h.os == "windows"),
            _ => false,
        };
        let can_upload = matches!(source, TabSource::Host { .. } | TabSource::Quick(_));
        self.tabs.push(TermTab {
            id,
            title,
            source,
            handle,
            view: TermView { want_focus: true, font_size: font_size.unwrap_or(0.0), windows_shell, can_upload, ..Default::default() },
            history_id,
            scheme,
            backspace,
            share: None,
            joined: None,
            auto: AutoReconnect::default(),
            activity: false,
            seen_output: None,
        });
        self.screen = Screen::Tab(id);
        id
    }

    // ----- console sharing ----------------------------------------------------------

    pub(super) fn start_history(&mut self, host_id: Option<Id>, label: &str, address: &str, username: &str, protocol: &str) -> u64 {
        self.history.start(HistoryEntry {
            id: 0,
            host_id,
            label: label.into(),
            address: address.into(),
            username: username.into(),
            protocol: protocol.into(),
            started_at: now_ms(),
            ended_at: None,
            error: None,
            transcript: None,
        })
    }

    /// Opens an SSH terminal to a saved host.
    pub fn connect_host(&mut self, host_id: &str, extra_script: Option<String>) {
        let Some(host) = self.vault.host(host_id).cloned() else { return };
        if !host.ssh_enabled {
            if let Some(t) = host.telnet.clone() {
                self.open_telnet(host.address.clone(), t.port.unwrap_or(DEFAULT_TELNET_PORT), Some(host_id.to_string()));
                return;
            }
        }
        let Some(plan) = self.plan_for_host(host_id) else { return };
        let cfg = self.vault.effective_ssh(&host);
        let label = host.display_label().to_string();
        let startup = cfg
            .startup_snippet_id
            .as_deref()
            .and_then(|s| self.vault.snippet(s))
            .map(|s| s.script.clone());
        let script = match (startup, extra_script.clone()) {
            (Some(a), Some(b)) => Some(format!("{a}\n{b}")),
            (a, b) => a.or(b),
        };
        // on a host marked for it, tmux takes over the shell (attaches to the session, or starts one)
        let script = if self.settings.feature_tmux && self.settings.tmux_hosts.iter().any(|h| h == host_id) {
            let tmux = "exec tmux new-session -A -s shellport";
            Some(match script {
                Some(s) => format!("{s}\n{tmux}"),
                None => tmux.to_string(),
            })
        } else {
            script
        };
        let opts = ShellOptions {
            term_type: cfg.term_type.clone().unwrap_or_else(|| self.settings.term_type.clone()),
            env: cfg.env.clone(),
            agent_forwarding: cfg.agent_forwarding.unwrap_or(false),
            startup_script: script,
            detect_os_for: if self.settings.detect_os { Some(host_id.to_string()) } else { None },
        };
        let hid = self.start_history(Some(host_id.to_string()), &label, &host.address, &plan.target.username, "ssh");
        let state = self.new_term_state(&label);
        let handle = ssh::terminal::spawn_ssh(&self.rt_handle(), state, plan, opts, self.bridge.clone());
        let scheme = cfg.color_scheme.clone().unwrap_or_else(|| self.settings.color_scheme.clone());
        self.push_tab(
            label,
            TabSource::Host { host_id: host_id.to_string(), extra_script },
            handle,
            Some(hid),
            scheme,
            cfg.backspace.unwrap_or_default(),
            cfg.font_size,
        );
        if cfg.forward_ports_on_connect.unwrap_or(false) {
            let ids: Vec<Id> = self
                .vault
                .rules()
                .into_iter()
                .filter(|(_, r)| r.host_id.as_deref() == Some(host_id))
                .map(|(id, _)| id)
                .collect();
            for id in ids {
                if !self.rule_status(&id).is_active() {
                    self.start_rule(&id);
                }
            }
        }
    }

    /// Connects from the search field: "user@host:port", "ssh user@host -p 2222",
    /// or a sharing code someone gave (joins their shared terminal).
    pub fn quick_connect(&mut self, text: &str) -> bool {
        // a link names the server itself, so it needs none of ours
        if let Some((server, code)) = crate::share::parse_link(text) {
            return match self.join_shared(&code, &server) {
                Ok(()) => true,
                Err(e) => {
                    self.toast_err(&e);
                    false
                }
            };
        }
        if crate::share::looks_like_code(text) {
            match self.share_server() {
                Some(server) => match self.join_shared(text, &server) {
                    Ok(()) => return true,
                    Err(e) => {
                        self.toast_err(&e);
                        return false;
                    }
                },
                None => {
                    // the server isn't known yet: ask for it with the code filled in
                    self.open_join_dialog(Some(text.trim().to_string()));
                    return true;
                }
            }
        }
        let Some((user, address, port)) = parse_quick(text) else {
            self.toast_err(tr("Type an address like user@server or user@server:2222"));
            return false;
        };
        let target = HopTarget {
            host_id: None,
            label: address.clone(),
            address: address.clone(),
            port,
            username: user.clone(),
            password: None,
            keys: Vec::new(),
            proxy: None,
            strict_host_key: false,
        };
        let plan = self.base_plan(target.clone(), None);
        let hid = self.start_history(None, &address, &address, &user, "ssh");
        let state = self.new_term_state(&address);
        let opts = ShellOptions {
            term_type: self.settings.term_type.clone(),
            env: Vec::new(),
            agent_forwarding: false,
            startup_script: None,
            detect_os_for: None,
        };
        let handle = ssh::terminal::spawn_ssh(&self.rt_handle(), state, plan, opts, self.bridge.clone());
        let scheme = self.settings.color_scheme.clone();
        self.push_tab(address, TabSource::Quick(target), handle, Some(hid), scheme, BackspaceMode::Del, None);
        true
    }

    pub fn open_local(&mut self) {
        let state = self.new_term_state("local");
        let shell = if self.settings.local_shell.trim().is_empty() { None } else { Some(self.settings.local_shell.clone()) };
        let handle = ssh::terminal::spawn_local(state, shell, self.bridge.clone());
        let hid = self.start_history(None, tr("Local terminal"), "localhost", "", "local");
        let scheme = self.settings.color_scheme.clone();
        self.push_tab(tr("Local terminal").into(), TabSource::Local, handle, Some(hid), scheme, BackspaceMode::Del, None);
    }

    pub fn open_telnet(&mut self, address: String, port: u16, host_id: Option<Id>) {
        let label = host_id
            .as_deref()
            .and_then(|h| self.vault.host(h))
            .map(|h| h.display_label().to_string())
            .unwrap_or_else(|| address.clone());
        let state = self.new_term_state(&label);
        let handle = ssh::terminal::spawn_telnet(&self.rt_handle(), state, address.clone(), port, self.settings.term_type.clone(), self.bridge.clone());
        let hid = self.start_history(host_id.clone(), &label, &address, "", "telnet");
        let scheme = self.settings.color_scheme.clone();
        self.push_tab(crate::trf!("{label} (telnet)", label = label), TabSource::Telnet { address, port, host_id }, handle, Some(hid), scheme, BackspaceMode::Del, None);
    }

    pub fn open_serial(&mut self, port: String, baud: u32) {
        let state = self.new_term_state(&port);
        let handle = ssh::terminal::spawn_serial(state, port.clone(), baud, self.bridge.clone());
        let hid = self.start_history(None, &port, &port, "", "serial");
        let scheme = self.settings.color_scheme.clone();
        self.settings.serial_port = port.clone();
        self.settings.serial_baud = baud;
        self.push_tab(format!("{port} @ {baud}"), TabSource::Serial { port, baud }, handle, Some(hid), scheme, BackspaceMode::Del, None);
    }

    /// Opens the tab's session again in its place. The screen and its
    /// history stay, so does the split view; `auto` counts it as one more
    /// automatic attempt.
    pub(super) fn reconnect_tab(&mut self, tab_id: u64, auto: bool) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else { return };
        let tab = self.tabs.remove(pos);
        tab.handle.close();
        if let Some(h) = tab.history_id {
            self.history.finish(h, None);
        }
        let screen = self.screen;
        let next_id = self.next_tab_id;
        self.open_source(tab.source.clone());
        let opened = self.tabs.last().is_some_and(|t| t.id >= next_id);
        if !opened {
            // it could not be opened (the host is gone, say): the old tab
            // stays as it was, without trying again
            let mut tab = tab;
            tab.auto = AutoReconnect { stopped: true, ..Default::default() };
            self.tabs.insert(pos.min(self.tabs.len()), tab);
            self.screen = screen;
            return;
        }
        let Some(mut new_tab) = self.tabs.pop() else { return };
        let id = new_tab.id;
        // the new session goes on below what the old one showed
        if !tab.handle.state.locked().fixed_size {
            let old = std::mem::replace(&mut tab.handle.state.locked().parser, vt100::Parser::new(2, 10, 0));
            let note = if auto { crate::trf!("Reconnecting (attempt {va})…", va = tab.auto.attempts + 1) } else { tr("Reconnecting…").to_string() };
            new_tab.handle.state.locked().take_screen(old, &note);
            new_tab.view = tab.view;
            // the new session learns the window's size
            new_tab.view.last_size = (0, 0);
            new_tab.view.mouse_button = None;
            new_tab.view.mouse_cell = None;
        }
        new_tab.title = tab.title;
        new_tab.scheme = tab.scheme;
        new_tab.backspace = tab.backspace;
        new_tab.auto = if auto { AutoReconnect { attempts: tab.auto.attempts + 1, ..Default::default() } } else { AutoReconnect::default() };
        self.tabs.insert(pos.min(self.tabs.len()), new_tab);
        if let Some(tree) = self.tiles.as_mut() {
            tree.replace(tab_id, id);
        }
        // the open tab stays open (an automatic attempt in the background
        // does not take it away)
        self.screen = match screen {
            Screen::Tab(s) if s == tab_id => Screen::Tab(id),
            other if auto => other,
            _ => Screen::Tab(id),
        };
    }

    /// Closes a tab the person asked to close: a live session asks first
    /// (unless switched off).
    pub fn request_close_tab(&mut self, tab_id: u64) {
        let live = self.tabs.iter().find(|t| t.id == tab_id).is_some_and(|t| t.handle.status() == TermStatus::Connected && t.joined.is_none());
        if live && self.settings.confirm_close_tab {
            let title = self.tabs.iter().find(|t| t.id == tab_id).map(|t| t.title.clone()).unwrap_or_default();
            self.dialog = Some(Dialog::ConfirmClose { tab: tab_id, title });
        } else {
            self.close_tab(tab_id);
        }
    }

    /// Opens a new session the way `source` describes; it becomes the last
    /// tab (when it could be opened).
    pub(super) fn open_source(&mut self, source: TabSource) {
        match source {
            TabSource::Host { host_id, extra_script } => self.connect_host(&host_id, extra_script),
            TabSource::Quick(t) => {
                let text = if t.username.is_empty() {
                    format!("{}:{}", t.address, t.port)
                } else {
                    format!("{}@{}:{}", t.username, t.address, t.port)
                };
                self.quick_connect(&text);
            }
            TabSource::Local => self.open_local(),
            TabSource::Telnet { address, port, host_id } => self.open_telnet(address, port, host_id),
            TabSource::Serial { port, baud } => self.open_serial(port, baud),
            TabSource::Shared { code, server } => {
                if let Err(e) = self.join_shared(&code, &server) {
                    self.toast_err(&e);
                }
            }
        }
    }

    /// The tab whose window shows `id`: the tabs of one window share its layout, so it is `id`.
    pub(crate) fn group_main(&self, id: u64) -> u64 {
        id
    }

    /// The tabs shown together with `id` in one window (`id` alone when it has the window to
    /// itself).
    pub(crate) fn group(&self, id: u64) -> Vec<u64> {
        match self.tiles.as_ref().filter(|n| n.contains(id)) {
            Some(n) => n.leaves().into_iter().filter(|l| self.tabs.iter().any(|t| t.id == *l)).collect(),
            None => vec![id],
        }
    }

    /// Opens a section of the vault (or the settings).
    pub(crate) fn open_section(&mut self, sec: Section) {
        if self.section != sec {
            self.editor = None;
        }
        self.section = sec;
        if sec == Section::Hosts {
            self.open_group = None;
        }
        self.screen = Screen::Vault;
    }

    /// Shows a tab (and its window), with the keyboard in it.
    pub(crate) fn show_tab(&mut self, id: u64) {
        self.screen = Screen::Tab(id);
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.view.want_focus = true;
        }
    }

    /// Split view: a new session to the same place (host, local shell,
    /// Telnet) beside the tab.
    pub(super) fn split_new(&mut self, tab_id: u64) {
        let Some(source) = self.tabs.iter().find(|t| t.id == tab_id).map(|t| t.source.clone()) else { return };
        if matches!(source, TabSource::Serial { .. } | TabSource::Shared { .. }) {
            self.toast_err(tr("A serial port or a joined session cannot be opened a second time."));
            return;
        }
        self.open_beside(tab_id, source);
    }

    /// Opens a session the way `source` describes and shows it beside the
    /// tab (while there is room).
    pub(super) fn open_beside(&mut self, tab_id: u64, source: TabSource) {
        if self.group(tab_id).len() >= MAX_PANES {
            self.toast_err(tr("At most six sessions fit side by side."));
            return;
        }
        let next_id = self.next_tab_id;
        self.open_source(source);
        if let Some(new_id) = self.tabs.last().map(|t| t.id).filter(|id| *id >= next_id) {
            self.join_split(tab_id, new_id);
        } else {
            // it could not be opened: the window stays on screen
            self.screen = Screen::Tab(tab_id);
        }
    }

    /// Shows the open tab `other` beside the tab (it leaves a window it was in).
    pub(super) fn join_split(&mut self, tab_id: u64, other: u64) {
        if other == tab_id || self.group(tab_id).len() >= MAX_PANES {
            return;
        }
        self.tile_drop(tab_id, other, crate::ui::tiling::Edge::Right);
    }

    /// Takes the tab out of its window; it stays open as a tab of its own, and the others stay
    /// together.
    pub(super) fn close_split(&mut self, tab_id: u64) {
        self.leave_split(tab_id);
    }

    /// Takes the tab out of its window. One of the tabs that stay is returned.
    fn leave_split(&mut self, tab_id: u64) -> Option<u64> {
        let tree = self.tiles.take()?;
        if !tree.contains(tab_id) {
            self.tiles = Some(tree);
            return None;
        }
        let rest = tree.remove(tab_id);
        let heir = rest.as_ref().and_then(|n| n.leaves().first().copied());
        self.tiles = rest.filter(|n| matches!(n, crate::ui::tiling::Node::Split { .. }));
        heir
    }

    /// The terminal tab with the keyboard focus: the open tab, or one
    /// shown beside it when that has the focus.
    pub(crate) fn focused_tab(&self) -> Option<u64> {
        let Screen::Tab(id) = self.screen else { return None };
        let group = self.group(id);
        group.iter().copied().find(|id| self.tabs.iter().any(|t| t.id == *id && t.view.focused)).or(group.first().copied())
    }

    pub fn close_tab(&mut self, tab_id: u64) {
        if let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) {
            // the rest of its window stays together
            let heir = self.leave_split(tab_id);
            let tab = self.tabs.remove(pos);
            tab.handle.close();
            if let Some(h) = tab.history_id {
                let err = match tab.handle.status() {
                    TermStatus::Failed(e) => Some(e),
                    _ => None,
                };
                self.history.finish(h, err);
            }
            if self.screen == Screen::Tab(tab_id) {
                self.screen = if let Some(p) = heir {
                    Screen::Tab(p)
                } else if self.tabs.is_empty() {
                    Screen::Vault
                } else {
                    let i = pos.saturating_sub(1).min(self.tabs.len() - 1);
                    Screen::Tab(self.tabs[i].id)
                };
            }
        }
    }

    // ----- port forwarding -------------------------------------------------------
}

/// "user@host", "user@host:2222", "ssh -p 2222 user@host", "host".
pub fn parse_quick(text: &str) -> Option<(String, String, u16)> {
    let mut t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix("ssh ") {
        t = rest.trim();
    }
    let mut port: Option<u16> = None;
    let mut target = None;
    let mut parts = t.split_whitespace();
    while let Some(p) = parts.next() {
        if p == "-p" {
            port = parts.next().and_then(|v| v.parse().ok());
        } else if let Some(v) = p.strip_prefix("-p") {
            port = v.parse().ok();
        } else if !p.starts_with('-') {
            target = Some(p.to_string());
        }
    }
    let target = target?;
    let (user, hostport) = match target.rsplit_once('@') {
        Some((u, h)) => (u.to_string(), h.to_string()),
        None => (String::new(), target.clone()),
    };
    let (host, p2) = if let Some(rest) = hostport.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        (h.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()))
    } else if hostport.matches(':').count() == 1 {
        let (h, p) = hostport.split_once(':')?;
        (h.to_string(), p.parse().ok())
    } else {
        (hostport.clone(), None)
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some((user, host, port.or(p2).unwrap_or(DEFAULT_SSH_PORT)))
}

pub fn looks_like_address(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (t.contains('@') || t.starts_with("ssh ") || t.contains('.') || t.contains(':'))
}
