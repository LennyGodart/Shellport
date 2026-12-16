//! Settings > Security: the app password and locking, certificates, backup. Forms open in
//! dialogs (see settings_dialogs.rs).

use egui::{RichText, Ui};

use crate::app::ShellportApp;
use crate::ui::icons::Icon;
use crate::ui::{layout, theme, widgets};

use super::settings_dialogs::SettingsDialog;

impl ShellportApp {
    /// Settings > Security.
    pub(super) fn settings_security(&mut self, ui: &mut Ui) {
        let set = self.app_password_set;
        layout::hero(
            ui,
            Icon::Shield,
            theme::ACCENT,
            "Security",
            "How Shellport protects what is stored on this computer. Your vault is always encrypted; an app password also keeps its key out of reach.",
            Some(if set { ("App password on", theme::OK) } else { ("No app password", theme::WARN) }),
        );
        ui.add_space(14.0);

        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "App password",
                if set {
                    "On. Your hosts, keys and passwords are encrypted with a key that exists only inside your app password: without it nothing on this computer can be read."
                } else {
                    "Off. Your vault is encrypted, but the key lies next to it. An app password locks everything: it is asked for at start and after the idle time, and the key is no longer stored without it."
                },
            );
            if set {
                if layout::row_action(ui, "Change the app password", "", "Change…") {
                    self.open_settings_dialog(SettingsDialog::AppPasswordChange);
                }
                if layout::row_action(ui, "Lock now", "Asks for the password again right away.", "Lock") {
                    self.lock_now();
                }
                if layout::row_action_danger(ui, "Turn off the app password", "", "Turn off…") {
                    self.open_settings_dialog(SettingsDialog::AppPasswordOff);
                }
            } else if layout::row_action(ui, "Protect with an app password", "", "Turn on…") {
                self.open_settings_dialog(SettingsDialog::AppPasswordOn);
            }
        });

        if set {
            ui.add_space(14.0);
            self.security_locking_card(ui);
        }
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "Connections and secrets",
                "SSH host keys are checked against Known Hosts: a changed key stops the connection and shows both fingerprints. Everything synced to your server is encrypted on this device first; the server never sees keys, passwords or host names.",
            );
            layout::row_toggle(
                ui,
                "Allow self-signed certificates",
                "Only for a server inside your own network that has no public certificate. Anyone on the network path could read and change what is sent, so keep this off for a server on the internet.",
                &mut self.settings.allow_invalid_certs,
            );
            if self.settings.allow_invalid_certs {
                ui.label(RichText::new(crate::lang::tr("Warning: connections to your server are not verified while this is on.")).color(theme::WARN).size(13.5));
            }
        });
        ui.add_space(14.0);
        self.settings_backup(ui);
    }

    /// When the app locks and how it is opened again (only with an app password).
    fn security_locking_card(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Locking", "");
            layout::row_with(ui, "Lock after", "The password is asked for again after this much time without use.", |ui| {
                egui::ComboBox::from_id_salt("auto-lock")
                    .selected_text(if self.settings.auto_lock_minutes == 0 { crate::lang::tr("never").to_string() } else { crate::trf!("{va} minutes without use", va = self.settings.auto_lock_minutes) })
                    .show_ui(ui, |ui| {
                        for m in [0u32, 1, 5, 10, 15, 30, 60] {
                            let label = if m == 0 { crate::lang::tr("never").to_string() } else { crate::trf!("{va} minutes without use", va = m) };
                            ui.selectable_value(&mut self.settings.auto_lock_minutes, m, label);
                        }
                    });
            });
            // not every start: only after the PC was restarted
            let before_mode = self.settings.unlock_mode.clone();
            layout::row_with(ui, "Ask for the password", "", |ui| {
                let shown = if self.settings.unlock_mode == "restart" { "only after the PC was restarted" } else { "every time Shellport starts" };
                egui::ComboBox::from_id_salt("unlock-mode").selected_text(crate::lang::tr(shown)).width(230.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.settings.unlock_mode, "always".to_string(), crate::lang::tr("every time Shellport starts"));
                    ui.selectable_value(&mut self.settings.unlock_mode, "restart".to_string(), crate::lang::tr("only after the PC was restarted"));
                });
            });
            if before_mode != self.settings.unlock_mode && self.settings.unlock_mode == "always" {
                crate::lock::forget_session();
            }
            if self.settings.unlock_mode == "restart" {
                widgets::subtle(ui, "Shellport opens without asking until you restart the PC (a shutdown with Windows fast startup does not count as a restart). \"Lock now\" and the idle lock still ask. Anyone who can use your PC while you are signed in can open Shellport then.");
                ui.add_space(6.0);
            }
            // fingerprint, face or PIN of Windows
            if crate::hello::available() {
                let mut on = crate::lock::hello_enabled();
                if layout::row_toggle(ui, "Unlock with Windows Hello", "Fingerprint, face or PIN of this PC instead of typing the password. Windows confirms it; the key stays protected for your Windows user.", &mut on) {
                    if on {
                        match self.vault.local_key() {
                            Some(key) => {
                                if let Err(e) = crate::lock::enable_hello(&key) {
                                    self.toast_err(&format!("Windows Hello could not be switched on: {e}"));
                                }
                            }
                            None => self.toast_err("The vault is not open."),
                        }
                    } else {
                        crate::lock::disable_hello();
                    }
                }
            } else if cfg!(windows) {
                widgets::subtle(ui, "Windows Hello is not set up on this PC (Windows Settings → Accounts → Sign-in options).");
            }
        });
    }
}
