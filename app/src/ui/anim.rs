//! Short, snappy animations. Clicks and layout always act at once; only
//! colours, opacity and small offsets move, for a fraction of a second, and
//! the window repaints only while something moves. Settings → Animations
//! switches them off (everything then jumps, as before).

use egui::emath::easing;
use egui::{vec2, Align2, Color32, Context, Id, Response, Ui, UiBuilder, Vec2};

/// Hover colour fades.
pub const HOVER: f32 = 0.1;
/// A page appearing.
pub const ENTER: f32 = 0.2;
/// Side panels and dialogs appearing.
pub const PANEL: f32 = 0.2;
/// Active tab highlight, the sidebar's moving highlight.
pub const SWITCH: f32 = 0.18;
pub const TOAST_IN: f32 = 0.22;
pub const TOAST_OUT: f32 = 0.24;

/// egui's own fades (popups, menus, dialogs, switches) when animations are on.
pub const EGUI_ANIMATION_TIME: f32 = 0.14;

fn flag_id() -> Id {
    Id::unique("anim-on")
}

pub fn set_enabled(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(flag_id(), on));
}

pub fn enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(flag_id()).unwrap_or(true))
}

/// Straight blend between two colours (`t` 0 = `a`, 1 = `b`), alpha included.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// 0 → 1 while the pointer rests on a widget, back to 0 when it leaves.
pub fn hover(ctx: &Context, id: Id, hovered: bool) -> f32 {
    if !enabled(ctx) {
        return if hovered { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time_and_easing(id.with("anim-hover"), hovered, HOVER, easing::quadratic_out)
}

/// The fill of a widget that changes colour on hover, fading between both.
pub fn hover_fill(ui: &Ui, resp: &Response, base: Color32, hovered: Color32) -> Color32 {
    mix(base, hovered, hover(ui.ctx(), resp.id, resp.hovered()))
}

/// A switch between two states (e.g. the active tab), eased.
pub fn switch(ctx: &Context, id: Id, on: bool, time: f32) -> f32 {
    if !enabled(ctx) {
        return if on { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time_and_easing(id, on, time, easing::cubic_out)
}

/// A value gliding to `target` (e.g. the sidebar highlight's position).
pub fn glide(ctx: &Context, id: Id, target: f32, time: f32) -> f32 {
    if !enabled(ctx) {
        // keep the stored value current, so turning animations on later
        // does not start from an old place
        return ctx.animate_value_with_time(id, target, 0.0);
    }
    ctx.animate_value_with_time(id, target, time)
}

/// Eased progress for something that started `age` seconds ago.
fn progress(ctx: &Context, age: f64, dur: f32) -> f32 {
    // the frame shows up about one frame later: count it in, as egui does
    let age = age as f32 + ctx.input(|i| i.predicted_dt);
    let t = (age / dur).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    easing::cubic_out(t)
}

/// Appearing: 0 → 1 over `dur` seconds, starting again whenever `key`
/// changes or the caller was not drawn in the frame before (a page came
/// back, a dialog opened again).
pub fn appear(ctx: &Context, id: Id, key: u64, dur: f32) -> f32 {
    let pass = ctx.cumulative_pass_nr();
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(id.with("anim-appear"), || (key, now, pass));
        if e.0 != key || e.2 + 1 < pass {
            e.0 = key;
            e.1 = now;
        }
        e.2 = pass;
        e.1
    });
    if !enabled(ctx) {
        return 1.0;
    }
    progress(ctx, now - start, dur)
}

/// Appearing once: 0 → 1 over `dur` seconds from the first frame `id` is seen.
pub fn born(ctx: &Context, id: Id, dur: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id.with("anim-born"), || now));
    if !enabled(ctx) {
        return 1.0;
    }
    progress(ctx, now - start, dur)
}

/// Draws `add` faded in and moved by `offset * (1 - t)`: at `t` = 1 it sits
/// where it belongs. Only the painting moves; the space the content takes in
/// its parent is that of the final place, so nothing around it reflows. The
/// content starts at a third of its opacity, never blank.
pub fn enter_ui<R>(ui: &mut Ui, t: f32, offset: Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    let rect = ui.available_rect_before_wrap().translate(offset * (1.0 - t));
    let layout = *ui.layout();
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), |ui| {
        if t < 1.0 {
            ui.multiply_opacity(0.35 + 0.65 * t);
        }
        add(ui)
    })
    .inner
}

/// An `egui::Modal` that glides up a few pixels while it fades in (the
/// fade itself is egui's). The backdrop stays put.
pub fn modal(ctx: &Context, id: Id) -> egui::Modal {
    let t = appear(ctx, id.with("anim-modal"), 0, PANEL);
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(0.0, (1.0 - t) * 16.0));
    egui::Modal::new(id).area(area)
}
