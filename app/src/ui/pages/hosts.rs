//! Hosts page: search/quick connect, toolbar, groups and host cards, and the
//! host and group editors (including jump-host chains and proxies).

use egui::{vec2, RichText, Ui};
use std::collections::HashMap;
use crate::i18n::tr;

use super::host_order::{self, DragList, HostDrag, HostDragNow};
use crate::app::{Dialog, Editor, ShellportApp};
use crate::model::*;
use crate::ui::icons::{self, Icon};
use crate::ui::{anim, theme, widgets};

const CARD_MIN: f32 = 280.0;
const GAP: f32 = 11.5;
/// A group's card lists this many of its hosts, one line each, and a link
/// to the rest when there are more.
const GROUP_PREVIEW: usize = 3;
const PREVIEW_ROW: f32 = 30.0;
const PREVIEW_MORE: f32 = 24.0;

/// How tall the cards of one row of groups are: as tall as the one listing
/// the most hosts (`lines`), with room for the "more" link when one has it.
fn group_card_height(lines: usize, more: bool) -> f32 {
    if lines == 0 {
        return widgets::CARD_HEIGHT;
    }
    widgets::CARD_HEIGHT + lines as f32 * PREVIEW_ROW + if more { PREVIEW_MORE } else { 0.0 } + 8.0
}

/// The hosts connected to most recently, newest first, at most `n`.
fn recent_hosts(mut hosts: Vec<(Id, Host)>, used: &HashMap<String, i64>, n: usize) -> Vec<(Id, Host)> {
    hosts.retain(|(id, _)| used.contains_key(id));
    host_order::by_last_use(&mut hosts, used);
    hosts.truncate(n);
    hosts
}

/// A primary-button drag on a host's card or row begins: what is dragged.
fn start_host_drag(ui: &Ui, r: &egui::Response, id: &Id, h: &Host, list: &DragList, sub: &str) {
    if r.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(r.rect.center());
        let drag = HostDrag { id: id.clone(), list: list.clone(), origin, size: r.rect.size(), os: h.os.clone(), label: h.display_label().to_string(), sub: sub.to_string() };
        egui::DragAndDrop::set_payload(ui.ctx(), drag);
    }
}

/// The copy of a dragged host's card that follows the pointer (a little
/// below and right of it, so the marker where it lands stays in sight).
fn paint_host_ghost(ctx: &egui::Context, d: &HostDragNow) {
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("host-drag-ghost")));
    let w = d.drag.size.x.clamp(200.0, 300.0);
    let rect = egui::Rect::from_min_size(d.pos + vec2(16.0, 12.0), vec2(w, widgets::CARD_HEIGHT));
    let os = d.drag.os.clone();
    widgets::paint_card(&p, rect, 1.0, false, |p, t| widgets::os_tile(p, t, &os), &d.drag.label, &d.drag.sub, None);
}

fn grid_columns(width: f32) -> (usize, f32) {
    let cols = (((width + GAP) / (CARD_MIN + GAP)).floor() as usize).max(1);
    let w = (width - GAP * (cols as f32 - 1.0)) / cols as f32;
    (cols, w)
}

// ----- host details panel pieces ----------------------------------------------------------

/// A rounded section of the details panel.
fn detail_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(theme::CARD)
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    ui.add_space(10.0);
}

fn card_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).family(theme::bold()).size(14.5).color(theme::TEXT));
}

fn divider(ui: &mut Ui) {
    let y = ui.cursor().top() + 2.0;
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
    ui.add_space(6.0);
}

/// An input with a border, an optional icon on the left and, for secrets,
/// an eye button that shows the text.
fn input(ui: &mut Ui, icon: Option<Icon>, text: &mut String, hint: &str, reveal: Option<&mut bool>) -> egui::Response {
    let height = 36.0;
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    ui.painter().rect(outer, 8.0, theme::CARD, egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER), egui::StrokeKind::Inside);
    let mut left = outer.left() + 12.0;
    if let Some(i) = icon {
        let ir = egui::Rect::from_center_size(egui::pos2(left + 7.0, outer.center().y), vec2(14.0, 14.0));
        icons::paint(ui.painter(), ir, i, theme::TEXT_DIM);
        left += 24.0;
    }
    let secret = reveal.is_some();
    let mut shown = false;
    let mut right = outer.right() - 10.0;
    if let Some(r) = reveal {
        let er = egui::Rect::from_center_size(egui::pos2(right - 10.0, outer.center().y), vec2(22.0, 22.0));
        let eye = ui.interact(er, ui.scope_id().with((hint, "eye")), egui::Sense::click());
        if eye.clicked() {
            *r = !*r;
        }
        shown = *r;
        // a simple eye: an outline with a pupil, struck through when hidden
        let c = er.center();
        let col = if eye.hovered() { theme::TEXT } else { theme::TEXT_DIM };
        let st = egui::Stroke::new(1.3_f32, col);
        ui.painter().add(egui::Shape::ellipse_stroke(c, vec2(8.0, 5.0), st));
        ui.painter().circle_filled(c, 2.2, col);
        if !shown {
            ui.painter().line_segment([c + vec2(-8.0, 6.0), c + vec2(8.0, -6.0)], st);
        }
        right -= 26.0;
    }
    let field = egui::Rect::from_min_max(egui::pos2(left, outer.top()), egui::pos2(right, outer.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.add(
        egui::TextEdit::singleline(text)
            .hint_text(RichText::new(hint).color(theme::TEXT_FAINT))
            .password(secret && !shown)
            .frame(egui::Frame::NONE)
            .font(egui::FontId::proportional(14.5))
            .desired_width(field.width()),
    )
}

/// A row that looks like an input and opens a list of choices: icon, the
/// current choice (dimmed when it is only a placeholder) and a value on the
/// right.
fn select_row(ui: &mut Ui, salt: &str, icon: Icon, text: &str, placeholder: bool, value: &str, add: impl FnOnce(&mut Ui)) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::click());
    let stroke = egui::Stroke::new(1.0_f32, anim::hover_fill(ui, &resp, theme::SIDEBAR_BORDER, theme::SELECTED));
    ui.painter().rect(r, 8.0, theme::CARD, stroke, egui::StrokeKind::Inside);
    let ir = egui::Rect::from_center_size(egui::pos2(r.left() + 19.0, r.center().y), vec2(14.0, 14.0));
    icons::paint(ui.painter(), ir, icon, theme::TEXT_DIM);
    let col = if placeholder { theme::TEXT_FAINT } else { theme::TEXT };
    ui.painter().text(egui::pos2(r.left() + 36.0, r.center().y), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(14.5), col);
    if !value.is_empty() {
        ui.painter().text(egui::pos2(r.right() - 12.0, r.center().y), egui::Align2::RIGHT_CENTER, value, egui::FontId::proportional(14.0), theme::TEXT_FAINT);
    }
    let popup = ui.make_persistent_id(salt);
    crate::ui::menu::dropdown_as_wide(ui, popup, &resp, add);
}

/// A small picture of a terminal theme: its background, a few lines of
/// text in its colours and a strip of its six main colours.
fn theme_preview(ui: &mut Ui, s: &crate::settings::ColorScheme) {
    let c = |v: [u8; 3]| egui::Color32::from_rgb(v[0], v[1], v[2]);
    let (r, _) = ui.allocate_exact_size(vec2(96.0, 64.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect(r, 6.0, c(s.background), egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER), egui::StrokeKind::Inside);
    let line = |y: f32, x0: f32, x1: f32, col: egui::Color32| {
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(r.left() + x0, r.top() + y), egui::pos2(r.left() + x1, r.top() + y + 4.0)), 2.0, col);
    };
    line(9.0, 10.0, 84.0, c(s.foreground));
    line(19.0, 10.0, 50.0, c(s.foreground));
    line(19.0, 54.0, 84.0, c(s.foreground));
    line(29.0, 10.0, 34.0, c(s.ansi[2]));
    line(29.0, 38.0, 62.0, c(s.foreground));
    line(29.0, 66.0, 76.0, c(s.foreground));
    line(29.0, 79.0, 82.0, c(s.cursor));
    let strip_top = r.bottom() - 10.0;
    let w = (r.width() - 2.0) / 6.0;
    for k in 0..6 {
        let x = r.left() + 1.0 + k as f32 * w;
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x, strip_top), egui::pos2(x + w, r.bottom() - 1.0)), 0.0, c(s.ansi[k + 1]));
    }
}

impl ShellportApp {
    pub fn host_subtitle(&self, h: &Host) -> String {
        let mut parts: Vec<String> = Vec::new();
        if h.ssh_enabled {
            parts.push("ssh".into());
        }
        if h.telnet.is_some() {
            parts.push("telnet".into());
        }
        let cfg = self.vault.effective_ssh(h);
        let user = cfg
            .username
            .clone()
            .filter(|u| !u.is_empty())
            .or_else(|| cfg.identity_id.as_deref().and_then(|i| self.vault.identity(i)).map(|i| i.username.clone()));
        if let Some(u) = user.filter(|u| !u.is_empty()) {
            parts.push(u);
        }
        if !cfg.jump_hosts.is_empty() {
            parts.push(crate::trf!("via {va} hop(s)", va = cfg.jump_hosts.len()));
        }
        parts.join(", ")
    }

    pub fn page_hosts(&mut self, ui: &mut Ui) {
        self.mascot.begin_frame();
        self.page_header(ui, tr("Find a host or ssh user@hostname..."), true, |app, ui| {
            let (main, arrow) = widgets::split_button(ui, Icon::Plus, tr("New host"));
            if main.clicked() {
                app.new_host_editor();
            }
            let popup = egui::Id::unique("new-host-menu");
            crate::ui::menu::dropdown(ui, popup, &arrow, |ui| {
                use crate::ui::menu;
                if menu::item(ui, Some(Icon::Plus), "New host", "").clicked() {
                    app.new_host_editor();
                }
                if menu::item(ui, Some(Icon::Folder), "New group", "Hosts that share their settings").clicked() {
                    app.editor = Some(Editor::Group {
                        id: None,
                        draft: Group { parent_id: app.open_group.clone(), ..Default::default() },
                        show_pw: false,
                    });
                }
                menu::section(ui, "Import hosts");
                if menu::item(ui, Some(Icon::Download), "Import from ~/.ssh/config", "The OpenSSH config of this PC").clicked() {
                    app.import_ssh_config();
                }
                if menu::item(ui, Some(Icon::Download), "Import from another client…", "A PuTTY export, MobaXterm or a CSV list").clicked() {
                    app.import_hostlist_file();
                }
                if menu::item(ui, Some(Icon::Download), "Import from PuTTY on this PC", "The sessions PuTTY saved here").clicked() {
                    app.import_putty_here();
                }
                menu::section(ui, "Export hosts");
                if menu::item(ui, Some(Icon::Upload), "As OpenSSH config…", "For OpenSSH, Termux, ConnectBot and more").clicked() {
                    app.export_hosts("ssh");
                }
                if menu::item(ui, Some(Icon::Upload), "As CSV list…", "").clicked() {
                    app.export_hosts("csv");
                }
                if menu::item(ui, Some(Icon::Upload), "For PuTTY (.reg)…", "").clicked() {
                    app.export_hosts("putty");
                }
            });
            ui.add_space(6.0);
            if widgets::tool_button(ui, Icon::Terminal, tr("Terminal")).clicked() {
                app.open_local();
            }
            if widgets::tool_button(ui, Icon::Serial, tr("Serial")).clicked() {
                app.open_serial_dialog();
            }
            if app.settings.feature_share {
                // someone shares their terminal and gives you a code
                let tip = tr("Join a shared session: see someone's terminal with the code they give you");
                let join = if ui.available_width() > 240.0 {
                    widgets::tool_button(ui, Icon::Join, tr("Join session")).on_hover_text(tip)
                } else {
                    icons::button(ui, Icon::Join, 30.0, tip)
                };
                if join.clicked() {
                    app.open_join_dialog(None);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let as_list = app.settings.hosts_as_list;
                if icons::button(ui, if as_list { Icon::Grid } else { Icon::List }, 30.0, if as_list { tr("Show as grid") } else { tr("Show as list") }).clicked() {
                    app.settings.hosts_as_list = !as_list;
                }
                let tag_btn = icons::button(ui, Icon::Tag, 30.0, tr("Filter by tag"));
                let tag_popup = ui.make_persistent_id("tag-filter");
                crate::ui::menu::dropdown(ui, tag_popup, &tag_btn, |ui| {
                    ui.set_min_width(180.0);
                    if ui.selectable_label(app.tag_filter.is_none(), tr("All tags")).clicked() {
                        app.tag_filter = None;
                    }
                    let mut tags: Vec<String> = app.vault.hosts().into_iter().flat_map(|(_, h)| h.tags).collect();
                    tags.sort();
                    tags.dedup();
                    for t in tags {
                        if ui.selectable_label(app.tag_filter.as_deref() == Some(t.as_str()), &t).clicked() {
                            app.tag_filter = Some(t);
                        }
                    }
                });
                if let Some(t) = app.tag_filter.clone() {
                    if ui.button(format!("#{t}  ✕")).clicked() {
                        app.tag_filter = None;
                    }
                }
            });
        });

        let query = self.search.trim().to_lowercase();
        let searching = !query.is_empty() && !query.contains('@');
        let scroll_out = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin { left: 30, right: 30, top: 10, bottom: 24 })
                .show(ui, |ui| {
                    let width = ui.available_width();
                    // breadcrumb inside a group
                    if let Some(gid) = self.open_group.clone() {
                        let chain = self.vault.group_chain(Some(&gid));
                        ui.horizontal(|ui| {
                            if ui.link(RichText::new(tr("All hosts")).size(15.0)).clicked() {
                                self.open_group = None;
                            }
                            for (id, g) in chain.iter().rev() {
                                ui.label(RichText::new("›").color(theme::TEXT_DIM));
                                if ui.link(RichText::new(&g.label).size(15.0)).clicked() {
                                    self.open_group = Some(id.clone());
                                }
                            }
                            if let Some((_, g)) = chain.first() {
                                let g = g.clone();
                                if ui.small_button(tr("Edit group")).clicked() {
                                    self.editor = Some(Editor::Group { id: Some(gid.clone()), draft: g, show_pw: false });
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }

                    // when each host was last connected to on this device
                    let used = self.history.last_used();

                    // the hosts connected to last, one row of them, on the
                    // first page only
                    if self.open_group.is_none() && !searching && self.tag_filter.is_none() && self.settings.show_recent_hosts {
                        let (cols, w) = grid_columns(width);
                        let recent = recent_hosts(self.vault.hosts(), &used, cols);
                        if !recent.is_empty() {
                            widgets::section_title(ui, tr("Recently connected"));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                for (id, h) in &recent {
                                    // the same host is also in the list below: its own ids here
                                    ui.push_id(("recent", id), |ui| self.host_card(ui, id, h, w, None));
                                }
                            });
                            ui.add_space(24.0);
                        }
                    }

                    // groups
                    let groups: Vec<(Id, Group)> = self
                        .vault
                        .groups()
                        .into_iter()
                        .filter(|(_, g)| {
                            if searching {
                                g.label.to_lowercase().contains(&query)
                            } else {
                                g.parent_id == self.open_group
                            }
                        })
                        .collect();
                    let groups_shown = !groups.is_empty() && self.tag_filter.is_none();
                    if groups_shown {
                        widgets::section_title(ui, tr("Groups"));
                        ui.add_space(4.0);
                        let (cols, w) = grid_columns(width);
                        for row in groups.chunks(cols) {
                            // the hosts each card lists; the cards of a row
                            // are as tall as the tallest
                            // (each in its full order: placed by hand first, then by last use)
                            let shown_max = if self.settings.show_group_previews { GROUP_PREVIEW } else { 0 };
                            let orders: Vec<Vec<(Id, Host)>> = row.iter().map(|(id, _)| host_order::group_order(self.vault.hosts_in_group(id), &used)).collect();
                            let lines = orders.iter().map(|o| o.len().min(shown_max)).max().unwrap_or(0);
                            let more = orders.iter().any(|o| o.len() > shown_max);
                            let h = group_card_height(lines, more);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                for ((id, g), order) in row.iter().zip(orders) {
                                    let shown = order.len().min(shown_max);
                                    self.group_card(ui, id, g, &order, shown, vec2(w, h));
                                }
                            });
                            ui.add_space(6.0);
                        }
                        ui.add_space(18.0);
                    }

                    // hosts: in the order set by hand (dragging them), except
                    // while searching or filtering by a tag (then by name)
                    let reorder = !searching && self.tag_filter.is_none();
                    let mut hosts: Vec<(Id, Host)> = self
                        .vault
                        .hosts()
                        .into_iter()
                        .filter(|(_, h)| {
                            if let Some(t) = &self.tag_filter {
                                if !h.tags.contains(t) {
                                    return false;
                                }
                            }
                            if searching {
                                h.display_label().to_lowercase().contains(&query)
                                    || h.address.to_lowercase().contains(&query)
                                    || h.tags.iter().any(|t| t.to_lowercase().contains(&query))
                            } else if self.tag_filter.is_some() {
                                true
                            } else {
                                h.group_id == self.open_group
                            }
                        })
                        .collect();
                    if reorder {
                        host_order::by_position(&mut hosts);
                    }
                    let drag_list = reorder.then(|| DragList::Hosts(self.open_group.clone()));
                    // favourites: one click to connect (the hosts used last are the cards above)
                    if !searching && self.tag_filter.is_none() && self.open_group.is_none() && self.settings.show_favorite_hosts {
                        let quick = self.quick_hosts();
                        if !quick.is_empty() {
                            widgets::section_title(ui, "Favorites");
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                for (id, label, fav) in &quick {
                                    let r = quick_chip(ui, label, *fav);
                                    if r.clicked() {
                                        self.connect_host(id, None);
                                    }
                                    crate::ui::menu::context(&r, |ui| {
                                        if ui.button(if *fav { "Remove from favorites" } else { "Add to favorites" }).clicked() {
                                            self.toggle_favorite(id);
                                            ui.close();
                                        }
                                    });
                                }
                            });
                            ui.add_space(14.0);
                        }
                    }
                    // every host here is in a group: no empty heading below them
                    if hosts.is_empty() && groups_shown {
                        return;
                    }
                    widgets::section_title(ui, tr("Hosts"));
                    ui.add_space(4.0);
                    if hosts.is_empty() {
                        if self.vault.hosts().is_empty() {
                            widgets::empty_state(ui, Icon::Hosts, tr("No hosts yet"), tr("Add a host, or type user@server above and press Connect."));
                        } else {
                            widgets::subtle(ui, tr("No hosts here."));
                        }
                    }
                    // where each host is on screen (a dragged one lands between them)
                    let mut slots: Vec<egui::Rect> = Vec::new();
                    if self.settings.hosts_as_list {
                        for (id, h) in &hosts {
                            slots.push(ui.push_id(("host-slot", id), |ui| self.host_row(ui, id, h, width, drag_list.as_ref())).inner);
                        }
                    } else {
                        let (cols, w) = grid_columns(width);
                        for row in hosts.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                for (id, h) in row {
                                    slots.push(ui.push_id(("host-slot", id), |ui| self.host_card(ui, id, h, w, drag_list.as_ref())).inner);
                                }
                            });
                            ui.add_space(6.0);
                        }
                    }
                    if let Some(list) = &drag_list {
                        self.host_drop(ui, list, &hosts, &slots, !self.settings.hosts_as_list);
                    }
                });
        });
        // a little visitor lives at the bottom edge of the page, on top of whatever is there
        // (it must not depend on free space: that changes with the window and made it flicker)
        if self.settings.mascot && scroll_out.inner_rect.height() >= 240.0 && scroll_out.inner_rect.width() >= 420.0 {
            let r = scroll_out.inner_rect;
            let strip = egui::Rect::from_min_max(egui::pos2(r.left() + 24.0, r.bottom() - 112.0), egui::pos2(r.right() - 24.0, r.bottom() - 4.0));
            // the little octopus plays with the real host cards above it
            self.mascot.calm = self.settings.mascot_calm;
            self.mascot.show(ui, strip, r);
        }
    }

    /// The favourite hosts (kept on this device).
    fn quick_hosts(&self) -> Vec<(Id, String, bool)> {
        let mut out: Vec<(Id, String, bool)> = Vec::new();
        for id in &self.settings.favorite_hosts {
            if let Some(h) = self.vault.host(id) {
                out.push((id.clone(), h.display_label().to_string(), true));
            }
        }
        out
    }

    /// Does the host's SSH port answer? A plain TCP connection from this PC, off the
    /// UI thread; the answer comes back as a message. A host that is reached through
    /// a jump host or a proxy cannot be tested from here.
    pub fn test_host_port(&mut self, id: &str) {
        let Some(h) = self.vault.host(id).cloned() else { return };
        let cfg = self.vault.effective_ssh(&h);
        let label = h.display_label().to_string();
        if !cfg.jump_hosts.is_empty() || cfg.proxy.is_some() {
            self.toast_err(&format!("{label} is reached through a jump host or a proxy; a direct test would say nothing about it."));
            return;
        }
        let port = cfg.port.unwrap_or(DEFAULT_SSH_PORT);
        let address = h.address.trim().to_string();
        let bridge = self.bridge.clone();
        self.toast(&format!("Testing {label}…"));
        std::thread::spawn(move || {
            let (text, ok) = match probe_port(&address, port, std::time::Duration::from_secs(3)) {
                Ok(ms) => (format!("{label}: port {port} answers ({ms} ms)"), true),
                Err(e) => (format!("{label}: port {port} does not answer ({e})"), false),
            };
            bridge.send(crate::ssh::Event::PortTest { text, ok });
        });
    }

    pub fn toggle_favorite(&mut self, id: &str) {
        if let Some(pos) = self.settings.favorite_hosts.iter().position(|f| f == id) {
            self.settings.favorite_hosts.remove(pos);
        } else {
            self.settings.favorite_hosts.push(id.to_string());
        }
    }

    /// A group's card: its name opens it, the hosts listed under it connect
    /// with a click, and a link opens the group for the rest.
    /// `order` is all its hosts in their order (placed by hand first); the
    /// first `shown` are listed and can be dragged to another place.
    fn group_card(&mut self, ui: &mut Ui, id: &Id, g: &Group, order: &[(Id, Host)], shown: usize, size: egui::Vec2) {
        use egui::{pos2, Align2, Color32, FontId, Rect, Sense, Stroke};
        let hosts = &order[..shown.min(order.len())];
        let total = order.len();
        let list = DragList::Card(id.clone());
        let dragged = self.dragged_host(ui.ctx()).filter(|(_, l)| *l == list).map(|(h, _)| h);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let header = Rect::from_min_size(rect.min, vec2(size.x, widgets::CARD_HEIGHT));
        let head = ui.interact(header, ui.scope_id().with(("group-head", id)), Sense::click());
        let rows: Vec<(Rect, egui::Response)> = hosts
            .iter()
            .enumerate()
            .map(|(i, (hid, _))| {
                let r = Rect::from_min_size(pos2(rect.left() + 8.0, header.bottom() + i as f32 * PREVIEW_ROW), vec2(size.x - 16.0, PREVIEW_ROW - 2.0));
                (r, ui.interact(r, ui.scope_id().with(("group-host", id, hid)), Sense::click_and_drag()))
            })
            .collect();
        let rest = total.saturating_sub(hosts.len());
        let more = (rest > 0).then(|| {
            let r = Rect::from_min_size(pos2(rect.left() + 8.0, header.bottom() + hosts.len() as f32 * PREVIEW_ROW), vec2(size.x - 16.0, PREVIEW_MORE));
            ui.interact(r, ui.scope_id().with(("group-more", id)), Sense::click())
        });

        // the card lifts a little while the pointer is on it, as host cards do
        let lift = anim::hover(ui.ctx(), head.id.with("lift"), ui.rect_contains_pointer(rect));
        let dy = vec2(0.0, -1.5 * lift);
        let p = ui.painter();
        let surface = rect.translate(dy);
        if lift > 0.0 {
            let shadow = egui::epaint::Shadow { offset: [0, 5], blur: 16, spread: 0, color: Color32::from_black_alpha((90.0 * lift) as u8) };
            p.add(shadow.as_shape(surface, 10));
        }
        p.rect_filled(surface, 10.0, theme::CARD);
        p.rect_stroke(surface, 10.0, Stroke::new(1.0_f32, anim::mix(theme::CARD_BORDER, theme::ACCENT.gamma_multiply(0.6), lift)), egui::StrokeKind::Inside);
        // the name: a click opens the group
        let hh = anim::hover(ui.ctx(), head.id, head.hovered());
        let head_rect = header.translate(dy);
        if hh > 0.0 {
            let shape = if hosts.is_empty() { egui::CornerRadius::same(10) } else { egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 } };
            p.rect_filled(head_rect, shape, theme::CARD_HOVER.gamma_multiply(hh));
        }
        let t = Rect::from_min_size(pos2(head_rect.left() + 12.0, head_rect.center().y - 20.0), vec2(40.0, 40.0));
        widgets::tile(p, t, theme::GROUP_TILE, Icon::Squares);
        let sub = if total == 1 { "1 Host".to_string() } else { crate::trf!("{n} Hosts", n = total) };
        let clip = Rect::from_min_max(pos2(t.right() + 11.0, head_rect.top()), pos2(head_rect.right() - 30.0, head_rect.bottom()));
        p.with_clip_rect(clip).text(pos2(t.right() + 11.0, head_rect.center().y - 17.0), Align2::LEFT_TOP, &g.label, FontId::new(14.0, theme::bold()), theme::TEXT);
        p.with_clip_rect(clip).text(pos2(t.right() + 11.0, head_rect.center().y + 2.0), Align2::LEFT_TOP, sub, FontId::proportional(12.0), theme::TEXT_DIM);
        icons::paint(p, Rect::from_center_size(pos2(head_rect.right() - 18.0, head_rect.center().y), vec2(12.0, 12.0)), Icon::ChevronRight, anim::mix(theme::TEXT_FAINT, theme::TEXT, hh));
        if !hosts.is_empty() {
            p.hline(head_rect.left() + 12.0..=head_rect.right() - 12.0, head_rect.bottom(), Stroke::new(1.0_f32, theme::CARD_BORDER));
        }
        // its hosts: a click connects, a drag puts one at another place
        for ((hid, h), (r, resp)) in hosts.iter().zip(&rows) {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(r.center());
                egui::DragAndDrop::set_payload(ui.ctx(), HostDrag { id: hid.clone(), list: list.clone(), origin, size: r.size(), os: h.os.clone(), label: h.display_label().to_string(), sub: h.address.clone() });
            }
            // the one being dragged stays faint at its old place
            let faint;
            let p = if dragged.as_ref() == Some(hid) {
                faint = { let mut f = p.clone(); f.multiply_opacity(0.4); f };
                &faint
            } else {
                p
            };
            let r = r.translate(dy);
            let rh = anim::hover(ui.ctx(), resp.id, resp.hovered());
            if rh > 0.0 {
                p.rect_filled(widgets::pressed_rect(resp, r), 6.0, theme::CARD_HOVER.gamma_multiply(rh));
            }
            let tile = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 10.0), vec2(20.0, 20.0));
            widgets::os_tile(p, tile, &h.os);
            let name_x = tile.right() + 10.0;
            let label = p.layout_no_wrap(h.display_label().to_string(), FontId::new(13.5, theme::bold()), theme::TEXT);
            let right_end = r.right() - 22.0;
            let row_clip = Rect::from_min_max(pos2(name_x, r.top()), pos2(right_end, r.bottom()));
            let label_w = label.size().x;
            p.with_clip_rect(row_clip).galley(pos2(name_x, r.center().y - label.size().y / 2.0), label, theme::TEXT);
            p.with_clip_rect(row_clip).text(pos2(name_x + label_w + 8.0, r.center().y), Align2::LEFT_CENTER, &h.address, FontId::proportional(12.0), theme::TEXT_FAINT);
            // connected (green) or connecting (yellow) right now
            if let Some(c) = self.host_status_color(hid) {
                p.circle_filled(pos2(r.right() - 10.0, r.center().y), 3.5, c);
            } else if rh > 0.0 {
                icons::paint(p, Rect::from_center_size(pos2(r.right() - 10.0, r.center().y), vec2(11.0, 11.0)), Icon::Play, theme::ACCENT.gamma_multiply(rh));
            }
        }
        if let Some(m) = &more {
            let mh = anim::hover(ui.ctx(), m.id, m.hovered());
            let r = m.rect.translate(dy);
            p.text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, crate::trf!("+{n} more", n = rest), FontId::proportional(12.5), anim::mix(theme::ACCENT, theme::ACCENT_HOVER, mh));
        }
        // a host of this card dragged within it: the line where it lands
        // (below the last row, "+N more" included, means after it)
        if !rows.is_empty() {
            let row_rects: Vec<Rect> = rows.iter().map(|(r, _)| *r).collect();
            self.host_drop_in(ui, &list, order, &row_rects, false, rect);
        }

        if head.clicked() || more.as_ref().is_some_and(|m| m.clicked()) {
            self.open_group = Some(id.clone());
            self.search.clear();
        }
        let (id2, g2) = (id.clone(), g.clone());
        head.context_menu(|ui| {
            if ui.button(tr("Open")).clicked() {
                self.open_group = Some(id2.clone());
                ui.close();
            }
            if ui.button(tr("Edit")).clicked() {
                self.editor = Some(Editor::Group { id: Some(id2.clone()), draft: g2.clone(), show_pw: false });
                ui.close();
            }
            if ui.button(tr("Delete")).clicked() {
                self.dialog = Some(Dialog::ConfirmDelete { id: id2.clone(), what: crate::trf!("group \"{va}\"", va = g2.label) });
                ui.close();
            }
        });
        for ((hid, h), (_, resp)) in hosts.iter().zip(rows) {
            if resp.clicked() {
                self.connect_host(hid, None);
            }
            self.host_menu(&resp, hid, h);
            resp.on_hover_text(crate::trf!("{va} – click to connect", va = h.address));
        }
    }

    fn host_status_color(&self, id: &str) -> Option<egui::Color32> {
        use crate::ssh::terminal::TermStatus;
        let mut best = None;
        for t in &self.tabs {
            if let crate::app::TabSource::Host { host_id, .. } = &t.source {
                if host_id == id {
                    match t.handle.status() {
                        TermStatus::Connected => return Some(theme::OK),
                        TermStatus::Connecting(_) => best = Some(theme::WARN),
                        _ => {}
                    }
                }
            }
        }
        best
    }

    /// A host's card; with `drag` it can be dragged to another place in
    /// that list. Returns where it is.
    fn host_card(&mut self, ui: &mut Ui, id: &Id, h: &Host, w: f32, drag: Option<&DragList>) -> egui::Rect {
        // when the page opens, the cards come in one after the other (30 ms apart, 200 ms each)
        let order = self.mascot.cards_so_far().min(24) as f64;
        let k = egui::emath::easing::cubic_out(((self.now() - self.page_since - order * 0.03) / 0.2).clamp(0.0, 1.0) as f32);
        if k < 1.0 {
            ui.ctx().request_repaint();
        }
        // the one being dragged stays faint at its old place
        let faint = if self.is_dragged(ui.ctx(), id, drag) { 0.4 } else { 1.0 };
        if k * faint < 1.0 {
            ui.scope(|ui| {
                ui.set_opacity(k * faint);
                self.host_card_inner(ui, id, h, w, drag)
            })
            .inner
        } else {
            self.host_card_inner(ui, id, h, w, drag)
        }
    }

    fn host_card_inner(&mut self, ui: &mut Ui, id: &Id, h: &Host, w: f32, drag: Option<&DragList>) -> egui::Rect {
        let sub = self.host_subtitle(h);
        let status = self.host_status_color(id).or_else(|| self.reach_color(id));
        let sense = if drag.is_some() { egui::Sense::click_and_drag() } else { egui::Sense::click() };
        let r = widgets::host_card_with(ui, sense, w, &h.os, h.display_label(), &sub, status);
        if let Some(list) = drag {
            start_host_drag(ui, &r, id, h, list, &sub);
        }
        let rect = r.rect;
        self.mascot.note_card(id, r.rect);
        // while the little crab works on this host's server, its card glows
        if self.mascot.highlighted() == Some(id.as_str()) {
            let pulse = 0.55 + 0.45 * (ui.input(|i| i.time) as f32 * 5.0).sin().abs();
            ui.painter().rect_stroke(r.rect.expand(2.0), 10.0, egui::Stroke::new(1.8, theme::ACCENT_HOVER.gamma_multiply(pulse)), egui::StrokeKind::Outside);
        }
        // edit button: appears on hover at the card's right, centred
        let edit_rect = egui::Rect::from_center_size(egui::pos2(r.rect.right() - 26.0, r.rect.center().y), vec2(32.0, 32.0));
        let edit = ui.interact(edit_rect, ui.scope_id().with(("edit-host", id)), egui::Sense::click());
        let shown = anim::hover(ui.ctx(), edit.id.with("shown"), r.hovered() || edit.hovered());
        if shown > 0.0 {
            let p = ui.painter();
            // fade the card's text under the button
            let under = anim::mix(theme::CARD, theme::CARD_HOVER, shown).gamma_multiply(shown);
            p.rect_filled(edit_rect.expand2(vec2(10.0, 0.0)).with_max_x(edit_rect.right()), 8.0, under);
            p.rect_filled(edit_rect, 8.0, anim::hover_fill(ui, &edit, theme::BUTTON, theme::ACCENT).gamma_multiply(shown));
            icons::paint(p, edit_rect.shrink(9.5), Icon::Pencil, egui::Color32::WHITE.gamma_multiply(shown));
        }
        // a favourite wears a small star in the corner
        if self.settings.favorite_hosts.iter().any(|f| f == id) {
            icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(r.rect.right() - 31.0, r.rect.top() + 14.0), vec2(11.0, 11.0)), Icon::Star, theme::WARN.gamma_multiply(0.9));
        }
        let edit = edit.on_hover_text(tr("Edit host"));
        if edit.clicked() {
            self.edit_host(id);
        } else if r.clicked() {
            self.connect_host(id, None);
        }
        self.host_menu(&r, id, h);
        let reach = self.reach_text(id);
        r.on_hover_text(format!("{}  ({}){}", h.address, if h.tags.is_empty() { tr("no tags").to_string() } else { h.tags.join(", ") }, reach));
        rect
    }

    /// A host's row in the list view; with `drag` it can be dragged to
    /// another place. Returns where it is.
    fn host_row(&mut self, ui: &mut Ui, id: &Id, h: &Host, width: f32, drag: Option<&DragList>) -> egui::Rect {
        let faint = self.is_dragged(ui.ctx(), id, drag);
        ui.scope(|ui| {
            if faint {
                ui.set_opacity(0.4);
            }
            self.host_row_inner(ui, id, h, width, drag)
        })
        .inner
    }

    fn host_row_inner(&mut self, ui: &mut Ui, id: &Id, h: &Host, width: f32, drag: Option<&DragList>) -> egui::Rect {
        let sense = if drag.is_some() { egui::Sense::click_and_drag() } else { egui::Sense::click() };
        let (rect, r) = ui.allocate_exact_size(vec2(width, 52.0), sense);
        if let Some(list) = drag {
            start_host_drag(ui, &r, id, h, list, &h.address);
        }
        self.mascot.note_card(id, rect);
        let p = ui.painter();
        p.rect_filled(widgets::pressed_rect(&r, rect), 8.0, anim::hover_fill(ui, &r, theme::CARD, theme::CARD_HOVER));
        if self.mascot.highlighted() == Some(id.as_str()) {
            let pulse = 0.55 + 0.45 * (ui.input(|i| i.time) as f32 * 5.0).sin().abs();
            p.rect_stroke(rect.expand(2.0), 10.0, egui::Stroke::new(1.8, theme::ACCENT_HOVER.gamma_multiply(pulse)), egui::StrokeKind::Outside);
        }
        let tile = egui::Rect::from_min_size(egui::pos2(rect.left() + 10.0, rect.top() + 9.0), vec2(34.0, 34.0));
        widgets::os_tile(p, tile, &h.os);
        p.text(egui::pos2(tile.right() + 14.0, rect.center().y), egui::Align2::LEFT_CENTER, h.display_label(), egui::FontId::new(16.0, theme::bold()), theme::TEXT);
        p.text(
            egui::pos2(rect.left() + width * 0.45, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{}  ·  {}", h.address, self.host_subtitle(h)),
            egui::FontId::proportional(14.0),
            theme::TEXT_DIM,
        );
        if self.settings.favorite_hosts.iter().any(|f| f == id) {
            icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.right() - 38.0, rect.center().y), vec2(12.0, 12.0)), Icon::Star, theme::WARN.gamma_multiply(0.9));
        }
        if let Some(c) = self.host_status_color(id).or_else(|| self.reach_color(id)) {
            ui.painter().circle_filled(egui::pos2(rect.right() - 16.0, rect.center().y), 4.0, c);
        }
        if r.clicked() {
            self.connect_host(id, None);
        }
        self.host_menu(&r, id, h);
        ui.add_space(4.0);
        rect
    }

    /// The host being dragged and its list: a real drag (from where it
    /// began), or the one the screenshot mode shows.
    fn dragged_host(&self, ctx: &egui::Context) -> Option<(Id, DragList)> {
        if let Some(d) = egui::DragAndDrop::payload::<HostDrag>(ctx) {
            return Some((d.id.clone(), d.list.clone()));
        }
        self.demo_host_drag.as_ref().map(|(id, list, _)| (id.clone(), list.clone()))
    }

    fn is_dragged(&self, ctx: &egui::Context, id: &Id, drag: Option<&DragList>) -> bool {
        drag.is_some() && self.dragged_host(ctx).is_some_and(|(h, l)| h == *id && Some(&l) == drag)
    }

    /// While a host of `list` is dragged over its hosts (`slots`, in the
    /// order of `order`): the marker where it would land, the copy under the
    /// pointer, scrolling near the edges, and the move when it is let go.
    fn host_drop(&mut self, ui: &mut Ui, list: &DragList, order: &[(Id, Host)], slots: &[egui::Rect], grid: bool) {
        let area = ui.clip_rect();
        self.host_drop_in(ui, list, order, slots, grid, area);
    }

    /// As `host_drop`, with the pointer counting only inside `area`.
    fn host_drop_in(&mut self, ui: &mut Ui, list: &DragList, order: &[(Id, Host)], slots: &[egui::Rect], grid: bool, area: egui::Rect) {
        let ctx = ui.ctx().clone();
        let drag = host_order::host_drag(&ctx).or_else(|| self.demo_drag_now(list, slots, grid));
        let Some(d) = drag.filter(|d| d.drag.list == *list) else { return };
        let Some(from) = order.iter().position(|(id, _)| *id == d.drag.id) else { return };
        // the page scrolls when the pointer is near its top or bottom edge
        if matches!(list, DragList::Hosts(_)) {
            let view = ui.clip_rect();
            let edge = 48.0;
            if d.pos.y < view.top() + edge {
                ui.scroll_with_delta(vec2(0.0, (view.top() + edge - d.pos.y).min(edge) * 0.25));
                ctx.request_repaint();
            } else if d.pos.y > view.bottom() - edge {
                ui.scroll_with_delta(vec2(0.0, -(d.pos.y - (view.bottom() - edge)).min(edge) * 0.25));
                ctx.request_repaint();
            }
        }
        let target = if grid { host_order::grid_drop(slots, d.pos, GAP) } else { host_order::column_drop(slots, d.pos) };
        let target = target.filter(|(before, _)| area.contains(d.pos) && *before != from && *before != from + 1);
        if let Some((before, marker)) = target {
            // the marker glides from gap to gap
            let mid = ui.scope_id().with(("host-drop-marker", format!("{list:?}")));
            let x = anim::glide(&ctx, mid.with("x"), marker.center().x, 0.08);
            let y = anim::glide(&ctx, mid.with("y"), marker.center().y, 0.08);
            let marker = egui::Rect::from_center_size(egui::pos2(x, y), marker.size());
            let p = ui.painter();
            p.rect_filled(marker, 2.0, theme::ACCENT);
            for end in [marker.left_top(), marker.right_bottom()] {
                p.circle_filled(end, 3.5, theme::ACCENT);
            }
            if d.released {
                egui::DragAndDrop::clear_payload(&ctx);
                self.move_host(order, from, before);
            }
        }
        paint_host_ghost(&ctx, &d);
    }

    /// The screenshot mode's drag: the pointer on the gap before its target.
    fn demo_drag_now(&self, list: &DragList, slots: &[egui::Rect], grid: bool) -> Option<HostDragNow> {
        let (id, l, before) = self.demo_host_drag.as_ref()?;
        if l != list || slots.is_empty() {
            return None;
        }
        let h = self.vault.host(id)?;
        let at = (*before).min(slots.len() - 1);
        let r = slots[at];
        // the pointer in the left half of the card / the upper part of the row
        let pos = if grid { egui::pos2(r.left() + 24.0, r.center().y) } else { egui::pos2(r.center().x, r.top() + 4.0) };
        let drag = HostDrag { id: id.clone(), list: l.clone(), origin: pos, size: slots[0].size(), os: h.os.clone(), label: h.display_label().to_string(), sub: h.address.clone() };
        Some(HostDragNow { drag, pos, released: false })
    }

    /// Moves the host at `from` to just before `before` in `order`: only the
    /// hosts whose place changes are saved (and synced).
    fn move_host(&mut self, order: &[(Id, Host)], from: usize, before: usize) {
        let places: Vec<(Id, Option<f64>)> = order.iter().map(|(id, h)| (id.clone(), h.position)).collect();
        for (id, place) in host_order::plan_move(&places, from, before) {
            if let Some(mut h) = self.vault.host(&id).cloned() {
                h.position = Some(place);
                self.vault.put(Some(id), ItemData::Host(h));
            }
        }
    }

    fn host_menu(&mut self, r: &egui::Response, id: &Id, h: &Host) {
        crate::ui::menu::context(&r, |ui| {
            if ui.button(tr("Connect")).clicked() {
                self.connect_host(id, None);
                ui.close();
            }
            if h.telnet.is_some() && ui.button(tr("Connect with Telnet")).clicked() {
                let port = h.telnet.as_ref().and_then(|t| t.port).unwrap_or(DEFAULT_TELNET_PORT);
                self.open_telnet(h.address.clone(), port, Some(id.clone()));
                ui.close();
            }
            if ui.button(tr("Open in SFTP")).clicked() {
                self.sftp_connect(id);
                ui.close();
            }
            if ui.button("Test the port").on_hover_text("Checks that the SSH port answers (a plain connection from this PC, nothing is sent)").clicked() {
                self.test_host_port(id);
                ui.close();
            }
            if self.settings.feature_docker && ui.button("Docker…").on_hover_text("Shows the Docker containers of this host: start, stop, restart and read their logs").clicked() {
                self.open_docker(id);
                ui.close();
            }
            self.plugin_menu(ui, h);
            if self.settings.feature_wol && ui.button("Wake up…").on_hover_text("Wake-on-LAN: wakes the computer if its network card listens for it").clicked() {
                let mac = self.settings.wol_macs.get(id.as_str()).cloned().unwrap_or_default();
                self.dialog = Some(Dialog::Wake { host_id: id.clone(), label: h.display_label().to_string(), address: h.address.clone(), mac, error: None });
                ui.close();
            }
            let tmux = self.settings.tmux_hosts.iter().any(|t| t == id);
            if self.settings.feature_tmux && ui.button(if tmux { "Don't attach tmux" } else { "Attach tmux when connecting" }).on_hover_text("Runs tmux right after login: it attaches to the session \"shellport\" or starts it, so work survives a dropped line").clicked() {
                if tmux {
                    self.settings.tmux_hosts.retain(|t| t != id);
                } else {
                    self.settings.tmux_hosts.push(id.clone());
                }
                ui.close();
            }
            let fav = self.settings.favorite_hosts.iter().any(|f| f == id);
            if ui.button(if fav { "Remove from favorites" } else { "Add to favorites" }).clicked() {
                self.toggle_favorite(id);
                ui.close();
            }
            ui.separator();
            if ui.button(tr("Edit")).clicked() {
                self.edit_host(id);
                ui.close();
            }
            if ui.button(tr("Duplicate")).clicked() {
                self.duplicate_host(id);
                ui.close();
            }
            if ui.button(tr("Copy address")).clicked() {
                ui.ctx().copy_text(h.address.clone());
                ui.close();
            }
            if ui.button(tr("Delete")).clicked() {
                self.dialog = Some(Dialog::ConfirmDelete { id: id.clone(), what: crate::trf!("host \"{va}\"", va = h.display_label()) });
                ui.close();
            }
        });
    }

    /// Saves a copy of the host and opens it in the panel.
    pub fn duplicate_host(&mut self, id: &str) {
        self.flush_host_draft();
        let Some(h) = self.vault.host(id).cloned() else { return };
        let mut copy = h.clone();
        copy.label = crate::trf!("{va} (copy)", va = h.display_label());
        let nid = self.vault.put(None, ItemData::Host(copy.clone()));
        self.editor = Some(Editor::Host { id: Some(nid), draft: copy, show_pw: false, env_name: String::new(), env_value: String::new() });
    }

    pub fn new_host_editor(&mut self) {
        self.flush_host_draft();
        let mut draft = Host { group_id: self.open_group.clone(), ..Default::default() };
        if crate::app::looks_like_address(&self.search) {
            if let Some((user, addr, port)) = crate::app::parse_quick(&self.search) {
                draft.address = addr;
                if !user.is_empty() {
                    draft.ssh.username = Some(user);
                }
                if port != DEFAULT_SSH_PORT {
                    draft.ssh.port = Some(port);
                }
            }
        }
        self.editor = Some(Editor::Host { id: None, draft, show_pw: false, env_name: String::new(), env_value: String::new() });
    }

    pub fn edit_host(&mut self, id: &str) {
        self.flush_host_draft();
        if let Some(h) = self.vault.host(id).cloned() {
            self.editor = Some(Editor::Host { id: Some(id.to_string()), draft: h, show_pw: false, env_name: String::new(), env_value: String::new() });
        }
    }

    /// Shared SSH settings form (hosts and groups).
    pub fn ssh_config_form(&self, ui: &mut Ui, cfg: &mut SshConfig, show_pw: &mut bool, inherit_label: &str, self_id: Option<&str>, env_new: Option<(&mut String, &mut String)>) {
        widgets::section_title(ui, "SSH");
        ui.columns(2, |cols| {
            widgets::optional_number(&mut cols[0], tr("Port"), &mut cfg.port, "22");
            widgets::optional_field(&mut cols[1], tr("Username"), &mut cfg.username, inherit_label);
        });
        let mut pw = cfg.password.clone().unwrap_or_default();
        if widgets::password_field(ui, tr("Password"), &mut pw, tr("Ask when connecting"), show_pw).changed() {
            cfg.password = if pw.is_empty() { None } else { Some(pw) };
        }
        // key
        ui.label(RichText::new(tr("Key")).color(theme::TEXT_DIM).size(13.0));
        let keys = self.vault.keys();
        let key_label = cfg
            .key_id
            .as_deref()
            .and_then(|k| self.vault.key(k))
            .map(|k| crate::trf!("{va}  ({vb})", va = k.label, vb = k.key_type))
            .unwrap_or_else(|| tr("No key").into());
        egui::ComboBox::from_id_salt(("cfg-key", self_id))
            .selected_text(key_label)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.key_id, None, tr("No key"));
                for (id, k) in &keys {
                    ui.selectable_value(&mut cfg.key_id, Some(id.clone()), crate::trf!("{va}  ({vb})", va = k.label, vb = k.key_type));
                }
            });
        // identity
        ui.label(RichText::new(tr("Identity")).color(theme::TEXT_DIM).size(13.0));
        let ids = self.vault.identities();
        let ident_label = cfg
            .identity_id
            .as_deref()
            .and_then(|i| self.vault.identity(i))
            .map(|i| crate::trf!("{va}  ({vb})", va = i.display_label(), vb = i.auth_summary()))
            .unwrap_or_else(|| tr("No identity").into());
        egui::ComboBox::from_id_salt(("cfg-ident", self_id))
            .selected_text(ident_label)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.identity_id, None, tr("No identity"));
                for (id, i) in &ids {
                    ui.selectable_value(&mut cfg.identity_id, Some(id.clone()), crate::trf!("{va}  ({vb})", va = i.display_label(), vb = i.auth_summary()));
                }
            });
        self.ssh_more_form(ui, cfg, inherit_label, self_id, env_new);
    }

    /// Jump hosts, proxy and the advanced options (hosts and groups).
    pub fn ssh_more_form(&self, ui: &mut Ui, cfg: &mut SshConfig, inherit_label: &str, self_id: Option<&str>, env_new: Option<(&mut String, &mut String)>) {
        // host chain
        ui.add_space(6.0);
        widgets::section_title(ui, tr("Host chain (jump hosts)"));
        widgets::subtle(ui, tr("Connect through these hosts in order before reaching this one."));
        let mut remove: Option<usize> = None;
        let mut up: Option<usize> = None;
        for (i, jid) in cfg.jump_hosts.iter().enumerate() {
            let label = self.vault.host(jid).map(|h| crate::trf!("{va}  ({vb})", va = h.display_label(), vb = h.address)).unwrap_or_else(|| tr("(deleted host)").into());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}.", i + 1)).color(theme::TEXT_DIM));
                ui.label(label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::button(ui, Icon::Close, 24.0, tr("Remove")).clicked() {
                        remove = Some(i);
                    }
                    if i > 0 && icons::button(ui, Icon::Up, 24.0, tr("Move up")).clicked() {
                        up = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            cfg.jump_hosts.remove(i);
        }
        if let Some(i) = up {
            cfg.jump_hosts.swap(i, i - 1);
        }
        let candidates: Vec<(Id, Host)> = self
            .vault
            .hosts()
            .into_iter()
            .filter(|(id, _)| Some(id.as_str()) != self_id && !cfg.jump_hosts.contains(id))
            .collect();
        egui::ComboBox::from_id_salt(("add-jump", self_id))
            .selected_text(tr("Add jump host…"))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (id, h) in &candidates {
                    if ui.selectable_label(false, crate::trf!("{va}  ({vb})", va = h.display_label(), vb = h.address)).clicked() {
                        cfg.jump_hosts.push(id.clone());
                    }
                }
            });
        if !cfg.jump_hosts.is_empty() {
            let chain: Vec<String> = cfg
                .jump_hosts
                .iter()
                .filter_map(|j| self.vault.host(j).map(|h| h.display_label().to_string()))
                .chain(std::iter::once(tr("this host").to_string()))
                .collect();
            widgets::subtle(ui, &format!("Route: {}", chain.join(" → ")));
        }

        // proxy
        ui.add_space(6.0);
        widgets::section_title(ui, tr("Proxy"));
        let mut has_proxy = cfg.proxy.is_some();
        if widgets::toggle_row(ui, tr("Connect through a proxy"), tr("HTTP CONNECT, SOCKS5 or SOCKS4"), &mut has_proxy) {
            cfg.proxy = if has_proxy { Some(ProxyConfig { port: 3128, ..Default::default() }) } else { None };
        }
        if let Some(p) = cfg.proxy.as_mut() {
            ui.horizontal(|ui| {
                for k in [ProxyKind::Http, ProxyKind::Socks5, ProxyKind::Socks4] {
                    if ui.selectable_label(p.kind == k, k.label()).clicked() {
                        if p.port == 0 || p.port == p.kind.default_port() {
                            p.port = k.default_port();
                        }
                        p.kind = k;
                    }
                }
            });
            ui.columns(2, |cols| {
                widgets::field(&mut cols[0], tr("Proxy host"), &mut p.host, "proxy.example.org");
                let mut port = Some(p.port);
                widgets::optional_number(&mut cols[1], tr("Proxy port"), &mut port, &p.kind.default_port().to_string());
                p.port = port.unwrap_or(0);
            });
            ui.columns(2, |cols| {
                widgets::optional_field(&mut cols[0], tr("Proxy user"), &mut p.username, "optional");
                let mut pw = p.password.clone().unwrap_or_default();
                cols[1].label(RichText::new(tr("Proxy password")).color(theme::TEXT_DIM).size(13.0));
                if cols[1].add(egui::TextEdit::singleline(&mut pw).password(true).desired_width(f32::INFINITY)).changed() {
                    p.password = if pw.is_empty() { None } else { Some(pw) };
                }
            });
        }

        // advanced
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new(tr("Advanced")).family(theme::bold()).size(16.0))
            .id_salt(("adv", self_id))
            .show(ui, |ui| {
                widgets::tri_state(ui, tr("Agent forwarding (keys from the keychain)"), &mut cfg.agent_forwarding, inherit_label);
                widgets::tri_state(ui, tr("Strict host key checking"), &mut cfg.strict_host_key, inherit_label);
                widgets::tri_state(ui, tr("Start this host's port forwarding with its terminal"), &mut cfg.forward_ports_on_connect, inherit_label);
                ui.columns(2, |cols| {
                    widgets::optional_number(&mut cols[0], "Keepalive (s)", &mut cfg.keepalive_secs, "60");
                    widgets::optional_number(&mut cols[1], "Timeout (s)", &mut cfg.timeout_secs, "20");
                });
                ui.label(RichText::new(tr("Startup snippet")).color(theme::TEXT_DIM).size(13.0));
                let snippets = self.vault.snippets();
                let current = cfg
                    .startup_snippet_id
                    .as_deref()
                    .and_then(|s| self.vault.snippet(s))
                    .map(|s| s.display_label())
                    .unwrap_or_else(|| tr("None").into());
                egui::ComboBox::from_id_salt(("startup", self_id))
                    .selected_text(current)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut cfg.startup_snippet_id, None, tr("None"));
                        for (id, s) in &snippets {
                            ui.selectable_value(&mut cfg.startup_snippet_id, Some(id.clone()), s.display_label());
                        }
                    });
                widgets::optional_field(ui, tr("Terminal type"), &mut cfg.term_type, "xterm-256color");
                ui.label(RichText::new(tr("Color scheme")).color(theme::TEXT_DIM).size(13.0));
                egui::ComboBox::from_id_salt(("scheme", self_id))
                    .selected_text(cfg.color_scheme.clone().unwrap_or_else(|| inherit_label.to_string()))
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut cfg.color_scheme, None, inherit_label);
                        for s in crate::settings::COLOR_SCHEMES {
                            ui.selectable_value(&mut cfg.color_scheme, Some(s.name.to_string()), s.name);
                        }
                    });
                ui.label(RichText::new(tr("Backspace sends")).color(theme::TEXT_DIM).size(13.0));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut cfg.backspace, None, inherit_label);
                    ui.selectable_value(&mut cfg.backspace, Some(BackspaceMode::Del), "DEL (^?)");
                    ui.selectable_value(&mut cfg.backspace, Some(BackspaceMode::CtrlH), "Ctrl-H (^H)");
                });
                ui.label(RichText::new(tr("Environment variables")).color(theme::TEXT_DIM).size(13.0));
                let mut rm = None;
                for (i, e) in cfg.env.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}={}", e.name, e.value)).monospace());
                        if icons::button(ui, Icon::Close, 22.0, tr("Remove")).clicked() {
                            rm = Some(i);
                        }
                    });
                }
                if let Some(i) = rm {
                    cfg.env.remove(i);
                }
                if let Some((n, v)) = env_new {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(n).hint_text("NAME").desired_width(110.0));
                        ui.add(egui::TextEdit::singleline(v).hint_text(tr("value")).desired_width(150.0));
                        if ui.button(tr("Add")).clicked() && !n.trim().is_empty() {
                            cfg.env.retain(|e| e.name != n.trim());
                            cfg.env.push(EnvVar { name: n.trim().to_string(), value: v.clone() });
                            n.clear();
                            v.clear();
                        }
                    });
                }
            });
    }

    /// Saves the host being edited when it changed (the panel has no Save
    /// button: edits are kept as they are made).
    pub fn flush_host_draft(&mut self) {
        let Some(Editor::Host { id, draft, .. }) = self.editor.as_mut() else { return };
        if draft.address.trim().is_empty() {
            return;
        }
        let mut h = draft.clone();
        h.address = h.address.trim().to_string();
        // the host may have been dragged to another place while the editor was open
        if let Some(stored) = id.as_deref().and_then(|i| self.vault.host(i)) {
            host_order::keep_order(stored, &mut h);
        }
        let unchanged = id.as_deref().and_then(|i| self.vault.host(i)).map(|stored| *stored == h).unwrap_or(false);
        if unchanged {
            return;
        }
        let new_id = self.vault.put(id.clone(), ItemData::Host(h));
        if let Some(Editor::Host { id, .. }) = self.editor.as_mut() {
            *id = Some(new_id);
        }
    }

    pub fn host_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Host { id, draft, show_pw, env_name, env_value }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut show = *show_pw;
        let mut en = env_name.clone();
        let mut ev = env_value.clone();
        let mut close = false;
        let mut connect = false;
        let mut delete = false;
        let mut duplicate = false;
        let more_key = ui.scope_id().with("host-show-more");
        let mut more = ui.data(|m| m.get_temp::<bool>(more_key).unwrap_or(false));

        // header: title, menu, close
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.label(RichText::new(tr("Host Details")).family(theme::bold()).size(15.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::ChevronRight, 30.0, tr("Close")).clicked() {
                    close = true;
                }
                let menu = icons::button(ui, Icon::Squares, 30.0, tr("More"));
                let popup = ui.make_persistent_id("host-details-menu");
                crate::ui::menu::dropdown(ui, popup, &menu, |ui| {
                    ui.set_min_width(150.0);
                    if id.is_some() && ui.button(tr("Duplicate")).clicked() {
                        duplicate = true;
                    }
                    if id.is_some() && ui.button(tr("Delete")).clicked() {
                        delete = true;
                    }
                    if id.is_none() {
                        ui.label(RichText::new(tr("Enter an address first")).color(theme::TEXT_DIM));
                    }
                });
            });
        });
        let sep = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), sep, egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
        ui.add_space(10.0);

        let bottom = 58.0;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - bottom).max(80.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Address
                detail_card(ui, |ui| {
                    card_title(ui, tr("Address"));
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
                        widgets::os_tile(ui.painter(), r, &d.os);
                        input(ui, None, &mut d.address, tr("IP or hostname"), None);
                    });
                });
                // General
                detail_card(ui, |ui| {
                    card_title(ui, tr("General"));
                    input(ui, None, &mut d.label, tr("Label"), None);
                    let groups = self.vault.groups();
                    let gl = d.group_id.as_deref().and_then(|g| self.vault.group(g)).map(|g| g.label.clone());
                    select_row(ui, "host-group", Icon::Squares, gl.as_deref().unwrap_or(tr("Parent group")), gl.is_none(), "", |ui| {
                        ui.selectable_value(&mut d.group_id, None, tr("No group"));
                        for (gid, g) in &groups {
                            ui.selectable_value(&mut d.group_id, Some(gid.clone()), &g.label);
                        }
                    });
                    let mut tags = d.tags.join(", ");
                    if input(ui, Some(Icon::Tag), &mut tags, tr("Tags"), None).changed() {
                        d.tags = tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
                    }
                    let bs = match d.ssh.backspace {
                        None => tr("Default"),
                        Some(BackspaceMode::Del) => "DEL (^?)",
                        Some(BackspaceMode::CtrlH) => "Ctrl-H (^H)",
                    };
                    select_row(ui, "host-backspace", Icon::Close, tr("Backspace"), true, bs, |ui| {
                        ui.selectable_value(&mut d.ssh.backspace, None, tr("Default"));
                        ui.selectable_value(&mut d.ssh.backspace, Some(BackspaceMode::Del), "DEL (^?)");
                        ui.selectable_value(&mut d.ssh.backspace, Some(BackspaceMode::CtrlH), "Ctrl-H (^H)");
                    });
                });
                // SSH port and credentials
                detail_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("SSH on")).family(theme::bold()).size(14.5));
                        let mut port = d.ssh.port.map(|p| p.to_string()).unwrap_or_default();
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut port)
                                .hint_text("22")
                                .desired_width(70.0)
                                .margin(egui::Margin::symmetric(8, 6)),
                        );
                        if r.changed() {
                            d.ssh.port = port.trim().parse().ok();
                        }
                        ui.label(RichText::new(tr("port")).family(theme::bold()).size(14.5));
                    });
                    divider(ui);
                    card_title(ui, tr("Credentials"));
                    let mut user = d.ssh.username.clone().unwrap_or_default();
                    if input(ui, Some(Icon::User), &mut user, tr("Username"), None).changed() {
                        d.ssh.username = if user.trim().is_empty() { None } else { Some(user) };
                    }
                    let mut pw = d.ssh.password.clone().unwrap_or_default();
                    if input(ui, Some(Icon::Lock), &mut pw, tr("Password"), Some(&mut show)).changed() {
                        d.ssh.password = if pw.is_empty() { None } else { Some(pw) };
                    }
                    // key and identity
                    let keys = self.vault.keys();
                    let ids = self.vault.identities();
                    let chosen = d
                        .ssh
                        .key_id
                        .as_deref()
                        .and_then(|k| self.vault.key(k))
                        .map(|k| format!("Key: {}", k.label))
                        .or_else(|| d.ssh.identity_id.as_deref().and_then(|i| self.vault.identity(i)).map(|i| format!("Identity: {}", i.display_label())));
                    let text = chosen.clone().unwrap_or_else(|| tr("+  SSH ID, Key, Certificate").into());
                    let key_resp = ui.add(egui::Label::new(RichText::new(text).color(if chosen.is_some() { theme::TEXT } else { theme::TEXT_DIM }).size(13.0)).sense(egui::Sense::click()));
                    let kp = ui.make_persistent_id("host-key-pick");
                    crate::ui::menu::dropdown(ui, kp, &key_resp, |ui| {
                        ui.set_min_width(240.0);
                        if ui.button(tr("No key or identity")).clicked() {
                            d.ssh.key_id = None;
                            d.ssh.identity_id = None;
                        }
                        if !keys.is_empty() {
                            ui.separator();
                        }
                        for (kid, k) in &keys {
                            if ui.button(crate::trf!("Key  {va}  ({vb})", va = k.label, vb = k.key_type)).clicked() {
                                d.ssh.key_id = Some(kid.clone());
                            }
                        }
                        if !ids.is_empty() {
                            ui.separator();
                        }
                        for (iid, i) in &ids {
                            if ui.button(crate::trf!("Identity  {va}  ({vb})", va = i.display_label(), vb = i.auth_summary())).clicked() {
                                d.ssh.identity_id = Some(iid.clone());
                            }
                        }
                    });
                    divider(ui);
                    let label = if more { tr("Show less  ⌃") } else { tr("Show more  ⌄") };
                    if ui.add(egui::Label::new(RichText::new(label).color(theme::TEXT_DIM).size(13.0)).sense(egui::Sense::click())).clicked() {
                        more = !more;
                    }
                    if more {
                        ui.add_space(6.0);
                        let inherit = if d.group_id.is_some() { tr("From group") } else { tr("Default") };
                        self.ssh_more_form(ui, &mut d.ssh, inherit, id.as_deref(), Some((&mut en, &mut ev)));
                        ui.add_space(6.0);
                        ui.label(RichText::new(tr("Notes")).color(theme::TEXT_DIM).size(13.0));
                        ui.add(egui::TextEdit::multiline(&mut d.notes).desired_rows(3).desired_width(f32::INFINITY));
                        // the terminal theme, as a small preview card (last
                        // in the expanded list)
                        ui.add_space(8.0);
                        let scheme_name = d.ssh.color_scheme.clone().unwrap_or_else(|| self.settings.color_scheme.clone());
                        let scheme = crate::settings::scheme(&scheme_name);
                        ui.horizontal(|ui| {
                            theme_preview(ui, scheme);
                            egui::ComboBox::from_id_salt("host-theme")
                                .selected_text(RichText::new(scheme.name).size(14.5))
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut d.ssh.color_scheme, None, tr("Default"));
                                    for s in crate::settings::COLOR_SCHEMES {
                                        ui.selectable_value(&mut d.ssh.color_scheme, Some(s.name.to_string()), s.name);
                                    }
                                });
                        });
                    }
                });
                // Telnet
                if let Some(t) = d.telnet.as_mut() {
                    let mut remove = false;
                    detail_card(ui, |ui| {
                        ui.horizontal(|ui| {
                            card_title(ui, tr("Telnet"));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if icons::button(ui, Icon::Trash, 26.0, tr("Remove Telnet")).clicked() {
                                    remove = true;
                                }
                            });
                        });
                        let mut port = t.port.map(|p| p.to_string()).unwrap_or_default();
                        if input(ui, None, &mut port, "Port 23", None).changed() {
                            t.port = port.trim().parse().ok();
                        }
                        let mut tu = t.username.clone().unwrap_or_default();
                        if input(ui, Some(Icon::User), &mut tu, tr("Username (optional)"), None).changed() {
                            t.username = if tu.trim().is_empty() { None } else { Some(tu) };
                        }
                    });
                    if remove {
                        d.telnet = None;
                    }
                } else {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), egui::Sense::click());
                    ui.painter().rect_filled(r, 10.0, anim::hover_fill(ui, &resp, theme::CARD, theme::CARD_HOVER));
                    let g = ui.painter().layout_no_wrap(tr("Add Telnet").into(), egui::FontId::new(15.0, theme::bold()), theme::TEXT);
                    let total = 22.0 + 8.0 + g.size().x;
                    let x0 = r.center().x - total / 2.0;
                    let c = egui::pos2(x0 + 11.0, r.center().y);
                    ui.painter().circle_stroke(c, 9.0, egui::Stroke::new(1.5_f32, theme::TEXT));
                    icons::paint(ui.painter(), egui::Rect::from_center_size(c, vec2(10.0, 10.0)), Icon::Plus, theme::TEXT);
                    ui.painter().galley(egui::pos2(x0 + 30.0, r.center().y - g.size().y / 2.0), g, theme::TEXT);
                    if resp.clicked() {
                        d.telnet = Some(TelnetConfig::default());
                    }
                }
            });

        // Connect, pinned at the bottom
        ui.add_space(8.0);
        let valid = !d.address.trim().is_empty();
        let (br, bresp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), egui::Sense::click());
        let fill = if !valid { theme::BUTTON } else { anim::hover_fill(ui, &bresp, theme::ACCENT, theme::ACCENT_HOVER) };
        ui.painter().rect_filled(if valid { widgets::pressed_rect(&bresp, br) } else { br }, 8.0, fill);
        ui.painter().text(br.center(), egui::Align2::CENTER_CENTER, tr("Connect"), egui::FontId::new(15.5, theme::bold()), egui::Color32::WHITE);
        if valid && bresp.clicked() {
            connect = true;
        }

        ui.data_mut(|m| m.insert_temp(more_key, more));
        if let Some(Editor::Host { draft, show_pw, env_name, env_value, .. }) = self.editor.as_mut() {
            *draft = d.clone();
            *show_pw = show;
            *env_name = en;
            *env_value = ev;
        }
        // keep edits once the person is not typing (and always before leaving)
        let typing = ui.ctx().egui_wants_keyboard_input();
        if !typing || close || connect || duplicate {
            self.flush_host_draft();
        }
        let id = match self.editor.as_ref() {
            Some(Editor::Host { id, .. }) => id.clone(),
            _ => id,
        };
        if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: crate::trf!("host \"{va}\"", va = d.display_label()) });
            }
        } else if duplicate {
            if let Some(i) = id {
                self.duplicate_host(&i);
            }
        } else if connect {
            self.editor = None;
            if let Some(i) = id {
                self.connect_host(&i, None);
            }
        } else if close {
            self.editor = None;
        }
    }

    pub fn group_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Group { id, draft, show_pw }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut show = *show_pw;
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Edit group") } else { tr("New group") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Name"), &mut d.label, tr("Production"));
        ui.label(RichText::new(tr("Parent group")).color(theme::TEXT_DIM).size(13.0));
        let groups: Vec<(Id, Group)> = self
            .vault
            .groups()
            .into_iter()
            .filter(|(gid, _)| {
                Some(gid.as_str()) != id.as_deref()
                    && !self.vault.group_chain(Some(gid)).iter().any(|(c, _)| Some(c.as_str()) == id.as_deref())
            })
            .collect();
        let gl = d
            .parent_id
            .as_deref()
            .and_then(|g| self.vault.group(g))
            .map(|g| g.label.clone())
            .unwrap_or_else(|| tr("None").into());
        egui::ComboBox::from_id_salt("group-parent")
            .selected_text(gl)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut d.parent_id, None, tr("None"));
                for (gid, g) in &groups {
                    ui.selectable_value(&mut d.parent_id, Some(gid.clone()), &g.label);
                }
            });
        widgets::subtle(ui, tr("Hosts in this group use these settings unless they set their own."));
        let inherit = if d.parent_id.is_some() { tr("From parent") } else { tr("Default") };
        self.ssh_config_form(ui, &mut d.ssh, &mut show, inherit, id.as_deref(), None);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!d.label.trim().is_empty(), egui::Button::new(RichText::new(tr("Save")).color(egui::Color32::WHITE).family(theme::bold())).fill(theme::ACCENT).min_size(vec2(90.0, 34.0))).clicked() {
                save = true;
            }
            if id.is_some() && widgets::danger(ui, tr("Delete")).clicked() {
                delete = true;
            }
        });
        if let Some(Editor::Group { draft, show_pw, .. }) = self.editor.as_mut() {
            *draft = d.clone();
            *show_pw = show;
        }
        if save {
            self.vault.put(id, ItemData::Group(d));
            self.editor = None;
        } else if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: crate::trf!("group \"{va}\" (its hosts are kept)", va = d.label) });
            }
        } else if close {
            self.editor = None;
        }
    }

    /// Imports hosts (and their key files) from the OpenSSH client config.
    pub fn import_ssh_config(&mut self) {
        let Some(home) = dirs::home_dir() else { return };
        let path = home.join(".ssh").join("config");
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.dialog = Some(Dialog::Message { title: tr("Nothing to import").into(), text: crate::trf!("{va} was not found.", va = path.display()) });
            return;
        };
        let entries = crate::import::parse_ssh_config(&text);
        let mut by_alias: std::collections::HashMap<String, Id> = std::collections::HashMap::new();
        let existing = self.vault.hosts();
        let mut added = 0;
        for e in &entries {
            if existing.iter().any(|(_, h)| h.label == e.alias) {
                continue;
            }
            let mut h = Host { label: e.alias.clone(), address: e.hostname.clone().unwrap_or_else(|| e.alias.clone()), ..Default::default() };
            h.ssh.username = e.user.clone();
            h.ssh.port = e.port.filter(|p| *p != DEFAULT_SSH_PORT);
            if let Some(kf) = &e.identity_file {
                let p = crate::import::expand_home(kf);
                if let Ok(text) = std::fs::read_to_string(&p) {
                    let key = SshKey { label: crate::trf!("{va} key", va = e.alias), private_key: text, ..Default::default() };
                    let key = crate::keys::complete(key.clone()).unwrap_or(key);
                    let kid = self.vault.put(None, ItemData::Key(key));
                    h.ssh.key_id = Some(kid);
                }
            }
            let id = self.vault.put(None, ItemData::Host(h));
            by_alias.insert(e.alias.clone(), id);
            added += 1;
        }
        // resolve ProxyJump aliases to imported hosts
        for e in &entries {
            let (Some(id), Some(jumps)) = (by_alias.get(&e.alias), &e.proxy_jump) else { continue };
            let ids: Vec<Id> = jumps.iter().filter_map(|j| by_alias.get(j).cloned()).collect();
            if ids.is_empty() {
                continue;
            }
            if let Some(mut h) = self.vault.host(id).cloned() {
                h.ssh.jump_hosts = ids;
                self.vault.put(Some(id.clone()), ItemData::Host(h));
            }
        }
        self.toast(&crate::trf!("Imported {added} host(s) from {va}.", added = added, va = path.display()));
    }
}

#[cfg(test)]
mod group_card_tests {
    use super::*;

    fn host(label: &str) -> (Id, Host) {
        (label.to_string(), Host { label: label.into(), ..Default::default() })
    }

    fn used(pairs: &[(&str, i64)]) -> HashMap<String, i64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn a_group_lists_its_most_used_hosts_first() {
        let u = used(&[("web", 10), ("db", 30), ("cache", 20)]);
        let order = host_order::group_order(vec![host("web"), host("db"), host("backup"), host("cache")], &u);
        let names: Vec<&str> = order.iter().take(GROUP_PREVIEW).map(|(_, h)| h.label.as_str()).collect();
        assert_eq!(names, ["db", "cache", "web"]);
        assert_eq!(order.len(), 4);
        // never used: by name
        let order = host_order::group_order(vec![host("Zeta"), host("alpha")], &HashMap::new());
        assert_eq!(order[0].1.label, "alpha");
        // placed by hand: the card lists those first, in their order
        let mut placed = vec![host("web"), host("db"), host("backup"), host("cache")];
        placed[2].1.position = Some(1.0);
        placed[0].1.position = Some(2.0);
        let order = host_order::group_order(placed, &u);
        let names: Vec<&str> = order.iter().take(GROUP_PREVIEW).map(|(_, h)| h.label.as_str()).collect();
        assert_eq!(names, ["backup", "web", "db"]);
    }

    #[test]
    fn recently_connected_shows_only_used_hosts_newest_first() {
        let u = used(&[("web", 10), ("db", 30)]);
        let recent = recent_hosts(vec![host("web"), host("db"), host("backup")], &u, 6);
        let names: Vec<&str> = recent.iter().map(|(_, h)| h.label.as_str()).collect();
        assert_eq!(names, ["db", "web"]);
        assert_eq!(recent_hosts(vec![host("web"), host("db")], &u, 1).len(), 1, "one row at most");
        assert!(recent_hosts(vec![host("web")], &HashMap::new(), 6).is_empty());
    }

    #[test]
    fn a_row_of_cards_is_as_tall_as_its_longest_list() {
        assert_eq!(group_card_height(0, false), widgets::CARD_HEIGHT);
        assert!(group_card_height(3, true) > group_card_height(3, false));
        assert!(group_card_height(2, false) < group_card_height(3, false));
    }
}

/// A small round button for a favourite (star) or a recently used host (clock).
fn quick_chip(ui: &mut Ui, label: &str, fav: bool) -> egui::Response {
    let shown: String = if label.chars().count() > 22 { format!("{}…", label.chars().take(21).collect::<String>()) } else { label.to_string() };
    let g = ui.painter().layout_no_wrap(shown, egui::FontId::proportional(13.5), theme::TEXT);
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0 + g.size().x + 12.0, 30.0), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, 15.0, if resp.hovered() { theme::CARD_HOVER } else { theme::CARD });
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), vec2(13.0, 13.0));
    icons::paint(p, icon, if fav { Icon::Star } else { Icon::Clock }, if fav { theme::WARN } else { theme::TEXT_DIM });
    p.galley(egui::pos2(rect.left() + 29.0, rect.center().y - g.size().y / 2.0), g, theme::TEXT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Connects to `address:port` and says how long it took, or why it did not work.
pub fn probe_port(address: &str, port: u16, timeout: std::time::Duration) -> Result<u128, String> {
    use std::net::ToSocketAddrs;
    let started = std::time::Instant::now();
    let addr = (address, port).to_socket_addrs().map_err(|e| format!("name not found: {e}"))?.next().ok_or_else(|| "no address found".to_string())?;
    std::net::TcpStream::connect_timeout(&addr, timeout).map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { "no answer in time".to_string() } else { e.to_string() })?;
    Ok(started.elapsed().as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_test_tells_open_from_closed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().unwrap().port();
        assert!(probe_port("127.0.0.1", port, std::time::Duration::from_secs(2)).is_ok(), "an open port answers");
        drop(listener);
        assert!(probe_port("127.0.0.1", port, std::time::Duration::from_secs(2)).is_err(), "a closed port does not");
        assert!(probe_port("nonexistent.invalid", 22, std::time::Duration::from_secs(2)).is_err(), "a name that does not exist");
    }
}

/// Whether a host answered on its SSH port the last time it was tried.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    pub up: bool,
    pub ms: Option<u128>,
}

impl ShellportApp {
    /// While the Hosts page is open, tries every 45 seconds (in the background, a few at a
    /// time) whether the hosts answer on their SSH port. Hosts behind a jump host or a proxy
    /// cannot be tried from here and are skipped.
    pub fn poll_reachability(&mut self) {
        use std::sync::atomic::Ordering;
        if !self.settings.host_status_dots || self.screenshot.is_some() || !(self.screen == crate::app::Screen::Vault && self.section == crate::app::Section::Hosts) {
            return;
        }
        let now = self.now();
        if self.reach_busy.load(Ordering::Relaxed) || now - self.reach_started < 45.0 {
            return;
        }
        self.reach_started = now;
        let mut targets: Vec<(String, String, u16)> = Vec::new();
        for (id, h) in self.vault.hosts() {
            let cfg = self.vault.effective_ssh(&h);
            if !h.ssh_enabled || h.address.trim().is_empty() || !cfg.jump_hosts.is_empty() || cfg.proxy.is_some() {
                continue;
            }
            targets.push((id, h.address.trim().to_string(), cfg.port.unwrap_or(DEFAULT_SSH_PORT)));
            if targets.len() >= 80 {
                break;
            }
        }
        if targets.is_empty() {
            return;
        }
        self.reach_busy.store(true, Ordering::Relaxed);
        let (map, busy, ctx) = (self.reach.clone(), self.reach_busy.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            for chunk in targets.chunks(8) {
                let jobs: Vec<_> = chunk
                    .iter()
                    .cloned()
                    .map(|(id, addr, port)| {
                        let map = map.clone();
                        std::thread::spawn(move || {
                            let r = probe_port(&addr, port, std::time::Duration::from_secs(2));
                            if let Ok(mut m) = map.lock() {
                                m.insert(id, Reach { up: r.is_ok(), ms: r.ok() });
                            }
                        })
                    })
                    .collect();
                for j in jobs {
                    let _ = j.join();
                }
            }
            busy.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// The dot of a host that is not connected: green answers, red does not.
    pub fn reach_color(&self, id: &str) -> Option<egui::Color32> {
        if !self.settings.host_status_dots {
            return None;
        }
        let r = self.reach.lock().ok()?.get(id).copied()?;
        Some(if r.up { theme::OK.gamma_multiply(0.6) } else { theme::ERROR.gamma_multiply(0.7) })
    }

    fn reach_text(&self, id: &str) -> String {
        match self.settings.host_status_dots.then(|| self.reach.lock().ok().and_then(|m| m.get(id).copied())).flatten() {
            Some(Reach { up: true, ms: Some(ms) }) => format!("  ·  answers ({ms} ms)"),
            Some(Reach { up: true, .. }) => "  ·  answers".to_string(),
            Some(_) => "  ·  does not answer".to_string(),
            None => String::new(),
        }
    }

    /// Writes the list of open host tabs when it changed, so the next start can offer them.
    pub fn track_session(&mut self) {
        if !self.session_prompted || self.screenshot.is_some() {
            return;
        }
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|t| match &t.source {
                crate::app::TabSource::Host { host_id, .. } if t.joined.is_none() => Some(host_id.clone()),
                _ => None,
            })
            .collect();
        if ids != self.saved_tabs {
            if let Ok(text) = serde_json::to_string(&ids) {
                let _ = crate::paths::write_atomic(&crate::paths::session_file(), text.as_bytes());
            }
            self.saved_tabs = ids;
        }
    }

    /// At start: offers the host tabs that were open last time (never connects by itself).
    pub fn offer_restore(&mut self) {
        if !self.settings.restore_tabs || self.screenshot.is_some() {
            self.session_prompted = true;
            return;
        }
        let ids: Vec<String> = std::fs::read_to_string(crate::paths::session_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        self.saved_tabs = ids.clone();
        let hosts: Vec<(Id, String)> = ids.into_iter().filter_map(|id| self.vault.host(&id).map(|h| (id.clone(), h.display_label().to_string()))).collect();
        if hosts.is_empty() || !self.tabs.is_empty() {
            self.session_prompted = true;
            return;
        }
        self.dialog = Some(Dialog::RestoreTabs { hosts });
    }
}
