//! The terminal's side panel (opened with the panel button in the window
//! bar): terminal settings, snippets, recent sessions and the colour themes
//! with previews, drawn in the open terminal's own colours.

use egui::{pos2, vec2, Color32, Rect, RichText, Sense, Ui};
use crate::i18n::tr;

use crate::app::{ShellportApp, TabSource};
use crate::model::ItemData;
use crate::settings::{self, ColorScheme};
use crate::ui::icons::{self, Icon};
use crate::ui::anim::{self, mix};
use crate::ui::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PanelTab {
    Terminal,
    Snippets,
    History,
    /// The AI assistant.
    Ai,
    #[default]
    Themes,
}

fn rgb(v: [u8; 3]) -> Color32 {
    Color32::from_rgb(v[0], v[1], v[2])
}

/// Whether a theme has a dark background (by its perceived brightness).
fn is_dark(s: &ColorScheme) -> bool {
    let [r, g, b] = s.background;
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) < 128.0
}

/// A painter's palette: an outline with four colour dots.
fn palette_icon(p: &egui::Painter, r: Rect, color: Color32) {
    let c = r.center();
    let rad = r.width().min(r.height()) * 0.45;
    p.circle_filled(c, rad, color);
    for (dx, dy) in [(-0.45_f32, -0.2_f32), (-0.1, -0.5), (0.35, -0.35), (0.45, 0.1)] {
        p.circle_filled(pos2(c.x + dx * rad, c.y + dy * rad), rad * 0.16, Color32::from_rgb(0x2a, 0x2a, 0x34));
    }
    p.circle_filled(pos2(c.x - 0.05 * rad, c.y + 0.42 * rad), rad * 0.2, Color32::from_rgb(0x2a, 0x2a, 0x34));
}

/// Small picture of a theme: its background, text lines and a cursor.
pub fn theme_thumb(ui: &mut Ui, s: &ColorScheme, size: egui::Vec2) -> Rect {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect(r, 6.0, rgb(s.background), egui::Stroke::new(1.0_f32, mix(rgb(s.background), rgb(s.ui), 0.45)), egui::StrokeKind::Inside);
    let w = r.width();
    let line = |y: f32, x0: f32, x1: f32, col: Color32| {
        p.rect_filled(Rect::from_min_max(pos2(r.left() + w * x0, r.top() + y), pos2(r.left() + w * x1, r.top() + y + 3.5)), 2.0, col);
    };
    let fg = rgb(s.foreground);
    line(8.0, 0.08, 0.92, fg);
    line(16.0, 0.08, 0.92, mix(fg, rgb(s.background), 0.35));
    line(24.0, 0.08, 0.32, rgb(s.ansi[2]));
    line(24.0, 0.36, 0.62, fg);
    line(24.0, 0.66, 0.8, fg);
    line(24.0, 0.84, 0.88, rgb(s.cursor));
    r
}

/// Three dots that rise and fall one after the other: "the answer is being
/// written". It keeps the screen redrawing while it is shown.
fn typing_dots(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(30.0, 18.0), Sense::hover());
    let t = ui.input(|i| i.time) as f32;
    for k in 0..3 {
        let phase = (t * 2.2 - k as f32 * 0.18).rem_euclid(1.0);
        // up fast, down slowly: a bump of 0..1 over the first half
        let lift = if phase < 0.5 { egui::emath::easing::cubic_out(phase * 2.0) } else { 1.0 - (phase - 0.5) * 2.0 }.clamp(0.0, 1.0);
        let c = pos2(r.left() + 6.0 + k as f32 * 9.0, r.center().y - lift * 3.5);
        ui.painter().circle_filled(c, 2.4, color.linear_multiply(0.45 + 0.55 * lift));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// A small square button with an icon, for the head of a panel.
fn panel_icon_button(ui: &mut Ui, icon: Icon, tip: &str, dim: Color32, bg: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let hover = theme::fade(ui.ctx(), resp.id.with("hover"), resp.hovered(), 0.12);
    if hover > 0.01 {
        ui.painter().rect_filled(r, 7.0, mix(bg, dim, 0.18 * hover));
    }
    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(15.0, 15.0)), icon, mix(dim, Color32::WHITE, 0.5 * hover));
    resp.on_hover_text(crate::lang::tr(tip))
}

/// A label with its switch at the right; the help shows when hovering.
fn panel_option(ui: &mut Ui, label: &str, help: &str, on: &mut bool, fg: Color32) {
    ui.horizontal(|ui| {
        let text = ui.label(RichText::new(crate::lang::tr(label)).size(12.5).color(fg));
        text.on_hover_text(help);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::ui::widgets::toggle(ui, on).on_hover_text(help);
        });
    });
}

/// A small button under an answer; the main one is filled with the accent.
fn panel_action(ui: &mut Ui, text: &str, main: bool, fg: Color32, bg: Color32) -> egui::Response {
    let b = if main {
        egui::Button::new(RichText::new(text).size(12.0).family(theme::bold()).color(Color32::WHITE)).fill(theme::ACCENT)
    } else {
        egui::Button::new(RichText::new(text).size(12.0).color(fg)).fill(mix(bg, fg, 0.16))
    };
    ui.add(b.corner_radius(7).min_size(vec2(0.0, 26.0)))
}

impl ShellportApp {
    /// The right-hand panel next to a terminal tab.
    pub fn term_side_panel(&mut self, ui: &mut egui::Ui, tab_id: u64) {
        let ctx = &ui.ctx().clone();
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else { return };
        let scheme = settings::scheme(&tab.scheme);
        let bg = rgb(scheme.background);
        let ui_col = rgb(scheme.ui);
        let fg = rgb(scheme.foreground);
        let card = mix(bg, ui_col, 0.06);
        egui::Panel::right("terminal-side-panel")
            .exact_size(300.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(egui::Margin { left: 4, right: 10, top: 4, bottom: 10 }))
            .show(ui, |ui| {
                // the panel stands at once (the terminal resizes once); its content fades in
                let t = anim::appear(ctx, egui::Id::unique("term-panel"), 0, anim::PANEL);
                anim::enter_ui(ui, t, egui::Vec2::ZERO, |ui| {
                    egui::Frame::new().fill(card).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        // tab row
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (t, icon, tip) in [
                                (PanelTab::Terminal, Some(Icon::Prompt), tr("Terminal")),
                                (PanelTab::Snippets, Some(Icon::Snippet), tr("Snippets")),
                                (PanelTab::History, Some(Icon::Clock), tr("History")),
                                (PanelTab::Ai, Some(Icon::Spark), tr("AI assistant")),
                                (PanelTab::Themes, None, tr("Themes")),
                            ]
                            .into_iter()
                            .filter(|(t, _, _)| *t != PanelTab::Ai || self.settings.feature_assistant)
                            {
                                let (r, resp) = ui.allocate_exact_size(vec2(40.0, 34.0), Sense::click());
                                let active = self.term_panel_tab == t;
                                let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
                                let a = anim::switch(ui.ctx(), resp.id.with("active"), active, anim::SWITCH);
                                let amount = (0.12 * h).max(0.24 * a);
                                if amount > 0.0 {
                                    ui.painter().rect_filled(r, 8.0, mix(bg, ui_col, amount));
                                }
                                let col = if active { fg } else { ui_col };
                                let ir = Rect::from_center_size(r.center(), vec2(17.0, 17.0));
                                match icon {
                                    Some(i) => icons::paint_nav(ui.painter(), ir, i, col, card),
                                    None => palette_icon(ui.painter(), ir, col),
                                }
                                if resp.on_hover_text(tip).clicked() {
                                    self.term_panel_tab = t;
                                }
                            }
                        });
                        ui.add_space(10.0);
                        match self.term_panel_tab {
                            PanelTab::Themes => self.panel_themes(ui, tab_id, fg, ui_col, bg),
                            PanelTab::Terminal => self.panel_terminal(ui, tab_id, fg, ui_col),
                            PanelTab::Snippets => self.panel_snippets(ui, tab_id, fg, ui_col, bg),
                            PanelTab::History => self.panel_history(ui, fg, ui_col, bg),
                            PanelTab::Ai => self.panel_ai(ui, tab_id, fg, ui_col, bg),
                        }
                    });
                });
            });
    }

    /// The AI assistant: ask in the panel; a command from the answer can be
    /// typed into the terminal, letter by letter, where it is seen.
    fn panel_ai(&mut self, ui: &mut Ui, tab_id: u64, fg: Color32, dim: Color32, bg: Color32) {
        self.ai.ensure_key();
        let claude = self.settings.ai_login == "claude";
        let soft = mix(bg, dim, 0.10);

        // the head: the assistant, how it is signed in, and two small buttons
        let mut open_settings = false;
        let mut clear = false;
        ui.horizontal(|ui| {
            // the name takes what the two buttons leave; a long model name is cut
            let left_w = (ui.available_width() - 68.0).max(80.0);
            ui.allocate_ui_with_layout(vec2(left_w, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                crate::ui::widgets::tile(ui.painter(), r, theme::ACCENT, Icon::Spark);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(egui::Label::new(RichText::new(crate::lang::tr("AI assistant")).family(theme::bold()).size(14.5).color(fg)).truncate());
                    let how = if claude { "Claude account" } else { "API key" };
                    ui.add(egui::Label::new(RichText::new(format!("{} · {}", crate::lang::tr(how), self.settings.ai_model)).size(11.5).color(dim)).truncate());
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if panel_icon_button(ui, Icon::Gear, "AI settings", dim, bg).clicked() {
                    open_settings = true;
                }
                if !self.ai.messages.is_empty() && panel_icon_button(ui, Icon::Trash, "Clear the conversation", dim, bg).clicked() {
                    clear = true;
                }
            });
        });
        if clear {
            self.ai.messages.clear();
            self.ai.error = None;
        }
        if open_settings {
            self.screen = crate::app::Screen::Vault;
            self.section = crate::app::Section::Settings;
            ui.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), 5usize));
        }
        ui.add_space(10.0);

        if self.ai.key.is_none() && !claude {
            egui::Frame::new().fill(soft).corner_radius(10).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(crate::lang::tr("Connect Claude")).family(theme::bold()).size(14.0).color(fg));
                ui.add_space(4.0);
                ui.label(RichText::new("Connect Claude: sign in with your Claude account, or add your own API key (Anthropic).").size(12.5).color(dim));
                ui.add_space(10.0);
                if ui.add(egui::Button::new(RichText::new("Connect Claude").color(Color32::WHITE).family(theme::bold())).fill(theme::ACCENT).corner_radius(8).min_size(vec2(ui.available_width(), 32.0))).clicked() {
                    self.screen = crate::app::Screen::Vault;
                    self.section = crate::app::Section::Settings;
                    ui.data_mut(|m| m.insert_temp(egui::Id::unique("settings-tab"), 5usize));
                }
            });
            return;
        }

        // what Claude may see and do in this terminal
        egui::Frame::new().fill(soft).corner_radius(9).inner_margin(egui::Margin::symmetric(11, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            panel_option(
                ui,
                "Send the terminal text along",
                "Adds the last lines of this terminal to your question, so the answer fits what you see. Off: only your text is sent. Passwords typed in a terminal are not shown there, but anything on screen is sent.",
                &mut self.settings.ai_send_screen,
                fg,
            );
            if self.settings.ai_autorun {
                ui.add_space(7.0);
                panel_option(
                    ui,
                    "Let Claude run commands itself",
                    "Claude types a command into this terminal, runs it where you watch, reads the output and carries on (up to 10 commands in a row). Risky commands are never run. You can stop it at any time. The output on screen is sent to Claude.",
                    &mut self.ai.auto,
                    fg,
                );
            }
        });
        if self.ai.auto_tab == Some(tab_id) {
            ui.add_space(6.0);
            egui::Frame::new().fill(mix(bg, theme::ACCENT, 0.16)).corner_radius(9).inner_margin(egui::Margin::symmetric(11, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spinner();
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(format!("Claude is working here (command {} of {})", self.ai.auto_steps.max(1), crate::ai::MAX_AUTO_STEPS)).size(12.5).color(theme::ACCENT_HOVER)).wrap());
                        ui.add_space(4.0);
                        if ui.small_button(crate::lang::tr("Stop")).clicked() {
                            self.ai.typing = None;
                            self.ai_stop_auto(Some("Stopped. What was typed so far stays in the terminal."));
                        }
                    });
                });
            });
        } else if let Some(note) = self.ai.auto_note.clone() {
            ui.add_space(6.0);
            ui.label(RichText::new(note).size(12.0).color(theme::WARN));
        }
        ui.add_space(8.0);

        // the conversation
        let input_h = 124.0;
        let avail = (ui.available_height() - input_h).max(80.0);
        let mut type_cmd: Option<(String, bool)> = None;
        let mut suggestion: Option<String> = None;
        egui::ScrollArea::vertical().max_height(avail).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            if self.ai.messages.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                    ui.painter().rect_filled(r, 10.0, mix(bg, theme::ACCENT, 0.22));
                    icons::paint(ui.painter(), r.shrink(10.0), Icon::Spark, theme::ACCENT_HOVER);
                    ui.add_space(8.0);
                    ui.label(RichText::new(crate::lang::tr("Ask about what you see")).family(theme::bold()).size(14.0).color(fg));
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Ask about what you see, for example \"why is the disk full?\". A suggested command can be typed into the terminal for you; you decide whether it runs.").size(12.5).color(dim));
                ui.add_space(10.0);
                for s in ["Why is the disk full?", "What is using the CPU?", "Explain the last error"] {
                    let r = ui.add(egui::Button::new(RichText::new(crate::lang::tr(s)).size(12.5).color(fg)).fill(soft).corner_radius(8).min_size(vec2(ui.available_width(), 30.0)));
                    if r.clicked() {
                        suggestion = Some(crate::lang::tr(s).to_string());
                    }
                    ui.add_space(3.0);
                }
            }
            for m in self.ai.messages.iter() {
                if m.auto {
                    // the output sent back to Claude: one quiet line
                    let first = m.text.lines().next().unwrap_or_default();
                    ui.label(RichText::new(format!("↳ {first}")).size(11.5).color(dim));
                    ui.add_space(4.0);
                    continue;
                }
                let (fill, name) = if m.from_user { (mix(bg, dim, 0.16), "You") } else { (mix(bg, theme::ACCENT, 0.18), "Claude") };
                egui::Frame::new().fill(fill).corner_radius(10).inner_margin(egui::Margin::symmetric(11, 9)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(crate::lang::tr(name)).size(11.0).family(theme::bold()).color(if m.from_user { dim } else { theme::ACCENT_HOVER }));
                    ui.add_space(2.0);
                    // text and code blocks: the code in monospace, without the fences
                    for (n, part) in m.text.split("```").enumerate() {
                        if n % 2 == 1 {
                            let code = part.split_once('\n').map(|(_, c)| c).unwrap_or(part).trim();
                            egui::Frame::new().fill(mix(bg, Color32::BLACK, 0.35)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(code).monospace().size(12.5).color(fg));
                            });
                        } else if !part.trim().is_empty() {
                            ui.label(RichText::new(part.trim()).size(13.0).color(fg));
                        }
                    }
                    if !m.from_user {
                        if let Some(cmd) = crate::ai::extract_command(&m.text).filter(|c| !c.contains('\n')) {
                            let risky = crate::ai::is_risky(&cmd);
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if panel_action(ui, "Type in terminal", false, fg, bg).on_hover_text("Types it where you can watch; you press Enter yourself").clicked() {
                                    type_cmd = Some((cmd.clone(), false));
                                }
                                if risky {
                                    ui.label(RichText::new("looks risky: not run for you").size(11.5).color(theme::WARN));
                                } else if panel_action(ui, "Type and run", true, fg, bg).on_hover_text("Types it and presses Enter").clicked() {
                                    type_cmd = Some((cmd.clone(), true));
                                }
                            });
                        }
                    }
                });
                ui.add_space(6.0);
            }
            if self.ai.busy {
                ui.horizontal(|ui| {
                    typing_dots(ui, theme::ACCENT_HOVER);
                    ui.label(RichText::new(crate::lang::tr("Thinking…")).size(12.5).color(dim));
                });
            }
            if let Some(e) = &self.ai.error {
                ui.label(RichText::new(e).size(12.5).color(theme::ERROR));
            }
        });
        if let Some(s) = suggestion {
            self.ai.input = s;
        }
        if let Some((cmd, run)) = type_cmd {
            self.ai_type(tab_id, &cmd, run);
        }

        // the question
        let mut send = false;
        egui::Frame::new()
            .fill(soft)
            .corner_radius(10)
            .stroke(egui::Stroke::new(1.0, mix(bg, dim, 0.28)))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let width = ui.available_width();
                let r = ui.add(egui::TextEdit::multiline(&mut self.ai.input).desired_rows(2).desired_width(width).frame(egui::Frame::NONE).hint_text("Ask Claude…"));
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift) {
                    // Enter sends, Shift+Enter makes a new line
                    self.ai.input = self.ai.input.trim_end_matches('\n').to_string();
                    send = true;
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::lang::tr("Enter sends")).size(11.0).color(dim));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ready = !self.ai.busy && !self.ai.input.trim().is_empty();
                        let b = egui::Button::new(RichText::new(crate::lang::tr("Send")).color(Color32::WHITE).family(theme::bold())).fill(theme::ACCENT).corner_radius(8).min_size(vec2(64.0, 28.0));
                        if ui.add_enabled(ready, b).clicked() {
                            send = true;
                        }
                        if self.ai.typing.is_some() && ui.small_button("Stop typing").clicked() {
                            self.ai.typing = None;
                        }
                    });
                });
            });
        if send {
            self.ai_send(tab_id);
        }
    }

    fn panel_themes(&mut self, ui: &mut Ui, tab_id: u64, fg: Color32, dim: Color32, bg: Color32) {
        // "Font" opens the terminal settings
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
        let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
        if h > 0.0 {
            ui.painter().rect_filled(r, 6.0, mix(bg, dim, 0.1 * h));
        }
        ui.painter().text(pos2(r.left() + 2.0, r.center().y), egui::Align2::LEFT_CENTER, tr("Font"), egui::FontId::new(14.5, theme::bold()), dim);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(r.right() - 10.0, r.center().y), vec2(12.0, 12.0)), Icon::ChevronRight, dim);
        if resp.clicked() {
            self.term_panel_tab = PanelTab::Terminal;
        }
        let y = ui.cursor().top() + 4.0;
        ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0_f32, mix(bg, dim, 0.2)));
        ui.add_space(12.0);
        // with this many themes: all of them, or only the dark or light ones
        let filter_id = egui::Id::unique("theme-filter");
        let mut filter = ui.data(|m| m.get_temp::<u8>(filter_id).unwrap_or(0));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Themes")).family(theme::bold()).size(14.5).color(dim));
            ui.label(RichText::new(format!("{}", settings::COLOR_SCHEMES.len())).size(12.5).color(dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (value, label) in [(2u8, tr("Light")), (1, tr("Dark")), (0, tr("All"))] {
                    let on = filter == value;
                    let b = egui::Button::new(RichText::new(label).size(12.5).color(if on { fg } else { dim }))
                        .fill(if on { mix(bg, dim, 0.22) } else { Color32::TRANSPARENT })
                        .corner_radius(6)
                        .min_size(vec2(0.0, 22.0));
                    if ui.add(b).clicked() {
                        filter = value;
                    }
                }
            });
        });
        ui.data_mut(|m| m.insert_temp(filter_id, filter));
        ui.add_space(4.0);
        let current = self.tabs.iter().find(|t| t.id == tab_id).map(|t| t.scheme.clone()).unwrap_or_default();
        let mut chosen: Option<&'static str> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for s in settings::COLOR_SCHEMES {
                let dark = is_dark(s);
                if (filter == 1 && !dark) || (filter == 2 && dark) {
                    continue;
                }
                let active = s.name.eq_ignore_ascii_case(&current);
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
                let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
                let amount = if active { 0.14 } else { 0.08 * h };
                if amount > 0.0 {
                    ui.painter().rect_filled(row, 8.0, mix(bg, dim, amount));
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(vec2(4.0, 6.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                theme_thumb(&mut child, s, vec2(72.0, 48.0));
                child.add_space(10.0);
                child.vertical(|ui| {
                    ui.add_space(6.0);
                    let name = RichText::new(s.name).size(14.5).color(if active { fg } else { dim });
                    ui.label(if active { name.family(theme::bold()) } else { name });
                    if active {
                        ui.label(RichText::new(tr("in use")).size(12.0).color(dim));
                    }
                });
                if resp.clicked() {
                    chosen = Some(s.name);
                }
                ui.add_space(4.0);
            }
        });
        if let Some(name) = chosen {
            self.apply_tab_scheme(tab_id, name);
        }
    }

    /// Uses a theme for this terminal and remembers it: for its host when
    /// the host has its own theme, otherwise as the default.
    fn apply_tab_scheme(&mut self, tab_id: u64, name: &str) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        tab.scheme = name.to_string();
        let host_id = match &tab.source {
            TabSource::Host { host_id, .. } => Some(host_id.clone()),
            _ => None,
        };
        let host = host_id.as_deref().and_then(|h| self.vault.host(h).cloned());
        match (host_id, host) {
            (Some(id), Some(mut h)) if h.ssh.color_scheme.is_some() => {
                h.ssh.color_scheme = Some(name.to_string());
                self.vault.put(Some(id), ItemData::Host(h));
            }
            _ => self.settings.color_scheme = name.to_string(),
        }
    }

    fn panel_terminal(&mut self, ui: &mut Ui, tab_id: u64, fg: Color32, dim: Color32) {
        let label = |ui: &mut Ui, t: &str| {
            ui.label(RichText::new(t).size(13.5).color(dim));
        };
        label(ui, tr("Font"));
        let before = self.settings.terminal_font.clone();
        egui::ComboBox::from_id_salt("panel-font")
            .selected_text(RichText::new(self.settings.terminal_font.clone()).color(fg))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for f in settings::TERMINAL_FONTS {
                    ui.selectable_value(&mut self.settings.terminal_font, f.to_string(), *f);
                }
            });
        if self.settings.terminal_font != before {
            theme::install_fonts(ui.ctx(), &self.settings.terminal_font);
        }
        ui.add_space(6.0);
        label(ui, tr("Font size"));
        ui.add(egui::Slider::new(&mut self.settings.font_size, 4.0..=40.0).step_by(1.0));
        ui.add_space(6.0);
        label(ui, tr("Cursor"));
        ui.horizontal(|ui| {
            for (s, l) in [
                (settings::CursorStyle::Block, tr("Block")),
                (settings::CursorStyle::Underline, tr("Underline")),
                (settings::CursorStyle::Bar, tr("Bar")),
            ] {
                ui.selectable_value(&mut self.settings.cursor_style, s, l);
            }
        });
        ui.checkbox(&mut self.settings.cursor_blink, RichText::new(tr("Blinking cursor")).color(fg));
        ui.add_space(6.0);
        ui.checkbox(&mut self.settings.copy_on_select, RichText::new(tr("Copy text when selected")).color(fg));
        ui.checkbox(&mut self.settings.right_click_paste, RichText::new(tr("Right click pastes")).color(fg));
        ui.checkbox(&mut self.settings.ctrl_a_selects_all, RichText::new(tr("Ctrl+A selects all")).color(fg));
        ui.checkbox(&mut self.settings.warn_multiline_paste, RichText::new(tr("Ask before pasting several lines")).color(fg));
        ui.checkbox(&mut self.settings.bell_flash, RichText::new(tr("Flash on bell")).color(fg));
        ui.checkbox(&mut self.settings.auto_reconnect, RichText::new(tr("Reconnect by itself")).color(fg));

        // console sharing
        let (shared, joined) = self
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| (t.share.is_some(), t.joined.is_some()))
            .unwrap_or((false, false));
        if joined || !self.settings.feature_share {
            return;
        }
        ui.add_space(14.0);
        label(ui, tr("Get help"));
        ui.label(RichText::new(tr("A helper enters a code and sees this terminal live, and can type in it while you allow it.")).size(12.5).color(dim));
        ui.add_space(4.0);
        let text = if shared { tr("This session is shared") } else { tr("Share this session") };
        let b = egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(theme::ACCENT).corner_radius(6).min_size(vec2(ui.available_width(), 30.0));
        if ui.add_enabled(!shared, b).clicked() {
            self.start_sharing(tab_id);
        }
    }

    fn panel_snippets(&mut self, ui: &mut Ui, tab_id: u64, fg: Color32, dim: Color32, bg: Color32) {
        let snippets = self.vault.snippets();
        if snippets.is_empty() {
            ui.label(RichText::new(tr("No snippets yet. Add them under Snippets in the vault.")).color(dim));
            return;
        }
        let mut send: Option<(String, bool)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (_, s) in snippets {
                egui::Frame::new().fill(mix(bg, dim, 0.08)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(s.display_label()).family(theme::bold()).color(fg));
                    let first = s.script.lines().next().unwrap_or("").to_string();
                    ui.label(RichText::new(first).monospace().size(12.5).color(dim));
                    ui.horizontal(|ui| {
                        if ui.button(tr("Run")).clicked() {
                            send = Some((s.script.clone(), true));
                        }
                        if ui.button(tr("Paste")).clicked() {
                            send = Some((s.script.clone(), false));
                        }
                    });
                });
                ui.add_space(6.0);
            }
        });
        if let Some((script, run)) = send {
            self.send_snippet(tab_id, script, run);
        }
    }

    fn panel_history(&mut self, ui: &mut Ui, fg: Color32, dim: Color32, bg: Color32) {
        let entries: Vec<_> = self.history.entries.iter().rev().take(30).cloned().collect();
        if entries.is_empty() {
            ui.label(RichText::new(tr("No sessions yet.")).color(dim));
            return;
        }
        let mut open: Option<String> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for e in entries {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
                if h > 0.0 {
                    ui.painter().rect_filled(r, 8.0, mix(bg, dim, 0.1 * h));
                }
                let title = if e.label.is_empty() { e.address.clone() } else { e.label.clone() };
                ui.painter().text(pos2(r.left() + 8.0, r.top() + 14.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(14.0), fg);
                let sub = format!("{} · {}", e.protocol, crate::ui::widgets::time_ago(e.started_at));
                ui.painter().text(pos2(r.left() + 8.0, r.top() + 32.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(12.0), dim);
                if resp.clicked() {
                    open = e.host_id.clone();
                }
            }
        });
        if let Some(h) = open {
            if self.vault.host(&h).is_some() {
                self.connect_host(&h, None);
            }
        }
    }
}
