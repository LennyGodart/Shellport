//! Work that runs beside the window: port-forwarding rules, connection
//! events, account sync and updates.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    /// Reconnects terminals whose connection broke, after a pause that
    /// grows with every attempt; the countdown shows on the terminal.
    pub(super) fn drive_reconnects(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let enabled = self.settings.auto_reconnect;
        let mut due = Vec::new();
        let mut waiting = false;
        for tab in &mut self.tabs {
            let reconnectable = matches!(tab.source, TabSource::Host { .. } | TabSource::Quick(_));
            let (status, lost) = {
                let st = tab.handle.state.locked();
                (st.status.clone(), st.connection_lost)
            };
            if reconnectable && tab.auto.step(&status, lost, enabled, now) {
                due.push(tab.id);
            }
            tab.view.reconnect_in = tab.auto.next_at.map(|at| (at - now).max(0.0));
            tab.view.reconnect_attempt = tab.auto.attempts + 1;
            waiting |= tab.auto.next_at.is_some();
        }
        if waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        for id in due {
            self.reconnect_tab(id, true);
        }
    }

    pub fn start_rule(&mut self, rule_id: &str) {
        let Some(ItemData::PortForward(rule)) = self.vault.get(rule_id).cloned() else { return };
        if !rule.is_valid() {
            self.toast_err(tr("This rule needs a host, ports and (for local/remote) a destination."));
            return;
        }
        let Some(plan) = rule.host_id.as_deref().and_then(|h| self.plan_for_host(h)) else {
            self.toast_err(tr("The rule's host no longer exists."));
            return;
        };
        if let Some(rt) = self.rules.get_mut(rule_id) {
            if let Some(r) = rt.running.take() {
                r.cancel.cancel();
            }
        }
        let running = ssh::forward::start(&self.rt_handle(), rule_id.to_string(), rule, plan, self.bridge.clone());
        self.rules.insert(
            rule_id.to_string(),
            RuleRuntime { running: Some(running), status: RuleStatus::Connecting(tr("Starting…").into()) },
        );
    }

    pub fn stop_rule(&mut self, rule_id: &str) {
        if let Some(rt) = self.rules.get_mut(rule_id) {
            if let Some(r) = rt.running.take() {
                r.cancel.cancel();
            }
            rt.status = RuleStatus::Stopped;
        }
    }

    pub fn rule_status(&self, rule_id: &str) -> RuleStatus {
        self.rules.get(rule_id).map(|r| r.status.clone()).unwrap_or(RuleStatus::Stopped)
    }

    // ----- events from background tasks ---------------------------------------------

    pub(super) fn process_events(&mut self) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                ssh::Event::Prompt(p) => {
                    let inputs = match &p {
                        ssh::Prompt::KeyboardInteractive { prompts, .. } => vec![String::new(); prompts.len()],
                        _ => vec![String::new()],
                    };
                    self.prompts.push_back(PromptUi { prompt: p, inputs });
                }
                ssh::Event::TrustHostKey { address, port, key_line } => {
                    let pattern = KnownHost::host_pattern(&address, port);
                    let existing: Vec<Id> = self
                        .vault
                        .known_hosts()
                        .into_iter()
                        // the old key of this very host (not a pattern for
                        // many, and no authority)
                        .filter(|(_, k)| !k.cert_authority && k.names_exactly(&address, port))
                        .map(|(id, _)| id)
                        .collect();
                    for id in existing {
                        self.vault.delete(&id);
                    }
                    self.vault.put(
                        None,
                        ItemData::KnownHost(KnownHost { hostnames: pattern, key: key_line, added_at: now_ms(), ..Default::default() }),
                    );
                }
                ssh::Event::OsDetected { host_id, os } => {
                    if let Some(mut h) = self.vault.host(&host_id).cloned() {
                        if h.os != os {
                            h.os = os;
                            self.vault.put(Some(host_id), ItemData::Host(h));
                        }
                    }
                }
                ssh::Event::ForwardStatus { rule_id, status } => {
                    let entry = self.rules.entry(rule_id).or_insert(RuleRuntime { running: None, status: RuleStatus::Stopped });
                    if entry.running.is_some() || status == RuleStatus::Stopped {
                        entry.status = status;
                    }
                }
                ssh::Event::Notice(n) => self.toast(&n),
                ssh::Event::Sftp(e) if self.is_upload(&e) => self.upload_event(e),
                ssh::Event::PortTest { text, ok } => {
                    if ok {
                        self.toast(&text)
                    } else {
                        self.toast_err(&text)
                    }
                }
                ssh::Event::Sftp(e) => self.sftp_event(e),
            }
        }
    }

    pub(super) fn process_sync(&mut self) {
        while let Ok(out) = self.sync.worker.results.try_recv() {
            match out {
                Outcome::Synced(r) => {
                    self.sync.in_flight = false;
                    let include = self.settings.sync_secrets;
                    self.take_synced_plugins(&r);
                    self.vault.apply_sync(r.rev, r.items, &r.pushed, &r.conflicts, include);
                    self.sync.last_ok = Some(now_ms());
                    self.sync.last_error = None;
                    self.sync.last_seen_revision = self.vault.revision;
                    if r.undecryptable > 0 {
                        self.toast_err(&crate::trf!("{va} synced items could not be decrypted and were skipped.", va = r.undecryptable));
                    }
                    if self.vault.dirty_count() > 0 && self.settings.auto_sync {
                        // edits made during the request are pushed next
                        self.sync.want_sync = true;
                    }
                }
                Outcome::SyncFailed(e) => {
                    self.sync.in_flight = false;
                    self.sync.last_error = Some(e);
                    self.sync.next_periodic = self.now() + 30.0;
                }
                Outcome::SessionExpired => {
                    self.sync.in_flight = false;
                    self.sync.busy = false;
                    self.sync.last_error = Some(tr("The session expired, please sign in again.").into());
                    self.sync.account = None;
                    Account::forget();
                    self.sync.worker.send(Job::SetAccount(None));
                }
                Outcome::SignedIn(acc) => {
                    self.sync.busy = false;
                    self.sync.form_password.clear();
                    self.sync.form_password2.clear();
                    self.sync.form_error = None;
                    // a different account than before: upload everything again
                    if self.sync.account.as_ref().map(|a| a.user_id != acc.user_id).unwrap_or(true) {
                        self.vault.reset_sync_state();
                    }
                    self.settings.sync_server = acc.server.clone();
                    self.sync.account = Some(acc);
                    self.sync.want_sync = true;
                    self.sync.next_periodic = 0.0;
                    self.sync.worker.send(Job::AccountInfo);
                    self.toast(tr("Signed in. Your vault now syncs end-to-end encrypted."));
                }
                Outcome::SignInFailed(e) => {
                    self.sync.busy = false;
                    self.sync.form_error = Some(e);
                }
                Outcome::SignedOut => {
                    self.sync.busy = false;
                    self.sync.account = None;
                    self.sync.info = None;
                    self.vault.reset_sync_state();
                    let _ = std::fs::remove_file(crate::plugins::sync::Places::here().state);
                    self.toast(tr("Signed out. Your data stays on this device."));
                }
                Outcome::Info(i) => {
                    self.sync.busy = false;
                    self.sync.info = Some(i);
                }
                Outcome::ServerInfo(r) => {
                    self.sync.busy = false;
                    self.sync.server_check = Some(match r {
                        Ok(i) => crate::trf!("Reached \"{va}\" (server {vb}, sign-ups {vc}).", va = i.name, vb = i.version, vc = match i.signup {
                                shellport_proto::SignupMode::Open => "open",
                                shellport_proto::SignupMode::Invite => tr("with invite code"),
                                shellport_proto::SignupMode::Closed => "closed",
                            }),
                        Err(e) => crate::trf!("Not reachable: {e}", e = e),
                    });
                }
                Outcome::Done(msg) => {
                    self.sync.busy = false;
                    self.sync.message = Some(msg.clone());
                    self.toast(&msg);
                }
                Outcome::Failed(e) => {
                    self.sync.busy = false;
                    self.sync.message = Some(e.clone());
                    self.toast_err(&e);
                }
                Outcome::RemoteChanged => {
                    self.sync.want_sync = true;
                    self.sync.change_seen_at = 0.0;
                }
            }
        }
    }

    /// Whether plugins take part in the sync on this device.
    fn plugins_sync(&self) -> bool {
        self.settings.feature_plugins && self.settings.sync_plugins && !self.is_demo()
    }

    /// The plugins' share of a sync answer.
    fn take_synced_plugins(&mut self, r: &crate::sync::SyncResult) {
        use crate::plugins::sync::{self, News};
        let sent = std::mem::take(&mut self.sync.plugins_sent);
        let Some(acc) = self.sync.account.as_ref().filter(|_| self.plugins_sync()) else { return };
        let places = sync::Places::here();
        let before = sync::State::load(&places, &acc.user_id);
        let mut state = before.clone();
        let deleted: Vec<String> = r.items.iter().filter(|i| i.deleted).map(|i| i.id.clone()).collect();
        let answer = sync::Answer { sent: &sent, conflicts: &r.conflicts, incoming: &r.plugins, deleted: &deleted, full: self.sync.full_round };
        let news = sync::apply(&places, &mut state, &acc.vault_key, &answer);
        if state != before {
            state.save(&places);
        }
        // the first look at the server is done: what only this device has goes up now
        if state.pulled && !before.pulled && !sync::outgoing(&places, &state, &acc.vault_key).is_empty() {
            self.sync.want_sync = true;
        }
        if !news.is_empty() {
            self.plugins_changed_on_disk();
        }
        for n in news {
            let text = match n {
                News::New(name) => crate::trf!("New plugin from another device: {va}. Set it up in Settings, Plugins.", va = name),
                News::Updated(name) => crate::trf!("New version of the plugin {va} from another device. Allow it in Settings, Plugins.", va = name),
                News::Removed(name) => crate::trf!("The plugin {va} was removed on another device.", va = name),
            };
            self.toast(&text);
        }
    }

    pub fn request_sync(&mut self) {
        self.sync.want_sync = true;
        self.sync.change_seen_at = 0.0;
    }

    pub(super) fn drive_sync(&mut self) {
        if self.sync.account.is_none() || self.sync.in_flight || self.is_demo() || (self.lock.as_ref().is_some_and(|l| l.startup)) {
            return;
        }
        let now = self.now();
        if self.vault.revision != self.sync.last_seen_revision {
            self.sync.last_seen_revision = self.vault.revision;
            self.sync.change_seen_at = now;
            if self.settings.auto_sync && self.vault.dirty_count() > 0 {
                self.sync.want_sync = true;
            }
        }
        // a plugin that was added, updated or removed here goes up without waiting
        if self.settings.auto_sync && self.plugins_sync() && now >= self.sync.next_plugin_look {
            self.sync.next_plugin_look = now + 15.0;
            self.ctx.request_repaint_after(std::time::Duration::from_secs(16));
            if let Some(acc) = &self.sync.account {
                let places = crate::plugins::sync::Places::here();
                let state = crate::plugins::sync::State::load(&places, &acc.user_id);
                if !state.pulled || !crate::plugins::sync::outgoing(&places, &state, &acc.vault_key).is_empty() {
                    self.sync.want_sync = true;
                }
            }
        }
        let periodic_due = self.settings.auto_sync && now >= self.sync.next_periodic;
        let debounce_ok = now - self.sync.change_seen_at > 1.5;
        if (self.sync.want_sync && debounce_ok) || periodic_due {
            self.sync.want_sync = false;
            self.sync.in_flight = true;
            self.sync.next_periodic = now + 300.0;
            let changes = self.vault.outgoing(self.settings.sync_secrets);
            let mut since = self.vault.sync_rev;
            let mut plugins = Vec::new();
            self.sync.full_round = false;
            if let Some(acc) = self.sync.account.as_ref().filter(|_| self.plugins_sync()) {
                let places = crate::plugins::sync::Places::here();
                let state = crate::plugins::sync::State::load(&places, &acc.user_id);
                if state.pulled {
                    plugins = crate::plugins::sync::outgoing(&places, &state, &acc.vault_key);
                } else {
                    // everything once more: an older Shellport on this device passed the plugins by
                    since = 0;
                    self.sync.full_round = true;
                }
            }
            self.sync.plugins_sent = plugins.clone();
            self.sync.worker.send(Job::Sync { since, changes, plugins });
        }
    }

    /// Where updates come from: the update server setting, else the sync
    /// server, else the server of the signed-in account.
    pub fn update_server(&self) -> Option<String> {
        self.settings
            .effective_update_server()
            .or_else(|| self.sync.account.as_ref().map(|a| crate::settings::normalize_server_url(&a.server)))
    }

    // ----- updates ------------------------------------------------------------------

    pub fn check_updates(&mut self, manual: bool) {
        let Some(server) = self.update_server() else {
            if manual {
                self.update.status = tr("Set an update server (or sign in to your sync server) first.").into();
            }
            return;
        };
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        self.update.status = tr("Checking for updates…").into();
        let tx = self.update.tx.clone();
        let ctx = self.ctx.clone();
        let invalid = self.settings.allow_invalid_certs;
        let channel = self.settings.update_channel.clone();
        std::thread::spawn(move || {
            let r = crate::update::check(&server, invalid, &channel).map_err(|e| e.to_string());
            let _ = tx.send(UpdateMsg::Checked(r, manual));
            ctx.request_repaint();
        });
    }

    pub fn download_update(&mut self) {
        let (Some(m), Some(server)) = (self.update.available.clone(), self.update_server()) else { return };
        if self.update.downloading {
            return;
        }
        // a Linux package (.rpm / .deb) goes in through the package manager;
        // any other copy replaces its own file
        let package = crate::update::package();
        if package.is_none() && !crate::update::can_replace_self() {
            self.update.status = crate::trf!("Shellport {va} is out, but this copy sits in a folder it cannot write to ({vb}). Install the new version there by hand.", va = m.version, vb = crate::paths::exe_dir().display());
            self.toast_err(&self.update.status.clone());
            return;
        }
        self.update.downloading = true;
        self.update.status = crate::trf!("Downloading version {va}…", va = m.version);
        let tx = self.update.tx.clone();
        let ctx = self.ctx.clone();
        let invalid = self.settings.allow_invalid_certs;
        let key = self.settings.update_public_key.clone();
        let progress = self.update.progress.clone();
        std::thread::spawn(move || {
            let c2 = ctx.clone();
            let r = crate::update::download(&server, invalid, &m, &key, &|d, t| {
                *progress.locked() = (d, t);
                c2.request_repaint();
            })
            .map_err(|e| e.to_string());
            match (r, package) {
                (Ok(file), Some(_)) => {
                    // the path of this program before the package replaces it
                    let exe = crate::paths::exe_path();
                    let _ = tx.send(UpdateMsg::Installing);
                    ctx.request_repaint();
                    let r = crate::update::install_package(&file).map(|()| exe).map_err(|e| e.to_string());
                    let _ = std::fs::remove_file(&file);
                    let _ = tx.send(UpdateMsg::Installed(r));
                }
                (r, _) => {
                    let _ = tx.send(UpdateMsg::Downloaded(r));
                }
            }
            ctx.request_repaint();
        });
    }

    pub(super) fn process_updates(&mut self) {
        while let Ok(m) = self.update.rx.try_recv() {
            match m {
                UpdateMsg::Checked(r, manual) => {
                    self.update.checking = false;
                    match r {
                        Ok(Some(m)) => {
                            self.update.status = crate::trf!("Version {va} is available.", va = m.version);
                            self.update.available = Some(m);
                            // right after start, before any session is open, the update
                            // installs by itself; later finds wait for the Update button
                            if !manual && self.settings.auto_install_updates && !self.update.auto_tried && self.tabs.is_empty() && !self.is_demo() {
                                self.update.auto_tried = true;
                                self.download_update();
                            }
                        }
                        Ok(None) => {
                            self.update.status = crate::trf!("Shellport {va} is up to date.", va = crate::update::CURRENT_VERSION);
                            if manual {
                                let s = self.update.status.clone();
                                self.toast(&s);
                            }
                        }
                        Err(e) => {
                            self.update.status = crate::trf!("Update check failed: {e}", e = e);
                            if manual {
                                let s = self.update.status.clone();
                                self.toast_err(&s);
                            }
                        }
                    }
                }
                UpdateMsg::Downloaded(r) => {
                    self.update.downloading = false;
                    match r {
                        Ok(path) => {
                            self.update.status = tr("Installing the update…").into();
                            self.save_all();
                            match crate::update::launch_replacement(&path) {
                                Ok(()) => {
                                    for t in &self.tabs {
                                        t.handle.close();
                                    }
                                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Err(e) => self.toast_err(&crate::trf!("Could not start the installer: {e}", e = e)),
                            }
                        }
                        Err(e) => {
                            self.update.status = crate::trf!("Download failed: {e}", e = e);
                            let s = self.update.status.clone();
                            self.toast_err(&s);
                        }
                    }
                }
                UpdateMsg::Installing => {
                    self.update.installing = true;
                    self.update.status = tr("Enter your password in the system dialog to install the update…").into();
                }
                UpdateMsg::Installed(r) => {
                    self.update.downloading = false;
                    self.update.installing = false;
                    match r {
                        Ok(exe) => {
                            self.update.status = tr("Update installed. Shellport starts again…").into();
                            self.save_all();
                            match crate::update::restart(&exe, std::process::id()) {
                                Ok(()) => {
                                    for t in &self.tabs {
                                        t.handle.close();
                                    }
                                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Err(e) => {
                                    self.update.available = None;
                                    self.toast(&crate::trf!("Update installed. Start Shellport again to use it ({e}).", e = e));
                                }
                            }
                        }
                        Err(e) => {
                            self.update.status = e;
                            let s = self.update.status.clone();
                            self.toast_err(&s);
                        }
                    }
                }
            }
        }
        let now = self.now();
        if self.settings.check_updates && now >= self.update.next_check {
            self.update.next_check = now + 6.0 * 3600.0;
            self.check_updates(false);
        }
    }

    // ----- persistence ---------------------------------------------------------------
}
