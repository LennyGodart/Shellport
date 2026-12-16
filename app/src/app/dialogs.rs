//! Prompts from connections (passwords, host keys ...), the dialogs and the
//! toasts.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    pub(super) fn show_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut current) = self.prompts.pop_front() else { return };
        let mut done: Option<bool> = None;
        let mut decision: Option<ssh::HostKeyDecision> = None;
        anim::modal(ctx, egui::Id::unique("prompt-modal")).show(ctx, |ui| {
            ui.set_width(470.0);
            match &current.prompt {
                ssh::Prompt::HostKey { host, fingerprint, key_type, changed_from, certificate_problem, strict, .. } => {
                    let changed = changed_from.is_some();
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                        icons::paint(ui.painter(), r, if changed { Icon::Warning } else { Icon::Shield }, if changed { theme::ERROR } else { theme::ACCENT_HOVER });
                        ui.label(RichText::new(if changed { tr("Host key changed!") } else { tr("Unknown host") }).family(theme::bold()).size(19.0));
                    });
                    ui.add_space(6.0);
                    if changed {
                        ui.label(
                            RichText::new(crate::trf!("The key of {host} differs from the saved one. This happens when a server is reinstalled, but it can also mean someone intercepts the connection.", host = host))
                            .color(theme::WARN),
                        );
                        if let Some(old) = changed_from {
                            ui.label(RichText::new(format!("Saved: {old}")).monospace().size(12.0).color(theme::TEXT_DIM));
                        }
                    } else {
                        ui.label(crate::trf!("{host} is not in your known hosts yet. Compare the fingerprint with the one the server's administrator gave you.", host = host));
                    }
                    if let Some(problem) = certificate_problem {
                        ui.add_space(4.0);
                        ui.label(RichText::new(crate::trf!("The host offered a certificate, but {problem}.", problem = problem)).color(theme::WARN));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(crate::trf!("{key_type}  {fingerprint}", key_type = key_type, fingerprint = fingerprint)).monospace().size(12.5));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if !(changed && *strict) {
                            if widgets::primary(ui, if changed { tr("Replace key and connect") } else { tr("Add and continue") }).clicked() {
                                decision = Some(ssh::HostKeyDecision::AcceptAndSave);
                            }
                            if widgets::secondary(ui, tr("Continue once")).clicked() {
                                decision = Some(ssh::HostKeyDecision::AcceptOnce);
                            }
                        } else {
                            ui.label(RichText::new(tr("Strict host key checking is on for this host.")).color(theme::TEXT_DIM));
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            decision = Some(ssh::HostKeyDecision::Reject);
                        }
                    });
                }
                ssh::Prompt::Secret { title, message, .. } => {
                    ui.label(RichText::new(title.clone()).family(theme::bold()).size(19.0));
                    ui.label(message.clone());
                    let is_secret = !title.to_lowercase().contains("username");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut current.inputs[0])
                            .password(is_secret)
                            .desired_width(f32::INFINITY)
                            .margin(vec2(10.0, 8.0)),
                    );
                    if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Continue")).clicked() || enter {
                            done = Some(true);
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            done = Some(false);
                        }
                    });
                }
                ssh::Prompt::KeyboardInteractive { title, instructions, prompts, .. } => {
                    ui.label(RichText::new(title.clone()).family(theme::bold()).size(19.0));
                    if !instructions.trim().is_empty() {
                        ui.label(instructions.clone());
                    }
                    let mut enter = false;
                    for (i, (label, echo)) in prompts.iter().enumerate() {
                        ui.label(RichText::new(label.clone()).color(theme::TEXT_DIM));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut current.inputs[i])
                                .password(!*echo)
                                .desired_width(f32::INFINITY)
                                .margin(vec2(10.0, 8.0)),
                        );
                        if i == 0 && ui.memory(|m| m.focused().is_none()) {
                            r.request_focus();
                        }
                        enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Continue")).clicked() || enter {
                            done = Some(true);
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            done = Some(false);
                        }
                    });
                }
            }
        });
        if let Some(d) = decision {
            if let ssh::Prompt::HostKey { reply, .. } = current.prompt {
                let _ = reply.send(d);
            }
            return;
        }
        match done {
            None => self.prompts.push_front(current),
            Some(ok) => match current.prompt {
                ssh::Prompt::Secret { reply, .. } => {
                    let _ = reply.send(if ok { Some(current.inputs[0].clone()) } else { None });
                }
                ssh::Prompt::KeyboardInteractive { reply, .. } => {
                    let _ = reply.send(if ok { Some(current.inputs.clone()) } else { None });
                }
                ssh::Prompt::HostKey { reply, .. } => {
                    let _ = reply.send(ssh::HostKeyDecision::Reject);
                }
            },
        }
    }

    pub fn open_serial_dialog(&mut self) {
        let ports = ssh::terminal::serial_ports();
        let port = if self.settings.serial_port.is_empty() {
            ports.first().cloned().unwrap_or_default()
        } else {
            self.settings.serial_port.clone()
        };
        self.dialog = Some(Dialog::Serial { port, baud: self.settings.serial_baud.to_string(), ports });
    }

    pub(super) fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let frame = egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(20));
        anim::modal(ctx, egui::Id::unique("dialog-modal")).frame(frame).show(ctx, |ui| {
            ui.set_width(450.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            match &mut dialog {
                Dialog::ConfirmDelete { id, what } => {
                    ui.label(RichText::new(crate::trf!("Delete {what}?", what = what)).family(theme::bold()).size(19.0));
                    ui.label(RichText::new(tr("With sync on, it is removed from your other devices too.")).color(theme::TEXT_DIM));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::danger(ui, tr("Delete")).clicked() {
                            let id = id.clone();
                            if self.rules.contains_key(&id) {
                                self.stop_rule(&id);
                            }
                            self.vault.delete(&id);
                            self.editor = None;
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Serial { port, baud, ports } => {
                    ui.label(RichText::new(tr("Serial connection")).family(theme::bold()).size(19.0));
                    ui.label(RichText::new(tr("Port")).color(theme::TEXT_DIM));
                    egui::ComboBox::from_id_salt("serial-port")
                        .selected_text(if port.is_empty() { "Choose a port".to_string() } else { port.clone() })
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for p in ports.iter() {
                                ui.selectable_value(port, p.clone(), p.clone());
                            }
                        });
                    ui.add(egui::TextEdit::singleline(port).hint_text(tr("or type it, e.g. COM3")).desired_width(f32::INFINITY));
                    ui.label(RichText::new(tr("Baud rate")).color(theme::TEXT_DIM));
                    ui.horizontal_wrapped(|ui| {
                        for b in ["9600", "19200", "38400", "57600", "115200", "230400"] {
                            if ui.selectable_label(baud == b, b).clicked() {
                                *baud = b.to_string();
                            }
                        }
                    });
                    ui.add(egui::TextEdit::singleline(baud).desired_width(120.0));
                    if ports.is_empty() {
                        ui.label(RichText::new(tr("No serial ports were found on this computer.")).color(theme::TEXT_DIM));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let valid = !port.trim().is_empty() && baud.trim().parse::<u32>().is_ok();
                        if ui.add_enabled(valid, egui::Button::new(RichText::new(tr("Connect")).color(Color32::WHITE)).fill(theme::ACCENT)).clicked() {
                            let b = baud.trim().parse().unwrap_or(115_200);
                            self.open_serial(port.trim().to_string(), b);
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::QuickTelnet { address, port } => {
                    ui.label(RichText::new(tr("Telnet connection")).family(theme::bold()).size(19.0));
                    widgets::field(ui, tr("Address"), address, "router.local");
                    widgets::field(ui, tr("Port"), port, "23");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Connect")).clicked() && !address.trim().is_empty() {
                            let p = port.trim().parse().unwrap_or(DEFAULT_TELNET_PORT);
                            self.open_telnet(address.trim().to_string(), p, None);
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::RunSnippet { snippet_id, hosts } => {
                    let snippet = self.vault.snippet(snippet_id).cloned();
                    ui.label(RichText::new(tr("Run snippet on hosts")).family(theme::bold()).size(19.0));
                    if let Some(s) = &snippet {
                        ui.label(RichText::new(s.display_label()).color(theme::TEXT_DIM));
                    }
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for (id, h) in self.vault.hosts() {
                            let mut on = hosts.contains(&id);
                            if ui.checkbox(&mut on, crate::trf!("{va}  ({vb})", va = h.display_label(), vb = h.address)).changed() {
                                if on {
                                    hosts.push(id.clone());
                                } else {
                                    hosts.retain(|x| *x != id);
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, &crate::trf!("Run on {va} host(s)", va = hosts.len())).clicked() && !hosts.is_empty() {
                            if let Some(mut s) = snippet.clone() {
                                s.run_on = hosts.clone();
                                let script = s.script.clone();
                                self.vault.put(Some(snippet_id.clone()), ItemData::Snippet(s));
                                let vars = crate::snippet_vars::placeholders(&script);
                                if vars.is_empty() {
                                    for h in hosts.clone() {
                                        self.connect_host(&h, Some(script.clone()));
                                    }
                                } else {
                                    self.dialog = Some(Dialog::SnippetVars { tab: None, hosts: hosts.clone(), script, run: true, values: vars });
                                }
                            }
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::SnippetPicker { tab } => {
                    ui.label(RichText::new(tr("Snippets")).family(theme::bold()).size(19.0));
                    let snippets = self.vault.snippets();
                    if snippets.is_empty() {
                        ui.label(RichText::new(tr("No snippets yet; add some under Snippets.")).color(theme::TEXT_DIM));
                    }
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        for (_, s) in snippets {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(s.display_label()).family(theme::bold()));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("Run").clicked() {
                                        self.send_snippet(*tab, s.script.clone(), true);
                                        keep = false;
                                    }
                                    if ui.button("Paste").clicked() {
                                        self.send_snippet(*tab, s.script.clone(), false);
                                        keep = false;
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
                    if widgets::secondary(ui, tr("Close")).clicked() {
                        keep = false;
                    }
                }
                Dialog::InstallPublicKey { key_id, host_id } => {
                    ui.label(RichText::new(tr("Install public key on a host")).family(theme::bold()).size(19.0));
                    ui.label(RichText::new(tr("Adds the key to ~/.ssh/authorized_keys on the host, so it can sign in with it.")).color(theme::TEXT_DIM));
                    let selected = host_id
                        .as_deref()
                        .and_then(|h| self.vault.host(h))
                        .map(|h| h.display_label().to_string())
                        .unwrap_or_else(|| tr("Choose host").into());
                    egui::ComboBox::from_id_salt("pk-host")
                        .selected_text(selected)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for (id, h) in self.vault.hosts() {
                                ui.selectable_value(host_id, Some(id.clone()), h.display_label());
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Install")).clicked() {
                            if let (Some(h), Some(k)) = (host_id.clone(), self.vault.key(key_id).cloned()) {
                                let line = k.public_key.trim().replace('\'', "");
                                // a command for the host: never translated
                                let script = format!("mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys && (grep -qxF '{line}' ~/.ssh/authorized_keys || echo '{line}' >> ~/.ssh/authorized_keys) && echo 'Shellport: key installed'");
                                self.connect_host(&h, Some(script));
                                keep = false;
                            }
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Message { title, text } => {
                    ui.label(RichText::new(title.clone()).family(theme::bold()).size(19.0));
                    ui.label(text.clone());
                    ui.add_space(8.0);
                    if widgets::primary(ui, "OK").clicked() {
                        keep = false;
                    }
                }
                Dialog::ConfirmClose { tab, title } => {
                    ui.label(RichText::new("Close this session?").family(theme::bold()).size(19.0));
                    ui.label(RichText::new(format!("\"{title}\" is still connected. Closing it ends what is running there.")).color(theme::TEXT_DIM));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::danger(ui, "Close session").clicked() {
                            let id = *tab;
                            self.close_tab(id);
                            keep = false;
                        }
                        if widgets::secondary(ui, "Keep it").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::SnippetVars { tab, hosts, script, run, values } => {
                    ui.label(RichText::new("Fill in the snippet").family(theme::bold()).size(19.0));
                    ui.label(RichText::new(script.lines().next().unwrap_or("").to_string()).monospace().size(12.5).color(theme::TEXT_DIM));
                    ui.add_space(4.0);
                    let defaults = crate::snippet_vars::placeholders(script);
                    for (name, value) in values.iter_mut() {
                        let hint = defaults.iter().find(|(n, _)| n == name).map(|(_, d)| d.clone()).unwrap_or_default();
                        widgets::field(ui, name, value, &hint);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, if *run { "Run" } else { "Paste" }).clicked() {
                            let filled = crate::snippet_vars::fill(script, values);
                            if let Some(t) = *tab {
                                self.send_snippet_text(t, &filled, *run);
                            }
                            for h in hosts.iter() {
                                self.connect_host(h, Some(filled.clone()));
                            }
                            keep = false;
                        }
                        if widgets::secondary(ui, "Cancel").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Wake { host_id, label, address, mac, error } => {
                    ui.label(RichText::new(format!("Wake up {label}")).family(theme::bold()).size(19.0));
                    ui.label(
                        RichText::new("Sends a Wake-on-LAN signal to the network card with this MAC address. The computer must be in the same network and have Wake-on-LAN switched on in its BIOS and system settings.")
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(4.0);
                    widgets::field(ui, "MAC address", mac, "aa:bb:cc:dd:ee:ff");
                    if let Some(e) = error.as_ref() {
                        ui.label(RichText::new(e.clone()).color(theme::ERROR));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, "Send wake-up").clicked() {
                            match crate::wol::parse_mac(mac) {
                                None => *error = Some("That is not a MAC address (six pairs of hex digits, like aa:bb:cc:dd:ee:ff).".into()),
                                Some(m) => match crate::wol::send(m, address) {
                                    Ok(_) => {
                                        self.settings.wol_macs.insert(host_id.clone(), crate::wol::format_mac(m));
                                        let msg = format!("Wake-up signal sent to {label}. It can take a minute until it answers.");
                                        self.toast(&msg);
                                        keep = false;
                                    }
                                    Err(e) => *error = Some(format!("The signal could not be sent: {e}")),
                                },
                            }
                        }
                        if widgets::secondary(ui, "Cancel").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::RestoreTabs { hosts } => {
                    ui.label(RichText::new("Reopen your last session?").family(theme::bold()).size(19.0));
                    ui.label(RichText::new("These hosts were open when Shellport was closed:").color(theme::TEXT_DIM));
                    ui.add_space(2.0);
                    for (_, label) in hosts.iter().take(12) {
                        ui.label(RichText::new(format!("•  {label}")));
                    }
                    if hosts.len() > 12 {
                        ui.label(RichText::new(format!("… +{} more", hosts.len() - 12)).color(theme::TEXT_FAINT));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, "Reopen").clicked() {
                            for (id, _) in hosts.iter().take(12) {
                                self.connect_host(id, None);
                            }
                            self.session_prompted = true;
                            keep = false;
                        }
                        if widgets::secondary(ui, "Not now").clicked() {
                            self.session_prompted = true;
                            keep = false;
                        }
                    });
                }
                Dialog::ServerUpdate { text } => {
                    ui.label(RichText::new(tr("Update your server")).family(theme::bold()).size(19.0));
                    ui.label(RichText::new(text.clone()).color(theme::TEXT_DIM));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Go to Update server")).clicked() {
                            self.screen = Screen::Vault;
                            self.section = Section::Settings;
                            self.open_settings_tab(11);
                            self.editor = None;
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Not now")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Upload { tab, files, dir } => {
                    let host = self.upload_host_label(*tab);
                    ui.label(RichText::new(crate::trf!("Upload to {host}", host = host)).family(theme::bold()).size(19.0));
                    for f in files.iter().take(5) {
                        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.to_string_lossy().into_owned());
                        ui.label(RichText::new(name).monospace().size(12.5));
                    }
                    if files.len() > 5 {
                        ui.label(RichText::new(crate::trf!("… and {va} more", va = files.len() - 5)).size(12.5).color(theme::TEXT_DIM));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Folder on the host")).color(theme::TEXT_DIM));
                    let r = ui.add(egui::TextEdit::singleline(dir).font(FontId::monospace(13.0)).margin(vec2(10.0, 7.0)).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.label(RichText::new(tr("~ is your home folder. Files with the same name there are replaced.")).size(12.5).color(theme::TEXT_DIM));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Upload")).clicked() || enter {
                            self.upload_files(*tab, std::mem::take(files), dir.trim().to_string());
                            keep = false;
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::SplitWith { tab, filter } => {
                    let tab = *tab;
                    let group = self.group(tab);
                    ui.label(RichText::new(tr("Show beside it")).family(theme::bold()).size(19.0));
                    ui.label(RichText::new(crate::trf!("{va} of {vb} places taken", va = group.len(), vb = MAX_PANES)).color(theme::TEXT_DIM));
                    if group.len() >= MAX_PANES {
                        ui.label(tr("At most six sessions fit side by side."));
                    } else {
                        // open tabs that are not shown in this window yet
                        let open: Vec<(u64, String)> = self
                            .tabs
                            .iter()
                            .filter(|t| !group.contains(&t.id))
                            .map(|t| (t.id, t.title.clone()))
                            .collect();
                        if !open.is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(tr("Open tabs")).family(theme::bold()));
                            for (id, title) in open {
                                if ui.button(title).clicked() {
                                    self.join_split(tab, id);
                                    keep = false;
                                }
                            }
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("New connection")).family(theme::bold()));
                        let r = ui.add(
                            egui::TextEdit::singleline(filter)
                                .hint_text(RichText::new(tr("Search hosts")).color(theme::TEXT_FAINT))
                                .margin(vec2(10.0, 7.0))
                                .desired_width(f32::INFINITY),
                        );
                        if filter.is_empty() && !r.has_focus() && !r.lost_focus() {
                            r.request_focus();
                        }
                        let query = filter.trim().to_lowercase();
                        let hosts: Vec<(Id, Host)> = self
                            .vault
                            .hosts()
                            .into_iter()
                            .filter(|(_, h)| query.is_empty() || h.display_label().to_lowercase().contains(&query) || h.address.to_lowercase().contains(&query))
                            .collect();
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            if query.is_empty() && ui.button(tr("Local terminal")).clicked() {
                                self.open_beside(tab, TabSource::Local);
                                keep = false;
                            }
                            for (id, h) in hosts {
                                if ui.button(crate::trf!("SSH  {va}", va = h.display_label())).on_hover_text(h.address.clone()).clicked() {
                                    self.open_beside(tab, TabSource::Host { host_id: id.clone(), extra_script: None });
                                    keep = false;
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                    if widgets::secondary(ui, tr("Cancel")).clicked() {
                        keep = false;
                    }
                }
                Dialog::CertAuthority { hosts, key, error } => {
                    ui.label(RichText::new(tr("Trust a certificate authority")).family(theme::bold()).size(19.0));
                    ui.label(
                        RichText::new(tr("Hosts whose host key it signed (an OpenSSH host certificate) connect without asking. Others are checked by their key as usual."))
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(4.0);
                    widgets::field(ui, tr("Hosts it signs for"), hosts, "*.example.org,10.0.0.*");
                    ui.label(RichText::new(tr("Public key of the authority")).color(theme::TEXT_DIM));
                    ui.add(
                        egui::TextEdit::multiline(key)
                            .hint_text(RichText::new(tr("ssh-ed25519 AAAA… (the CA's .pub file)")).color(theme::TEXT_FAINT))
                            .font(FontId::monospace(12.0))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                    if let Some(e) = error.as_ref() {
                        ui.label(RichText::new(e.clone()).color(theme::ERROR));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Trust")).clicked() {
                            match crate::model::cert_authority_from(hosts, key) {
                                Ok(entry) => {
                                    let label = entry.hostnames.clone();
                                    self.vault.put(None, ItemData::KnownHost(entry));
                                    self.toast(&crate::trf!("Host certificates for {label} are trusted now.", label = label));
                                    keep = false;
                                }
                                Err(e) => *error = Some(e),
                            }
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::JoinShare { code, server, error } => {
                    ui.label(RichText::new(tr("Join a shared session")).family(theme::bold()).size(19.0));
                    ui.label(
                        RichText::new(tr("Someone shares their terminal (right-click in it → Share this session) and tells you the code. You see their screen and can type in it while they allow it."))
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Code")).color(theme::TEXT_DIM));
                    let r = ui.add(
                        egui::TextEdit::singleline(code)
                            .hint_text(RichText::new("XXXX-XXXX-XXXX-XXXX-XXXX-XXXX").color(theme::TEXT_FAINT))
                            .font(FontId::monospace(16.0))
                            .margin(vec2(10.0, 7.0))
                            .desired_width(f32::INFINITY),
                    );
                    if code.is_empty() && !r.has_focus() {
                        r.request_focus();
                    }
                    // a pasted link brings its server along
                    if let Some((s, c)) = crate::share::parse_link(code) {
                        *server = s;
                        *code = c;
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    widgets::field(ui, tr("Server"), server, "sync.example.org:18080");
                    if let Some(e) = error.as_ref() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e.clone()).color(theme::ERROR));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, tr("Join")).clicked() || enter {
                            match self.join_shared(code, server) {
                                Ok(()) => keep = false,
                                Err(e) => *error = Some(e),
                            }
                        }
                        if widgets::secondary(ui, tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                }
            }
        });
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    pub(super) fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = self.now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        let on = anim::enabled(ctx);
        // each toast is its own area: it slides in from the right and fades
        // out at the end; the ones above glide down when one leaves. The
        // newest sits on top, as before.
        let mut bottom = 0.0_f32;
        let mut wake = f64::MAX;
        let newest: Vec<&Toast> = self.toasts.iter().rev().take(4).collect();
        for t in newest.into_iter().rev() {
            let id = egui::Id::unique(("toast", t.seq));
            let (grow, fade) = if on {
                let grow = egui::emath::easing::cubic_out(((now - t.born) as f32 / anim::TOAST_IN).clamp(0.0, 1.0));
                let fade = ((t.until - now) as f32 / anim::TOAST_OUT).clamp(0.0, 1.0);
                (grow, fade)
            } else {
                (1.0, 1.0)
            };
            // repaint while it moves, else when its fade-out (or its end) comes
            let next = if !on {
                t.until
            } else if grow < 1.0 || fade < 1.0 {
                now
            } else {
                t.until - anim::TOAST_OUT as f64
            };
            wake = wake.min(next);
            let y = anim::glide(ctx, id.with("y"), bottom, anim::SWITCH);
            let resp = egui::Area::new(id)
                .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0 + (1.0 - grow) * 24.0, -18.0 - y))
                .order(egui::Order::Foreground)
                .interactable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    ui.multiply_opacity(grow.min(fade));
                    egui::Frame::new()
                        .fill(theme::PANEL)
                        .stroke(egui::Stroke::new(1.0_f32, t.color.linear_multiply(0.7)))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.label(RichText::new(&t.text).color(theme::TEXT));
                        });
                });
            bottom += resp.response.rect.height() + 6.0;
        }
        let wait = (wake - now).max(0.0);
        if wait <= 0.0 {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
    }


    /// Puts `tab` on the given side of the terminal `target`, so both share one window. A tab
    /// that already sits in the window moves.
    pub fn tile_drop(&mut self, target: u64, tab: u64, edge: crate::ui::tiling::Edge) {
        use crate::ui::tiling::Node;
        let exists = |id: u64| self.tabs.iter().any(|t| t.id == id);
        if target == tab || !exists(target) || !exists(tab) {
            return;
        }
        let tree = match self.tiles.take() {
            Some(t) if t.contains(target) => t,
            _ => Node::Leaf(target),
        };
        let mut tree = tree.remove(tab).unwrap_or(Node::Leaf(target));
        tree.insert(target, tab, edge);
        self.tiles = Some(tree);
        self.screen = Screen::Tab(tab);
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
            t.view.want_focus = true;
        }
    }

    /// Typing in every open session at once, on or off.
    pub fn toggle_broadcast(&mut self) {
        let on = !self.tabs.iter().any(|t| t.view.broadcast);
        let n = self.tabs.iter().filter(|t| t.handle.status() == TermStatus::Connected && t.joined.is_none()).count();
        if on && n < 2 {
            self.toast_err("Open at least two connected sessions first.");
            return;
        }
        for t in &mut self.tabs {
            t.view.broadcast = on && t.handle.status() == TermStatus::Connected && t.joined.is_none();
        }
        if on {
            self.toast(&format!("Typing now goes to all {n} sessions."));
        } else {
            self.toast("Typing goes to this session only again.");
        }
    }

    /// Marks tabs that got output while they were in the background, and ends the "type
    /// everywhere" mode when fewer than two sessions are left.
    pub(crate) fn poll_activity(&mut self) {
        let current = match self.screen {
            Screen::Tab(id) => Some(id),
            _ => None,
        };
        let mut notes: Vec<String> = Vec::new();
        for t in &mut self.tabs {
            let last = t.handle.state.locked().last_output;
            if Some(t.id) == current {
                t.activity = false;
                t.seen_output = Some(last);
                continue;
            }
            if t.seen_output != Some(last) {
                let quiet = t.seen_output.is_some_and(|s| s.elapsed().as_secs_f64() >= 10.0);
                if quiet && !t.activity {
                    notes.push(t.title.clone());
                }
                if quiet {
                    t.activity = true;
                }
                t.seen_output = Some(last);
            }
        }
        for n in notes {
            self.toast(&format!("{n}: new output"));
        }
    }

    /// Asks the AI assistant about the text on the screen.
    pub(crate) fn explain_with_ai(&mut self, tab_id: u64, text: String) {
        self.term_panel = true;
        self.term_panel_tab = crate::ui::term_panel::PanelTab::Ai;
        self.ai.input = format!("Explain what is on this terminal screen, what went wrong if something did, and what I should do next:\n```\n{}\n```", text.trim());
        self.ai_send(tab_id);
    }

    // ----- main areas ------------------------------------------------------------------------
}
