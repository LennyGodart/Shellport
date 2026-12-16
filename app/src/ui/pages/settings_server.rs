//! Settings > Server: setting up, updating, reaching and removing the person's own Shellport
//! server. Optional: everything else in Shellport works without one. What needs a form opens in a
//! dialog (settings_dialogs.rs).

use egui::{vec2, Color32, RichText, Ui};

use crate::app::ShellportApp;
use crate::sync::Job;
use crate::ui::icons::Icon;
use crate::ui::{layout, theme, widgets};

use super::settings_dialogs::SettingsDialog;

/// The host part of a server address: "http://192.168.1.20:18080" → "192.168.1.20".
pub(super) fn server_host(url: &str) -> String {
    let s = url.trim();
    let s = s.split_once("://").map(|(_, rest)| rest).unwrap_or(s);
    let s = s.split('/').next().unwrap_or(s);
    let s = s.rsplit_once('@').map(|(_, h)| h).unwrap_or(s);
    if let Some(rest) = s.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest).to_string();
    }
    s.split(':').next().unwrap_or(s).to_string()
}

/// The step-by-step server guide (German, as asked), also shipped as
/// server/ANLEITUNG.md.
pub(super) const SERVER_GUIDE: &str = include_str!("../../../server/ANLEITUNG.md");
pub(super) const GUIDE_KEY: &str = "server-guide-open";
/// The same for TrueNAS SCALE, where the server runs as an app.
pub(super) const TRUENAS_GUIDE: &str = include_str!("../../../server/truenas/ANLEITUNG-TRUENAS.md");
pub(super) const TRUENAS_KEY: &str = "server-guide-truenas-open";

/// Shows the guide's Markdown: headings, paragraphs, lists, quotes and
/// command blocks (which can be copied).
pub(super) fn guide_view(ui: &mut Ui, guide: &str) {
    let plain = |s: &str| s.replace("**", "").replace('`', "");
    let mut code: Option<String> = None;
    let mut para = String::new();
    let flush = |ui: &mut Ui, para: &mut String| {
        if !para.trim().is_empty() {
            ui.label(RichText::new(plain(para.trim())).size(14.0));
        }
        para.clear();
    };
    for line in guide.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(block) => {
                    egui::Frame::new().fill(theme::TITLEBAR).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(block.trim_end()).monospace().size(13.0).color(theme::TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if ui.small_button("Kopieren").clicked() {
                                    ui.ctx().copy_text(block.trim_end().to_string());
                                }
                            });
                        });
                    });
                }
                None => {
                    flush(ui, &mut para);
                    code = Some(String::new());
                }
            }
            continue;
        }
        if let Some(block) = code.as_mut() {
            block.push_str(line);
            block.push('\n');
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            flush(ui, &mut para);
            ui.add_space(4.0);
        } else if let Some(h) = t.strip_prefix("## ") {
            flush(ui, &mut para);
            ui.add_space(8.0);
            ui.label(RichText::new(h).family(theme::bold()).size(17.0));
        } else if let Some(h) = t.strip_prefix("# ") {
            flush(ui, &mut para);
            ui.label(RichText::new(h).family(theme::bold()).size(22.0));
        } else if let Some(q) = t.strip_prefix("> ") {
            flush(ui, &mut para);
            ui.label(RichText::new(plain(q)).color(theme::WARN).size(14.0));
        } else if t.starts_with("- ") || t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) && t.contains(". ") {
            flush(ui, &mut para);
            let item = t.strip_prefix("- ").map(|s| format!("•  {s}")).unwrap_or_else(|| t.to_string());
            para.push_str(&item);
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(t);
        }
    }
    flush(ui, &mut para);
}

impl ShellportApp {
    /// Takes in what the background server setup reports.
    pub(crate) fn poll_server_setup(&mut self) {
        use crate::server_setup::SetupMsg;
        let Some(rx) = self.server_setup.rx.as_ref() else { return };
        let msgs: Vec<SetupMsg> = rx.try_iter().collect();
        for m in msgs {
            match m {
                SetupMsg::Step(s) => self.server_setup.step = s,
                SetupMsg::Log(l) => {
                    self.server_setup.log.push(l);
                    let n = self.server_setup.log.len();
                    if n > 200 {
                        self.server_setup.log.drain(..n - 200);
                    }
                }
                SetupMsg::AccessKey(k) => {
                    // this device uses it from now on; other devices are given it by hand
                    crate::sync::set_access_key(&k);
                    self.server_setup.access_key = Some(k);
                }
                SetupMsg::Done { address, invite } => {
                    self.server_setup.running = false;
                    self.server_setup.rx = None;
                    self.server_setup.result = Some(Ok(address.clone()));
                    if self.server_setup.removing {
                        // the account it belonged to is gone with it
                        crate::sync::Account::forget();
                        self.sync.worker.send(Job::SetAccount(None));
                        self.sync.account = None;
                        self.sync.info = None;
                        self.server_setup.info = None;
                        self.server_setup.info_for.clear();
                        self.server_setup.remove_confirm.clear();
                        self.toast("The server was deleted from the host. Your hosts and keys stay on this device.");
                    } else if self.server_setup.localing {
                        // plain again: no key any more, and the account goes to the plain address
                        crate::sync::set_access_key("");
                        self.server_setup.access_key = None;
                        self.server_setup.proxy_done_port = None;
                        self.server_setup.proxy_confirming = false;
                        self.switch_account_server(&address);
                        self.toast("The server is back on your own network. The access key is not needed any more.");
                    } else if self.server_setup.proxying {
                        let port: u16 = address.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0);
                        self.server_setup.proxy_done_port = Some(port);
                        self.toast("The server now listens on this host only. Set up your web server with the lines below.");
                    } else if self.server_setup.publishing {
                        self.toast(&format!("{address} is on your server. Shellport apps signed in to it will find the update."));
                        // look for it right away, so the check shows it works
                        self.check_updates(true);
                    } else if self.server_setup.updating {
                        // behind HTTPS on a domain the account moves to the new address
                        if address.starts_with("https://") && self.sync.account.as_ref().is_some_and(|a| a.server != address) {
                            if let Some(mut acc) = self.sync.account.clone() {
                                acc.server = address.clone();
                                let _ = acc.save();
                                self.settings.sync_server = address.clone();
                                self.sync.worker.send(Job::SetAccount(Some(acc.clone())));
                                self.sync.account = Some(acc);
                                self.toast("Your server is now reachable through your domain with HTTPS; Shellport uses it from now on.");
                            }
                        }
                        // ask the server again what it is now
                        self.server_setup.info_for.clear();
                        self.toast("Your server is up to date. Console sharing works now.");
                    } else {
                        // ready to create the account
                        self.sync.form_server = address;
                        self.sync.form_invite = invite;
                        self.sync.register_mode = true;
                    }
                    break;
                }
                SetupMsg::Failed(e) => {
                    self.server_setup.running = false;
                    self.server_setup.rx = None;
                    self.server_setup.result = Some(Err(e));
                    break;
                }
            }
        }
    }

    /// The host the server goes on (or runs on).
    pub(super) fn setup_host_combo(&mut self, ui: &mut Ui, running: bool, salt: &str) {
        let hosts = self.vault.hosts();
        let current = self
            .server_setup
            .host
            .as_deref()
            .and_then(|h| self.vault.host(h))
            .map(|h| format!("{}  ({})", h.display_label(), h.address))
            .unwrap_or_else(|| "Choose a host…".into());
        ui.add_enabled_ui(!running, |ui| {
            egui::ComboBox::from_id_salt(("server-setup-host", salt)).selected_text(current).width(300.0).show_ui(ui, |ui| {
                for (id, h) in &hosts {
                    ui.selectable_value(&mut self.server_setup.host, Some(id.clone()), format!("{}  ({})", h.display_label(), h.address));
                }
            });
        });
    }

    /// Starts setting up (or updating) the server on the chosen host.
    pub(super) fn run_server_setup(&mut self, mode: crate::server_setup::Mode) {
        let Some(plan) = self.server_setup.host.clone().and_then(|h| self.plan_for_host(&h)) else { return };
        self.server_setup.log.clear();
        self.server_setup.result = None;
        self.server_setup.step = "Starting…".into();
        self.server_setup.running = true;
        self.server_setup.updating = matches!(mode, crate::server_setup::Mode::Update { .. });
        self.server_setup.proxying = matches!(mode, crate::server_setup::Mode::Proxy { .. });
        self.server_setup.removing = matches!(mode, crate::server_setup::Mode::Remove);
        self.server_setup.localing = matches!(mode, crate::server_setup::Mode::Local { .. });
        self.server_setup.publishing = false;
        self.server_setup.rx = Some(crate::server_setup::start(self.rt.handle(), plan, mode, self.bridge.clone(), self.ctx.clone()));
    }

    /// Puts this version of the program on the server as an update.
    pub(super) fn run_publish(&mut self) {
        let Some(plan) = self.server_setup.host.clone().and_then(|h| self.plan_for_host(&h)) else { return };
        self.server_setup.log.clear();
        self.server_setup.result = None;
        self.server_setup.step = "Starting…".into();
        self.server_setup.running = true;
        self.server_setup.updating = false;
        self.server_setup.proxying = false;
        self.server_setup.removing = false;
        self.server_setup.localing = false;
        self.server_setup.publishing = true;
        self.server_setup.rx = Some(crate::server_setup::publish(
            self.rt.handle(),
            plan,
            crate::paths::exe_path(),
            crate::update::platform().to_string(),
            crate::update::CURRENT_VERSION.to_string(),
            self.bridge.clone(),
            self.ctx.clone(),
        ));
    }

    /// What a running or finished setup or update shows.
    pub(super) fn setup_progress(&mut self, ui: &mut Ui) {
        if self.server_setup.running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(self.server_setup.step.clone()).color(theme::TEXT));
            });
        }
        if !self.server_setup.log.is_empty() {
            let tail: Vec<String> = self.server_setup.log.iter().rev().take(6).rev().cloned().collect();
            ui.label(RichText::new(tail.join("\n")).monospace().size(12.0).color(theme::TEXT_DIM));
        }
        match &self.server_setup.result {
            Some(Ok(name)) if self.server_setup.publishing => {
                ui.label(RichText::new(format!("Done: {name} is on your server, so other devices find it as an update.")).color(theme::OK));
            }
            Some(Ok(_)) if self.server_setup.removing => {
                ui.label(RichText::new("Done: the server and all its data are deleted from the host.").color(theme::OK));
            }
            Some(Ok(_)) if self.server_setup.proxying => {}
            Some(Ok(address)) if self.server_setup.localing => {
                ui.label(RichText::new(format!("Done: the server answers at {address} again, for your own network. Accounts and data are unchanged.")).color(theme::OK));
            }
            Some(Ok(address)) if self.server_setup.updating => {
                ui.label(RichText::new(format!("Done: the server at {address} runs the new version. Your accounts and data are unchanged.")).color(theme::OK));
            }
            Some(Ok(address)) => {
                ui.label(
                    RichText::new(format!(
                        "The server runs at {address}. The address and invite code are filled in below: enter your e-mail and a password and press Create account."
                    ))
                    .color(theme::OK),
                );
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e.clone()).color(theme::ERROR));
            }
            None => {}
        }
    }

    /// After the switch to a web server in front: the access key, the lines
    /// for the web server and the public address to move the account to.
    pub(super) fn proxy_result(&mut self, ui: &mut Ui, current_server: &str) {
        let Some(port) = self.server_setup.proxy_done_port else { return };
        ui.add_space(6.0);
        ui.label(RichText::new(format!("The server listens on 127.0.0.1:{port} (this host only).")).color(theme::OK));
        if let Some(key) = self.server_setup.access_key.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Access key").color(theme::TEXT_DIM));
                ui.label(RichText::new(&key).monospace());
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(key.clone());
                }
            });
            widgets::subtle(ui, "This device already has it. Enter it on every other device when you sign in (field \"Access key\"). It is not shown again after you leave this page.");
        }
        widgets::field(ui, "Your domain (as the web server knows it)", &mut self.server_setup.domain, "sync.example.org");
        let domain = crate::server_setup::valid_domain(&self.server_setup.domain).unwrap_or_else(|| "sync.example.org".into());
        widgets::subtle(ui, "Add one of these to the web server's configuration for that domain, then reload it. HTTPS (your certificate) stays with the web server. It only lets requests with the key header through and only the paths the app uses.");
        for (name, text) in crate::server_setup::proxy_snippets(&domain, port) {
            egui::CollapsingHeader::new(name).id_salt(("proxy-snippet", name)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&text).monospace().size(12.0).color(theme::TEXT));
                });
                if ui.small_button("Copy these lines").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
            });
        }
        ui.add_space(4.0);
        widgets::field(ui, "Public address once the web server is set up", &mut self.server_setup.public_url, "https://sync.example.org");
        // the test, then the account moves
        if let Some(rx) = &self.server_setup.switch_rx {
            if let Ok(r) = rx.try_recv() {
                self.server_setup.switch_rx = None;
                match r {
                    Ok(_) => {
                        let to = self.server_setup.switch_to.clone();
                        self.switch_account_server(&to);
                        self.server_setup.switch_msg = Some(Ok(format!("Works. Shellport now uses {to}.")));
                    }
                    Err(e) => self.server_setup.switch_msg = Some(Err(e)),
                }
            }
        }
        let busy = self.server_setup.switch_rx.is_some();
        ui.horizontal(|ui| {
            let url_ok = self.server_setup.public_url.trim().len() > 8;
            if ui.add_enabled(url_ok && !busy, egui::Button::new(RichText::new("Test and use this address").color(Color32::WHITE)).fill(theme::ACCENT)).clicked() {
                let url = crate::settings::normalize_server_url(&self.server_setup.public_url);
                self.server_setup.switch_to = url.clone();
                self.server_setup.switch_msg = None;
                self.server_setup.switch_rx = Some(crate::server_setup::ask_info(&url, self.settings.allow_invalid_certs, self.ctx.clone()));
            }
            if busy {
                ui.spinner();
            }
        });
        match &self.server_setup.switch_msg {
            Some(Ok(m)) => {
                ui.label(RichText::new(m).color(theme::OK));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("{e} (is the web server set up and reloaded, and is the key right?)")).color(theme::ERROR));
            }
            None => {}
        }
        let _ = current_server;
    }

    /// Moves the signed-in account to another address of the same server.
    pub(super) fn switch_account_server(&mut self, address: &str) {
        if let Some(mut acc) = self.sync.account.clone() {
            acc.server = address.to_string();
            let _ = acc.save();
            self.settings.sync_server = address.to_string();
            self.sync.worker.send(Job::SetAccount(Some(acc.clone())));
            self.sync.account = Some(acc);
            self.server_setup.info_for.clear();
            self.request_sync();
        }
    }

    /// Asks the server what it is (again after an update).
    pub(super) fn refresh_server_info(&mut self, server: &str) {
        // ask the server what it is (again after an update)
        if self.server_setup.info_for != server && self.server_setup.info_rx.is_none() {
            self.server_setup.info_for = server.to_string();
            self.server_setup.info = None;
            self.server_setup.info_rx = Some(crate::server_setup::ask_info(server, self.settings.allow_invalid_certs, self.ctx.clone()));
        }
        if let Some(rx) = &self.server_setup.info_rx {
            if let Ok(r) = rx.try_recv() {
                self.server_setup.info = Some(r);
                self.server_setup.info_rx = None;
            }
        }
        // the host it runs on: the saved host with the server's address
        if self.server_setup.host.is_none() {
            let wanted = server_host(server);
            self.server_setup.host = self.vault.hosts().into_iter().find(|(_, h)| h.address.trim().eq_ignore_ascii_case(&wanted)).map(|(id, _)| id);
        }
    }

    /// The server page: set up, update, reach and remove the person's own server. What needs a
    /// form opens in a dialog (settings_dialogs.rs).
    pub(super) fn settings_server(&mut self, ui: &mut Ui) {
        self.server_guide_windows(ui);
        let account = self.sync.account.clone();
        if let Some(acc) = &account {
            self.refresh_server_info(&acc.server);
        }
        let status: (String, Color32) = match (&account, &self.server_setup.info) {
            (None, _) => ("Not connected".to_string(), theme::TEXT_DIM),
            (Some(_), None) => ("Asking the server…".to_string(), theme::TEXT_DIM),
            (Some(_), Some(Err(_))) => ("Not answering".to_string(), theme::ERROR),
            (Some(_), Some(Ok(i))) if crate::server_setup::is_current(i) => (crate::trf!("Version {va} · up to date", va = i.version), theme::OK),
            (Some(_), Some(Ok(i))) => (crate::trf!("Version {va} · update available", va = i.version), theme::WARN),
        };
        layout::hero(
            ui,
            Icon::Hosts,
            theme::ACCENT,
            "Your own server",
            "Optional. With a server of your own your devices sync, you can share sessions over the internet and hand out Shellport updates. Everything else works without it.",
            Some((status.0.as_str(), status.1)),
        );
        ui.add_space(14.0);
        self.server_activity_card(ui);

        match account {
            Some(acc) => {
                layout::settings_card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    layout::card_title(ui, "Status and update", "");
                    let (text, color) = match &self.server_setup.info {
                        None => ("Asking the server…".to_string(), theme::TEXT_DIM),
                        Some(Err(e)) => (crate::trf!("The server does not answer right now: {e}", e = e), theme::ERROR),
                        Some(Ok(i)) if crate::server_setup::is_current(i) => (crate::trf!("{va} · version {vb} · up to date", va = i.name, vb = i.version), theme::OK),
                        Some(Ok(i)) => (
                            crate::trf!("{va} · version {vb} · an older version: update it for the newest security and features (console sharing needs it)", va = i.name, vb = i.version),
                            theme::WARN,
                        ),
                    };
                    ui.label(RichText::new(text).color(color));
                    ui.add_space(8.0);
                    if layout::row_action(
                        ui,
                        "Update the server",
                        "Copies the newest server version to its host and rebuilds it. Accounts, data, invite code and port stay.",
                        "Update…",
                    ) {
                        self.open_settings_dialog(SettingsDialog::ServerUpdate);
                    }
                });
                ui.add_space(14.0);
                layout::settings_card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    layout::card_title(ui, "Addresses and access", "Only needed to reach the server from outside your home network, or behind a web server you already run.");
                    if acc.server.starts_with("https://") {
                        layout::row_with(ui, "Public address with HTTPS", "Your server is already reachable with HTTPS.", |ui| layout::chip(ui, "Active", theme::OK));
                    } else if layout::row_action(ui, "Public address with HTTPS", "Use a domain with an automatic certificate, to reach the server from anywhere.", "Set up…") {
                        self.open_settings_dialog(SettingsDialog::ServerHttps);
                    }
                    if layout::row_action(ui, "Behind your own web server", "Let nginx, Apache or Caddy pass requests on; Shellport then listens only on the host itself.", "Set up…") {
                        self.open_settings_dialog(SettingsDialog::ServerProxy);
                    }
                    if self.server_setup.proxy_done_port.is_some() && layout::row_action(ui, "Web server settings", "The access key and the lines for your web server.", "Show…") {
                        self.open_settings_dialog(SettingsDialog::ServerProxyResult);
                    }
                    if layout::row_action(ui, "Back to my own network", "Undo \"behind my web server\": the plain address of the host again, no key.", "Switch back…") {
                        self.open_settings_dialog(SettingsDialog::ServerLocal);
                    }
                });
                ui.add_space(14.0);
                layout::settings_card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    layout::card_title(ui, "Updates for your devices", "");
                    let label = crate::trf!("Publish {va}", va = crate::update::CURRENT_VERSION);
                    if layout::row_action(ui, "Publish this version", "Puts this Shellport on your server, so every device signed in to it finds it as an update.", &label) {
                        self.open_settings_dialog(SettingsDialog::ServerPublish);
                    }
                });
            }
            None => {
                layout::settings_card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    layout::card_title(ui, "Get a server", "");
                    if layout::row_action(
                        ui,
                        "Set up a server on one of your hosts",
                        "Pick a host with Docker (a NAS, a home server, a rented server). Shellport does the rest over SSH.",
                        "Set up…",
                    ) {
                        self.open_settings_dialog(SettingsDialog::ServerSetup);
                    }
                    if layout::row_action(ui, "I already have a server", "Enter its address and sign in on the Sync page.", "Go to Sync") {
                        self.open_settings_tab(3);
                    }
                });
            }
        }
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Guides", "Step by step, for setting a server up by hand (in German).");
            if layout::row_action(ui, "Server guide", "With Docker Compose on any host.", "Open") {
                ui.data_mut(|m| m.insert_temp(egui::Id::unique(GUIDE_KEY), true));
            }
            if layout::row_action(ui, "TrueNAS guide", "On TrueNAS SCALE the server runs as an app.", "Open") {
                ui.data_mut(|m| m.insert_temp(egui::Id::unique(TRUENAS_KEY), true));
            }
        });
        ui.add_space(14.0);
        layout::settings_card().stroke(egui::Stroke::new(1.0_f32, theme::ERROR.linear_multiply(0.45))).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if layout::row_action_danger(ui, "Remove the server", "Deletes the server and everything on it from its host. This cannot be undone.", "Remove…") {
                self.open_settings_dialog(SettingsDialog::ServerRemove);
            }
        });
    }

    /// What a running or finished setup, update or removal reports.
    pub(super) fn server_activity_card(&mut self, ui: &mut Ui) {
        if !(self.server_setup.running || self.server_setup.result.is_some()) {
            return;
        }
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "What is happening", "");
            self.setup_progress(ui);
            if !self.server_setup.running {
                ui.add_space(6.0);
                if widgets::secondary(ui, "Dismiss").clicked() {
                    self.server_setup.result = None;
                    self.server_setup.log.clear();
                }
            }
        });
        ui.add_space(14.0);
    }

    /// The guide windows, opened from the server page.
    pub(super) fn server_guide_windows(&mut self, ui: &mut Ui) {
        let guide_id = egui::Id::unique(GUIDE_KEY);
        let mut open = ui.data(|m| m.get_temp::<bool>(guide_id).unwrap_or(false));
        if open {
            egui::Window::new("Server-Anleitung")
                .open(&mut open)
                .default_size(vec2(620.0, 640.0))
                .resizable(true)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| guide_view(ui, SERVER_GUIDE));
                });
            ui.data_mut(|m| m.insert_temp(guide_id, open));
        }
        let truenas_id = egui::Id::unique(TRUENAS_KEY);
        let mut truenas_open = ui.data(|m| m.get_temp::<bool>(truenas_id).unwrap_or(false));
        if truenas_open {
            egui::Window::new("TrueNAS-Anleitung")
                .open(&mut truenas_open)
                .default_size(vec2(620.0, 640.0))
                .resizable(true)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| guide_view(ui, TRUENAS_GUIDE));
                });
            ui.data_mut(|m| m.insert_temp(truenas_id, truenas_open));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn server_hosts() {
        assert_eq!(super::server_host("http://192.168.1.20:18080"), "192.168.1.20");
        assert_eq!(super::server_host("https://sync.example.org/"), "sync.example.org");
        assert_eq!(super::server_host("nas.local:18080"), "nas.local");
        assert_eq!(super::server_host("http://[fd00::5]:18080"), "fd00::5");
    }
}
