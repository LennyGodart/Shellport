//! Settings > Sync: the account, what is synced, the devices. The server itself has its own page,
//! and forms open in dialogs (see settings_dialogs.rs).

use egui::{RichText, Ui};

use crate::app::ShellportApp;
use crate::sync::Job;
use crate::ui::icons::Icon;
use crate::ui::{layout, theme, widgets};

use super::settings_dialogs::SettingsDialog;

impl ShellportApp {
    /// Settings > Sync.
    pub(super) fn settings_sync(&mut self, ui: &mut Ui) {
        match self.sync.account.clone() {
            Some(acc) => self.sync_signed_in(ui, &acc),
            None => self.sync_signed_out(ui),
        }
    }

    fn sync_signed_in(&mut self, ui: &mut Ui, acc: &crate::sync::Account) {
        let busy = self.sync.busy;
        let (state, color) = if self.sync.last_error.is_some() {
            ("Sync failed", theme::ERROR)
        } else if self.sync.in_flight {
            ("Syncing…", theme::WARN)
        } else {
            ("Signed in", theme::OK)
        };
        layout::hero(ui, Icon::Cloud, theme::ACCENT, "Sync", &format!("{} · {}", acc.email, acc.server), Some((state, color)));
        ui.add_space(14.0);

        // what is synced, and when
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Status", "");
            let line = match (&self.sync.last_error, self.sync.in_flight) {
                (_, true) => crate::lang::tr("Syncing…").to_string(),
                (Some(e), _) => crate::trf!("Last sync failed: {e}", e = e),
                (None, _) => crate::trf!("Last sync: {va}", va = widgets::time_ago(self.sync.last_ok.unwrap_or(0))),
            };
            ui.label(RichText::new(line).color(if self.sync.last_error.is_some() { theme::ERROR } else { theme::TEXT_DIM }));
            ui.label(RichText::new(crate::trf!("{va} local change(s) waiting", va = self.vault.dirty_count())).color(theme::TEXT_DIM).size(13.0));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if widgets::primary(ui, "Sync now").clicked() {
                    self.request_sync();
                }
                if widgets::secondary(ui, "Refresh devices").clicked() {
                    self.sync.busy = true;
                    self.sync.worker.send(Job::AccountInfo);
                }
                if busy {
                    ui.spinner();
                }
            });
            ui.add_space(12.0);
            layout::row_toggle(ui, "Sync automatically", "Push changes right away and receive other devices' changes live", &mut self.settings.auto_sync);
            let before = self.settings.sync_secrets;
            layout::row_toggle(
                ui,
                "Sync keys, identities and passwords",
                "Everything is encrypted on this device before upload; the server never sees it.",
                &mut self.settings.sync_secrets,
            );
            if before != self.settings.sync_secrets && self.settings.sync_secrets {
                // upload what was held back so far
                self.vault.reset_sync_state();
                self.request_sync();
            }
            if self.settings.feature_plugins {
                let before = self.settings.sync_plugins;
                layout::row_toggle(
                    ui,
                    "Sync plugins",
                    "Your plugins are the same on all your devices, in their newest version. You allow a plugin on every device yourself. Programs on the PC that a plugin starts do not come along.",
                    &mut self.settings.sync_plugins,
                );
                if before != self.settings.sync_plugins && self.settings.sync_plugins {
                    // what came by while this was off is fetched again
                    let places = crate::plugins::sync::Places::here();
                    let mut state = crate::plugins::sync::State::load(&places, &acc.user_id);
                    state.pulled = false;
                    state.save(&places);
                    self.request_sync();
                }
            }
        });
        ui.add_space(14.0);

        // the devices
        if let Some(info) = self.sync.info.clone() {
            layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                layout::card_title(ui, "Your devices", &crate::trf!("{va} items stored on the server", va = info.item_count));
                for d in info.devices {
                    let name = if d.current { crate::trf!("{va}  (this device)", va = d.name) } else { d.name.clone() };
                    let seen = crate::trf!("last seen {va}", va = widgets::time_ago(d.last_seen));
                    layout::row_with(ui, &name, &seen, |ui| {
                        if !d.current && widgets::secondary(ui, "Sign out device").clicked() {
                            self.sync.busy = true;
                            self.sync.worker.send(Job::RevokeDevice(d.id.clone()));
                        }
                    });
                }
            });
            ui.add_space(14.0);
        }

        // the server behind the account: its own page
        self.refresh_server_info(&acc.server);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Server", &acc.server);
            let (text, color) = match &self.server_setup.info {
                None => ("Asking the server…".to_string(), theme::TEXT_DIM),
                Some(Err(e)) => (crate::trf!("The server does not answer right now: {e}", e = e), theme::ERROR),
                Some(Ok(i)) if crate::server_setup::is_current(i) => (crate::trf!("{va} · version {vb} · up to date", va = i.name, vb = i.version), theme::OK),
                Some(Ok(i)) => (crate::trf!("{va} · version {vb} · an update is available", va = i.name, vb = i.version), theme::WARN),
            };
            ui.label(RichText::new(text).color(color));
            ui.add_space(8.0);
            if widgets::secondary(ui, "Server settings…").clicked() {
                self.open_settings_tab(11);
            }
        });
        ui.add_space(14.0);

        // the account itself
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Account", "");
            if layout::row_action(ui, "Password", "Change the password of your sync account.", "Change…") {
                self.open_settings_dialog(SettingsDialog::ChangeSyncPassword);
            }
            if layout::row_action(ui, "Sign out", "Stops syncing on this device. Your data stays here.", "Sign out") {
                self.sync.busy = true;
                self.sync.worker.send(Job::Logout);
            }
            if layout::row_action_danger(ui, "Delete account", "Deletes all synced data on the server. Data on this device stays.", "Delete…") {
                self.open_settings_dialog(SettingsDialog::DeleteAccount);
            }
        });
    }

    fn sync_signed_out(&mut self, ui: &mut Ui) {
        layout::hero(
            ui,
            Icon::Cloud,
            theme::ACCENT,
            "Sync",
            "Keeps your hosts, groups, keys, tunnels, snippets, known hosts and plugins the same on all your devices, through a server of your own. Everything is encrypted on your device first. Optional.",
            Some(("Not signed in", theme::TEXT_DIM)),
        );
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Account", "");
            if layout::row_action(ui, "Sign in", "With an account on your server.", "Sign in…") {
                self.sync.register_mode = false;
                self.open_settings_dialog(SettingsDialog::SignIn);
            }
            if layout::row_action(ui, "Create account", "A new account on your server. You need its address, and an invite code if it asks for one.", "Create account…") {
                self.sync.register_mode = true;
                self.open_settings_dialog(SettingsDialog::SignIn);
            }
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "No server yet?", "");
            if layout::row_action(ui, "Set up a server", "A server of your own is a small program on a NAS or a rented server. Shellport can set it up for you over SSH.", "Set up…") {
                self.open_settings_tab(11);
            }
        });
    }
}
