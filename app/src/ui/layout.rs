//! Building blocks of the settings pages: a navigation with icons, cards
//! with a hairline border, switch rows, a segmented control, status
//! capsules and code boxes with a Copy button.

use egui::{vec2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, Ui};

use super::icons::{self, Icon};
use super::theme;
use super::widgets::{secondary, subtle, tile, toggle};

/// A card of the settings pages: the card colour with a hairline border.
pub fn settings_card() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::CARD)
        .corner_radius(12)
        .inner_margin(egui::Margin::same(18))
        .stroke(Stroke::new(1.0, theme::CARD_BORDER))
}

/// A small heading above a group of entries, in capitals.
pub fn nav_header(ui: &mut Ui, text: &str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(RichText::new(crate::lang::tr(text).to_uppercase()).size(11.0).family(theme::bold()).color(theme::TEXT_FAINT));
    });
    ui.add_space(4.0);
}

/// An entry of the settings navigation: icon, label, a bar at the left
/// while chosen.
pub fn nav_item(ui: &mut Ui, icon: Icon, label: &str, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let hover = theme::fade(ui.ctx(), resp.id.with("hover"), resp.hovered(), 0.12);
    let on = theme::fade(ui.ctx(), resp.id.with("on"), active, 0.15);
    let p = ui.painter();
    let fill = theme::mix(theme::mix(theme::MAIN_BG, theme::CARD, hover), theme::SELECTED, on);
    if hover > 0.01 || on > 0.01 {
        p.rect_filled(rect, 8.0, fill);
    }
    if on > 0.01 {
        let bar = Rect::from_center_size(egui::pos2(rect.left() + 3.0, rect.center().y), vec2(3.0, 16.0 * on));
        p.rect_filled(bar, 1.5, theme::ACCENT);
    }
    let color = theme::mix(theme::TEXT_DIM, theme::TEXT, on.max(hover * 0.6));
    icons::paint_topic(p, Rect::from_center_size(egui::pos2(rect.left() + 24.0, rect.center().y), vec2(16.0, 16.0)), icon, color, fill);
    let font = FontId::new(14.0, if active { theme::bold() } else { egui::FontFamily::Proportional });
    let galley = p.layout_no_wrap(crate::lang::tr(label).to_string(), font, color);
    p.galley(egui::pos2(rect.left() + 44.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp
}

/// A status label: a dot and a word in a tinted capsule.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(crate::lang::tr(text).to_string(), FontId::new(12.0, theme::bold()), color);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 28.0, 22.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 11.0, theme::mix(theme::CARD, color, 0.16));
    p.circle_filled(egui::pos2(rect.left() + 11.0, rect.center().y), 3.0, color);
    p.galley(egui::pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0), galley, color);
}

/// The head of a settings page: a tile with an icon, a title, an optional
/// status capsule and a line of text below.
pub fn hero(ui: &mut Ui, icon: Icon, tile_color: Color32, title: &str, text: &str, status: Option<(&str, Color32)>) {
    settings_card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
            tile(ui.painter(), rect, tile_color, icon);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::lang::tr(title)).family(theme::bold()).size(18.0).color(theme::TEXT));
                    if let Some((t, c)) = status {
                        ui.add_space(4.0);
                        chip(ui, t, c);
                    }
                });
                if !text.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(crate::lang::tr(text)).color(theme::TEXT_DIM).size(13.0));
                }
            });
        });
    });
}

/// The heading of a card: a title and, below, a line saying what it is for.
pub fn card_title(ui: &mut Ui, title: &str, text: &str) {
    ui.label(RichText::new(crate::lang::tr(title)).family(theme::bold()).size(15.5).color(theme::TEXT));
    if !text.is_empty() {
        ui.add_space(2.0);
        subtle(ui, text);
    }
    ui.add_space(10.0);
}

fn row_frame() -> egui::Frame {
    egui::Frame::new().fill(theme::ROW).corner_radius(9).inner_margin(egui::Margin::symmetric(14, 11))
}

/// A switch on its own row: label and help at the left, the switch at the right.
pub fn row_toggle(ui: &mut Ui, label: &str, help: &str, on: &mut bool) -> bool {
    let mut changed = false;
    row_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 56.0);
                ui.label(RichText::new(crate::lang::tr(label)).color(theme::TEXT).size(14.0));
                if !help.is_empty() {
                    ui.add_space(1.0);
                    ui.label(RichText::new(crate::lang::tr(help)).color(theme::TEXT_DIM).size(12.5));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                changed = toggle(ui, on).changed();
            });
        });
    });
    ui.add_space(6.0);
    changed
}

/// A row with a label and a help text at the left and a free control at the right.
pub fn row_with(ui: &mut Ui, label: &str, help: &str, control: impl FnOnce(&mut Ui)) {
    row_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 230.0).max(120.0));
                ui.label(RichText::new(crate::lang::tr(label)).color(theme::TEXT).size(14.0));
                if !help.is_empty() {
                    ui.add_space(1.0);
                    ui.label(RichText::new(crate::lang::tr(help)).color(theme::TEXT_DIM).size(12.5));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        });
    });
    ui.add_space(6.0);
}

/// A row of choices in one capsule; the chosen one is filled. Returns
/// whether the choice changed. `options` are (value, label).
pub fn segmented(ui: &mut Ui, value: &mut String, options: &[(&str, &str)]) -> bool {
    let font = FontId::new(13.5, theme::bold());
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, l)| ui.painter().layout_no_wrap(crate::lang::tr(l).to_string(), font.clone(), theme::TEXT))
        .collect();
    let pad = 16.0;
    let h = 30.0;
    let total: f32 = galleys.iter().map(|g| g.size().x + 2.0 * pad).sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, h + 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, theme::INSET);
    let mut x = rect.left() + 3.0;
    let mut changed = false;
    for ((val, _), galley) in options.iter().zip(galleys) {
        let w = galley.size().x + 2.0 * pad;
        let seg = Rect::from_min_size(egui::pos2(x, rect.top() + 3.0), vec2(w, h));
        let resp = ui.interact(seg, ui.scope_id().with(("segment", *val)), Sense::click());
        let active = value == val;
        let on = theme::fade(ui.ctx(), resp.id.with("on"), active, 0.15);
        let hover = theme::fade(ui.ctx(), resp.id.with("hover"), resp.hovered() && !active, 0.12);
        let p = ui.painter();
        p.rect_filled(seg, 8.0, theme::mix(theme::mix(theme::INSET, theme::BUTTON, hover), theme::ACCENT, on));
        let color = theme::mix(theme::TEXT_DIM, Color32::WHITE, on.max(hover * 0.7));
        p.galley(egui::pos2(seg.center().x - galley.size().x / 2.0, seg.center().y - galley.size().y / 2.0), galley, color);
        if resp.clicked() && !active {
            *value = (*val).to_string();
            changed = true;
        }
        x += w;
    }
    changed
}

/// Monospace text in a dark box with a Copy button. Returns true when Copy
/// was pressed (the text is already on the clipboard).
pub fn code_box(ui: &mut Ui, text: &str) -> bool {
    let mut copied = false;
    egui::Frame::new().fill(theme::INSET).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 80.0);
                ui.add(egui::Label::new(RichText::new(text).monospace().size(12.5).color(theme::TEXT)).wrap());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if secondary(ui, "Copy").clicked() {
                    ui.ctx().copy_text(text.to_string());
                    copied = true;
                }
            });
        });
    });
    copied
}

/// A row with a name, a line of help and a button at the right: what is behind it opens when
/// the button is pressed (a dialog), so the page itself stays short. True when it was pressed.
pub fn row_action(ui: &mut Ui, label: &str, help: &str, button: &str) -> bool {
    let mut clicked = false;
    row_with(ui, label, help, |ui| clicked = secondary(ui, button).clicked());
    clicked
}

/// The same for something that deletes or cannot be undone: the button is red.
pub fn row_action_danger(ui: &mut Ui, label: &str, help: &str, button: &str) -> bool {
    let mut clicked = false;
    row_with(ui, label, help, |ui| clicked = super::widgets::danger(ui, button).clicked());
    clicked
}

/// What was chosen in the footer of a dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Nothing,
    Ok,
    Cancel,
}

/// A dialog of the settings: a title and a body. The body says whether the dialog stays open;
/// Escape and a click outside close it too. Returns whether it stays open.
pub fn dialog(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut Ui) -> bool) -> bool {
    let frame = egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0_f32, theme::SIDEBAR_BORDER))
        .corner_radius(14)
        .inner_margin(egui::Margin::same(22));
    let resp = super::anim::modal(ctx, egui::Id::unique(("settings-dialog", id))).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new(crate::lang::tr(title)).family(theme::bold()).size(19.0).color(theme::TEXT));
        ui.add_space(4.0);
        body(ui)
    });
    resp.inner && !resp.should_close()
}

/// The footer of a dialog: the main button at the right, Cancel beside it.
pub fn dialog_buttons(ui: &mut Ui, ok: &str, enabled: bool, danger: bool) -> Choice {
    let mut choice = Choice::Nothing;
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let main = ui
            .add_enabled_ui(enabled, |ui| if danger { super::widgets::danger(ui, ok) } else { super::widgets::primary(ui, ok) })
            .inner;
        if main.clicked() {
            choice = Choice::Ok;
        }
        if secondary(ui, "Cancel").clicked() {
            choice = Choice::Cancel;
        }
    });
    choice
}
