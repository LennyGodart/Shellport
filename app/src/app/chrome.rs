//! The window around the pages: the tab bar with the window buttons, the
//! sync badge and the sidebar.

use super::*;
use crate::i18n::tr;

impl ShellportApp {
    /// Window shortcuts, taken before a terminal sees the keys (plain Ctrl+T
    /// and Ctrl+W stay with the shell, where Ctrl+W deletes a word):
    /// Ctrl+Tab / Ctrl+Shift+Tab next / previous tab, Ctrl+Shift+T a new
    /// connection (the hosts page, typing goes into its search field),
    /// Ctrl+Shift+W closes the focused terminal, Ctrl+Shift+D splits it (a
    /// new session beside it), Ctrl+Shift+1 … 9 open that terminal tab,
    /// Ctrl+Shift+S picks a snippet for it, Ctrl+Shift+B switches its
    /// broadcast on or off.
    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || !self.prompts.is_empty() || !self.settings.tab_shortcuts {
            return;
        }
        let Shortcuts { previous, next, new_tab, close, digit, split, assistant, snippets, broadcast } = ctx.input_mut(take_shortcuts);
        let mut target = None;
        if previous || next {
            // a split view counts once
            let mut order = vec![Screen::Vault, Screen::Sftp];
            order.extend(self.tabs.iter().filter(|t| self.group_main(t.id) == t.id).map(|t| Screen::Tab(t.id)));
            let current = match self.screen {
                Screen::Tab(id) => Screen::Tab(self.group_main(id)),
                other => other,
            };
            let at = order.iter().position(|s| *s == current).unwrap_or(0);
            let n = order.len();
            target = Some(order[if next { (at + 1) % n } else { (at + n - 1) % n }]);
        }
        if let Some(id) = digit.and_then(|n| self.tabs.get(n)).map(|t| t.id) {
            self.show_tab(id);
        }
        if new_tab {
            self.section = Section::Hosts;
            self.focus_search = true;
            target = Some(Screen::Vault);
        }
        if close {
            if let Some(id) = self.focused_tab() {
                self.close_tab(id);
            }
        }
        if split && self.settings.feature_split {
            if let Some(id) = self.focused_tab() {
                self.split_new(id);
            }
        }
        if snippets {
            if let Some(id) = self.focused_tab() {
                self.dialog = Some(Dialog::SnippetPicker { tab: id });
            }
        }
        if !self.settings.feature_broadcast {
            // switched off while it was running: it stops
            for t in &mut self.tabs {
                t.view.broadcast = false;
            }
        }
        if broadcast && self.settings.feature_broadcast {
            if let Some(t) = self.focused_tab().and_then(|id| self.tabs.iter_mut().find(|t| t.id == id)) {
                t.view.broadcast = !t.view.broadcast;
            }
        }
        if assistant && self.settings.feature_assistant {
            self.assistant.open = !self.assistant.open;
            self.assistant.focus_input = self.assistant.open;
            if !self.assistant.open {
                // back to the terminal
                if let Some(t) = self.focused_tab().and_then(|id| self.tabs.iter_mut().find(|t| t.id == id)) {
                    t.view.want_focus = true;
                }
            }
        }
        if let Some(screen) = target {
            self.screen = screen;
            if let Screen::Tab(id) = screen {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.view.want_focus = true;
                }
            }
        }
    }

    /// Window-bar colours for what is on screen now.
    /// The slim window bar of the lock screen.
    pub(crate) fn lock_bar(&self, ui: &mut egui::Ui) {
        locked_bar(ui, &self.chrome());
    }

    pub(crate) fn chrome(&self) -> Chrome {
        if let Screen::Tab(id) = self.screen {
            if let Some(t) = self.tabs.iter().find(|t| t.id == id) {
                return Chrome::terminal(crate::settings::scheme(&t.scheme));
            }
        }
        Chrome::app()
    }

    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let chrome = self.chrome();
        egui::Panel::top("tabbar")
            .exact_size(50.0)
            .frame(egui::Frame::new().fill(chrome.bar).inner_margin(egui::Margin { left: 10, right: 6, top: 9, bottom: 9 }))
            .show(ui, |ui| {
                // the empty part of the bar moves the window; a double click
                // maximises it (tabs and buttons drawn later take their clicks)
                let bar_rect = ui.max_rect().expand2(vec2(10.0, 9.0));
                let bar = ui.interact(bar_rect, ui.scope_id().with("window-drag"), Sense::click_and_drag());
                if bar.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if bar.double_clicked() {
                    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if icons::button(ui, Icon::Menu, 28.0, tr("Settings")).clicked() {
                        self.screen = Screen::Vault;
                        self.section = Section::Settings;
                    }
                    ui.add_space(4.0);
                    let active = self.screen == Screen::Vault;
                    let (open_vault, menu) = tab_chip(ui, &chrome, Icon::Vault, tr("Vaults"), active, true, None);
                    if open_vault {
                        self.screen = Screen::Vault;
                    }
                    // the arrow beside it: straight to one of the vault's sections
                    if let Some(menu) = menu {
                        let popup_id = ui.make_persistent_id("vault-sections-menu");
                        if self.demo_menu.as_deref() == Some("vault") {
                            egui::Popup::open_id(ctx, popup_id);
                        }
                        widgets::menu_popup(&menu, popup_id).show(|ui| {
                            widgets::menu_body(ui, 230.0);
                            // the section open now is marked
                            let open = (self.screen == Screen::Vault).then_some(self.section);
                            for (sec, icon, label) in [
                                (Section::Hosts, Icon::Hosts, tr("Hosts")),
                                (Section::Keychain, Icon::Key, tr("Keychain")),
                                (Section::PortForwarding, Icon::Forward, tr("Port Forwarding")),
                                (Section::Snippets, Icon::Snippet, tr("Snippets")),
                                (Section::KnownHosts, Icon::Shield, tr("Known Hosts")),
                                (Section::Logs, Icon::Clock, tr("Logs")),
                            ] {
                                if widgets::menu_item(ui, icon, label, "", open == Some(sec)).clicked() {
                                    self.open_section(sec);
                                }
                            }
                            widgets::menu_separator(ui);
                            if widgets::menu_item(ui, Icon::Gear, tr("Settings"), "", open == Some(Section::Settings)).clicked() {
                                self.open_section(Section::Settings);
                            }
                        });
                    }
                    let active = self.screen == Screen::Sftp;
                    // while files are transferred, how far they got
                    let badge = self.sftp.progress().map(|p| format!("{p} %"));
                    if tab_chip(ui, &chrome, Icon::Folder, "SFTP", active, false, badge.as_deref()).0 {
                        self.screen = Screen::Sftp;
                    }
                    let mut close: Option<u64> = None;
                    let mut select: Option<u64> = None;
                    // every tab of the split view on screen counts as open
                    let shown = match self.screen {
                        Screen::Tab(id) => self.group(id),
                        _ => Vec::new(),
                    };
                    // The buttons on the right keep their place (their width is the one of the last
                    // frame). The tabs get what is left and scroll there, with an arrow on each side
                    // as soon as they do not all fit: they never run under the buttons.
                    let right_id = ui.scope_id().with("tabbar-right-w");
                    let over_id = ui.scope_id().with("tabbar-tabs-over");
                    let pos_id = ui.scope_id().with("tabbar-tabs-pos");
                    let by_id = ui.scope_id().with("tabbar-tabs-by");
                    let last_id = ui.scope_id().with("tabbar-tabs-last");
                    let right_w: f32 = ctx.data(|d| d.get_temp(right_id)).unwrap_or(250.0);
                    let was_over: bool = ctx.data(|d| d.get_temp(over_id)).unwrap_or(false);
                    let (offset, _): (f32, f32) = ctx.data(|d| d.get_temp(pos_id)).unwrap_or((0.0, 0.0));
                    let (arrow, gap, plus_w) = (26.0, 8.0, 28.0);
                    let mut room = ui.available_width() - right_w - plus_w - 2.0 * gap;
                    if was_over {
                        room -= 2.0 * (arrow + gap);
                    }
                    let room = room.max(90.0);
                    if was_over {
                        let left = ui.add_enabled_ui(offset > 0.5, |ui| icons::button(ui, Icon::ChevronLeft, arrow, tr("Show the tabs further left"))).inner;
                        if left.clicked() {
                            ctx.data_mut(|d| d.insert_temp(by_id, 260.0_f32));
                            ctx.request_repaint();
                        }
                    }
                    // the tab that is open now comes into view when it changes (also a new one)
                    let current = match self.screen {
                        Screen::Tab(id) => Some(id),
                        _ => None,
                    };
                    let came = ctx.data(|d| d.get_temp::<Option<u64>>(last_id)) != Some(current);
                    ctx.data_mut(|d| d.insert_temp(last_id, current));
                    let by: f32 = ctx.data_mut(|d| d.remove_temp::<f32>(by_id)).unwrap_or(0.0);
                    let scrolled = egui::ScrollArea::horizontal()
                        .id_salt("terminal-tabs")
                        .max_width(room)
                        .auto_shrink([true, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            if by != 0.0 {
                                ui.scroll_with_delta_animation(vec2(by, 0.0), egui::style::ScrollAnimation::duration(0.25));
                            }
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                for t in &self.tabs {
                                    let active = shown.contains(&t.id);
                                    let dot = match t.handle.status() {
                                        TermStatus::Connected => theme::OK,
                                        TermStatus::Connecting(_) => theme::WARN,
                                        TermStatus::Failed(_) => theme::ERROR,
                                        TermStatus::Closed(_) => theme::TEXT_FAINT,
                                    };
                                    let (sel, cls, rect) = terminal_chip(ui, &chrome, t.id, &t.title, active, dot, t.view.broadcast);
                                    if came && current == Some(t.id) {
                                        ui.scroll_to_rect_animation(rect.expand2(vec2(12.0, 0.0)), Some(egui::Align::Center), egui::style::ScrollAnimation::duration(0.25));
                                    }
                                    if sel {
                                        select = Some(t.id);
                                    }
                                    if cls {
                                        close = Some(t.id);
                                    }
                                }
                            });
                        });
                    let content_w = scrolled.content_size.x;
                    let view_w = scrolled.inner_rect.width();
                    let over = content_w > view_w + 1.0;
                    let max_now = (content_w - view_w).max(0.0);
                    let off_now = scrolled.state.clamped_offset().x;
                    ctx.data_mut(|d| {
                        d.insert_temp(over_id, over);
                        d.insert_temp(pos_id, (off_now, max_now));
                    });
                    if over != was_over {
                        ctx.request_repaint();
                    }
                    if over {
                        let right = ui.add_enabled_ui(off_now < max_now - 0.5, |ui| icons::button(ui, Icon::ChevronRight, arrow, tr("Show the tabs further right"))).inner;
                        if right.clicked() {
                            ctx.data_mut(|d| d.insert_temp(by_id, -260.0_f32));
                            ctx.request_repaint();
                        }
                    }
                    if let Some(id) = select {
                        self.show_tab(id);
                    }
                    if let Some(id) = close {
                        self.request_close_tab(id);
                    }
                    // a tab of the split view dragged back into the bar
                    // comes out of it
                    if let Some(d) = tab_drag(ctx).filter(|d| bar_rect.contains(d.pos) && shown.len() > 1 && shown.contains(&d.id)) {
                        drag_note(ctx, d.pos, tr("Release to take it out of the split view"));
                        if d.released {
                            egui::DragAndDrop::clear_payload(ctx);
                            self.close_split(d.id);
                        }
                    }
                    let plus = icons::button(ui, Icon::Plus, 28.0, tr("New tab"));
                    let popup_id = ui.make_persistent_id("new-tab-menu");
                    if self.demo_menu.as_deref() == Some("newtab") {
                        egui::Popup::open_id(ctx, popup_id);
                    }
                    widgets::menu_popup(&plus, popup_id).show(|ui| {
                        widgets::menu_body(ui, 270.0);
                        if widgets::menu_item(ui, Icon::Terminal, tr("Local terminal"), "", false).clicked() {
                            self.open_local();
                        }
                        if widgets::menu_item(ui, Icon::Serial, tr("Serial port…"), "", false).clicked() {
                            self.open_serial_dialog();
                        }
                        if widgets::menu_item(ui, Icon::Prompt, tr("Telnet…"), "", false).clicked() {
                            self.dialog = Some(Dialog::QuickTelnet { address: String::new(), port: "23".into() });
                        }
                        if self.settings.feature_share && widgets::menu_item(ui, Icon::Join, tr("Join shared session…"), "", false).clicked() {
                            self.open_join_dialog(None);
                        }
                        // saved hosts, the ones used last first
                        let used = self.history.last_used();
                        let mut hosts = self.vault.hosts();
                        hosts.sort_by(|a, b| used.get(&b.0).cmp(&used.get(&a.0)).then_with(|| a.1.display_label().to_lowercase().cmp(&b.1.display_label().to_lowercase())));
                        if !hosts.is_empty() {
                            widgets::menu_separator(ui);
                            widgets::menu_heading(ui, tr("SSH to a saved host"));
                        }
                        egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                            for (id, h) in hosts.iter().take(15) {
                                if widgets::menu_item(ui, Icon::Hosts, h.display_label(), &h.address, false).clicked() {
                                    self.connect_host(id, None);
                                }
                            }
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // remember how wide this part is: the tabs keep clear of it
                        let right_edge = ui.max_rect().right();
                        window_buttons(ui, &chrome);
                        ui.add_space(4.0);
                        // over a terminal: the button for its side panel
                        if matches!(self.screen, Screen::Tab(_)) && panel_button(ui, &chrome, self.term_panel) {
                            self.term_panel = !self.term_panel;
                        }
                        if self.settings.feature_assistant && assistant_button(ui, &chrome, self.assistant.open) {
                            self.assistant.open = !self.assistant.open;
                            self.assistant.focus_input = self.assistant.open;
                        }
                        self.sync_badge(ui);
                        if self.app_password_set && icons::button(ui, Icon::Lock, 28.0, "Lock Shellport now").clicked() {
                            self.lock_now();
                        }
                        if let Some(m) = self.update.available.clone() {
                            let label = if self.update.installing {
                                tr("Installing…").into()
                            } else if self.update.downloading {
                                let (d, t) = *self.update.progress.locked();
                                if t > 0 {
                                    crate::trf!("Update {va}%", va = d * 100 / t.max(1))
                                } else {
                                    tr("Updating…").into()
                                }
                            } else {
                                tr("Update").into()
                            };
                            let b = egui::Button::new(RichText::new(label).color(theme::TITLEBAR).family(theme::bold()))
                                .fill(Color32::WHITE)
                                .corner_radius(6)
                                .min_size(vec2(0.0, 24.0));
                            if ui.add(b).on_hover_text(crate::trf!("Install Shellport {va}", va = m.version)).clicked() && !self.update.downloading {
                                self.download_update();
                            }
                        }
                        let used = (right_edge - ui.min_rect().left()).max(0.0) + 8.0;
                        let old: f32 = ctx.data(|d| d.get_temp(right_id)).unwrap_or(0.0);
                        if (used - old).abs() > 0.5 {
                            ctx.data_mut(|d| d.insert_temp(right_id, used));
                            ctx.request_repaint();
                        }
                    });
                });
            });
    }

    pub(super) fn sync_badge(&mut self, ui: &mut egui::Ui) {
        let (icon, color, tip) = match (&self.sync.account, &self.sync.last_error) {
            (None, _) => (Icon::CloudOff, theme::TEXT_DIM, tr("Sync is off: sign in to your Shellport server in Settings").to_string()),
            (Some(a), Some(e)) => (Icon::Cloud, theme::ERROR, format!("{}: {e}", a.email)),
            (Some(a), None) => {
                let state = if self.sync.in_flight {
                    "syncing…".to_string()
                } else {
                    crate::trf!("synced {va}", va = widgets::time_ago(self.sync.last_ok.unwrap_or(0)))
                };
                (Icon::Cloud, if self.sync.in_flight { theme::WARN } else { theme::OK }, format!("{} - {state}", a.email))
            }
        };
        let r = icons::button(ui, icon, 28.0, &tip);
        ui.painter().circle_filled(pos2(r.rect.right() - 6.0, r.rect.top() + 7.0), 3.0, color);
        if r.clicked() {
            if self.sync.account.is_some() {
                self.request_sync();
            }
            self.screen = Screen::Vault;
            self.section = Section::Settings;
            self.open_settings_tab(3);
        }
    }

    // ----- sidebar ------------------------------------------------------------------------

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        // a narrow window (half the screen, snapped) keeps only the icons
        let compact = ctx.content_rect().width() < 900.0;
        egui::Panel::left("sidebar")
            .exact_size(if compact { 60.0 } else { theme::SIDEBAR_WIDTH })
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(egui::Margin { left: 10, right: 10, top: 12, bottom: 10 })
                    .stroke(egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.data_mut(|m| m.insert_temp(egui::Id::unique("sidebar-compact"), compact));
                let area = ui.available_rect_before_wrap();
                let step = NAV_ITEM_HEIGHT + ui.spacing().item_spacing.y;
                let items = [
                    (Section::Hosts, Icon::Hosts, tr("Hosts")),
                    (Section::Keychain, Icon::Key, tr("Keychain")),
                    (Section::PortForwarding, Icon::Forward, tr("Port Forwarding")),
                    (Section::Snippets, Icon::Snippet, tr("Snippets")),
                    (Section::KnownHosts, Icon::Shield, tr("Known Hosts")),
                    (Section::Logs, Icon::Clock, tr("Logs")),
                ];
                // the highlight of the open section glides to it
                let active = items.iter().position(|(s, _, _)| *s == self.section);
                let pill_id = ui.scope_id().with("nav-pill");
                let shown = anim::switch(ctx, pill_id.with("shown"), active.is_some(), anim::SWITCH);
                // with no section of the list open (Settings) it fades where it was
                let last_id = pill_id.with("last");
                let idx = match active {
                    Some(i) => {
                        ui.data_mut(|m| m.insert_temp(last_id, i));
                        i
                    }
                    None => ui.data(|m| m.get_temp::<usize>(last_id)).unwrap_or(0),
                };
                let at = anim::glide(ctx, pill_id, idx as f32, anim::SWITCH);
                let pill = Rect::from_min_size(pos2(area.left(), area.top() + at * step), vec2(area.width(), NAV_ITEM_HEIGHT));
                if shown > 0.0 {
                    ui.painter().rect_filled(pill, 7.0, NAV_ACTIVE.gamma_multiply(shown));
                }
                for (sec, icon, label) in items {
                    if nav_item(ui, icon, label, self.section == sec, pill, shown) {
                        if self.section != sec {
                            self.editor = None;
                        }
                        self.section = sec;
                        if sec == Section::Hosts {
                            self.open_group = None;
                        }
                    }
                }
                // settings open from the menu button in the window bar; the
                // sidebar only lists the vault's sections
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    let running = self.rules.values().filter(|r| matches!(r.status, RuleStatus::Running { .. })).count();
                    if running > 0 {
                        ui.label(RichText::new(crate::trf!("{running} tunnel(s) active", running = running)).color(theme::OK).size(13.0));
                    }
                });
            });
    }

    // ----- prompts & dialogs ------------------------------------------------------------------
}

pub(super) const NAV_ITEM_HEIGHT: f32 = 36.0;

/// The open section's highlight: a little darker than the input fields.
pub(super) const NAV_ACTIVE: Color32 = Color32::from_rgb(0x38, 0x3c, 0x50);

pub(super) const NAV_HOVER: Color32 = Color32::from_rgb(0x30, 0x34, 0x48);

/// A sidebar entry. The highlight of the open section (`pill`, drawn by the
/// sidebar, gliding between entries) shows through; `pill_alpha` is how much
/// of it is shown.
pub(super) fn nav_item(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, pill: Rect, pill_alpha: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), NAV_ITEM_HEIGHT), Sense::click());
    let p = ui.painter();
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered() && !active);
    let hover_bg = mix(theme::SIDEBAR, NAV_HOVER, h);
    if h > 0.0 {
        p.rect_filled(widgets::pressed_rect(&resp, rect), 7.0, hover_bg);
    }
    // the icons cut holes in the colour behind them: that colour is the
    // highlight as far as it covers this entry
    let cover = ((rect.bottom().min(pill.bottom()) - rect.top().max(pill.top())) / rect.height()).clamp(0.0, 1.0) * pill_alpha;
    let bg = mix(hover_bg, NAV_ACTIVE, cover);
    let compact = ui.data(|m| m.get_temp::<bool>(egui::Id::unique("sidebar-compact")).unwrap_or(false));
    let icon_x = if compact { rect.center().x } else { rect.left() + 18.0 };
    let ir = Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(16.0, 16.0));
    icons::paint_nav(p, ir, icon, theme::TEXT, bg);
    if compact {
        return resp.on_hover_text(crate::lang::tr(label)).clicked();
    }
    p.text(pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, crate::lang::tr(label), FontId::new(14.5, egui::FontFamily::Proportional), theme::TEXT);
    resp.clicked()
}

/// Colours of the window bar. Over a terminal the bar takes the terminal's
/// background and its theme's UI colour.
#[derive(Clone, Copy)]
pub(crate) struct Chrome {
    bar: Color32,
    chip: Color32,
    chip_hover: Color32,
    chip_active: Color32,
    text: Color32,
    text_active: Color32,
    icon: Color32,
}

/// A window-bar chip's fill and text colour: hover and the open tab fade.
pub(super) fn chip_fill(ui: &egui::Ui, chrome: &Chrome, resp: &egui::Response, active: bool) -> (Color32, Color32) {
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    let a = anim::switch(ui.ctx(), resp.id.with("active"), active, anim::SWITCH);
    (mix(mix(chrome.chip, chrome.chip_hover, h), chrome.chip_active, a), mix(chrome.text, chrome.text_active, a))
}

impl Chrome {
    pub(super) fn app() -> Chrome {
        // white overlays of 5 % (tabs) and 10 % (the open one) on the bar
        Chrome {
            bar: theme::TITLEBAR,
            chip: mix(theme::TITLEBAR, Color32::WHITE, 0.05),
            chip_hover: mix(theme::TITLEBAR, Color32::WHITE, 0.08),
            chip_active: mix(theme::TITLEBAR, Color32::WHITE, 0.10),
            text: theme::TEXT,
            text_active: theme::TEXT,
            icon: theme::TEXT_DIM,
        }
    }

    pub(super) fn terminal(s: &crate::settings::ColorScheme) -> Chrome {
        let c = |v: [u8; 3]| Color32::from_rgb(v[0], v[1], v[2]);
        let (bg, ui) = (c(s.background), c(s.ui));
        Chrome {
            bar: bg,
            chip: mix(bg, ui, 0.075),
            chip_hover: mix(bg, ui, 0.14),
            chip_active: mix(bg, ui, 0.24),
            text: ui,
            text_active: c(s.foreground),
            icon: ui,
        }
    }
}

/// A tab of the window bar: whether it was clicked, and with `with_menu`
/// the arrow part on its right (a menu opens from it). A `badge` is a small
/// note after the text (how far transfers got).
pub(super) fn tab_chip(ui: &mut egui::Ui, chrome: &Chrome, icon: Icon, text: &str, active: bool, with_menu: bool, badge: Option<&str>) -> (bool, Option<egui::Response>) {
    let font = FontId::new(14.5, theme::bold());
    let g = ui.painter().layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let badge_g = badge.map(|b| ui.painter().layout_no_wrap(b.to_string(), FontId::new(11.5, theme::bold()), Color32::WHITE));
    let badge_w = badge_g.as_ref().map_or(0.0, |b| b.size().x + 14.0 + 7.0);
    let extra = if with_menu { 30.0 } else { 0.0 };
    let w = 10.0 + 16.0 + 8.0 + g.size().x + badge_w + 14.0 + extra;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    let sep_x = rect.right() - extra;
    let main_rect = Rect::from_min_max(rect.min, pos2(sep_x, rect.bottom()));
    let resp = ui.interact(main_rect, ui.scope_id().with(("chip", text)), Sense::click());
    let menu = with_menu.then(|| ui.interact(Rect::from_min_max(pos2(sep_x, rect.top()), rect.max), ui.scope_id().with(("chip-menu", text)), Sense::click()));
    let p = ui.painter();
    let a = chip_fill(ui, chrome, &resp, active);
    p.rect_filled(widgets::pressed_rect(&resp, rect), 9.0, a.0);
    let ir = Rect::from_center_size(pos2(rect.left() + 10.0 + 8.0, rect.center().y), vec2(15.0, 15.0));
    let col = a.1;
    icons::paint(p, ir, icon, col);
    let text_right = ir.right() + 8.0 + g.size().x;
    p.galley(pos2(ir.right() + 8.0, rect.center().y - g.size().y / 2.0), g, col);
    if let Some(b) = badge_g {
        let pill = Rect::from_min_size(pos2(text_right + 7.0, rect.center().y - 9.0), vec2(b.size().x + 14.0, 18.0));
        p.rect_filled(pill, 9.0, theme::ACCENT);
        p.galley(pill.center() - b.size() / 2.0, b, Color32::WHITE);
    }
    if let Some(m) = &menu {
        // the arrow part lights up on its own
        let h = anim::hover(ui.ctx(), m.id, m.hovered());
        if h > 0.0 {
            let part = Rect::from_min_max(pos2(sep_x, rect.top()), rect.max);
            p.rect_filled(part, egui::CornerRadius { nw: 0, sw: 0, ne: 9, se: 9 }, chrome.chip_hover.gamma_multiply(h));
        }
        p.line_segment([pos2(sep_x, rect.top()), pos2(sep_x, rect.bottom())], egui::Stroke::new(2.0_f32, chrome.bar));
        icons::paint(p, Rect::from_center_size(pos2(sep_x + extra / 2.0, rect.center().y), vec2(11.0, 11.0)), Icon::ChevronDown, col);
    }
    (resp.clicked(), menu)
}

/// A tab title that fits the tab and still tells the tabs apart. The usual shell title is
/// "user@host: path": the user is dropped, and a long path loses its beginning (its end says
/// more: which folder, which command). Other long titles lose their middle.
pub(super) fn short_title(title: &str) -> String {
    const FITS: usize = 24;
    const MAX: usize = 28;
    let n = title.chars().count();
    if n <= FITS {
        return title.to_string();
    }
    if let Some((head, rest)) = title.split_once(": ") {
        let rest = rest.trim();
        if let (Some((_, host)), false, false) = (head.split_once('@'), head.contains(' '), rest.is_empty()) {
            let whole = format!("{host}: {rest}");
            if whole.chars().count() <= MAX {
                return whole;
            }
            let host: String = host.chars().take(10).collect();
            let room = MAX - host.chars().count() - 2;
            let r = rest.chars().count();
            let tail: String = rest.chars().skip(r.saturating_sub(room - 1)).collect();
            return format!("{host}: …{tail}");
        }
    }
    let first: String = title.chars().take(11).collect();
    let last: String = title.chars().skip(n - 12).collect();
    format!("{first}…{last}")
}

pub(super) fn terminal_chip(ui: &mut egui::Ui, chrome: &Chrome, id: u64, title: &str, active: bool, dot: Color32, broadcast: bool) -> (bool, bool, Rect) {
    let font = FontId::new(13.5, egui::FontFamily::Proportional);
    let shown = short_title(title);
    let shortened = shown != title;
    let g = ui.painter().layout_no_wrap(shown, font, Color32::PLACEHOLDER);
    let w = 26.0 + g.size().x + 6.0 + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    // ids of their own, so closing one tab does not hand its state to the next
    // a click opens it, a drag takes it into the split view
    let resp = ui.interact(rect, ui.scope_id().with(("tab-chip", id)), Sense::click_and_drag());
    // a cut title shows in full when the pointer rests on the tab
    let resp = if shortened { resp.on_hover_text(title) } else { resp };
    if resp.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.center());
        egui::DragAndDrop::set_payload(ui.ctx(), TabDrag { id, origin });
    }
    let close_rect = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(17.0, 17.0));
    let close = ui.interact(close_rect, ui.scope_id().with(("tab-close", id)), Sense::click());
    // a new tab pops in
    let born = anim::born(ui.ctx(), ui.scope_id().with(("tab-born", id)), anim::SWITCH);
    let mut p = ui.painter().clone();
    p.multiply_opacity(born);
    let (fill, text) = chip_fill(ui, chrome, &resp, active);
    let dragged = resp.dragged() && egui::DragAndDrop::has_payload_of_type::<TabDrag>(ui.ctx());
    if dragged {
        // it stays faint in the bar; a copy follows the pointer
        p.multiply_opacity(0.4);
        if let Some(at) = ui.ctx().pointer_latest_pos() {
            let ghost = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.scope_id().with(("tab-ghost", id))));
            let g = ghost.layout_no_wrap(g.text().to_string(), FontId::new(13.5, egui::FontFamily::Proportional), chrome.text_active);
            let r = Rect::from_min_size(at + vec2(14.0, 12.0), vec2(26.0 + g.size().x + 12.0, 30.0));
            ghost.rect_filled(r, 9.0, chrome.chip_active);
            ghost.rect_stroke(r, 9.0, egui::Stroke::new(1.0_f32, theme::ACCENT), egui::StrokeKind::Inside);
            ghost.circle_filled(pos2(r.left() + 14.0, r.center().y), 3.5, dot);
            ghost.galley(pos2(r.left() + 26.0, r.center().y - g.size().y / 2.0), g, chrome.text_active);
        }
    }
    let body = widgets::pressed_rect(&resp, rect).shrink((1.0 - born) * 3.0);
    p.rect_filled(body, 9.0, fill);
    p.circle_filled(pos2(rect.left() + 14.0, rect.center().y), 3.5, dot);
    // what is typed in it goes to the other broadcasting tabs too
    if broadcast {
        p.circle_stroke(pos2(rect.left() + 14.0, rect.center().y), 6.5, egui::Stroke::new(1.5_f32, theme::ACCENT));
    }
    p.galley(pos2(rect.left() + 26.0, rect.center().y - g.size().y / 2.0), g, text);
    let ch = anim::hover(ui.ctx(), close.id, close.hovered());
    if ch > 0.0 {
        p.rect_filled(close_rect, 5.0, chrome.chip_hover.gamma_multiply(ch));
    }
    icons::paint(&p, close_rect.shrink(5.0), Icon::Close, mix(chrome.icon, text, ch));
    let middle = resp.middle_clicked();
    (resp.clicked() && !close.clicked(), close.clicked() || middle, rect)
}

/// The slim window bar over the lock screen: it moves the window and has the
/// window buttons, but shows no tabs.
fn locked_bar(ui: &mut egui::Ui, chrome: &Chrome) {
    let ctx = ui.ctx().clone();
    egui::Panel::top("tabbar")
        .exact_size(50.0)
        .frame(egui::Frame::new().fill(chrome.bar).inner_margin(egui::Margin { left: 10, right: 6, top: 9, bottom: 9 }))
        .show(ui, |ui| {
            let bar = ui.interact(ui.max_rect().expand2(vec2(10.0, 9.0)), ui.scope_id().with("window-drag"), Sense::click_and_drag());
            if bar.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                window_buttons(ui, chrome);
            });
        });
}

/// Minimise, maximise/restore and close, drawn in the window bar because
/// the window has no system title bar.
pub(super) fn window_buttons(ui: &mut egui::Ui, chrome: &Chrome) {
    let ctx = ui.ctx().clone();
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let h = ui.available_height();
    // right-to-left layout: close first
    for kind in 0..3 {
        let (rect, resp) = ui.allocate_exact_size(vec2(40.0, h), Sense::click());
        let t = anim::hover(&ctx, resp.id, resp.hovered());
        let p = ui.painter();
        let (hover_bg, hover_fg) = if kind == 0 { (Color32::from_rgb(0xe8, 0x11, 0x23), Color32::WHITE) } else { (chrome.chip_hover, chrome.text_active) };
        let (bg, fg) = (mix(Color32::TRANSPARENT, hover_bg, t), mix(chrome.icon, hover_fg, t));
        if bg.a() > 0 {
            p.rect_filled(rect, 6.0, bg);
        }
        let c = rect.center();
        let s = egui::Stroke::new(1.2_f32, fg);
        match kind {
            0 => {
                p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
                p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
            }
            1 => {
                if maximized {
                    p.rect_stroke(Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(8.0, 8.0)), 1.0, s, egui::StrokeKind::Middle);
                    p.line_segment([c + vec2(-3.0, -4.5), c + vec2(4.5, -4.5)], s);
                    p.line_segment([c + vec2(4.5, -4.5), c + vec2(4.5, 3.0)], s);
                } else {
                    p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, s, egui::StrokeKind::Middle);
                }
            }
            _ => {
                p.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], s);
            }
        }
        if resp.clicked() {
            match kind {
                0 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                1 => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized)),
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            }
        }
    }
}

/// The side-panel button: a window outline with its right part filled.
pub(super) fn panel_button(ui: &mut egui::Ui, chrome: &Chrome, open: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 30.0), Sense::click());
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    let a = anim::switch(ui.ctx(), resp.id.with("open"), open, anim::SWITCH);
    let fill = mix(mix(Color32::TRANSPARENT, chrome.chip_hover, h), chrome.chip_active, a);
    if fill.a() > 0 {
        ui.painter().rect_filled(r, 6.0, fill);
    }
    let col = mix(chrome.icon, chrome.text_active, h.max(a));
    let b = Rect::from_center_size(r.center(), vec2(17.0, 14.0));
    ui.painter().rect_stroke(b, 2.5, egui::Stroke::new(1.4_f32, col), egui::StrokeKind::Middle);
    let side = Rect::from_min_max(pos2(b.right() - 6.0, b.top()), b.right_bottom());
    ui.painter().rect_filled(side, 2.0, col);
    resp.on_hover_text(tr("Side panel: themes, font, snippets, history")).clicked()
}

/// The assistant's button in the window bar: a star, lit while its panel
/// is open.
pub(super) fn assistant_button(ui: &mut egui::Ui, chrome: &Chrome, open: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 30.0), Sense::click());
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    let a = anim::switch(ui.ctx(), resp.id.with("open"), open, anim::SWITCH);
    let fill = mix(mix(Color32::TRANSPARENT, chrome.chip_hover, h), chrome.chip_active, a);
    if fill.a() > 0 {
        ui.painter().rect_filled(r, 6.0, fill);
    }
    let col = mix(chrome.icon, theme::ACCENT_HOVER, h.max(a));
    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(17.0, 17.0)), Icon::Sparkle, col);
    resp.on_hover_text(tr("Assistant (Ctrl+Shift+I)")).clicked()
}

/// Resizing from the window edges (the window has no system frame).
pub(super) fn edge_resize(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let r = ctx.content_rect();
    let m = 5.0;
    let (l, rt, t, b) = (pos.x <= r.left() + m, pos.x >= r.right() - m, pos.y <= r.top() + m, pos.y >= r.bottom() - m);
    let dir = match (l, rt, t, b) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeWest)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeEast)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeNorth)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeSouth)),
        _ => None,
    };
    if let Some((d, icon)) = dir {
        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
        }
    }
}

/// The window shortcuts pressed this frame (see `handle_shortcuts`); their
/// key presses are taken out, so a terminal does not get them as well.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Shortcuts {
    pub(super) previous: bool,
    pub(super) next: bool,
    pub(super) new_tab: bool,
    pub(super) close: bool,
    /// Ctrl+Shift+1 … 9, counted from 0.
    pub(super) digit: Option<usize>,
    /// Ctrl+Shift+D: a new session beside the focused one.
    pub(super) split: bool,
    /// Ctrl+Shift+I: the assistant's panel.
    pub(super) assistant: bool,
    /// Ctrl+Shift+S: pick a snippet for the focused terminal.
    pub(super) snippets: bool,
    /// Ctrl+Shift+B: broadcast from the focused terminal, or stop.
    pub(super) broadcast: bool,
}

/// The tab drag going on, once the pointer has moved away from where it
/// began.
pub(super) fn tab_drag(ctx: &egui::Context) -> Option<TabDragNow> {
    let d = egui::DragAndDrop::payload::<TabDrag>(ctx)?;
    ctx.input(|i| {
        let pos = i.pointer.latest_pos()?;
        (d.origin.distance(pos) > 12.0).then_some(TabDragNow { id: d.id, pos, released: i.pointer.any_released() })
    })
}

/// A short note beside the pointer while a tab is dragged.
pub(super) fn drag_note(ctx: &egui::Context, at: egui::Pos2, text: &str) {
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("tab-drag-note")));
    let g = p.layout_no_wrap(text.to_string(), FontId::proportional(12.5), Color32::WHITE);
    let r = Rect::from_min_size(at + vec2(14.0, 46.0), g.size() + vec2(20.0, 10.0));
    p.rect_filled(r, 8.0, theme::ACCENT);
    p.galley(r.min + vec2(10.0, 5.0), g, Color32::WHITE);
}

pub(super) fn take_shortcuts(i: &mut egui::InputState) -> Shortcuts {
    use egui::{Key, Modifiers};
    let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    // with Shift first: the plain Ctrl+Tab pattern would match it as well
    let previous = i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab);
    let next = i.consume_key(Modifiers::CTRL, Key::Tab);
    Shortcuts {
        previous,
        next,
        new_tab: i.consume_key(ctrl_shift, Key::T),
        close: i.consume_key(ctrl_shift, Key::W),
        digit: digits.iter().position(|k| i.consume_key(ctrl_shift, *k)),
        split: i.consume_key(ctrl_shift, Key::D),
        assistant: i.consume_key(ctrl_shift, Key::I),
        snippets: i.consume_key(ctrl_shift, Key::S),
        broadcast: i.consume_key(ctrl_shift, Key::B),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one key press with these modifiers does, as Windows and Linux
    /// report Ctrl (both `ctrl` and `command`).
    fn press(key: egui::Key, shift: bool) -> (Shortcuts, bool) {
        let modifiers = egui::Modifiers { ctrl: true, command: true, shift, ..Default::default() };
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::ModifiersChanged(modifiers), egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }],
            ..Default::default()
        };
        let mut got = None;
        let mut out = ctx.run_pass(input, |ctx| {
            let s = ctx.input_mut(take_shortcuts);
            // whether the key press is still there for the terminal
            let left = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. })));
            got = Some((s, left));
        });
        // nothing draws the frame here
        out.textures_delta.clear();
        got.unwrap()
    }

    #[test]
    fn tab_shortcuts() {
        let (s, left) = press(egui::Key::Tab, false);
        assert_eq!(s, Shortcuts { next: true, ..Default::default() });
        assert!(!left, "the terminal does not get Ctrl+Tab");
        assert_eq!(press(egui::Key::Tab, true).0, Shortcuts { previous: true, ..Default::default() });
        assert_eq!(press(egui::Key::T, true).0, Shortcuts { new_tab: true, ..Default::default() });
        assert_eq!(press(egui::Key::W, true).0, Shortcuts { close: true, ..Default::default() });
        assert_eq!(press(egui::Key::Num3, true).0, Shortcuts { digit: Some(2), ..Default::default() });
        assert_eq!(press(egui::Key::D, true).0, Shortcuts { split: true, ..Default::default() });
        assert_eq!(press(egui::Key::S, true).0, Shortcuts { snippets: true, ..Default::default() });
        assert_eq!(press(egui::Key::B, true).0, Shortcuts { broadcast: true, ..Default::default() });
    }

    #[test]
    fn plain_ctrl_letters_stay_with_the_shell() {
        for key in [egui::Key::T, egui::Key::W, egui::Key::D, egui::Key::S, egui::Key::B, egui::Key::Num3] {
            let (s, left) = press(key, false);
            assert_eq!(s, Shortcuts::default(), "{key:?}");
            assert!(left, "Ctrl+{key:?} reaches the terminal");
        }
    }
}

#[cfg(test)]
mod tab_title_tests {
    use super::short_title;

    #[test]
    fn short_titles_stay_as_they_are() {
        assert_eq!(short_title("godle972@srv-godle972: ~"), "godle972@srv-godle972: ~");
        assert_eq!(short_title("NAS"), "NAS");
    }

    #[test]
    fn tabs_of_one_host_stay_apart() {
        let a = short_title("godle972@srv-godle972: /var/www/html/shop/public");
        let b = short_title("godle972@srv-godle972: /var/log/nginx/archive");
        assert_ne!(a, b);
        assert!(a.ends_with("shop/public"), "{a}");
        assert!(b.ends_with("nginx/archive"), "{b}");
        assert!(a.chars().count() <= 28 && b.chars().count() <= 28);
    }

    #[test]
    fn the_user_is_dropped_when_that_makes_it_fit() {
        assert_eq!(short_title("godle972@srv-godle972: ~/www/site"), "srv-godle972: ~/www/site");
    }

    #[test]
    fn other_long_titles_lose_their_middle() {
        let s = short_title("a very long title without any pattern at all");
        assert_eq!(s.chars().count(), 24);
        assert!(s.starts_with("a very long") && s.ends_with("at all") && s.contains('…'), "{s}");
    }
}
