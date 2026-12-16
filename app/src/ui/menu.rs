//! Menus that drop down from a button or open on a right click, with one look everywhere: flat rows
//! with room to breathe, a clear highlight under the pointer, an icon where it helps, a short
//! grey line of explanation where a name alone would not say enough, and small section titles.
//! They close with a click outside, with Escape, or once something was chosen.

use egui::{pos2, vec2, Align, Color32, FontId, Id, Layout, Rect, Response, Sense, Stroke, Ui};

use super::icons::{self, Icon};
use super::theme;

/// The narrowest a menu gets, so short names do not make a thin sliver.
const MIN_WIDTH: f32 = 230.0;

/// Gives the menu's contents their look: rows without a button frame, highlighted under the pointer.
pub fn style(ui: &mut Ui) {
    let s = ui.style_mut();
    s.spacing.item_spacing = vec2(0.0, 2.0);
    s.spacing.button_padding = vec2(12.0, 7.0);
    s.spacing.interact_size.y = 32.0;
    let w = &mut s.visuals.widgets;
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = 7.into();
        state.expansion = 0.0;
    }
    w.inactive.bg_fill = Color32::TRANSPARENT;
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    w.hovered.bg_fill = theme::SELECTED;
    w.hovered.weak_bg_fill = theme::SELECTED;
    w.hovered.fg_stroke = Stroke::new(1.0_f32, theme::TEXT);
    w.active.bg_fill = theme::ACCENT.linear_multiply(0.55);
    w.active.weak_bg_fill = theme::ACCENT.linear_multiply(0.55);
    w.active.fg_stroke = Stroke::new(1.0_f32, theme::TEXT);
    w.open.bg_fill = theme::SELECTED;
    w.open.weak_bg_fill = theme::SELECTED;
}

fn contents(ui: &mut Ui, min_width: f32, add: impl FnOnce(&mut Ui)) {
    style(ui);
    ui.set_min_width(min_width);
    ui.with_layout(Layout::top_down_justified(Align::LEFT), add);
}

/// The list that opens below `anchor` after a click on it (the click is handled here: nothing to
/// toggle by hand).
pub fn dropdown(_ui: &mut Ui, id: Id, anchor: &Response, add: impl FnOnce(&mut Ui)) {
    super::widgets::menu_popup(anchor, id).show(|ui| contents(ui, MIN_WIDTH, add));
}

/// The same for a list that has to be as wide as the thing it opens from.
pub fn dropdown_as_wide(_ui: &mut Ui, id: Id, anchor: &Response, add: impl FnOnce(&mut Ui)) {
    let width = (anchor.rect.width() - 8.0).max(MIN_WIDTH.min(160.0));
    super::widgets::menu_popup(anchor, id).show(|ui| contents(ui, width, add));
}

/// The list that opens at the pointer on a right click on `response`.
pub fn context(response: &Response, add: impl FnOnce(&mut Ui)) {
    response.context_menu(|ui| contents(ui, MIN_WIDTH - 30.0, add));
}

/// How wide a row has to be for its text (and hint) to fit. The menu grows to the widest row, so
/// nothing sticks out of it.
fn row_width(ui: &Ui, icon: Option<Icon>, text: &str, hint: &str) -> f32 {
    let measure = |s: &str, size: f32| ui.painter().layout_no_wrap(crate::lang::tr(s).to_string(), FontId::proportional(size), theme::TEXT).size().x;
    let widest = measure(text, 14.5).max(if hint.is_empty() { 0.0 } else { measure(hint, 12.5) });
    13.0 + if icon.is_some() { 27.0 } else { 0.0 } + widest + 16.0
}

fn row(ui: &mut Ui, icon: Option<Icon>, text: &str, hint: &str, color: Color32) -> Response {
    let height = if hint.is_empty() { 34.0 } else { 48.0 };
    let need = row_width(ui, icon, text, hint).max(MIN_WIDTH - 30.0);
    // the menu is as wide as its widest row (it settles within a frame)
    ui.set_min_width(need);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(need), height), Sense::click());
    paint_row(ui, rect, &resp, icon, text, hint, color);
    resp
}

/// A row of a menu: an icon (or none), the name, and below it a grey line when `hint` is given.
pub fn item(ui: &mut Ui, icon: Option<Icon>, text: &str, hint: &str) -> Response {
    // the same rows as the menus of the window bar
    match (icon, hint.is_empty()) {
        (Some(icon), true) => super::widgets::menu_item(ui, icon, crate::lang::tr(text), "", false),
        (Some(icon), false) => super::widgets::menu_item_described(ui, icon, crate::lang::tr(text), crate::lang::tr(hint)),
        (None, _) => row(ui, None, text, hint, theme::TEXT),
    }
}

fn paint_row(ui: &Ui, rect: Rect, resp: &Response, icon: Option<Icon>, text: &str, hint: &str, color: Color32) {
    let p = ui.painter();
    if resp.hovered() || resp.has_focus() {
        p.rect_filled(rect.shrink2(vec2(0.0, 0.5)), 7.0, if resp.is_pointer_button_down_on() { theme::ACCENT.linear_multiply(0.55) } else { theme::SELECTED });
    }
    let mut x = rect.left() + 13.0;
    let top = if hint.is_empty() { rect.center().y } else { rect.top() + 17.0 };
    if let Some(icon) = icon {
        icons::paint(p, Rect::from_center_size(pos2(x + 7.0, top), vec2(15.0, 15.0)), icon, if color == theme::TEXT { theme::TEXT_DIM } else { color });
        x += 27.0;
    }
    p.text(pos2(x, top), egui::Align2::LEFT_CENTER, crate::lang::tr(text), FontId::proportional(14.5), color);
    if !hint.is_empty() {
        p.text(pos2(x, rect.top() + 34.0), egui::Align2::LEFT_CENTER, crate::lang::tr(hint), FontId::proportional(12.5), theme::TEXT_FAINT);
    }
}

/// A small title between groups of rows.
pub fn section(ui: &mut Ui, text: &str) {
    super::widgets::menu_heading(ui, &crate::lang::tr(text).to_uppercase());
}
