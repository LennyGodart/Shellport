//! The dialogs of the settings: what a button on a settings page opens (signing in, changing a
//! password, setting up or removing the server …), so the pages themselves stay short.

use egui::{vec2, RichText, Ui};

use crate::app::ShellportApp;
use crate::i18n::tr;
use crate::sync::Job;
use crate::ui::layout::{self, Choice};
use crate::ui::{theme, widgets};

use super::settings_server::TRUENAS_KEY;

/// Which dialog is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsDialog {
    SignIn,
    ChangeSyncPassword,
    DeleteAccount,
    AppPasswordOn,
    AppPasswordChange,
    AppPasswordOff,
    ServerSetup,
    ServerUpdate,
    ServerHttps,
    ServerProxy,
    ServerProxyResult,
    ServerLocal,
    ServerPublish,
    ServerRemove,
    Shortcuts,
    UpdateAdvanced,
    ResetSettings,
}

/// What is typed in a dialog (kept between frames).
#[derive(Clone, Default)]
struct Form {
    a: String,
    b: String,
    show: bool,
    error: Option<String>,
}

fn form_id() -> egui::Id {
    egui::Id::unique("settings-dialog-form")
}

fn bullets(ui: &mut Ui, lines: &[String]) {
    for line in lines {
        ui.label(RichText::new(format!("•  {line}")).color(theme::TEXT_DIM).size(13.0));
    }
}

impl ShellportApp {
    /// Opens a dialog of the settings with an empty form.
    pub fn open_settings_dialog(&mut self, kind: SettingsDialog) {
        self.ctx.data_mut(|m| m.insert_temp(form_id(), Form::default()));
        self.settings_dialog = Some(kind);
    }

    /// Draws the open dialog of the settings (over every page).
    pub fn show_settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(kind) = self.settings_dialog else { return };
        let keep = match kind {
            SettingsDialog::SignIn => self.dlg_sign_in(ctx),
            SettingsDialog::ChangeSyncPassword => self.dlg_change_sync_password(ctx),
            SettingsDialog::DeleteAccount => self.dlg_delete_account(ctx),
            SettingsDialog::AppPasswordOn => self.dlg_app_password(ctx, kind),
            SettingsDialog::AppPasswordChange => self.dlg_app_password(ctx, kind),
            SettingsDialog::AppPasswordOff => self.dlg_app_password(ctx, kind),
            SettingsDialog::ServerSetup => self.dlg_server_setup(ctx),
            SettingsDialog::ServerUpdate => self.dlg_server_update(ctx),
            SettingsDialog::ServerHttps => self.dlg_server_https(ctx),
            SettingsDialog::ServerProxy => self.dlg_server_proxy(ctx),
            SettingsDialog::ServerProxyResult => self.dlg_server_proxy_result(ctx),
            SettingsDialog::ServerLocal => self.dlg_server_local(ctx),
            SettingsDialog::ServerPublish => self.dlg_server_publish(ctx),
            SettingsDialog::ServerRemove => self.dlg_server_remove(ctx),
            SettingsDialog::Shortcuts => self.dlg_shortcuts(ctx),
            SettingsDialog::UpdateAdvanced => self.dlg_update_advanced(ctx),
            SettingsDialog::ResetSettings => self.dlg_reset(ctx),
        };
        if !keep {
            self.settings_dialog = None;
        }
    }

    // ----- sync ---------------------------------------------------------------------------

    fn dlg_sign_in(&mut self, ctx: &egui::Context) -> bool {
        // signed in: done
        if self.sync.account.is_some() {
            return false;
        }
        let busy = self.sync.busy;
        let title = if self.sync.register_mode { "Create account" } else { "Sign in" };
        layout::dialog(ctx, "sign-in", title, 440.0, |ui| {
            let mut mode = if self.sync.register_mode { "register" } else { "login" }.to_string();
            layout::segmented(ui, &mut mode, &[("login", "Sign in"), ("register", "Create account")]);
            self.sync.register_mode = mode == "register";
            ui.add_space(6.0);
            widgets::field(ui, "Server address", &mut self.sync.form_server, "https://sync.example.org or http://192.168.1.20:18080");
            let mut show_key = ui.data(|m| m.get_temp::<bool>(egui::Id::unique("form-key-show")).unwrap_or(false));
            widgets::password_field(ui, "Access key (only if your server asks for one)", &mut self.sync.form_key, "optional", &mut show_key);
            ui.data_mut(|m| m.insert_temp(egui::Id::unique("form-key-show"), show_key));
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.sync.form_server.trim().is_empty() && !busy, egui::Button::new(tr("Test connection"))).clicked() {
                    if !self.sync.form_key.trim().is_empty() {
                        crate::sync::set_access_key(&self.sync.form_key);
                    }
                    self.sync.busy = true;
                    self.sync.server_check = None;
                    self.sync.worker.send(Job::TestServer(self.sync.form_server.clone()));
                }
                if let Some(c) = &self.sync.server_check {
                    ui.label(RichText::new(c).color(if c.starts_with("Reached") { theme::OK } else { theme::ERROR }).size(13.0));
                }
            });
            ui.add_space(4.0);
            widgets::field(ui, "Email", &mut self.sync.form_email, "you@example.org");
            let mut show = self.sync.show_pw;
            widgets::password_field(ui, "Password", &mut self.sync.form_password, if self.sync.register_mode { "at least 10 characters" } else { "" }, &mut show);
            if self.sync.register_mode {
                widgets::password_field(ui, "Repeat password", &mut self.sync.form_password2, "", &mut show);
                widgets::field(ui, "Invite code (if the server asks for one)", &mut self.sync.form_invite, "optional");
                widgets::subtle(ui, "The password encrypts your vault. The server cannot reset it: keep it safe.");
            }
            self.sync.show_pw = show;
            if let Some(e) = &self.sync.form_error {
                ui.label(RichText::new(e).color(theme::ERROR));
            }
            let ok = !self.sync.form_server.trim().is_empty()
                && self.sync.form_email.contains('@')
                && if self.sync.register_mode {
                    self.sync.form_password.chars().count() >= 10 && self.sync.form_password == self.sync.form_password2
                } else {
                    !self.sync.form_password.is_empty()
                };
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("Working…")).color(theme::TEXT_DIM));
                });
            }
            match layout::dialog_buttons(ui, title, ok && !busy, false) {
                Choice::Ok => {
                    if !self.sync.form_key.trim().is_empty() {
                        crate::sync::set_access_key(&self.sync.form_key);
                    }
                    self.sync.busy = true;
                    self.sync.form_error = None;
                    self.sync.worker.send(Job::Login {
                        server: self.sync.form_server.clone(),
                        email: self.sync.form_email.trim().to_string(),
                        password: self.sync.form_password.clone(),
                        register: self.sync.register_mode,
                        invite: Some(self.sync.form_invite.clone()),
                    });
                    true
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_change_sync_password(&mut self, ctx: &egui::Context) -> bool {
        let busy = self.sync.busy;
        layout::dialog(ctx, "sync-password", "Change password", 420.0, |ui| {
            let mut s = false;
            widgets::password_field(ui, "Current password", &mut self.sync.pw_current, "", &mut s);
            widgets::password_field(ui, "New password", &mut self.sync.pw_new, "at least 10 characters", &mut s);
            widgets::password_field(ui, "Repeat new password", &mut self.sync.pw_new2, "", &mut s);
            ui.add_space(2.0);
            ui.checkbox(&mut self.sync.revoke_others, tr("Sign out all other devices"));
            widgets::subtle(ui, "Your vault key stays the same; only its wrapping changes. There is no recovery without the password.");
            let ok = self.sync.pw_new.chars().count() >= 10 && self.sync.pw_new == self.sync.pw_new2 && !self.sync.pw_current.is_empty();
            match layout::dialog_buttons(ui, "Change password", ok && !busy, false) {
                Choice::Ok => {
                    self.sync.busy = true;
                    self.sync.worker.send(Job::ChangePassword {
                        current: std::mem::take(&mut self.sync.pw_current),
                        new: std::mem::take(&mut self.sync.pw_new),
                        revoke_others: self.sync.revoke_others,
                    });
                    self.sync.pw_new2.clear();
                    false
                }
                Choice::Cancel => {
                    self.sync.pw_current.clear();
                    self.sync.pw_new.clear();
                    self.sync.pw_new2.clear();
                    false
                }
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_delete_account(&mut self, ctx: &egui::Context) -> bool {
        let busy = self.sync.busy;
        layout::dialog(ctx, "sync-delete", "Delete account", 420.0, |ui| {
            widgets::subtle(ui, "Deletes all synced data on the server. Data on this device stays.");
            ui.add_space(4.0);
            let mut s = false;
            widgets::password_field(ui, "Password", &mut self.sync.delete_pw, "", &mut s);
            match layout::dialog_buttons(ui, "Delete my account", !self.sync.delete_pw.is_empty() && !busy, true) {
                Choice::Ok => {
                    self.sync.busy = true;
                    self.sync.worker.send(Job::DeleteAccount { password: std::mem::take(&mut self.sync.delete_pw) });
                    false
                }
                Choice::Cancel => {
                    self.sync.delete_pw.clear();
                    false
                }
                Choice::Nothing => true,
            }
        })
    }

    // ----- app password ---------------------------------------------------------------------

    fn dlg_app_password(&mut self, ctx: &egui::Context, kind: SettingsDialog) -> bool {
        let mut f: Form = ctx.data(|m| m.get_temp(form_id())).unwrap_or_default();
        let (title, ok_label, danger) = match kind {
            SettingsDialog::AppPasswordOn => ("Turn on app password", "Turn on app password", false),
            SettingsDialog::AppPasswordChange => ("Change app password", "Change password", false),
            _ => ("Turn off app password", "Turn off", true),
        };
        let keep = layout::dialog(ctx, "app-password", title, 420.0, |ui| {
            match kind {
                SettingsDialog::AppPasswordOn => {
                    widgets::subtle(ui, "Your vault is encrypted, but the key lies next to it. An app password locks everything: it is asked for at start and after the idle time, and the key is no longer stored without it.");
                    ui.add_space(4.0);
                    widgets::password_field(ui, "New app password", &mut f.a, "at least 8 characters", &mut f.show);
                    widgets::password_field(ui, "Repeat", &mut f.b, "", &mut f.show);
                }
                SettingsDialog::AppPasswordChange => {
                    widgets::password_field(ui, "Current app password", &mut f.a, "", &mut f.show);
                    widgets::password_field(ui, "New app password", &mut f.b, "at least 8 characters", &mut f.show);
                }
                _ => {
                    widgets::subtle(ui, "Without an app password the key of your vault lies next to it again.");
                    ui.add_space(4.0);
                    widgets::password_field(ui, "Current app password", &mut f.a, "", &mut f.show);
                }
            }
            if let Some(e) = &f.error {
                ui.label(RichText::new(tr_dyn(e)).color(theme::ERROR));
            }
            ui.add_space(2.0);
            widgets::subtle(ui, "There is no way to recover the vault without the app password. Keep it safe; your synced account and server are not affected.");
            let ready = match kind {
                SettingsDialog::AppPasswordOn => f.a == f.b && crate::lock::check_new_password(&f.a).is_ok(),
                SettingsDialog::AppPasswordChange => !f.a.is_empty() && crate::lock::check_new_password(&f.b).is_ok(),
                _ => !f.a.is_empty(),
            };
            match layout::dialog_buttons(ui, ok_label, ready, danger) {
                Choice::Cancel => false,
                Choice::Nothing => true,
                Choice::Ok => match kind {
                    SettingsDialog::AppPasswordOn => match self.vault.local_key() {
                        Some(key) => match crate::lock::enable(&f.a, &key) {
                            Ok(()) => {
                                self.app_password_set = true;
                                // the sign-in file is written again, now under the password
                                if let Some(acc) = self.sync.account.clone() {
                                    let _ = acc.save();
                                }
                                self.toast("App password is on. Shellport asks for it from now on.");
                                false
                            }
                            Err(e) => {
                                f.error = Some(e.to_string());
                                true
                            }
                        },
                        None => {
                            f.error = Some("The vault is not open.".into());
                            true
                        }
                    },
                    SettingsDialog::AppPasswordChange => match crate::lock::change(&f.a, &f.b) {
                        Ok(()) => {
                            self.toast("App password changed.");
                            false
                        }
                        Err(crate::lock::Failure::Wrong) => {
                            f.error = Some("The current app password is wrong.".into());
                            true
                        }
                        Err(crate::lock::Failure::Other(e)) => {
                            f.error = Some(e);
                            true
                        }
                    },
                    _ => match crate::lock::disable(&f.a) {
                        Ok(_) => {
                            self.app_password_set = false;
                            if let Some(acc) = self.sync.account.clone() {
                                let _ = acc.save();
                            }
                            self.toast("App password is off.");
                            false
                        }
                        Err(crate::lock::Failure::Wrong) => {
                            f.error = Some("The current app password is wrong.".into());
                            true
                        }
                        Err(crate::lock::Failure::Other(e)) => {
                            f.error = Some(e);
                            true
                        }
                    },
                },
            }
        });
        ctx.data_mut(|m| m.insert_temp(form_id(), f));
        keep
    }

    // ----- server ---------------------------------------------------------------------------

    fn dlg_server_setup(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        layout::dialog(ctx, "server-setup", "Set up the server automatically", 500.0, |ui| {
            widgets::subtle(
                ui,
                "Pick one of your hosts that has Docker (your NAS, a home server or a rented server). Shellport signs in over SSH, copies the server there, starts it with Docker Compose and fills in the address and invite code on the Sync page. Then you only create your account.",
            );
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "install");
            if self.server_setup.port == 0 {
                self.server_setup.port = crate::server_setup::DEFAULT_PORT;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Port")).color(theme::TEXT_DIM).size(13.0));
                ui.add_enabled(!running, egui::DragValue::new(&mut self.server_setup.port).range(1024..=65535).speed(1));
                ui.label(RichText::new(tr("(any free port; 8080 is often taken on a NAS)")).color(theme::TEXT_FAINT).size(12.0));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("On TrueNAS SCALE the server runs as an app, not through Docker Compose:")).color(theme::TEXT_DIM).size(13.0));
                if ui.link(tr("TrueNAS guide")).clicked() {
                    ui.data_mut(|m| m.insert_temp(egui::Id::unique(TRUENAS_KEY), true));
                }
            });
            match layout::dialog_buttons(ui, "Set up server", self.server_setup.host.is_some() && !running, false) {
                Choice::Ok => {
                    let mode = crate::server_setup::Mode::Install { port: self.server_setup.port };
                    self.run_server_setup(mode);
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_update(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        let Some(server) = self.sync.account.as_ref().map(|a| a.server.clone()) else { return false };
        layout::dialog(ctx, "server-update", "Update server", 480.0, |ui| {
            widgets::subtle(ui, "Signs in to the host the server runs on, copies the newest server version there and rebuilds it with Docker Compose. Accounts, data, invite code and port stay as they are.");
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "update");
            match layout::dialog_buttons(ui, "Update server", self.server_setup.host.is_some() && !running, false) {
                Choice::Ok => {
                    let mode = crate::server_setup::Mode::Update { url: server.clone(), allow_invalid_certs: self.settings.allow_invalid_certs, domain: None };
                    self.run_server_setup(mode);
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_https(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        let Some(server) = self.sync.account.as_ref().map(|a| a.server.clone()) else { return false };
        layout::dialog(ctx, "server-https", "Public address with HTTPS", 500.0, |ui| {
            widgets::subtle(
                ui,
                "To use your server from anywhere: point a domain at the host, open ports 80 and 443, type the domain here. Shellport adds HTTPS with an automatic certificate, closes the plain port to the outside, allows sign-up only with the invite code and moves your account to the domain.",
            );
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "https");
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Domain")).color(theme::TEXT_DIM).size(13.0));
            ui.add(egui::TextEdit::singleline(&mut self.server_setup.domain).hint_text("sync.example.org").desired_width(f32::INFINITY).margin(vec2(10.0, 7.0)));
            let domain = crate::server_setup::valid_domain(&self.server_setup.domain);
            match layout::dialog_buttons(ui, "Switch to HTTPS", self.server_setup.host.is_some() && !running && domain.is_some(), false) {
                Choice::Ok => {
                    let mode = crate::server_setup::Mode::Update { url: server.clone(), allow_invalid_certs: self.settings.allow_invalid_certs, domain };
                    self.run_server_setup(mode);
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_proxy(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        if self.server_setup.proxy_port == 0 {
            self.server_setup.proxy_port = crate::server_setup::random_port();
        }
        layout::dialog(ctx, "server-proxy", "Behind your own web server", 520.0, |ui| {
            widgets::subtle(
                ui,
                "If the host already serves websites, let your own web server (nginx, Apache, Caddy) pass requests on. Shellport then listens only on this host, on a high port nobody can reach from outside, and answers only requests that carry a secret access key, which only your Shellport apps have. Everything else gets nothing.",
            );
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "proxy");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Port on the host")).color(theme::TEXT_DIM).size(13.0));
                ui.add_enabled(!running, egui::DragValue::new(&mut self.server_setup.proxy_port).range(1024..=65535).speed(1));
                if ui.add_enabled(!running, egui::Button::new(tr("Random"))).clicked() {
                    self.server_setup.proxy_port = crate::server_setup::random_port();
                }
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(theme::CARD).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(tr("This is what happens")).family(theme::bold()));
                let port = self.server_setup.proxy_port;
                bullets(
                    ui,
                    &[
                        tr("Shellport signs in to the host over SSH.").to_string(),
                        crate::trf!("The server is restarted so that it only listens on 127.0.0.1:{port} of the host. Nobody from outside can reach that port any more.", port = port),
                        tr("A long secret access key is created. The server answers every request without it with an empty 404 page.").to_string(),
                        tr("This device gets the key by itself. Other devices need it typed in once when they sign in.").to_string(),
                        tr("Your accounts and synced data stay as they are.").to_string(),
                        tr("Until your web server passes requests on (you get ready lines for nginx, Apache and Caddy), the server is not reachable from other devices, and sync from here stops working until you enter the new address.").to_string(),
                    ],
                );
            });
            match layout::dialog_buttons(ui, "Yes, put it behind my web server", self.server_setup.host.is_some() && !running, false) {
                Choice::Ok => {
                    let mode = crate::server_setup::Mode::Proxy { port: self.server_setup.proxy_port };
                    self.run_server_setup(mode);
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_proxy_result(&mut self, ctx: &egui::Context) -> bool {
        let server = self.sync.account.as_ref().map(|a| a.server.clone()).unwrap_or_default();
        layout::dialog(ctx, "server-proxy-result", "Your web server settings", 560.0, |ui| {
            egui::ScrollArea::vertical().max_height(480.0).auto_shrink([false, true]).show(ui, |ui| {
                self.proxy_result(ui, &server);
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| !widgets::secondary(ui, "Close").clicked()).inner
        })
    }

    fn dlg_server_local(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        if self.server_setup.port == 0 {
            self.server_setup.port = crate::server_setup::DEFAULT_PORT;
        }
        layout::dialog(ctx, "server-local", "Back to my own network", 520.0, |ui| {
            widgets::subtle(ui, "Undo \"behind my web server\": the server listens on the host's normal address again (for example http://192.168.1.20:18080), no access key is asked for and no web server is needed. Accounts and synced data stay.");
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "local");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Port")).color(theme::TEXT_DIM).size(13.0));
                ui.add_enabled(!running, egui::DragValue::new(&mut self.server_setup.port).range(1024..=65535).speed(1));
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(theme::CARD).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(tr("This is what happens")).family(theme::bold()));
                let port = self.server_setup.port;
                bullets(
                    ui,
                    &[
                        crate::trf!("The server is restarted and listens on port {port} of the host for every device in your network.", port = port),
                        tr("The access key is switched off; requests no longer need it.").to_string(),
                        tr("Your accounts and synced data stay. This device uses the plain address from now on.").to_string(),
                        tr("Other devices that used the web server's address must be given the plain address (Settings → Sync). Remove the entry from your web server if you do not need it any more.").to_string(),
                        tr("Do not open this port to the internet: without the key and HTTPS it is only meant for your own network.").to_string(),
                    ],
                );
            });
            match layout::dialog_buttons(ui, "Yes, switch back", self.server_setup.host.is_some() && !running, false) {
                Choice::Ok => {
                    let mode = crate::server_setup::Mode::Local { port: self.server_setup.port };
                    self.run_server_setup(mode);
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_publish(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        layout::dialog(ctx, "server-publish", "Updates for your devices", 480.0, |ui| {
            widgets::subtle(
                ui,
                &format!("Puts this Shellport ({}) on your server, so every device signed in to it finds it as an update. Choose the host the server runs on.", crate::update::CURRENT_VERSION),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "publish");
            match layout::dialog_buttons(ui, &crate::trf!("Publish {va}", va = crate::update::CURRENT_VERSION), self.server_setup.host.is_some() && !running, false) {
                Choice::Ok => {
                    self.run_publish();
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_server_remove(&mut self, ctx: &egui::Context) -> bool {
        let running = self.server_setup.running;
        layout::dialog(ctx, "server-remove", "Remove the server", 500.0, |ui| {
            widgets::subtle(
                ui,
                "Takes the Shellport server off the host again and deletes everything of it: the running server, all accounts and everything synced to it, its settings and its files. This cannot be undone. Your hosts, keys and snippets stay on your devices; Shellport on them just has no server any more.",
            );
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Runs on")).color(theme::TEXT_DIM).size(13.0));
            self.setup_host_combo(ui, running, "remove");
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.server_setup.remove_confirm).hint_text(tr("type DELETE to confirm")).desired_width(240.0).margin(vec2(10.0, 7.0)));
            let ready = self.server_setup.host.is_some() && !running && self.server_setup.remove_confirm.trim() == "DELETE";
            match layout::dialog_buttons(ui, "Delete the server from the host", ready, true) {
                Choice::Ok => {
                    self.run_server_setup(crate::server_setup::Mode::Remove);
                    false
                }
                Choice::Cancel => {
                    self.server_setup.remove_confirm.clear();
                    false
                }
                Choice::Nothing => true,
            }
        })
    }

    // ----- others ---------------------------------------------------------------------------

    fn dlg_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        layout::dialog(ctx, "shortcuts", "All shortcuts", 620.0, |ui| {
            egui::ScrollArea::vertical().max_height(520.0).auto_shrink([false, true]).show(ui, |ui| {
                self.settings_shortcuts(ui);
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| !widgets::secondary(ui, "Close").clicked()).inner
        })
    }

    fn dlg_update_advanced(&mut self, ctx: &egui::Context) -> bool {
        layout::dialog(ctx, "update-advanced", "Update server and signature", 500.0, |ui| {
            widgets::subtle(ui, "Only if you run your own update server or sign your releases.");
            ui.add_space(4.0);
            widgets::field(ui, "Update server", &mut self.settings.update_server, "empty = your sync server");
            widgets::field(ui, "Release signing key (optional)", &mut self.settings.update_public_key, "base64 public key; when set, only signed updates install");
            widgets::subtle(ui, "To put a new version on your server for your devices, use Server > Updates for your devices.");
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| !widgets::primary(ui, "Done").clicked()).inner
        })
    }

    fn dlg_reset(&mut self, ctx: &egui::Context) -> bool {
        layout::dialog(ctx, "reset", "Reset settings", 460.0, |ui| {
            widgets::subtle(
                ui,
                "Puts every setting back to how it was at the first start. Your hosts, keys and account stay, and so do favourites, Wake-on-LAN addresses, tmux hosts, the device name and the server address.",
            );
            match layout::dialog_buttons(ui, "Yes, reset", true, true) {
                Choice::Ok => {
                    let keep = self.settings.clone();
                    let mut fresh = crate::settings::Settings::default();
                    fresh.sync_server = keep.sync_server;
                    fresh.device_name = keep.device_name;
                    fresh.favorite_hosts = keep.favorite_hosts;
                    fresh.wol_macs = keep.wol_macs;
                    fresh.tmux_hosts = keep.tmux_hosts;
                    fresh.agent_hosts = keep.agent_hosts;
                    fresh.agent_levels = keep.agent_levels;
                    self.settings = fresh;
                    crate::lang::set(&self.settings.language);
                    crate::ui::theme::install_fonts(ui.ctx(), &self.settings.terminal_font);
                    self.toast("Settings are back to their defaults.");
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }
}

/// A message that may have a German text (the rest stays as it is).
fn tr_dyn(s: &str) -> &str {
    crate::lang::tr(s)
}
