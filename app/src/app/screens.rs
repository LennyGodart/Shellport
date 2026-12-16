//! The main screens: a terminal tab, the vault pages, and the header and
//! toolbar the pages share.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    pub(super) fn terminal_screen(&mut self, ui: &mut egui::Ui, tab_id: u64) {
        let ctx = ui.ctx().clone();
        if self.term_panel {
            self.term_side_panel(ui, tab_id);
        }
        // terminals sharing one window: a tab that was closed leaves its place, and a layout of
        // one tab is no layout
        if let Some(t) = self.tiles.take() {
            let alive: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
            self.tiles = t.retain(&|id| alive.contains(&id)).filter(|n| matches!(n, crate::ui::tiling::Node::Split { .. }));
        }
        let layout = self.tiles.clone().filter(|n| n.contains(tab_id));
        let settings = self.settings.clone();
        let broadcasting = self.tabs.iter().filter(|t| t.view.broadcast).count();
        // files dragged over the window, or dropped onto it this frame
        // (Windows and X11; Wayland does not hand them over)
        let (hovering, dropped, pointer) = ui.input(|i| {
            let dropped: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (!i.raw.hovered_files.is_empty(), dropped, i.pointer.latest_pos())
        });
        let mut drop_target = tab_id;
        let mut results: Vec<(u64, TermAction, BarAction)> = Vec::new();
        let mut panes_now: Vec<(u64, Rect)> = Vec::new();
        let mut clicked_pane: Option<u64> = None;
        let mut resize: Option<(Vec<usize>, usize, f32, f32)> = None;
        // a tab dragged from the tab bar: it lands on a side of the terminal under the pointer
        let drag = super::chrome::tab_drag(&ctx).or(self.demo_drag);
        let mut dropped_tab: Option<(u64, u64, crate::ui::tiling::Edge)> = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::MAIN_BG)).show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let (panes, dividers) = match &layout {
                Some(n) => n.layout(full),
                None => (vec![(tab_id, full)], Vec::new()),
            };
            // the pane under the pointer takes dropped files (the focused one when the window
            // does not say where the pointer is)
            drop_target = pointer
                .and_then(|p| panes.iter().find(|(_, r)| r.contains(p)).map(|(id, _)| *id))
                .or_else(|| panes.iter().map(|(id, _)| *id).find(|id| self.tabs.iter().any(|t| t.id == *id && t.view.focused)))
                .unwrap_or(tab_id);
            for (id, rect) in &panes {
                // each terminal has ids of its own: with the same ones, two terminals would share
                // one keyboard focus and every key would be typed twice
                let mut pane = ui.new_child(egui::UiBuilder::new().max_rect(*rect).id_salt(("terminal-pane", *id)).layout(egui::Layout::top_down(egui::Align::Min)));
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == *id) else { continue };
                tab.view.panes = panes.len();
                tab.view.broadcast_peers = broadcasting;
                tab.view.title = tab.title.clone();
                tab.view.tmux_offer = settings.feature_tmux && matches!(&tab.source, TabSource::Host { host_id, .. } if !settings.tmux_hosts.iter().any(|h| h == host_id));
                let scheme = crate::settings::scheme(&tab.scheme);
                let mut bar = BarAction::None;
                if tab.share.is_some() || tab.joined.is_some() {
                    bar = share_bar(&mut pane, tab, scheme);
                }
                let action = terminal_view::show(&mut pane, &tab.handle, &mut tab.view, &settings, scheme, tab.backspace);
                if tab.view.clicked {
                    clicked_pane = Some(*id);
                }
                if hovering && *id == drop_target {
                    let text = if tab.view.can_upload { tr("Drop to upload to the host") } else { tr("Drop to insert the paths") };
                    let p = pane.painter();
                    p.rect_filled(*rect, 0.0, Color32::from_black_alpha(150));
                    p.rect_stroke(rect.shrink(6.0), 10.0, egui::Stroke::new(2.0_f32, theme::ACCENT), egui::StrokeKind::Inside);
                    p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(18.0), Color32::WHITE);
                }
                let title = tab.handle.state.locked().parser.screen().title().to_string();
                if !title.trim().is_empty() && title.len() < 80 {
                    tab.title = title;
                }
                results.push((*id, action, bar));
            }
            if panes.len() > 1 {
                // the active terminal wears a thin frame
                if let Some((_, r)) = panes.iter().find(|(id, _)| *id == tab_id) {
                    ui.painter().rect_stroke(*r, 0.0, egui::Stroke::new(1.5_f32, theme::ACCENT), egui::StrokeKind::Inside);
                }
                // the strips between them: drag to change the sizes
                for d in &dividers {
                    let row = d.axis == crate::ui::tiling::Axis::Row;
                    let r = ui.interact(d.rect, ui.scope_id().with(("tile-divider", d.path.clone(), d.index)), Sense::drag());
                    let lit = r.hovered() || r.dragged();
                    if lit {
                        ui.ctx().set_cursor_icon(if row { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
                    }
                    let c = d.rect.center();
                    let line = if row { [pos2(c.x, d.rect.top()), pos2(c.x, d.rect.bottom())] } else { [pos2(d.rect.left(), c.y), pos2(d.rect.right(), c.y)] };
                    ui.painter().line_segment(line, egui::Stroke::new(if lit { 2.5_f32 } else { 1.0_f32 }, if lit { theme::ACCENT } else { theme::SIDEBAR_BORDER }));
                    if r.dragged() {
                        let delta = if row { r.drag_delta().x } else { r.drag_delta().y };
                        resize = Some((d.path.clone(), d.index, delta, d.usable));
                    }
                }
            }
            // a tab being pulled into the window shows where it would go
            if let Some(d) = drag.filter(|d| full.contains(d.pos)) {
                if let Some((target, rect)) = panes.iter().find(|(id, r)| r.contains(d.pos) && *id != d.id) {
                    let edge = crate::ui::tiling::nearest_edge(*rect, d.pos);
                    let zone = crate::ui::tiling::drop_zone(*rect, edge);
                    let p = ui.painter();
                    p.rect_filled(zone, 8.0, theme::ACCENT.gamma_multiply(0.28));
                    p.rect_stroke(zone, 8.0, egui::Stroke::new(2.0_f32, theme::ACCENT), egui::StrokeKind::Inside);
                    p.text(zone.center(), Align2::CENTER_CENTER, tr("Release to show it here"), FontId::proportional(14.0), Color32::WHITE);
                    if d.released {
                        dropped_tab = Some((*target, d.id, edge));
                    }
                }
            }
            panes_now = panes;
        });
        self.pane_rects = panes_now;
        if let Some((path, index, delta, usable)) = resize {
            if let Some(t) = self.tiles.as_mut() {
                t.resize(&path, index, delta, usable);
                ctx.request_repaint();
            }
        }
        if let Some((target, tab, edge)) = dropped_tab {
            egui::DragAndDrop::clear_payload(&ctx);
            if self.settings.feature_split {
                self.tile_drop(target, tab, edge);
            }
        }
        // a click in another terminal of the window makes its tab the active one
        if let Some(id) = clicked_pane {
            if id != tab_id && layout.is_some() {
                self.screen = Screen::Tab(id);
            }
        }
        // what was typed in a broadcasting tab goes to the others too
        let typed: Vec<(u64, Vec<u8>)> = self
            .tabs
            .iter_mut()
            .filter(|t| !t.view.broadcast_out.is_empty())
            .map(|t| (t.id, std::mem::take(&mut t.view.broadcast_out)))
            .collect();
        for (from, bytes) in typed {
            for t in self.tabs.iter_mut().filter(|t| t.view.broadcast && t.id != from) {
                if t.handle.status() == TermStatus::Connected {
                    t.handle.send(bytes.clone());
                    t.view.scroll = 0;
                }
            }
        }
        for (id, action, bar) in results {
            self.term_action(id, action);
            self.bar_action(id, bar);
        }
        if !dropped.is_empty() && self.dialog.is_none() {
            self.files_for_tab(drop_target, dropped);
        }
    }

    fn term_action(&mut self, tab_id: u64, action: TermAction) {
        match action {
            TermAction::Reconnect => {
                // while it reconnects by itself, the next attempt starts now
                let waiting = self.tabs.iter_mut().find(|t| t.id == tab_id).and_then(|t| t.auto.next_at.as_mut().map(|at| *at = 0.0));
                if waiting.is_none() {
                    self.reconnect_tab(tab_id, false);
                }
            }
            TermAction::StopReconnect => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.auto.stopped = true;
                    t.auto.next_at = None;
                }
            }
            TermAction::Close => self.request_close_tab(tab_id),
            TermAction::OpenSnippets => self.dialog = Some(Dialog::SnippetPicker { tab: tab_id }),
            TermAction::EditHost => {
                let host = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| match &t.source {
                    TabSource::Host { host_id, .. } => Some(host_id.clone()),
                    _ => None,
                });
                if let Some(h) = host {
                    self.screen = Screen::Vault;
                    self.section = Section::Hosts;
                    self.edit_host(&h);
                }
            }
            TermAction::Share => self.start_sharing(tab_id),
            TermAction::SplitRight => self.split_new(tab_id),
            TermAction::SplitWith => self.dialog = Some(Dialog::SplitWith { tab: tab_id, filter: String::new() }),
            TermAction::CloseSplit => self.close_split(tab_id),
            TermAction::BroadcastAll => {
                for t in &mut self.tabs {
                    t.view.broadcast = true;
                }
            }
            TermAction::BroadcastOff => {
                for t in &mut self.tabs {
                    t.view.broadcast = false;
                }
            }
            TermAction::UploadFiles => {
                if let Some(files) = rfd::FileDialog::new().set_title(tr("Files to upload")).pick_files() {
                    self.files_for_tab(tab_id, files);
                }
            }
            TermAction::Explain(text) => self.explain_with_ai(tab_id, text),
            TermAction::EnableTmux => {
                let host = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| match &t.source {
                    TabSource::Host { host_id, .. } => Some(host_id.clone()),
                    _ => None,
                });
                if let Some(h) = host {
                    if !self.settings.tmux_hosts.contains(&h) {
                        self.settings.tmux_hosts.push(h);
                    }
                    self.toast("tmux is on for this host: from now on a running command survives a dropped line.");
                    self.reconnect_tab(tab_id, false);
                }
            }
            TermAction::None => {}
        }
    }

    fn bar_action(&mut self, tab_id: u64, bar: BarAction) {
        match bar {
            BarAction::StopSharing => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    if let Some(ShareUi::Active(s)) = t.share.take() {
                        s.stop();
                    }
                }
                self.toast(tr("Sharing stopped. The code no longer works."));
            }
            BarAction::Copied => self.toast("Code copied. Send it to your helper."),
            BarAction::CopiedLink => self.toast("Link copied. It opens in any browser, or your helper pastes it into Shellport. They must be able to reach the address in it (same network or VPN)."),
            BarAction::Leave => self.close_tab(tab_id),
            BarAction::None => {}
        }
    }

    pub(super) fn vault_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        self.sidebar(ui);
        if self.editor.is_some() {
            // the host panel scrolls by itself and keeps Connect at the bottom
            let host = matches!(self.editor, Some(Editor::Host { .. }));
            egui::Panel::right("editor")
                .exact_size(theme::EDITOR_WIDTH)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme::MAIN_BG)
                        .inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 14 })
                        .stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER)),
                )
                .show(ui, |ui| {
                    // the panel stands at once; its content slides in
                    let t = anim::appear(ctx, egui::Id::unique("editor-panel"), self.editor_key(), anim::PANEL);
                    anim::enter_ui(ui, t, vec2(10.0, 0.0), |ui| {
                        if host {
                            self.editor_panel(ui);
                        } else {
                            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                                self.editor_panel(ui);
                            });
                        }
                    });
                });
        }
        let page = egui::Id::unique(("vault", self.section, &self.open_group)).value();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::MAIN_BG))
            .show(ui, |ui| {
                let t = anim::appear(ctx, egui::Id::unique("page"), page, anim::ENTER);
                anim::enter_ui(ui, t, vec2(0.0, 6.0), |ui| match self.section {
                    Section::Hosts => self.page_hosts(ui),
                    Section::Keychain => self.page_keychain(ui),
                    Section::PortForwarding => self.page_forwarding(ui),
                    Section::Snippets => self.page_snippets(ui),
                    Section::KnownHosts => self.page_known_hosts(ui),
                    Section::Logs => self.page_logs(ui),
                    Section::Settings => self.page_settings(ui),
                });
            });
    }

    /// Which editor is open (its kind and item), so the panel's content
    /// slides in again when another one opens.
    pub(super) fn editor_key(&self) -> u64 {
        let item: Option<&Id> = match &self.editor {
            Some(Editor::Host { id, .. })
            | Some(Editor::Group { id, .. })
            | Some(Editor::Key { id, .. })
            | Some(Editor::Identity { id, .. })
            | Some(Editor::Rule { id, .. })
            | Some(Editor::Snippet { id, .. })
            | Some(Editor::Package { id, .. }) => id.as_ref(),
            Some(Editor::GenerateKey { .. }) | None => None,
        };
        let kind = self.editor.as_ref().map(std::mem::discriminant);
        egui::Id::unique((kind, item)).value()
    }

    /// Header strip shared by the vault pages: search field + toolbar.
    /// The bar at the top of the vault pages other than Hosts: their buttons
    /// on the left and a search button on the right that opens a search
    /// field below (only Hosts shows the field always).
    pub fn page_toolbar(&mut self, ui: &mut egui::Ui, placeholder: &str, toolbar: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let key = egui::Id::unique(("page-search-open", placeholder));
        let mut open = ui.data(|m| m.get_temp::<bool>(key).unwrap_or(false)) || !self.search.is_empty();
        let mut just_opened = false;
        egui::Frame::new()
            .fill(theme::HEADER_BG)
            .inner_margin(egui::Margin { left: 12, right: 14, top: 10, bottom: 10 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    toolbar(self, ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::button(ui, Icon::Search, 32.0, tr("Search")).clicked() {
                            open = !open;
                            just_opened = open;
                            if !open {
                                self.search.clear();
                            }
                        }
                    });
                });
                if open {
                    ui.add_space(8.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::hover());
                    ui.painter().rect_filled(rect, 6.0, theme::FIELD_BG);
                    let edit_rect = rect.shrink2(vec2(11.0, 3.0));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    let r = child.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text(RichText::new(crate::lang::tr(placeholder)).color(theme::TEXT_DIM).size(14.5))
                            .font(FontId::new(14.5, egui::FontFamily::Proportional))
                            .frame(egui::Frame::NONE)
                            .desired_width(edit_rect.width()),
                    );
                    if just_opened {
                        r.request_focus();
                    }
                }
            });
        ui.data_mut(|m| m.insert_temp(key, open));
    }

    pub fn page_header(&mut self, ui: &mut egui::Ui, placeholder: &str, with_connect: bool, toolbar: impl FnOnce(&mut Self, &mut egui::Ui)) {
        egui::Frame::new()
            .fill(theme::HEADER_BG)
            .inner_margin(egui::Margin { left: 9, right: 9, top: 9, bottom: 8 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::hover());
                ui.painter().rect_filled(rect, 6.0, theme::FIELD_BG);
                let connect_w = if with_connect { 78.0 } else { 0.0 };
                let edit_rect = Rect::from_min_max(pos2(rect.left() + 11.0, rect.top() + 3.0), pos2(rect.right() - connect_w - 10.0, rect.bottom() - 3.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let te = egui::TextEdit::singleline(&mut self.search)
                    .hint_text(RichText::new(crate::lang::tr(placeholder)).color(theme::TEXT_DIM).size(14.5))
                    .font(FontId::new(14.5, egui::FontFamily::Proportional))
                    .frame(egui::Frame::NONE)
                    .desired_width(edit_rect.width());
                let r = child.add(te);
                if std::mem::take(&mut self.focus_search) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if with_connect {
                    let br = Rect::from_min_size(pos2(rect.right() - connect_w - 4.0, rect.top() + 4.0), vec2(connect_w, 27.0));
                    // a sharing code joins that shared session instead
                    let is_code = crate::share::looks_like_code(&self.search) || crate::share::looks_like_link(&self.search);
                    let enabled = is_code || looks_like_address(&self.search);
                    let resp = ui.interact(br, ui.scope_id().with("connect-btn"), Sense::click());
                    let fill = if enabled && resp.hovered() {
                        theme::ACCENT_HOVER
                    } else if enabled {
                        theme::ACCENT
                    } else {
                        Color32::from_rgb(0x4b, 0x4f, 0x62)
                    };
                    ui.painter().rect_filled(br, 5.0, fill);
                    ui.painter().text(
                        br.center(),
                        Align2::CENTER_CENTER,
                        crate::lang::tr(if is_code { "Join" } else { "Connect" }),
                        FontId::new(14.0, theme::bold()),
                        if enabled { Color32::WHITE } else { Color32::from_rgb(0x6f, 0x73, 0x84) },
                    );
                    if (resp.clicked() || enter) && enabled {
                        let text = self.search.clone();
                        if self.quick_connect(&text) {
                            self.search.clear();
                        }
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    toolbar(self, ui);
                });
            });
    }
}
