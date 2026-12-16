//! Port forwarding: rule list with live status, start/stop, rule editor.

use egui::{vec2, Color32, RichText, Ui};
use crate::i18n::tr;

use crate::app::{Dialog, Editor, ShellportApp};
use crate::model::*;
use crate::ssh::forward::RuleStatus;
use crate::ui::icons::{self, Icon};
use crate::ui::{anim, theme, widgets};

impl ShellportApp {
    pub fn page_forwarding(&mut self, ui: &mut Ui) {
        self.page_toolbar(ui, tr("Search port forwarding rules..."), |app, ui| {
            let (main, arrow) = widgets::split_button(ui, Icon::Plus, tr("New forwarding"));
            let popup = ui.make_persistent_id("rule-menu");
            if main.clicked() {
                app.editor = Some(Editor::Rule { id: None, draft: PortForward::default() });
            }
            egui::Popup::from_toggle_button_response(&arrow).id(popup).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                ui.set_min_width(240.0);
                for (k, text) in [
                    (PfKind::Local, tr("Local rule (local port → host → target)")),
                    (PfKind::Remote, tr("Remote rule (host port → this device)")),
                    (PfKind::Dynamic, tr("Dynamic rule (SOCKS proxy)")),
                ] {
                    if ui.button(text).clicked() {
                        app.editor = Some(Editor::Rule { id: None, draft: PortForward { kind: k, ..Default::default() } });
                    }
                }
            });
        });
        let q = self.search.trim().to_lowercase();
        let rules: Vec<(Id, PortForward)> = self
            .vault
            .rules()
            .into_iter()
            .filter(|(_, r)| {
                q.is_empty()
                    || r.label.to_lowercase().contains(&q)
                    || r.dest_host.to_lowercase().contains(&q)
                    || r.local_port.to_string().contains(&q)
            })
            .collect();
        if rules.is_empty() && q.is_empty() {
            // nothing yet: one invitation in the middle of the page
            let mut start = false;
            widgets::centered_empty(ui, Icon::Forward, tr("Set up port forwarding"), tr("Reach databases, web apps and other services behind your hosts."), Some(tr("New forwarding")), &mut start);
            if start {
                self.editor = Some(Editor::Rule { id: None, draft: PortForward::default() });
            }
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 30, right: 30, top: 10, bottom: 24 }).show(ui, |ui| {
                widgets::section_title(ui, tr("Port Forwarding"));
                if rules.is_empty() {
                    widgets::subtle(ui, tr("No rule matches the search."));
                }
                let width = ui.available_width();
                for (id, r) in rules {
                    self.rule_row(ui, &id, &r, width);
                    ui.add_space(10.0);
                }
            });
        });
    }

    fn rule_row(&mut self, ui: &mut Ui, id: &Id, r: &PortForward, width: f32) {
        let status = self.rule_status(id);
        let host_label = r
            .host_id
            .as_deref()
            .and_then(|h| self.vault.host(h))
            .map(|h| h.display_label().to_string())
            .unwrap_or_else(|| tr("(no host)").into());
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 78.0), egui::Sense::click());
        let p = ui.painter();
        p.rect_filled(widgets::pressed_rect(&resp, rect), 10.0, anim::hover_fill(ui, &resp, theme::CARD, theme::CARD_HOVER));
        let tile_color = match r.kind {
            PfKind::Local => Color32::from_rgb(0x1f, 0x6f, 0xb8),
            PfKind::Remote => Color32::from_rgb(0x8a, 0x45, 0xc7),
            PfKind::Dynamic => Color32::from_rgb(0x1e, 0x8a, 0x6a),
        };
        let tile = egui::Rect::from_min_size(egui::pos2(rect.left() + 16.0, rect.center().y - 26.5), vec2(53.0, 53.0));
        widgets::tile(p, tile, tile_color, Icon::Forward);
        let title = if r.label.trim().is_empty() { r.describe(&host_label) } else { r.label.clone() };
        p.text(egui::pos2(tile.right() + 15.0, rect.center().y - 11.0), egui::Align2::LEFT_CENTER, &title, egui::FontId::new(17.0, theme::bold()), theme::TEXT);
        let (dot, line) = match &status {
            RuleStatus::Stopped => (theme::TEXT_FAINT, format!("{} · stopped", r.describe(&host_label))),
            RuleStatus::Connecting(m) => (theme::WARN, m.clone()),
            RuleStatus::Running { connections, detail } => (theme::OK, crate::trf!("{detail} · {connections} open connection(s)", detail = detail, connections = connections)),
            RuleStatus::Failed(e) => (theme::ERROR, e.clone()),
        };
        p.circle_filled(egui::pos2(tile.right() + 20.0, rect.center().y + 13.0), 4.0, dot);
        p.text(egui::pos2(tile.right() + 30.0, rect.center().y + 13.0), egui::Align2::LEFT_CENTER, line, egui::FontId::proportional(13.5), theme::TEXT_DIM);

        // start / stop button
        let btn = egui::Rect::from_center_size(egui::pos2(rect.right() - 40.0, rect.center().y), vec2(40.0, 40.0));
        let b = ui.interact(btn, ui.scope_id().with(("rule-toggle", id)), egui::Sense::click());
        let active = status.is_active();
        ui.painter().rect_filled(widgets::pressed_rect(&b, btn), 9.0, anim::hover_fill(ui, &b, theme::BUTTON, theme::BUTTON_HOVER));
        icons::paint(ui.painter(), btn.shrink(12.0), if active { Icon::Stop } else { Icon::Play }, if active { theme::ERROR } else { theme::OK });
        let b = b.on_hover_text(if active { tr("Stop tunnel") } else { tr("Start tunnel") });
        if b.clicked() {
            if active {
                self.stop_rule(id);
            } else {
                self.start_rule(id);
            }
        } else if resp.clicked() {
            self.editor = Some(Editor::Rule { id: Some(id.clone()), draft: r.clone() });
        }
        let (id2, r2) = (id.clone(), r.clone());
        resp.context_menu(|ui| {
            if ui.button(if active { tr("Stop") } else { tr("Start") }).clicked() {
                if active {
                    self.stop_rule(&id2);
                } else {
                    self.start_rule(&id2);
                }
                ui.close();
            }
            if ui.button(tr("Edit")).clicked() {
                self.editor = Some(Editor::Rule { id: Some(id2.clone()), draft: r2.clone() });
                ui.close();
            }
            if ui.button(tr("Delete")).clicked() {
                self.dialog = Some(Dialog::ConfirmDelete { id: id2.clone(), what: tr("this rule").into() });
                ui.close();
            }
        });
    }

    pub fn rule_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Rule { id, draft }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut close = false;
        let mut save = false;
        let mut save_start = false;
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Edit rule") } else { tr("New rule") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Type")).color(theme::TEXT_DIM).size(13.0));
        ui.horizontal(|ui| {
            for k in [PfKind::Local, PfKind::Remote, PfKind::Dynamic] {
                if ui.selectable_label(d.kind == k, k.label()).clicked() {
                    d.kind = k;
                }
            }
        });
        widgets::subtle(
            ui,
            match d.kind {
                PfKind::Local => tr("A port on this device leads, through the host, to a target the host can reach."),
                PfKind::Remote => tr("A port on the host leads back through this device to a target this device can reach."),
                PfKind::Dynamic => tr("A SOCKS proxy on this device; programs using it browse through the host."),
            },
        );
        widgets::field(ui, tr("Label"), &mut d.label, tr("Database tunnel"));
        ui.label(RichText::new(tr("Host")).color(theme::TEXT_DIM).size(13.0));
        let hosts = self.vault.hosts();
        let hl = d.host_id.as_deref().and_then(|h| self.vault.host(h)).map(|h| h.display_label().to_string()).unwrap_or_else(|| tr("Choose host").into());
        egui::ComboBox::from_id_salt("rule-host")
            .selected_text(hl)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (hid, h) in &hosts {
                    ui.selectable_value(&mut d.host_id, Some(hid.clone()), crate::trf!("{va}  ({vb})", va = h.display_label(), vb = h.address));
                }
            });
        let (bind_label, port_label) = match d.kind {
            PfKind::Remote => (tr("Bind address on the host"), tr("Port on the host")),
            PfKind::Dynamic => (tr("Bind address"), tr("SOCKS port")),
            PfKind::Local => (tr("Bind address"), tr("Local port")),
        };
        ui.columns(2, |cols| {
            widgets::field(&mut cols[0], bind_label, &mut d.bind_address, "127.0.0.1");
            let mut lp = if d.local_port == 0 { None } else { Some(d.local_port) };
            widgets::optional_number(&mut cols[1], port_label, &mut lp, "8080");
            d.local_port = lp.unwrap_or(0);
        });
        if d.kind != PfKind::Dynamic {
            ui.columns(2, |cols| {
                widgets::field(&mut cols[0], tr("Destination address"), &mut d.dest_host, "localhost");
                let mut dp = if d.dest_port == 0 { None } else { Some(d.dest_port) };
                widgets::optional_number(&mut cols[1], tr("Destination port"), &mut dp, "80");
                d.dest_port = dp.unwrap_or(0);
            });
        }
        if d.bind_address.trim() == "0.0.0.0" || d.bind_address.trim() == "::" {
            ui.label(RichText::new(tr("Binding to all addresses makes the tunnel reachable from other machines.")).color(theme::WARN).size(13.0));
        }
        widgets::toggle_row(ui, tr("Start automatically"), tr("When Shellport starts"), &mut d.auto_start);
        if let Some(h) = d.host_id.as_deref().and_then(|h| self.vault.host(h)) {
            widgets::subtle(ui, &d.describe(h.display_label()));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let valid = d.is_valid();
            if ui.add_enabled(valid, egui::Button::new(RichText::new(tr("Save")).color(Color32::WHITE)).fill(theme::ACCENT).min_size(vec2(80.0, 34.0))).clicked() {
                save = true;
            }
            if ui.add_enabled(valid, egui::Button::new(tr("Save and start")).min_size(vec2(0.0, 34.0))).clicked() {
                save = true;
                save_start = true;
            }
            if id.is_some() && widgets::danger(ui, tr("Delete")).clicked() {
                delete = true;
            }
        });
        if let Some(Editor::Rule { draft, .. }) = self.editor.as_mut() {
            *draft = d.clone();
        }
        if save {
            let was_active = id.as_deref().map(|i| self.rule_status(i).is_active()).unwrap_or(false);
            let rid = self.vault.put(id, ItemData::PortForward(d));
            self.editor = None;
            if save_start || was_active {
                self.start_rule(&rid);
            }
        } else if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: tr("this rule").into() });
            }
        } else if close {
            self.editor = None;
        }
    }
}
