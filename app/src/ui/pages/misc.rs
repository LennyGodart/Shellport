//! Known hosts and connection logs, plus the editor dispatch.

use egui::{vec2, Color32, RichText, Ui};
use crate::i18n::tr;

use crate::app::{Dialog, Editor, ShellportApp};
use crate::model::*;
use crate::ui::icons::{self, Icon};
use crate::ui::{anim, theme, widgets};

impl ShellportApp {
    pub fn editor_panel(&mut self, ui: &mut Ui) {
        match self.editor {
            Some(Editor::Host { .. }) => self.host_editor(ui),
            Some(Editor::Group { .. }) => self.group_editor(ui),
            Some(Editor::Key { .. }) => self.key_editor(ui),
            Some(Editor::GenerateKey { .. }) => self.generate_key_editor(ui),
            Some(Editor::Identity { .. }) => self.identity_editor(ui),
            Some(Editor::Rule { .. }) => self.rule_editor(ui),
            Some(Editor::Snippet { .. }) => self.snippet_editor(ui),
            Some(Editor::Package { .. }) => self.package_editor(ui),
            None => {}
        }
    }

    pub fn page_known_hosts(&mut self, ui: &mut Ui) {
        self.page_toolbar(ui, tr("Search known hosts..."), |app, ui| {
            if widgets::tool_button(ui, Icon::Plus, tr("Authority")).on_hover_text(tr("Trust a certificate authority for host keys")).clicked() {
                app.dialog = Some(Dialog::CertAuthority { hosts: String::new(), key: String::new(), error: None });
            }
            if widgets::tool_button(ui, Icon::Download, tr("Import")).on_hover_text("Import ~/.ssh/known_hosts").clicked() {
                app.import_known_hosts();
            }
        });
        let q = self.search.trim().to_lowercase();
        let list: Vec<(Id, KnownHost)> = self
            .vault
            .known_hosts()
            .into_iter()
            .filter(|(_, k)| q.is_empty() || k.hostnames.to_lowercase().contains(&q))
            .collect();
        if list.is_empty() && q.is_empty() {
            let mut import = false;
            widgets::centered_empty(ui, Icon::Shield, tr("No known hosts yet"), tr("A server's key is saved here when you trust it on first connect."), Some(tr("Import")), &mut import);
            if import {
                self.import_known_hosts();
            }
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 30, right: 30, top: 14, bottom: 24 }).show(ui, |ui| {
                widgets::section_title(ui, tr("Known Hosts"));
                ui.add_space(4.0);
                // a grid of small cards
                let gap = 11.0;
                let width = ui.available_width();
                let cols = (((width + gap) / (205.0 + gap)).floor() as usize).max(1);
                let w = (width - gap * (cols as f32 - 1.0)) / cols as f32;
                for row in list.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (id, k) in row {
                            let (rect, resp) = ui.allocate_exact_size(vec2(w, 48.0), egui::Sense::click());
                            let p = ui.painter();
                            p.rect_filled(rect, 8.0, anim::hover_fill(ui, &resp, theme::CARD, theme::CARD_HOVER));
                            let tile = egui::Rect::from_min_size(egui::pos2(rect.left() + 10.0, rect.top() + 9.0), vec2(30.0, 30.0));
                            // an authority gets the accent colour and a key
                            let (tile_color, glyph) = if k.cert_authority { (theme::ACCENT, Icon::Key) } else { (theme::GROUP_TILE, Icon::Shield) };
                            p.rect_filled(tile, 6.0, tile_color);
                            icons::paint_nav(p, tile.shrink(7.0), glyph, Color32::WHITE, tile_color);
                            let clip = egui::Rect::from_min_max(egui::pos2(tile.right() + 10.0, rect.top()), egui::pos2(rect.right() - 8.0, rect.bottom()));
                            p.with_clip_rect(clip).text(egui::pos2(clip.left(), rect.center().y), egui::Align2::LEFT_CENTER, &k.hostnames, egui::FontId::new(13.5, egui::FontFamily::Proportional), theme::TEXT);
                            let fp = crate::keys::fingerprint_of_line(&k.key).unwrap_or_default();
                            let resp = if k.cert_authority {
                                resp.on_hover_text(crate::trf!("Certificate authority for {va}\nHosts whose key it signed connect without asking.\n{vb}  {vc}", va = k.hostnames, vb = k.key_type(), vc = fp))
                            } else {
                                resp.on_hover_text(crate::trf!("{va}\n{vb}  {vc}", va = k.hostnames, vb = k.key_type(), vc = fp))
                            };
                            let del = egui::Rect::from_center_size(egui::pos2(rect.right() - 22.0, rect.center().y), vec2(28.0, 28.0));
                            let d = ui.interact(del, ui.scope_id().with(("kh-del", id)), egui::Sense::click());
                            let shown = anim::hover(ui.ctx(), d.id.with("shown"), resp.hovered() || d.hovered());
                            if shown > 0.0 {
                                let fill = anim::hover_fill(ui, &d, theme::BUTTON, theme::ERROR.linear_multiply(0.6)).gamma_multiply(shown);
                                ui.painter().rect_filled(del, 7.0, fill);
                                icons::paint(ui.painter(), del.shrink(8.0), Icon::Trash, theme::TEXT.gamma_multiply(shown));
                            }
                            if d.clicked() {
                                let what = if k.cert_authority { crate::trf!("the certificate authority for {va}", va = k.hostnames) } else { crate::trf!("the saved key of {va}", va = k.hostnames) };
                                self.dialog = Some(Dialog::ConfirmDelete { id: id.clone(), what });
                            }
                        }
                    });
                    ui.add_space(gap);
                }
            });
        });
    }

    fn import_known_hosts(&mut self) {
        let Some(home) = dirs::home_dir() else { return };
        let path = home.join(".ssh").join("known_hosts");
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.dialog = Some(Dialog::Message { title: tr("Nothing to import").into(), text: crate::trf!("{va} was not found.", va = path.display()) });
            return;
        };
        let existing = self.vault.known_hosts();
        let mut n = 0;
        for line in crate::import::parse_known_hosts(&text) {
            if existing.iter().any(|(_, k)| k.hostnames == line.hosts && k.key == line.key && k.cert_authority == line.cert_authority) {
                continue;
            }
            self.vault.put(
                None,
                ItemData::KnownHost(KnownHost { hostnames: line.hosts, key: line.key, comment: line.comment, added_at: now_ms(), cert_authority: line.cert_authority }),
            );
            n += 1;
        }
        self.toast(&crate::trf!("Imported {n} known host key(s).", n = n));
    }

    pub fn page_logs(&mut self, ui: &mut Ui) {
        self.page_toolbar(ui, tr("Search logs..."), |app, ui| {
            if widgets::tool_button(ui, Icon::Trash, tr("Clear logs")).clicked() {
                app.history.clear();
            }
            if widgets::tool_button(ui, Icon::Folder, tr("Session recordings")).clicked() {
                let dir = crate::paths::logs_dir();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = crate::paths::open_with_system(&dir) {
                    app.toast_err(&crate::trf!("Cannot open {va}: {e}", va = dir.display(), e = e));
                }
            }
        });
        let q = self.search.trim().to_lowercase();
        // what was said in the session recordings is searched too (read again only when the query changes)
        if q != self.log_hits_query {
            self.log_hits_query = q.clone();
            self.log_hits.clear();
            if q.chars().count() >= 3 {
                for e in self.history.entries.iter().rev().take(300) {
                    let Some(path) = e.transcript.as_deref() else { continue };
                    let Ok(bytes) = std::fs::read(path) else { continue };
                    let tail = &bytes[bytes.len().saturating_sub(4 * 1024 * 1024)..];
                    if String::from_utf8_lossy(tail).to_lowercase().contains(&q) {
                        self.log_hits.insert(e.id);
                    }
                }
            }
        }
        let hits = self.log_hits.clone();
        let entries: Vec<_> = self
            .history
            .entries
            .iter()
            .rev()
            .filter(|e| q.is_empty() || e.label.to_lowercase().contains(&q) || e.address.to_lowercase().contains(&q) || hits.contains(&e.id))
            .cloned()
            .collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 12, bottom: 24 }).show(ui, |ui| {
                if !self.settings.session_logs {
                    widgets::subtle(ui, tr("Session recording is off. Turn it on in Settings → Terminal to keep a text copy of every session."));
                    ui.add_space(6.0);
                }
                // what the assistant and MCP agents did through Shellport
                let agent = crate::agent::read_agent_log(200);
                if !agent.is_empty() {
                    egui::CollapsingHeader::new(RichText::new(crate::trf!("AI activity ({va})", va = agent.len())).family(theme::bold()))
                        .default_open(false)
                        .show(ui, |ui| {
                            for a in agent.iter().rev().take(100) {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(widgets::datetime(a.at)).color(theme::TEXT_DIM).size(12.5));
                                    let who = if a.via == "assistant" { tr("Assistant") } else { tr("Agent") };
                                    ui.label(RichText::new(who).color(theme::ACCENT_HOVER).size(12.5));
                                    ui.label(RichText::new(&a.host).family(theme::bold()));
                                    ui.label(RichText::new(&a.action).monospace().size(12.5));
                                    ui.label(RichText::new(&a.outcome).color(theme::TEXT_DIM).size(12.5));
                                });
                            }
                        });
                    ui.add_space(8.0);
                }
                if entries.is_empty() {
                    widgets::empty_state(ui, Icon::Clock, tr("No connections yet"), tr("Every session you open is listed here."));
                    return;
                }
                // a table: Date, User, Host, Saved
                let width = ui.available_width();
                let cols = [0.0_f32, 0.22, 0.52, 0.86];
                let x = |rect: egui::Rect, i: usize| rect.left() + 12.0 + (rect.width() - 24.0) * cols[i];
                let (head, _) = ui.allocate_exact_size(vec2(width, 34.0), egui::Sense::hover());
                for (i, t) in ["Date  ⇅", tr("User"), tr("Host"), tr("Saved")].iter().enumerate() {
                    ui.painter().text(egui::pos2(x(head, i), head.center().y), egui::Align2::LEFT_CENTER, *t, egui::FontId::new(13.0, theme::bold()), theme::TEXT_DIM);
                }
                ui.painter().hline(head.x_range(), head.bottom(), egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
                for e in entries {
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, 52.0), egui::Sense::click());
                    let p = ui.painter();
                    let fill = anim::hover_fill(ui, &resp, Color32::TRANSPARENT, theme::CARD);
                    if fill.a() > 0 {
                        p.rect_filled(rect, 6.0, fill);
                    }
                    let font = |s: f32| egui::FontId::new(s, egui::FontFamily::Proportional);
                    // date and time span
                    let (day, from) = date_parts(e.started_at);
                    let until = match (&e.ended_at, &e.error) {
                        (None, _) => "now".to_string(),
                        (Some(end), _) => date_parts(*end).1,
                    };
                    p.text(egui::pos2(x(rect, 0), rect.center().y - 9.0), egui::Align2::LEFT_CENTER, day, egui::FontId::new(13.5, theme::bold()), theme::TEXT);
                    p.text(egui::pos2(x(rect, 0), rect.center().y + 10.0), egui::Align2::LEFT_CENTER, format!("{from} - {until}"), font(12.0), theme::TEXT_DIM);
                    // who connected, from which device
                    let user = if e.username.is_empty() { "—".to_string() } else { e.username.clone() };
                    p.text(egui::pos2(x(rect, 1), rect.center().y - 9.0), egui::Align2::LEFT_CENTER, user, font(13.5), theme::TEXT);
                    p.text(egui::pos2(x(rect, 1), rect.center().y + 10.0), egui::Align2::LEFT_CENTER, &self.settings.device_name, font(12.0), theme::TEXT_DIM);
                    // host with its OS tile
                    let os = e.host_id.as_deref().and_then(|h| self.vault.host(h)).map(|h| h.os.clone()).unwrap_or_default();
                    let tile = egui::Rect::from_min_size(egui::pos2(x(rect, 2), rect.center().y - 13.0), vec2(26.0, 26.0));
                    widgets::os_tile(p, tile, &os);
                    let clip = egui::Rect::from_min_max(egui::pos2(tile.right() + 8.0, rect.top()), egui::pos2(x(rect, 3) - 10.0, rect.bottom()));
                    let title = if e.label.is_empty() { e.address.clone() } else { e.label.clone() };
                    p.with_clip_rect(clip).text(egui::pos2(clip.left(), rect.center().y - 9.0), egui::Align2::LEFT_CENTER, title, font(13.5), theme::TEXT);
                    let sub = match &e.error {
                        Some(err) if !err.is_empty() => format!("{} · failed", e.protocol),
                        _ => crate::trf!("{va}, {vb}", va = e.protocol, vb = if e.username.is_empty() { &e.address } else { &e.username }),
                    };
                    let sub_col = if e.error.as_deref().is_some_and(|x| !x.is_empty()) { theme::ERROR } else { theme::TEXT_DIM };
                    p.with_clip_rect(clip).text(egui::pos2(clip.left(), rect.center().y + 10.0), egui::Align2::LEFT_CENTER, sub, font(12.0), sub_col);
                    // a saved transcript can be opened
                    let saved = e.transcript.as_deref().is_some_and(|t| std::path::Path::new(t).exists());
                    let sr = egui::Rect::from_center_size(egui::pos2(x(rect, 3) + 12.0, rect.center().y), vec2(24.0, 24.0));
                    p.rect_filled(sr, 5.0, if saved { theme::BUTTON } else { theme::CARD });
                    icons::paint(p, sr.shrink(6.0), Icon::File, if saved { theme::TEXT } else { theme::TEXT_FAINT });
                    let resp = match &e.error {
                        Some(err) if !err.is_empty() => resp.on_hover_text(widgets::friendly_reason(err)),
                        _ => resp,
                    };
                    if resp.clicked() && saved {
                        if let Some(t) = e.transcript.as_deref() {
                            let _ = std::process::Command::new("notepad").arg(t).spawn();
                        }
                    }
                    if resp.double_clicked() {
                        if let Some(h) = e.host_id.clone() {
                            self.connect_host(&h, None);
                        }
                    }
                    ui.painter().hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER.linear_multiply(0.6)));
                }
            });
        });
    }
}

pub fn _unused(_: RichText) {}

/// "Nov 12, 2026" and "13:05" in local time.
fn date_parts(ms: i64) -> (String, String) {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(t) => (t.format("%b %d, %Y").to_string(), t.format("%H:%M").to_string()),
        None => (String::new(), String::new()),
    }
}
