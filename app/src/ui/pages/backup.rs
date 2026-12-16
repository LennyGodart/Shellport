//! Settings → Backup: everything in one encrypted file (see `crate::backup`),
//! and importing such a file again, merged or replacing the vault.
//!
//! Argon2id takes a moment, so encrypting and decrypting run on a thread;
//! `poll_backup` picks the result up every frame.

use std::path::{Path, PathBuf};
use crate::i18n::tr;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use egui::{Color32, RichText, Ui};
use zeroize::{Zeroize, Zeroizing};

use crate::app::ShellportApp;
use crate::backup::{self, ExportPayload};
use crate::store::ImportMode;
use crate::ui::{anim, theme, widgets};

/// Largest file the import reads (exports are a few hundred KB at most).
const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;

pub enum BackupDialog {
    Export { summary: String },
    Import { path: PathBuf, bytes: Vec<u8> },
}

enum BackupDone {
    Exported { path: PathBuf, summary: String },
    Decrypted(Result<ExportPayload, String>),
    Failed(String),
}

#[derive(Default)]
pub struct BackupUi {
    dialog: Option<BackupDialog>,
    password: String,
    password2: String,
    show_pw: bool,
    mode: ImportMode,
    confirm_replace: bool,
    error: Option<String>,
    pub busy: bool,
    rx: Option<Receiver<BackupDone>>,
}

impl BackupUi {
    fn open(&mut self, dialog: BackupDialog) {
        self.close();
        self.dialog = Some(dialog);
    }

    fn close(&mut self) {
        self.password.zeroize();
        self.password2.zeroize();
        *self = BackupUi::default();
    }
}

fn error_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::ERROR).size(13.5));
}

/// A password row that stays inside the window: the shared widget leaves a
/// little too little room for its button, which would widen the window and
/// make the next row wider than this one.
fn password_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, show: &mut bool) -> egui::Response {
    let width = ui.available_width() - 60.0;
    ui.scope(|ui| {
        ui.set_max_width(width);
        widgets::password_field(ui, label, value, hint, show)
    })
    .inner
}

fn accent_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::WHITE)).fill(theme::ACCENT)
}

impl ShellportApp {
    /// The card on the settings page.
    pub(crate) fn settings_backup(&mut self, ui: &mut Ui) {
        crate::ui::layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_title(ui, tr("Backup"));
            widgets::subtle(
                ui,
                tr("Save all hosts, groups, keys, identities, passwords, tunnels, snippets and known hosts in one file, encrypted with a password you choose. Import it again on this or any other device."),
            );
            ui.add_space(4.0);
            let usable = !self.vault.ephemeral && !self.is_demo() && !self.backup.busy;
            ui.horizontal(|ui| {
                if ui.add_enabled(usable, egui::Button::new(tr("Export to file…"))).clicked() {
                    let summary = backup::describe(&self.vault.export_items());
                    self.backup.open(BackupDialog::Export { summary });
                }
                if ui.add_enabled(usable, egui::Button::new(tr("Import from file…"))).clicked() {
                    self.pick_import_file();
                }
            });
            if self.vault_error.is_some() {
                widgets::subtle(ui, tr("Not available: the vault of this device could not be opened."));
            }
        });
    }

    fn pick_import_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("Choose a Shellport export file"))
            .add_filter(tr("Shellport export"), &[backup::EXTENSION])
            .add_filter(tr("All files"), &["*"])
            .pick_file()
        else {
            return;
        };
        let too_big = std::fs::metadata(&path).map(|m| m.len() > MAX_IMPORT_BYTES).unwrap_or(false);
        if too_big {
            self.toast_err(tr("This file is far too big for a Shellport export."));
            return;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.toast_err(&crate::trf!("Cannot read the file: {e}", e = e));
                return;
            }
        };
        if let Err(e) = backup::read_envelope(&bytes) {
            self.toast_err(&e.to_string());
            return;
        }
        self.backup.open(BackupDialog::Import { path, bytes });
    }

    /// The export / import window, drawn over every page.
    pub(crate) fn show_backup(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.backup.dialog.take() else { return };
        let mut keep = true;
        let frame = egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(20));
        let resp = anim::modal(ctx, egui::Id::unique("backup-modal")).frame(frame).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            keep = match &dialog {
                BackupDialog::Export { summary } => self.export_dialog(ui, summary),
                BackupDialog::Import { path, bytes } => self.import_dialog(ui, path, bytes),
            };
        });
        if resp.should_close() && !self.backup.busy {
            keep = false;
        }
        if keep {
            self.backup.dialog = Some(dialog);
        } else {
            self.backup.close();
        }
    }

    fn export_dialog(&mut self, ui: &mut Ui, summary: &str) -> bool {
        let mut keep = true;
        let busy = self.backup.busy;
        ui.label(RichText::new(tr("Export to an encrypted file")).family(theme::bold()).size(19.0));
        ui.label(RichText::new(crate::trf!("Contains {summary}.", summary = summary)).color(theme::TEXT_DIM));
        ui.add_space(4.0);
        let mut show = self.backup.show_pw;
        password_row(ui, tr("Export password"), &mut self.backup.password, tr("at least 8 characters"), &mut show);
        let r = password_row(ui, tr("Repeat password"), &mut self.backup.password2, "", &mut show);
        self.backup.show_pw = show;
        let long = self.backup.password.chars().count() >= backup::MIN_PASSWORD_LEN;
        let same = self.backup.password == self.backup.password2;
        if !self.backup.password2.is_empty() && !same {
            error_label(ui, tr("The passwords differ."));
        }
        widgets::subtle(
            ui,
            tr("The file holds your passwords and private keys, readable only with this password. Nobody can recover it – not even you – so keep it safe."),
        );
        if let Some(e) = &self.backup.error {
            error_label(ui, e);
        }
        ui.add_space(8.0);
        let ready = long && same && !busy;
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, accent_button(tr("Choose file and export…"))).clicked() || (ready && enter) {
                self.start_export();
            }
            if ui.add_enabled(!busy, egui::Button::new(tr("Cancel"))).clicked() {
                keep = false;
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new(tr("Encrypting…")).color(theme::TEXT_DIM));
            }
        });
        keep
    }

    fn start_export(&mut self) {
        let Some(mut path) = rfd::FileDialog::new()
            .set_title(tr("Save the encrypted export"))
            .set_file_name(backup::default_file_name())
            .add_filter(tr("Shellport export"), &[backup::EXTENSION])
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension(backup::EXTENSION);
        }
        let items = self.vault.export_items();
        let summary = backup::describe(&items);
        let password = Zeroizing::new(self.backup.password.clone());
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = backup::encrypt_export(items, &password)
                .and_then(|bytes| backup::write_file(&path, &bytes).map_err(anyhow::Error::from));
            let done = match res {
                Ok(()) => BackupDone::Exported { path, summary },
                Err(e) => BackupDone::Failed(crate::trf!("Export failed: {e}", e = e)),
            };
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        self.backup.busy = true;
        self.backup.error = None;
        self.backup.rx = Some(rx);
    }

    fn import_dialog(&mut self, ui: &mut Ui, path: &Path, bytes: &[u8]) -> bool {
        let mut keep = true;
        let busy = self.backup.busy;
        ui.label(RichText::new(tr("Import from a file")).family(theme::bold()).size(19.0));
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        ui.label(RichText::new(name).color(theme::TEXT_DIM));
        ui.add_space(4.0);
        let mut show = self.backup.show_pw;
        let r = password_row(ui, tr("Export password"), &mut self.backup.password, tr("the password chosen when exporting"), &mut show);
        self.backup.show_pw = show;
        ui.add_space(4.0);
        ui.add_enabled_ui(!busy, |ui| {
            ui.radio_value(&mut self.backup.mode, ImportMode::Merge, tr("Merge (recommended)"));
            widgets::subtle(ui, tr("Adds new entries and updates entries that exist in both. Nothing is deleted."));
            ui.radio_value(&mut self.backup.mode, ImportMode::Replace, tr("Replace everything"));
            widgets::subtle(ui, tr("Afterwards this device holds exactly what is in the file; everything else is deleted."));
            if self.backup.mode == ImportMode::Replace {
                if self.sync.account.is_some() {
                    error_label(ui, tr("Sync is on: deleted entries are removed from all your devices as well."));
                }
                ui.checkbox(&mut self.backup.confirm_replace, tr("I understand that entries not in the file will be deleted"));
            }
        });
        if let Some(e) = &self.backup.error {
            error_label(ui, e);
        }
        ui.add_space(8.0);
        let ready = !self.backup.password.is_empty()
            && (self.backup.mode == ImportMode::Merge || self.backup.confirm_replace)
            && !busy;
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, accent_button(tr("Import"))).clicked() || (ready && enter) {
                self.start_import(bytes);
            }
            if ui.add_enabled(!busy, egui::Button::new(tr("Cancel"))).clicked() {
                keep = false;
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new(tr("Decrypting…")).color(theme::TEXT_DIM));
            }
        });
        keep
    }

    fn start_import(&mut self, bytes: &[u8]) {
        let bytes = bytes.to_vec();
        let password = Zeroizing::new(self.backup.password.clone());
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = backup::decrypt_export(&bytes, &password).map_err(|e| e.to_string());
            let _ = tx.send(BackupDone::Decrypted(res));
            ctx.request_repaint();
        });
        self.backup.busy = true;
        self.backup.error = None;
        self.backup.rx = Some(rx);
    }

    /// Screenshot mode: shows the export or import window with sample input.
    pub(crate) fn demo_backup(&mut self, import: bool) {
        let dialog = if import {
            BackupDialog::Import { path: PathBuf::from(backup::default_file_name()), bytes: Vec::new() }
        } else {
            BackupDialog::Export { summary: backup::describe(&self.vault.export_items()) }
        };
        self.backup.open(dialog);
        self.backup.password = tr("correct horse").into();
        if import {
            self.backup.mode = ImportMode::Replace;
        } else {
            self.backup.password2 = tr("correct horse").into();
        }
    }

    /// Picks up a finished export or import.
    pub(crate) fn poll_backup(&mut self) {
        let Some(rx) = self.backup.rx.as_ref() else { return };
        let done = match rx.try_recv() {
            Ok(d) => d,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => BackupDone::Failed(tr("The operation stopped unexpectedly.").into()),
        };
        self.backup.rx = None;
        self.backup.busy = false;
        match done {
            BackupDone::Exported { path, summary } => {
                self.backup.close();
                self.toast(&crate::trf!("Exported {summary} to {va}", summary = summary, va = path.display()));
            }
            BackupDone::Failed(e) => self.backup.error = Some(e),
            BackupDone::Decrypted(Err(e)) => {
                self.backup.password.zeroize();
                self.backup.error = Some(e);
            }
            BackupDone::Decrypted(Ok(payload)) => {
                let mode = self.backup.mode;
                let summary = backup::describe(&payload.items);
                let report = self.vault.import_items(payload.items, mode);
                crate::paths::log(&format!(
                    "imported backup made by Shellport {} on {} ({mode:?}): {}",
                    payload.app_version,
                    widgets::datetime(payload.created_at),
                    report.describe()
                ));
                self.backup.close();
                if let Some(g) = self.open_group.clone() {
                    if self.vault.group(&g).is_none() {
                        self.open_group = None;
                    }
                }
                self.save_all();
                self.request_sync();
                self.toast(&crate::trf!("Imported {summary} ({va})", summary = summary, va = report.describe()));
            }
        }
    }
}
