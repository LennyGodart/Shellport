//! Keychain: SSH keys (generate, import, certificates) and identities.

use crate::lock::LockExt;
use crate::i18n::tr;
use std::sync::{Arc, Mutex};

use egui::{vec2, RichText, Ui};

use crate::app::{Dialog, Editor, ShellportApp};
use crate::keys::KeyKind;
use crate::model::*;
use crate::ui::icons::{self, Icon};
use crate::ui::{theme, widgets};

impl ShellportApp {
    pub fn page_keychain(&mut self, ui: &mut Ui) {
        self.page_toolbar(ui, tr("Search keys and identities..."), |app, ui| {
            let (main, arrow) = widgets::split_button(ui, Icon::Plus, tr("New key"));
            if main.clicked() {
                app.editor = Some(Editor::GenerateKey { label: String::new(), kind: KeyKind::Ed25519, passphrase: String::new(), job: None, error: None });
            }
            let popup = ui.make_persistent_id("key-menu");
            egui::Popup::from_toggle_button_response(&arrow).id(popup).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                ui.set_min_width(220.0);
                if ui.button(tr("Generate key")).clicked() {
                    app.editor = Some(Editor::GenerateKey { label: String::new(), kind: KeyKind::Ed25519, passphrase: String::new(), job: None, error: None });
                }
                if ui.button(tr("Import key from file…")).clicked() {
                    app.import_key_file();
                }
                if ui.button(tr("Paste key")).clicked() {
                    app.editor = Some(Editor::Key { id: None, draft: SshKey::default(), show_pw: false, error: None });
                }
            });
            if widgets::tool_button(ui, Icon::User, tr("Identity")).clicked() {
                app.editor = Some(Editor::Identity { id: None, draft: Identity::default(), show_pw: false });
            }
            if widgets::tool_button(ui, Icon::File, tr("Import")).clicked() {
                app.import_key_file();
            }
        });
        let q = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 30, right: 30, top: 10, bottom: 24 }).show(ui, |ui| {
                let width = ui.available_width();
                let cols = (((width + 15.0) / 385.0).floor() as usize).max(1);
                let w = (width - 15.0 * (cols as f32 - 1.0)) / cols as f32;
                let keys: Vec<(Id, SshKey)> = self.vault.keys().into_iter().filter(|(_, k)| q.is_empty() || k.label.to_lowercase().contains(&q)).collect();
                widgets::section_title(ui, tr("Keys"));
                if keys.is_empty() {
                    widgets::subtle(ui, tr("No keys yet. Generate one or import an existing private key."));
                }
                for row in keys.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 15.0;
                        for (id, k) in row {
                            let title = if k.label.is_empty() { k.key_type.clone() } else { k.label.clone() };
                            let r = widgets::card(ui, w, theme::GROUP_TILE, Icon::Key, &title, &k.key_type, None);
                            if r.clicked() {
                                self.editor = Some(Editor::Key { id: Some(id.clone()), draft: k.clone(), show_pw: false, error: None });
                            }
                            let (id2, k2) = (id.clone(), k.clone());
                            r.context_menu(|ui| {
                                if ui.button(tr("Copy public key")).clicked() {
                                    ui.ctx().copy_text(k2.public_key.clone());
                                    ui.close();
                                }
                                if ui.button(tr("Install on a host…")).clicked() {
                                    self.dialog = Some(Dialog::InstallPublicKey { key_id: id2.clone(), host_id: None });
                                    ui.close();
                                }
                                if ui.button(tr("Delete")).clicked() {
                                    self.dialog = Some(Dialog::ConfirmDelete { id: id2.clone(), what: crate::trf!("key \"{va}\"", va = k2.label) });
                                    ui.close();
                                }
                            });
                        }
                    });
                    ui.add_space(11.0);
                }
                ui.add_space(20.0);
                widgets::section_title(ui, tr("Identities"));
                let idents: Vec<(Id, Identity)> = self
                    .vault
                    .identities()
                    .into_iter()
                    .filter(|(_, i)| q.is_empty() || i.display_label().to_lowercase().contains(&q))
                    .collect();
                if idents.is_empty() {
                    widgets::subtle(ui, tr("Identities bundle a username with a password and/or key, reusable across hosts."));
                }
                for row in idents.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 15.0;
                        for (id, i) in row {
                            // "Auth password", "Auth key"...
                            let sub = crate::trf!("Auth {va}", va = i.auth_summary());
                            let r = widgets::card(ui, w, theme::GROUP_TILE, Icon::User, i.display_label(), &sub, None);
                            if r.clicked() {
                                self.editor = Some(Editor::Identity { id: Some(id.clone()), draft: i.clone(), show_pw: false });
                            }
                        }
                    });
                    ui.add_space(11.0);
                }
            });
        });
    }

    fn import_key_file(&mut self) {
        let start = dirs::home_dir().map(|h| h.join(".ssh"));
        let mut dlg = rfd::FileDialog::new().set_title(tr("Choose a private key"));
        if let Some(s) = start {
            dlg = dlg.set_directory(s);
        }
        if let Some(path) = dlg.pick_file() {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let label = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let draft = SshKey { label, private_key: text, ..Default::default() };
                    let (draft, error) = match crate::keys::complete(draft.clone()) {
                        Ok(k) => (k, None),
                        Err(e) => (draft, Some(e.to_string())),
                    };
                    self.editor = Some(Editor::Key { id: None, draft, show_pw: false, error });
                }
                Err(e) => self.toast_err(&crate::trf!("Cannot read the file: {e}", e = e)),
            }
        }
    }

    pub fn key_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Key { id, draft, show_pw, error }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut show = *show_pw;
        let mut err = error.clone();
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let mut install = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Edit key") } else { tr("Add key") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Label"), &mut d.label, tr("My laptop key"));
        ui.label(RichText::new(tr("Private key")).color(theme::TEXT_DIM).size(13.0));
        ui.add(
            egui::TextEdit::multiline(&mut d.private_key)
                .font(egui::TextStyle::Monospace)
                .desired_rows(8)
                .desired_width(f32::INFINITY)
                .hint_text("-----BEGIN OPENSSH PRIVATE KEY-----"),
        );
        let mut pass = d.passphrase.clone().unwrap_or_default();
        if widgets::password_field(ui, tr("Passphrase"), &mut pass, tr("Only if the key is encrypted"), &mut show).changed() {
            d.passphrase = if pass.is_empty() { None } else { Some(pass) };
        }
        ui.label(RichText::new(tr("Public key")).color(theme::TEXT_DIM).size(13.0));
        ui.horizontal(|ui| {
            let mut pk = d.public_key.clone();
            ui.add(egui::TextEdit::singleline(&mut pk).desired_width(ui.available_width() - 80.0).interactive(false));
            if ui.button(tr("Copy")).clicked() {
                ui.ctx().copy_text(d.public_key.clone());
            }
        });
        if let Some(fp) = crate::keys::fingerprint_of_line(&d.public_key) {
            widgets::subtle(ui, &crate::trf!("{va}  {vb}", va = d.key_type, vb = fp));
        }
        let mut cert = d.certificate.clone().unwrap_or_default();
        ui.label(RichText::new(tr("Certificate (optional)")).color(theme::TEXT_DIM).size(13.0));
        if ui
            .add(egui::TextEdit::multiline(&mut cert).font(egui::TextStyle::Monospace).desired_rows(2).desired_width(f32::INFINITY).hint_text(tr("ssh-ed25519-cert-v01@openssh.com AAAA...")))
            .changed()
        {
            d.certificate = if cert.trim().is_empty() { None } else { Some(cert) };
        }
        if let Some(e) = &err {
            ui.label(RichText::new(e).color(theme::ERROR));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if widgets::primary(ui, tr("Save")).clicked() {
                match crate::keys::complete(d.clone()) {
                    Ok(k) => {
                        d = k;
                        save = true;
                    }
                    Err(e) => err = Some(e.to_string()),
                }
            }
            if id.is_some() {
                if widgets::secondary(ui, tr("Install on host…")).clicked() {
                    install = true;
                }
                if widgets::danger(ui, tr("Delete")).clicked() {
                    delete = true;
                }
            }
        });
        if let Some(Editor::Key { draft, show_pw, error, .. }) = self.editor.as_mut() {
            *draft = d.clone();
            *show_pw = show;
            *error = err;
        }
        if save {
            self.vault.put(id, ItemData::Key(d));
            self.editor = None;
        } else if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: crate::trf!("key \"{va}\"", va = d.label) });
            }
        } else if install {
            if let Some(i) = id {
                self.dialog = Some(Dialog::InstallPublicKey { key_id: i, host_id: None });
            }
        } else if close {
            self.editor = None;
        }
    }

    pub fn generate_key_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::GenerateKey { label, kind, passphrase, job, error }) = self.editor.as_mut() else { return };
        let mut close = false;
        let mut finished: Option<SshKey> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Generate key")).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Label"), label, tr("Shellport key"));
        ui.label(RichText::new(tr("Type")).color(theme::TEXT_DIM).size(13.0));
        ui.horizontal_wrapped(|ui| {
            for k in KeyKind::ALL {
                if ui.selectable_label(*kind == k, k.label()).clicked() {
                    *kind = k;
                }
            }
        });
        widgets::subtle(ui, tr("ED25519 is short, fast and supported by every current server."));
        let mut show = false;
        widgets::password_field(ui, tr("Passphrase (optional)"), passphrase, tr("Encrypts the private key"), &mut show);
        if let Some(e) = error.as_ref() {
            ui.label(RichText::new(e.clone()).color(theme::ERROR));
        }
        ui.add_space(12.0);
        let running = job.is_some();
        if let Some(j) = job.as_ref() {
            let done = j.locked().take();
            match done {
                Some(Ok(k)) => finished = Some(k),
                Some(Err(e)) => {
                    *error = Some(e);
                    *job = None;
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Generating…"));
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
        } else if widgets::primary(ui, tr("Generate")).clicked() && !running {
            let slot = Arc::new(Mutex::new(None));
            let s2 = slot.clone();
            let (l, k, p) = (label.clone(), *kind, passphrase.clone());
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let r = crate::keys::generate(k, &l, if p.is_empty() { None } else { Some(&p) }).map_err(|e| e.to_string());
                *s2.locked() = Some(r);
                ctx.request_repaint();
            });
            *job = Some(slot);
        }
        if let Some(k) = finished {
            let id = self.vault.put(None, ItemData::Key(k.clone()));
            self.editor = Some(Editor::Key { id: Some(id), draft: k, show_pw: false, error: None });
            self.toast(tr("Key generated. Copy the public key or install it on a host."));
        } else if close {
            self.editor = None;
        }
    }

    pub fn identity_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Identity { id, draft, show_pw }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut show = *show_pw;
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Edit identity") } else { tr("New identity") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Label"), &mut d.label, tr("Deploy user"));
        widgets::field(ui, tr("Username"), &mut d.username, "root");
        let mut pw = d.password.clone().unwrap_or_default();
        if widgets::password_field(ui, tr("Password"), &mut pw, "optional", &mut show).changed() {
            d.password = if pw.is_empty() { None } else { Some(pw) };
        }
        ui.label(RichText::new(tr("Key")).color(theme::TEXT_DIM).size(13.0));
        let keys = self.vault.keys();
        let kl = d.key_id.as_deref().and_then(|k| self.vault.key(k)).map(|k| k.label.clone()).unwrap_or_else(|| tr("No key").into());
        egui::ComboBox::from_id_salt("ident-key")
            .selected_text(kl)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut d.key_id, None, tr("No key"));
                for (kid, k) in &keys {
                    ui.selectable_value(&mut d.key_id, Some(kid.clone()), crate::trf!("{va}  ({vb})", va = k.label, vb = k.key_type));
                }
            });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!d.username.trim().is_empty(), egui::Button::new(RichText::new(tr("Save")).color(egui::Color32::WHITE)).fill(theme::ACCENT).min_size(vec2(90.0, 34.0))).clicked() {
                save = true;
            }
            if id.is_some() && widgets::danger(ui, tr("Delete")).clicked() {
                delete = true;
            }
        });
        if let Some(Editor::Identity { draft, show_pw, .. }) = self.editor.as_mut() {
            *draft = d.clone();
            *show_pw = show;
        }
        if save {
            self.vault.put(id, ItemData::Identity(d));
            self.editor = None;
        } else if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: crate::trf!("identity \"{va}\"", va = d.display_label()) });
            }
        } else if close {
            self.editor = None;
        }
    }
}
