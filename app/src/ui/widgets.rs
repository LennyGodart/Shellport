//! Reusable widgets in the app's style.

use egui::{vec2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, Ui};
use crate::i18n::tr;

use super::icons::{self, Icon};
use super::{anim, theme};

/// How a painted button looks: its fill at rest and under the pointer, its
/// text colour, and an edge and a glow if it has them.
struct ButtonLook {
    fill: Color32,
    hover: Color32,
    text: Color32,
    bold: bool,
    edge: Option<Color32>,
    glow: Option<Color32>,
}

/// A button drawn in the app's style: the colour fades in under the
/// pointer, it sinks a pixel while held, and keyboard focus shows a ring.
fn styled_button(ui: &mut Ui, text: &str, look: ButtonLook) -> Response {
    let text = crate::lang::tr(text);
    let enabled = ui.is_enabled();
    let font = if look.bold { FontId::new(14.0, theme::bold()) } else { FontId::proportional(14.0) };
    let text_color = if enabled { look.text } else { look.text.gamma_multiply(0.55) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, text_color);
    let size = vec2((galley.size().x + 28.0).max(64.0), 32.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let h = if enabled { anim::hover(ui.ctx(), resp.id, resp.hovered()) } else { 0.0 };
        let r = pressed_rect(&resp, rect);
        if let Some(glow) = look.glow {
            if h > 0.0 {
                let shadow = egui::epaint::Shadow { offset: [0, 3], blur: 12, spread: 0, color: glow.gamma_multiply(0.45 * h) };
                p.add(shadow.as_shape(r, 8));
            }
        }
        let fill = anim::mix(look.fill, look.hover, h);
        p.rect_filled(r, 8.0, if enabled { fill } else { fill.gamma_multiply(0.5) });
        if let Some(edge) = look.edge {
            p.rect_stroke(r, 8.0, Stroke::new(1.0_f32, edge), egui::StrokeKind::Inside);
        }
        if resp.has_focus() {
            p.rect_stroke(r.expand(2.0), 10.0, Stroke::new(1.5_f32, theme::ACCENT_HOVER), egui::StrokeKind::Outside);
        }
        p.galley(r.center() - galley.size() / 2.0, galley, text_color);
    }
    resp
}

/// Filled accent button.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    styled_button(
        ui,
        text,
        ButtonLook { fill: theme::ACCENT, hover: theme::ACCENT_HOVER, text: Color32::WHITE, bold: true, edge: None, glow: Some(theme::ACCENT) },
    )
}

/// Neutral button.
pub fn secondary(ui: &mut Ui, text: &str) -> Response {
    styled_button(
        ui,
        text,
        ButtonLook { fill: theme::BUTTON, hover: theme::BUTTON_HOVER, text: theme::TEXT, bold: false, edge: Some(theme::CARD_BORDER), glow: None },
    )
}

pub fn danger(ui: &mut Ui, text: &str) -> Response {
    styled_button(
        ui,
        text,
        ButtonLook { fill: theme::ERROR.linear_multiply(0.85), hover: theme::ERROR, text: Color32::WHITE, bold: true, edge: None, glow: Some(theme::ERROR) },
    )
}

/// Toolbar button: icon + label, background only on hover.
pub fn tool_button(ui: &mut Ui, icon: Icon, text: &str) -> Response {
    let font = FontId::new(14.5, theme::bold());
    let galley = ui.painter().layout_no_wrap(crate::lang::tr(text).to_string(), font, theme::TEXT);
    let w = 10.0 + 16.0 + 8.0 + galley.size().x + 11.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 31.0), Sense::click());
    let fill = anim::hover_fill(ui, &resp, Color32::TRANSPARENT, theme::BUTTON);
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, 6.0, fill);
    }
    let icon_rect = Rect::from_center_size(egui::pos2(rect.left() + 10.0 + 8.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon_rect, icon, theme::TEXT);
    ui.painter().galley(
        egui::pos2(icon_rect.right() + 8.0, rect.center().y - galley.size().y / 2.0),
        galley,
        theme::TEXT,
    );
    resp
}

/// Split button: main part and a dropdown arrow. Returns (main, arrow).
pub fn split_button(ui: &mut Ui, icon: Icon, text: &str) -> (Response, Response) {
    let font = FontId::new(14.5, theme::bold());
    let galley = ui.painter().layout_no_wrap(crate::lang::tr(text).to_string(), font, theme::TEXT);
    let main_w = 10.0 + 14.0 + 7.0 + galley.size().x + 11.0;
    let (rect, _) = ui.allocate_exact_size(vec2(main_w + 2.0 + 29.0, 31.0), Sense::hover());
    let main_rect = Rect::from_min_size(rect.min, vec2(main_w, 31.0));
    let arrow_rect = Rect::from_min_size(egui::pos2(main_rect.right() + 2.0, rect.top()), vec2(29.0, 31.0));
    let main = ui.interact(main_rect, ui.scope_id().with(("split-main", text)), Sense::click());
    let arrow = ui.interact(arrow_rect, ui.scope_id().with(("split-arrow", text)), Sense::click());
    let p = ui.painter();
    let fill = |r: &Response| anim::hover_fill(ui, r, theme::BUTTON, theme::BUTTON_HOVER);
    p.rect_filled(main_rect, egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, fill(&main));
    p.rect_filled(arrow_rect, egui::CornerRadius { nw: 0, sw: 0, ne: 6, se: 6 }, fill(&arrow));
    let ir = Rect::from_center_size(egui::pos2(main_rect.left() + 10.0 + 7.0, main_rect.center().y), vec2(14.0, 14.0));
    icons::paint(p, ir, icon, theme::TEXT);
    p.galley(egui::pos2(ir.right() + 7.0, main_rect.center().y - galley.size().y / 2.0), galley, theme::TEXT);
    icons::paint(p, arrow_rect.shrink2(vec2(9.0, 10.0)), Icon::ChevronDown, theme::TEXT);
    (main, arrow)
}

// ----- dropdown menus ----------------------------------------------------------------

/// A dropdown menu opening below `button` (a click on it opens and closes
/// it, a click on an entry closes it): rounded, with a soft edge and
/// shadow, a little apart from the button.
pub fn menu_popup(button: &Response, id: egui::Id) -> egui::Popup<'static> {
    egui::Popup::from_toggle_button_response(button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .align(egui::RectAlign::BOTTOM_START)
        .gap(6.0)
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(Stroke::new(1.0_f32, theme::SIDEBAR_BORDER))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(6))
                .shadow(egui::epaint::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(140) }),
        )
}

/// Sets a menu's width and the gap between its entries.
pub fn menu_body(ui: &mut Ui, width: f32) {
    ui.set_min_width(width);
    ui.set_max_width(width);
    ui.spacing_mut().item_spacing.y = 2.0;
}

/// One entry of a dropdown menu, across its whole width: an icon, the text
/// and on the right a dim hint (a shortcut). `current` marks the open one.
pub fn menu_item(ui: &mut Ui, icon: Icon, text: &str, hint: &str, current: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    // what is behind the icon (its holes are drawn in that colour)
    let behind = if current {
        let fill = anim::mix(theme::SELECTED, theme::BUTTON_HOVER, h * 0.5);
        p.rect_filled(rect, 7.0, fill);
        p.rect_filled(Rect::from_center_size(egui::pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 14.0)), 2.0, theme::ACCENT);
        fill
    } else {
        if h > 0.0 {
            p.rect_filled(pressed_rect(&resp, rect), 7.0, theme::BUTTON_HOVER.gamma_multiply(h));
        }
        anim::mix(theme::PANEL, theme::BUTTON_HOVER, h)
    };
    let ir = Rect::from_center_size(egui::pos2(rect.left() + 19.0, rect.center().y), vec2(15.0, 15.0));
    let icon_color = if current { theme::ACCENT_HOVER } else { anim::mix(theme::TEXT_DIM, theme::TEXT, h) };
    // the sidebar's icons, so a section looks the same in both places
    icons::paint_nav(p, ir, icon, icon_color, behind);
    let hint_w = if hint.is_empty() {
        0.0
    } else {
        let r = p.text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, hint, FontId::proportional(12.0), theme::TEXT_FAINT);
        r.width() + 12.0
    };
    let clip = Rect::from_min_max(egui::pos2(ir.right() + 11.0, rect.top()), egui::pos2(rect.right() - 10.0 - hint_w, rect.bottom()));
    p.with_clip_rect(clip).text(egui::pos2(ir.right() + 11.0, rect.center().y), egui::Align2::LEFT_CENTER, text, FontId::proportional(14.0), theme::TEXT);
    resp
}

/// A menu entry with a second line saying what it does, its icon on a
/// small tile.
pub fn menu_item_described(ui: &mut Ui, icon: Icon, title: &str, description: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    if h > 0.0 {
        p.rect_filled(pressed_rect(&resp, rect), 7.0, theme::BUTTON_HOVER.gamma_multiply(h));
    }
    let tile = Rect::from_center_size(egui::pos2(rect.left() + 22.0, rect.center().y), vec2(30.0, 30.0));
    let tile_fill = anim::mix(theme::BUTTON, theme::ACCENT, h);
    p.rect_filled(tile, 7.0, tile_fill);
    icons::paint_nav(p, tile.shrink(8.0), icon, anim::mix(theme::TEXT_DIM, Color32::WHITE, h), tile_fill);
    let x = tile.right() + 12.0;
    let clip = Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(rect.right() - 8.0, rect.bottom()));
    p.with_clip_rect(clip).text(egui::pos2(x, rect.center().y - 1.0), egui::Align2::LEFT_BOTTOM, title, FontId::new(14.0, theme::bold()), theme::TEXT);
    p.with_clip_rect(clip).text(egui::pos2(x, rect.center().y + 2.0), egui::Align2::LEFT_TOP, description, FontId::proportional(12.0), theme::TEXT_DIM);
    resp
}

/// A thin line between groups of menu entries.
pub fn menu_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(rect.left() + 6.0..=rect.right() - 6.0, rect.center().y, Stroke::new(1.0_f32, theme::SIDEBAR_BORDER));
}

/// A small dim heading above a group of menu entries.
pub fn menu_heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.bottom() - 4.0), egui::Align2::LEFT_BOTTOM, text, FontId::new(11.5, theme::bold()), theme::TEXT_FAINT);
}

/// A label above a single-line text field.
pub fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> Response {
    ui.label(RichText::new(crate::lang::tr(label)).color(theme::TEXT_DIM).size(13.0));
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(vec2(10.0, 7.0)),
    )
}

pub fn password_field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, show: &mut bool) -> Response {
    ui.label(RichText::new(crate::lang::tr(label)).color(theme::TEXT_DIM).size(13.0));
    ui.horizontal(|ui| {
        let w = ui.available_width() - 96.0;
        let r = ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .password(!*show)
                .desired_width(w)
                .margin(vec2(10.0, 7.0)),
        );
        let eye = if *show { tr("Hide") } else { tr("Show") };
        if ui.small_button(eye).clicked() {
            *show = !*show;
        }
        r
    })
    .inner
}

pub fn optional_field(ui: &mut Ui, label: &str, value: &mut Option<String>, hint: &str) {
    let mut s = value.clone().unwrap_or_default();
    if field(ui, label, &mut s, hint).changed() {
        *value = if s.trim().is_empty() { None } else { Some(s) };
    }
}

/// Number field bound to an Option (empty = inherit).
pub fn optional_number<T>(ui: &mut Ui, label: &str, value: &mut Option<T>, hint: &str)
where
    T: std::str::FromStr + ToString + Copy,
{
    ui.label(RichText::new(label).color(theme::TEXT_DIM).size(13.0));
    let id = ui.scope_id().with(("optnum", label));
    let mut text: String = ui
        .data_mut(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.map(|v| v.to_string()).unwrap_or_default());
    let r = ui.add(
        egui::TextEdit::singleline(&mut text)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(vec2(10.0, 7.0)),
    );
    if r.changed() {
        *value = text.trim().parse::<T>().ok();
    }
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(crate::lang::tr(text)).family(theme::bold()).size(15.5).color(theme::TEXT));
    ui.add_space(3.0);
}

pub fn subtle(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(crate::lang::tr(text)).color(theme::TEXT_DIM).size(13.0));
}

/// Coloured square with a white glyph.
pub fn tile(p: &egui::Painter, rect: Rect, color: Color32, icon: Icon) {
    p.rect_filled(rect, rect.width() * 0.18, color);
    icons::paint_topic(p, rect.shrink(rect.width() * 0.26), icon, Color32::WHITE, color);
}

/// A connection message for people: library wording ("Failed to open
/// channel (AdministrativelyProhibited)", "os error 10061") replaced by
/// what it means. Messages that are already plain pass through.
pub fn friendly_reason(msg: &str) -> String {
    let m = msg.trim();
    let lower = m.to_lowercase();
    if lower.contains("administrativelyprohibited") {
        return tr("The server does not allow this forwarding: TCP forwarding is switched off there (AllowTcpForwarding in its SSH settings).").into();
    }
    if lower.contains("os error 10061") || lower.contains("connection refused") {
        return tr("The connection was refused: nothing listens on that port. Is SSH running there, and is the port right?").into();
    }
    if lower.contains("os error 10060") || lower.contains("timed out") && !lower.contains("did not answer") {
        return tr("No answer in time: the machine is offline, or a firewall blocks the port.").into();
    }
    if lower.contains("os error 11001") || lower.contains("no such host") {
        return tr("This name could not be found. Check the spelling, or use the IP address.").into();
    }
    if lower == "cancelled" {
        return tr("Connecting was cancelled.").into();
    }
    if lower == "connection lost" {
        return tr("The connection to the host broke: the network dropped, the computer slept, or the server restarted.").into();
    }
    if lower == "shell ended" || lower == "disconnected" {
        return tr("The remote shell has ended. Reconnect to open a new one.").into();
    }
    m.to_string()
}

/// A host's tile: its operating system's colour and logo (the logo glyphs
/// of the bundled Nerd Font), or a prompt sign when the OS is not known.
pub fn os_tile(p: &egui::Painter, rect: Rect, os: &str) {
    p.rect_filled(rect, rect.width() * 0.18, theme::os_color(os));
    match theme::os_glyph(os) {
        Some(g) => {
            p.text(rect.center() + vec2(0.0, rect.height() * 0.02), egui::Align2::CENTER_CENTER, g, FontId::monospace(rect.height() * 0.62), Color32::WHITE);
        }
        None => icons::paint(p, rect.shrink(rect.width() * 0.26), Icon::Prompt, Color32::WHITE),
    }
}

pub const CARD_HEIGHT: f32 = 60.0;

/// A clickable card with tile, title and subtitle (host / group style).
pub fn card(ui: &mut Ui, width: f32, tile_color: Color32, icon: Icon, title: &str, subtitle: &str, status: Option<Color32>) -> Response {
    card_with(ui, Sense::click(), width, |p, t| tile(p, t, tile_color, icon), title, subtitle, status)
}

/// A host's card, with its operating system's logo.
pub fn host_card(ui: &mut Ui, width: f32, os: &str, title: &str, subtitle: &str, status: Option<Color32>) -> Response {
    host_card_with(ui, Sense::click(), width, os, title, subtitle, status)
}

/// A host's card that senses what `sense` says (click and drag: it can be
/// dragged to another place).
pub fn host_card_with(ui: &mut Ui, sense: Sense, width: f32, os: &str, title: &str, subtitle: &str, status: Option<Color32>) -> Response {
    card_with(ui, sense, width, |p, t| os_tile(p, t, os), title, subtitle, status)
}

fn card_with(ui: &mut Ui, sense: Sense, width: f32, paint_tile: impl FnOnce(&egui::Painter, Rect), title: &str, subtitle: &str, status: Option<Color32>) -> Response {
    let (hit, resp) = ui.allocate_exact_size(vec2(width, CARD_HEIGHT), sense);
    // under the pointer the card lifts a little: it rises and casts a shadow
    let h = anim::hover(ui.ctx(), resp.id, resp.hovered());
    paint_card(ui.painter(), hit, h, resp.is_pointer_button_down_on(), paint_tile, title, subtitle, status);
    resp
}

/// How a card looks: `lift` (0 to 1) raises it with a shadow (under the
/// pointer), `pressed` makes it a pixel smaller (held down). Also draws the
/// copy of a card that follows the pointer while it is dragged.
#[allow(clippy::too_many_arguments)]
pub fn paint_card(p: &egui::Painter, hit: Rect, lift: f32, pressed: bool, paint_tile: impl FnOnce(&egui::Painter, Rect), title: &str, subtitle: &str, status: Option<Color32>) {
    let rect = hit.translate(vec2(0.0, -1.5 * lift));
    if lift > 0.0 {
        let shadow = egui::epaint::Shadow { offset: [0, 5], blur: 16, spread: 0, color: Color32::from_black_alpha((90.0 * lift) as u8) };
        p.add(shadow.as_shape(rect, 10));
    }
    let surface = if pressed { rect.shrink(1.0) } else { rect };
    p.rect_filled(surface, 10.0, anim::mix(theme::CARD, theme::CARD_HOVER, lift));
    p.rect_stroke(surface, 10.0, Stroke::new(1.0_f32, anim::mix(theme::CARD_BORDER, theme::ACCENT.gamma_multiply(0.6), lift)), egui::StrokeKind::Inside);
    let t = Rect::from_min_size(egui::pos2(rect.left() + 12.0, rect.center().y - 20.0), vec2(40.0, 40.0));
    paint_tile(p, t);
    let text_x = t.right() + 11.0;
    let title_g = p.layout_no_wrap(title.to_string(), FontId::new(14.0, theme::bold()), theme::TEXT);
    let sub_g = p.layout_no_wrap(subtitle.to_string(), FontId::new(12.0, egui::FontFamily::Proportional), theme::TEXT_DIM);
    let y0 = rect.center().y - 17.0;
    let clip = Rect::from_min_max(egui::pos2(text_x, rect.top()), egui::pos2(rect.right() - 26.0, rect.bottom()));
    p.with_clip_rect(clip).galley(egui::pos2(text_x, y0), title_g, theme::TEXT);
    p.with_clip_rect(clip).galley(egui::pos2(text_x, y0 + 19.0), sub_g, theme::TEXT_DIM);
    if let Some(c) = status {
        p.circle_filled(egui::pos2(rect.right() - 13.0, rect.top() + 13.0), 4.0, c);
    }
}

/// The background of a clickable surface: a pixel smaller while it is
/// held down, so a press is felt at once.
pub fn pressed_rect(resp: &Response, rect: Rect) -> Rect {
    if resp.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    }
}

/// iOS-style switch.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = theme::fade(ui.ctx(), resp.id, *on, 0.16);
    let bg = theme::mix(theme::BUTTON_HOVER, theme::ACCENT, t);
    ui.painter().rect_filled(rect, 11.0, bg);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, Color32::WHITE);
    resp
}

pub fn toggle_row(ui: &mut Ui, label: &str, help: &str, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 50.0);
            ui.label(RichText::new(crate::lang::tr(label)).color(theme::TEXT));
            if !help.is_empty() {
                ui.label(RichText::new(crate::lang::tr(help)).color(theme::TEXT_DIM).size(12.5));
            }
        });
        changed = toggle(ui, on).changed();
    });
    changed
}

/// Optional tri-state boolean (inherit / on / off) as a combo.
pub fn tri_state(ui: &mut Ui, label: &str, value: &mut Option<bool>, inherit_label: &str) {
    ui.label(RichText::new(label).color(theme::TEXT_DIM).size(13.0));
    let text = match value {
        None => inherit_label.to_string(),
        Some(true) => tr("On").to_string(),
        Some(false) => tr("Off").to_string(),
    };
    egui::ComboBox::from_id_salt(("tri", label))
        .selected_text(text)
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, inherit_label);
            ui.selectable_value(value, Some(true), tr("On"));
            ui.selectable_value(value, Some(false), tr("Off"));
        });
}

pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
}

/// Empty-state message with a big icon.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        // it floats a little (2 px, slowly) so an empty page is not dead
        let bob = (ui.input(|i| i.time) as f32 * 1.6).sin() * 2.0;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        let rect = rect.translate(vec2(0.0, bob));
        ui.painter().rect_filled(rect, 16.0, theme::CARD);
        icons::paint(ui.painter(), rect.shrink(18.0), icon, theme::TEXT_DIM);
        ui.add_space(12.0);
        ui.label(RichText::new(title).family(theme::bold()).size(18.0));
        ui.label(RichText::new(text).color(theme::TEXT_DIM));
    });
}

/// An empty page: a small icon tile, a title and one line of text in the
/// middle of the remaining space, with an optional button below.
pub fn centered_empty(ui: &mut Ui, icon: Icon, title: &str, text: &str, button: Option<&str>, clicked: &mut bool) {
    let avail = ui.available_rect_before_wrap();
    let block_h = if button.is_some() { 150.0 } else { 110.0 };
    let top = avail.top() + ((avail.height() - block_h) / 2.0).max(20.0);
    let rect = Rect::from_min_max(egui::pos2(avail.left(), top), egui::pos2(avail.right(), top + block_h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Center)));
    let (tile, _) = child.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
    let bob = (child.input(|i| i.time) as f32 * 1.6).sin() * 2.0;
    child.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    let tile = tile.translate(vec2(0.0, bob));
    child.painter().rect_filled(tile, 10.0, theme::CARD);
    icons::paint(child.painter(), tile.shrink(11.0), icon, theme::TEXT);
    child.add_space(14.0);
    child.label(RichText::new(title).family(theme::bold()).size(15.5));
    child.add_space(2.0);
    child.label(RichText::new(text).color(theme::TEXT_DIM).size(13.0));
    if let Some(b) = button {
        child.add_space(12.0);
        if child.add(egui::Button::new(RichText::new(b).family(theme::bold()).size(13.5)).fill(theme::BUTTON).corner_radius(6)).clicked() {
            *clicked = true;
        }
    }
    ui.allocate_rect(avail, Sense::hover());
}


/// Human-readable byte size.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn time_ago(ms: i64) -> String {
    if ms <= 0 {
        return "never".into();
    }
    let secs = (crate::model::now_ms() - ms) / 1000;
    match secs {
        s if s < 60 => tr("just now").into(),
        s if s < 3600 => crate::trf!("{va} min ago", va = s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => crate::trf!("{va} days ago", va = s / 86_400),
    }
}

pub fn datetime(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
