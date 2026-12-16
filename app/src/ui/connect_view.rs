//! The screens for connecting and for a connection that did not work.
//!
//! Both tell the same story: the route from this PC through a secure channel
//! to the host, drawn as three nodes on a line, with the steps listed beneath
//! it. While connecting, small packets travel along the part of the route that
//! is being worked on, finished parts turn solid, and each finished step shows
//! how long it took. When it does not work, the route breaks at the place
//! where it stopped, and the reason stands under the step that failed.
//!
//! The motion has a job each: packets say "working here", the solid line says
//! "this part is done", a new message slides in so a change is seen, the break
//! (a short shake and a ring of sparks) says "this did not work", and a hint
//! after a few seconds tells a slow connection from a frozen one. Everything
//! eases out and stays under 400 ms, except the endless packets.

use egui::emath::easing::cubic_out;
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui};

use super::icons::{self, Icon};
use super::theme;

/// The three steps of a connection, in order.
pub const STEP_NAMES: [&str; 3] = ["Reaching the host", "Secure connection", "Opening the shell"];

/// What is remembered between frames of one tab: when each step was reached,
/// the message on show (and the one before it), and how far it got.
#[derive(Default, Clone)]
pub struct ConnectAnim {
    /// When step 0 began (the start), and when steps 1, 2 and "up" were reached; 0 = not yet.
    pub times: [f64; 4],
    pub cur: String,
    pub prev: String,
    pub changed: f64,
    /// The furthest step reached (0..=3).
    pub reached: usize,
}

impl ConnectAnim {
    /// Notes this frame's stage and message while connecting.
    pub fn track(&mut self, started: f64, now: f64, stage: usize, msg: &str) {
        if (self.times[0] - started).abs() > 1e-6 {
            // a new attempt
            *self = ConnectAnim { times: [started, 0.0, 0.0, 0.0], ..Default::default() };
        }
        for s in 1..=stage.min(3) {
            if self.times[s] == 0.0 {
                self.times[s] = now;
            }
        }
        self.reached = self.reached.max(stage.min(3));
        if msg != self.cur {
            self.prev = std::mem::replace(&mut self.cur, msg.to_string());
            self.changed = now;
        }
    }

    /// How long step `i` took (or has taken so far), when it began.
    fn duration(&self, i: usize, now: f64) -> Option<f64> {
        let begin = if i == 0 { self.times[0] } else { self.times[i] };
        if begin == 0.0 {
            return None;
        }
        let end = if self.times[i + 1] != 0.0 { self.times[i + 1] } else { now };
        Some((end - begin).max(0.0))
    }
}

pub struct Connecting<'a> {
    pub title: &'a str,
    pub msg: &'a str,
    pub stage: usize,
    pub started: f64,
    pub now: f64,
    /// Fades the whole screen (1 = shown).
    pub alpha: f32,
    /// 0..1 once the connection is up (the route turns green).
    pub success: f32,
}

pub struct Failure<'a> {
    pub title: &'a str,
    /// The error as the library worded it.
    pub raw: &'a str,
    /// The error in plain words.
    pub friendly: &'a str,
    pub since: f64,
    pub now: f64,
    /// A failure (red) or an ordinary end of the session (grey).
    pub failed: bool,
    /// Joining a shared session rather than connecting to a host.
    pub joined: bool,
    /// Shelly may come and work on the break.
    pub mascot: bool,
    /// Offer to keep this host's sessions alive with tmux (when the line was lost).
    pub tmux_offer: bool,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum FailAction {
    None,
    Reconnect,
    EditHost,
    Close,
    /// Keep sessions alive with tmux from now on.
    Tmux,
}

// ---- pieces ----------------------------------------------------------------

fn fade(c: Color32, alpha: f32) -> Color32 {
    c.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// The background: the app's own page colour, so the screen sits in the
/// same world as the vault pages (red and blue appear only in small marks).
fn backdrop(p: &egui::Painter, rect: Rect, alpha: f32) {
    p.rect_filled(rect, 0.0, fade(theme::MAIN_BG, alpha));
}

/// A node of the route: a rounded square with an icon, lit or dim.
fn node(p: &egui::Painter, c: Pos2, icon: Icon, lit: f32, color: Color32, alpha: f32) {
    let r = Rect::from_center_size(c, vec2(50.0, 50.0));
    p.rect_filled(r.translate(vec2(0.0, 4.0)).expand(1.0), 15.0, fade(Color32::from_black_alpha(80), alpha));
    p.rect_filled(r, 14.0, fade(theme::mix(theme::PANEL, color, lit * 0.9), alpha));
    p.rect_stroke(r, 14.0, Stroke::new(1.5, fade(theme::mix(theme::BUTTON_HOVER, color, lit), alpha)), egui::StrokeKind::Inside);
    icons::paint(p, r.shrink(13.0), icon, fade(theme::mix(theme::TEXT_DIM, Color32::WHITE, lit), alpha));
}

/// A stretch of the route: dotted where nothing is done, solid where it is,
/// with packets travelling along it while it is being worked on.
fn segment(p: &egui::Painter, from: Pos2, to: Pos2, solid: f32, flow: bool, t: f32, color: Color32, alpha: f32) {
    let len = to.x - from.x;
    if len <= 1.0 {
        return;
    }
    let dots = (len / 12.0) as i32;
    for i in 0..=dots {
        let x = from.x + 6.0 + i as f32 * 12.0;
        if x < to.x {
            p.circle_filled(pos2(x, from.y), 1.8, fade(theme::BUTTON_HOVER, alpha));
        }
    }
    if solid > 0.0 {
        p.line_segment([from, pos2(from.x + len * solid.min(1.0), from.y)], Stroke::new(3.0, fade(color, alpha)));
    }
    if flow {
        for k in 0..3 {
            let ph = (t * 0.7 + k as f32 / 3.0) % 1.0;
            let edge = (ph * (1.0 - ph) * 4.0).clamp(0.0, 1.0);
            let pos = pos2(from.x + len * ph, from.y);
            p.circle_filled(pos, 7.0, fade(theme::ACCENT, alpha * 0.2 * edge));
            p.circle_filled(pos, 3.2, fade(theme::ACCENT_HOVER, alpha * edge));
        }
    }
}

/// The place where the route broke: a red disc with a cross, a ring that
/// spreads and a few sparks that fly out and fade.
fn break_mark(p: &egui::Painter, c: Pos2, since: f32, alpha: f32) {
    let pop = cubic_out((since / 0.25).clamp(0.0, 1.0));
    let ring = (since / 0.6).clamp(0.0, 1.0);
    if ring < 1.0 {
        p.circle_stroke(c, 12.0 + ring * 24.0, Stroke::new(1.6, fade(theme::ERROR, alpha * (1.0 - ring) * 0.7)));
        for k in 0..8 {
            let ang = k as f32 * std::f32::consts::TAU / 8.0 + 0.4;
            let (s, co) = ang.sin_cos();
            let r0 = 15.0 + ring * 26.0;
            p.line_segment([c + vec2(co, s) * r0, c + vec2(co, s) * (r0 + 6.0)], Stroke::new(2.0, fade(theme::ERROR, alpha * (1.0 - ring))));
        }
    }
    let r = 12.0 * (0.5 + 0.5 * pop);
    p.circle_filled(c, r, fade(theme::ERROR, alpha));
    let s = Stroke::new(2.4, fade(Color32::WHITE, alpha * pop));
    let d = r * 0.42;
    p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], s);
    p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], s);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Done,
    Active,
    Pending,
    Failed,
    Muted,
}

/// One line of the step list. Returns its height.
#[allow(clippy::too_many_arguments)]
fn row(p: &egui::Painter, x: f32, y: f32, width: f32, mark: Mark, label: &str, right: &str, detail: Option<(&str, Color32)>, t: f32, alpha: f32) -> f32 {
    let c = pos2(x + 11.0, y + 12.0);
    match mark {
        Mark::Done => {
            p.circle_filled(c, 9.0, fade(theme::OK, alpha));
            let s = Stroke::new(2.0, fade(Color32::WHITE, alpha));
            p.line_segment([c + vec2(-4.0, 0.5), c + vec2(-1.2, 3.2)], s);
            p.line_segment([c + vec2(-1.2, 3.2), c + vec2(4.2, -3.2)], s);
        }
        Mark::Active => {
            p.circle_stroke(c, 9.0, Stroke::new(1.5, fade(theme::ACCENT, alpha * 0.35)));
            let n = 20;
            let from = t * 5.0;
            let pts: Vec<Pos2> = (0..=n).map(|i| {
                let a = from + 2.2 * i as f32 / n as f32;
                c + vec2(a.cos(), a.sin()) * 9.0
            }).collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.2, fade(theme::ACCENT_HOVER, alpha))));
        }
        Mark::Pending => {
            p.circle_stroke(c, 9.0, Stroke::new(1.5, fade(theme::BUTTON_HOVER, alpha)));
        }
        Mark::Failed => {
            p.circle_filled(c, 9.0, fade(theme::ERROR, alpha));
            let s = Stroke::new(2.0, fade(Color32::WHITE, alpha));
            p.line_segment([c + vec2(-3.4, -3.4), c + vec2(3.4, 3.4)], s);
            p.line_segment([c + vec2(-3.4, 3.4), c + vec2(3.4, -3.4)], s);
        }
        Mark::Muted => {
            p.circle_stroke(c, 9.0, Stroke::new(1.5, fade(theme::TEXT_FAINT, alpha)));
            p.line_segment([c + vec2(-3.5, 0.0), c + vec2(3.5, 0.0)], Stroke::new(1.5, fade(theme::TEXT_FAINT, alpha)));
        }
    }
    let label_color = match mark {
        Mark::Done | Mark::Active | Mark::Failed => theme::TEXT,
        Mark::Pending | Mark::Muted => theme::TEXT_FAINT,
    };
    p.text(pos2(x + 32.0, y + 12.0), Align2::LEFT_CENTER, crate::lang::tr(label), FontId::new(14.5, if mark == Mark::Failed { theme::bold() } else { egui::FontFamily::Proportional }), fade(label_color, alpha));
    if !right.is_empty() {
        p.text(pos2(x + width, y + 12.0), Align2::RIGHT_CENTER, right, FontId::proportional(12.5), fade(theme::TEXT_FAINT, alpha));
    }
    let mut h = 28.0;
    if let Some((text, color)) = detail {
        let g = p.layout(text.to_string(), FontId::proportional(13.5), fade(color, alpha), width - 34.0);
        let gh = g.size().y;
        p.galley(pos2(x + 32.0, y + 26.0), g, fade(color, alpha));
        h += gh + 6.0;
    }
    h + 6.0
}

/// How the time a step took reads: "0.4 s", or "<0.1 s".
fn seconds(d: f64) -> String {
    if d < 0.05 {
        "<0.1 s".to_string()
    } else {
        format!("{d:.1} s")
    }
}

/// The header: a dot and a word in capitals, the time at the right.
fn header(p: &egui::Painter, x: f32, y: f32, width: f32, word: &str, color: Color32, pulse: bool, t: f32, right: &str, alpha: f32) {
    let dot_r = if pulse { 3.5 + 1.0 * (t * 3.0).sin().abs() } else { 3.5 };
    p.circle_filled(pos2(x + 5.0, y), dot_r, fade(color, alpha));
    if pulse {
        let ring = (t * 0.9) % 1.0;
        p.circle_stroke(pos2(x + 5.0, y), 4.0 + ring * 7.0, Stroke::new(1.2, fade(color, alpha * (1.0 - ring) * 0.6)));
    }
    p.text(pos2(x + 18.0, y), Align2::LEFT_CENTER, crate::lang::tr(word).to_uppercase(), FontId::new(12.0, theme::bold()), fade(color, alpha));
    if !right.is_empty() {
        p.text(pos2(x + width, y), Align2::RIGHT_CENTER, right, FontId::proportional(12.5), fade(theme::TEXT_FAINT, alpha));
    }
}

fn clip_title(title: &str, max: usize) -> String {
    if title.chars().count() > max {
        format!("{}…", title.chars().take(max - 1).collect::<String>())
    } else {
        title.to_string()
    }
}

/// The column everything stands in, and the place of the route's nodes.
struct Frame {
    col: Rect,
    nodes: [Pos2; 3],
}

fn frame(rect: Rect, rise: f32) -> Frame {
    let w = (rect.width() - 48.0).clamp(260.0, 600.0);
    let top = (rect.center().y - 250.0).max(rect.top() + 14.0) + rise;
    let col = Rect::from_min_size(pos2(rect.center().x - w / 2.0, top), vec2(w, 520.0));
    let y = col.top() + 190.0;
    let inset = 34.0;
    Frame { col, nodes: [pos2(col.left() + inset, y), pos2(col.center().x, y), pos2(col.right() - inset, y)] }
}

fn node_labels(p: &egui::Painter, f: &Frame, host: &str, lit: [f32; 3], alpha: f32) {
    let labels = [crate::lang::tr("This PC").to_string(), crate::lang::tr("Secure channel").to_string(), clip_title(host, if f.col.width() < 380.0 { 10 } else { 18 })];
    for i in 0..3 {
        let c = theme::mix(theme::TEXT_FAINT, theme::TEXT, lit[i]);
        p.text(f.nodes[i] + vec2(0.0, 42.0), Align2::CENTER_CENTER, &labels[i], FontId::proportional(12.5), fade(c, alpha));
    }
}

/// Where Shelly can stand on the route next to the break without covering a
/// node: on the line, left of the break if there is room, else right of it.
fn repair_spot(at: Pos2, stop: usize, nodes: [Pos2; 3]) -> Option<Pos2> {
    let [n0, n1, n2] = nodes;
    let (left, right, off) = match stop {
        0 => (n0, n1, 58.0),
        1 => (n0, n2, 78.0),
        _ => (n1, n2, 58.0),
    };
    if at.x - off >= left.x + 72.0 {
        return Some(pos2(at.x - off, n0.y));
    }
    if at.x + off <= right.x - 72.0 {
        return Some(pos2(at.x + off, n0.y));
    }
    None
}

// ---- connecting ------------------------------------------------------------

/// The screen shown while connecting. Returns true when Cancel was pressed.
pub fn draw_connecting(ui: &mut Ui, rect: Rect, anim: &mut ConnectAnim, c: &Connecting) -> bool {
    let now = c.now;
    let t = (now - c.started) as f32;
    anim.track(c.started, now, c.stage, c.msg);
    let ok = cubic_out(c.success.clamp(0.0, 1.0));
    let enter = cubic_out((t / 0.3).clamp(0.0, 1.0));
    let alpha = c.alpha * enter;
    let f = frame(rect, if c.alpha < 1.0 { 0.0 } else { (1.0 - enter) * 14.0 });
    let painter = ui.painter_at(rect);
    let route_color = theme::mix(theme::ACCENT, theme::OK, ok);
    backdrop(&painter, rect, c.alpha * enter);

    // header, name and the message in the line below it
    let up = c.success > 0.0;
    let head_word = if up { "Connected" } else { "Connecting" };
    let head_color = if up { theme::OK } else { theme::ACCENT_HOVER };
    header(&painter, f.col.left(), f.col.top() + 16.0, f.col.width(), head_word, head_color, !up, t, &format!("{:.0} s", t.max(0.0)), alpha);
    let shown = if c.title.is_empty() { crate::lang::tr("Connecting").to_string() } else { clip_title(c.title, 30) };
    painter.text(pos2(f.col.left(), f.col.top() + 62.0), Align2::LEFT_CENTER, shown, FontId::new(28.0, theme::bold()), fade(theme::TEXT, alpha));
    let dots = ".".repeat(((t * 2.5) as usize) % 4);
    let short = |m: &str| {
        let mut line = m.trim_end_matches('…').trim_end_matches('.').to_string();
        if line.chars().count() > 52 {
            line = format!("{}…", line.chars().take(51).collect::<String>());
        }
        line
    };
    let k = cubic_out(((now - anim.changed) / 0.22).clamp(0.0, 1.0) as f32);
    let line_y = f.col.top() + 100.0;
    if !anim.prev.is_empty() && k < 1.0 {
        painter.text(pos2(f.col.left(), line_y - k * 7.0), Align2::LEFT_CENTER, short(&anim.prev), FontId::proportional(14.5), fade(theme::TEXT_DIM, alpha * (1.0 - k)));
    }
    let new_alpha = if anim.prev.is_empty() { 1.0 } else { k };
    painter.text(pos2(f.col.left(), line_y + (1.0 - k) * 7.0), Align2::LEFT_CENTER, format!("{}{dots}", short(&anim.cur)), FontId::proportional(14.5), fade(theme::TEXT_DIM, alpha * new_alpha));

    // the route
    let since = |i: usize| if anim.times[i] == 0.0 { 0.0 } else { (now - anim.times[i]) as f32 };
    let stage = c.stage.min(3);
    let seg_a = if stage >= 1 { cubic_out((since(1) / 0.4).clamp(0.0, 1.0)) } else { 0.0 };
    let mid_lit = if stage >= 2 { cubic_out((since(2) / 0.3).clamp(0.0, 1.0)) } else if stage == 1 { 0.35 } else { 0.0 };
    let seg_b = if up { ok } else { 0.0 };
    let end_lit = ok;
    let [n0, n1, n2] = f.nodes;
    segment(&painter, n0 + vec2(32.0, 0.0), n1 - vec2(32.0, 0.0), seg_a, stage == 0, t, route_color, alpha);
    segment(&painter, n1 + vec2(32.0, 0.0), n2 - vec2(32.0, 0.0), seg_b, stage == 2 && !up, t, route_color, alpha);
    if stage == 1 && !up {
        // the handshake: rings spread from the lock
        for j in 0..2 {
            let ph = (t * 0.9 + j as f32 * 0.5) % 1.0;
            painter.circle_stroke(n1, 30.0 + ph * 18.0, Stroke::new(1.5, fade(theme::ACCENT, alpha * (1.0 - ph) * 0.6)));
        }
    }
    if up {
        // up: a ring spreads from the host
        let r = (c.success).clamp(0.0, 1.0);
        if r < 1.0 {
            painter.circle_stroke(n2, 30.0 + r * 30.0, Stroke::new(2.0, fade(theme::OK, alpha * (1.0 - r) * 0.8)));
        }
    }
    node(&painter, n0, Icon::Prompt, 1.0, route_color, alpha);
    node(&painter, n1, Icon::Lock, mid_lit, route_color, alpha);
    node(&painter, n2, Icon::Hosts, end_lit, route_color, alpha);
    node_labels(&painter, &f, c.title, [1.0, mid_lit, end_lit], alpha);

    // the steps, each fading in a little after the one before
    let mut y = f.col.top() + 258.0;
    for i in 0..3 {
        let st = cubic_out(((t - 0.12 - i as f32 * 0.07) / 0.25).clamp(0.0, 1.0));
        let done = stage > i;
        let mark = if done { Mark::Done } else if stage == i { Mark::Active } else { Mark::Pending };
        let right = match (mark, anim.duration(i, now)) {
            (Mark::Done, Some(d)) => seconds(d),
            (Mark::Active, Some(d)) => seconds(d),
            _ => String::new(),
        };
        y += row(&painter, f.col.left(), y, f.col.width(), mark, STEP_NAMES[i], &right, None, t, alpha * st);
    }

    // a hint when it takes long: slow is not the same as frozen
    let hint = cubic_out(((t - 7.0) / 0.4).clamp(0.0, 1.0)) * (1.0 - ok);
    if hint > 0.0 {
        painter.text(pos2(f.col.left(), y + 8.0), Align2::LEFT_CENTER, crate::lang::tr("Taking longer than usual. Is the host online and the address right?"), FontId::proportional(13.0), fade(theme::WARN, alpha * hint));
        y += 22.0;
    }

    // Cancel, as plain text with an underline on hover (not while it is being finished)
    let mut cancelled = false;
    if !up {
        let r = Rect::from_min_size(pos2(f.col.left(), y + 14.0), vec2(84.0, 30.0));
        let resp = ui.interact(r, ui.scope_id().with("connect-cancel"), Sense::click());
        let hov = theme::fade(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
        painter.rect_filled(r, 8.0, fade(theme::mix(theme::BUTTON, theme::BUTTON_HOVER, hov), alpha));
        painter.text(r.center(), Align2::CENTER_CENTER, crate::lang::tr("Cancel"), FontId::proportional(13.5), fade(theme::TEXT, alpha));
        cancelled = c.alpha >= 1.0 && resp.clicked();
    }
    ui.ctx().request_repaint();
    cancelled
}

// ---- failure ---------------------------------------------------------------

/// The screen for a connection that did not work (or a session that ended).
pub fn draw_failure(ui: &mut Ui, rect: Rect, anim: &ConnectAnim, f: &Failure) -> FailAction {
    let now = f.now;
    let t = (now - f.since) as f32;
    let enter = cubic_out((t / 0.3).clamp(0.0, 1.0));
    let fr = frame(rect, (1.0 - enter) * 14.0);
    let painter = ui.painter_at(rect);
    backdrop(&painter, rect, enter);

    let reached = anim.reached.min(3);
    // where it stopped: the line before the channel, the channel itself, the line after it
    let stop = reached.min(2);
    let word = match (f.joined, f.failed) {
        (false, true) => "Connection failed",
        (false, false) => "Session ended",
        (true, true) => "Could not join",
        (true, false) => "Sharing ended",
    };
    header(&painter, fr.col.left(), fr.col.top() + 16.0, fr.col.width(), word, if f.failed { theme::ERROR } else { theme::TEXT_DIM }, false, t, "", enter);
    painter.text(pos2(fr.col.left(), fr.col.top() + 62.0), Align2::LEFT_CENTER, clip_title(f.title, 30), FontId::new(28.0, theme::bold()), fade(theme::TEXT, enter));
    let sub = if f.failed { crate::lang::tr("The connection could not be made.") } else { crate::lang::tr("The session is over.") };
    painter.text(pos2(fr.col.left(), fr.col.top() + 100.0), Align2::LEFT_CENTER, sub, FontId::proportional(14.5), fade(theme::TEXT_DIM, enter));

    // the route, shaken once when it breaks
    let shake = if f.failed && t > 0.2 && t < 0.6 { ((t - 0.2) * 55.0).sin() * 4.0 * (1.0 - (t - 0.2) / 0.4) } else { 0.0 };
    let [n0, n1, n2] = fr.nodes.map(|n| n + vec2(shake, 0.0));
    let line_color = if f.failed { theme::ACCENT } else { theme::TEXT_DIM };
    // how far each stretch is drawn before the break
    let draw_in = cubic_out(((t - 0.05) / 0.35).clamp(0.0, 1.0));
    let (a_solid, b_solid, mid_lit, end_lit) = if !f.failed {
        (1.0, 1.0, 0.6, 0.6)
    } else {
        match stop {
            0 => (0.55 * draw_in, 0.0, 0.0, 0.0),
            1 => (1.0 * draw_in, 0.0, 0.0, 0.0),
            _ => (1.0 * draw_in, 0.55 * draw_in, 1.0, 0.0),
        }
    };
    segment(&painter, n0 + vec2(32.0, 0.0), n1 - vec2(32.0, 0.0), a_solid, false, t, line_color, enter);
    segment(&painter, n1 + vec2(32.0, 0.0), n2 - vec2(32.0, 0.0), b_solid, false, t, line_color, enter);
    node(&painter, n0, Icon::Prompt, if f.failed { 1.0 } else { 0.6 }, line_color, enter);
    node(&painter, n1, Icon::Lock, mid_lit, line_color, enter);
    node(&painter, n2, Icon::Hosts, end_lit, line_color, enter);
    let break_at = match stop {
        0 => pos2(n0.x + (n1.x - n0.x) * 0.55, n0.y),
        1 => n1 + vec2(0.0, -34.0),
        _ => pos2(n1.x + (n2.x - n1.x) * 0.55, n0.y),
    };
    if f.failed && t > 0.2 {
        break_mark(&painter, break_at, t - 0.2, enter);
    }
    node_labels(&painter, &Frame { col: fr.col, nodes: [n0, n1, n2] }, f.title, [1.0, mid_lit, end_lit], enter);
    // Shelly comes to the place where it broke and works on it with a wrench (it
    // does not claim to have mended it; after 40 seconds it rests, and nothing moves)
    if f.failed && f.mascot && t > 1.2 {
        if let Some(feet) = repair_spot(break_at, stop, [n0, n1, n2]) {
            let work = (t - 1.2).min(40.0);
            super::mascot::draw_repair(&painter, feet, break_at, work);
            if t - 1.2 < 40.0 && ui.input(|i| i.viewport().focused).unwrap_or(true) {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
    }

    // the steps: what worked, where it stopped and why
    let mut y = fr.col.top() + 258.0;
    let failed_at = if reached >= 3 { None } else { Some(reached) };
    for i in 0..3 {
        let st = cubic_out(((t - 0.1 - i as f32 * 0.07) / 0.25).clamp(0.0, 1.0));
        let (mark, right, detail) = match failed_at {
            Some(fi) if f.failed && i == fi => (Mark::Failed, anim.duration(i, f.since).map(seconds).unwrap_or_default(), Some((f.friendly, theme::TEXT_DIM))),
            Some(fi) if i > fi => (Mark::Muted, String::new(), None),
            _ => (Mark::Done, anim.duration(i, f.since).map(seconds).unwrap_or_default(), None),
        };
        y += row(&painter, fr.col.left(), y, fr.col.width(), mark, STEP_NAMES[i], &right, detail, t, enter * st);
    }
    if failed_at.is_none() {
        // it was up and then it ended
        let st = cubic_out(((t - 0.31) / 0.25).clamp(0.0, 1.0));
        let (mark, label) = if f.failed { (Mark::Failed, "Connection lost") } else { (Mark::Muted, "Session ended") };
        y += row(&painter, fr.col.left(), y, fr.col.width(), mark, label, "", Some((f.friendly, theme::TEXT_DIM)), t, enter * st);
    }

    // what can be done, and the library's own words for whoever needs them
    let mut action = FailAction::None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(fr.col.left(), y + 10.0), vec2(fr.col.width(), 200.0))).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_opacity(cubic_out(((t - 0.3) / 0.25).clamp(0.0, 1.0)));
    // the line was lost while it was up: what may still be running, and how to keep it safe
    let lost_after_up = f.failed && failed_at.is_none();
    if lost_after_up && f.tmux_offer {
        child.label(egui::RichText::new(crate::lang::tr("The commands you started may still be running on the host. With tmux they carry on, and you pick them up again when you reconnect.")).color(theme::TEXT_DIM).size(13.0));
        child.add_space(6.0);
    }
    child.horizontal(|ui| {
        if super::widgets::primary(ui, if f.joined { "Join again" } else { "Reconnect" }).clicked() {
            action = FailAction::Reconnect;
        }
        if lost_after_up && f.tmux_offer && super::widgets::secondary(ui, "Keep it alive next time (tmux)").clicked() {
            action = FailAction::Tmux;
        }
        if !f.joined && super::widgets::secondary(ui, "Edit host").clicked() {
            action = FailAction::EditHost;
        }
        if super::widgets::secondary(ui, "Close tab").clicked() {
            action = FailAction::Close;
        }
    });
    if f.failed && f.raw.trim() != f.friendly.trim() {
        child.add_space(8.0);
        egui::CollapsingHeader::new(egui::RichText::new(crate::lang::tr("Technical details")).size(12.5).color(theme::TEXT_DIM))
            .id_salt("fail-details")
            .show(&mut child, |ui| {
                egui::Frame::new().fill(theme::INSET).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(egui::RichText::new(f.raw).monospace().size(12.0).color(theme::TEXT_DIM)).wrap());
                    ui.add_space(4.0);
                    if ui.small_button(crate::lang::tr("Copy")).clicked() {
                        ui.ctx().copy_text(f.raw.to_string());
                    }
                });
            });
    }
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        // the app's own fonts (the bold family is one of them)
        theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
        ctx
    }

    const SCREEN: Rect = Rect { min: Pos2 { x: 0.0, y: 0.0 }, max: Pos2 { x: 900.0, y: 600.0 } };

    fn frame_at(ctx: &egui::Context, now: f64, draw: impl FnOnce(&mut Ui)) {
        let mut draw = Some(draw);
        let input = egui::RawInput { screen_rect: Some(SCREEN), time: Some(now), ..Default::default() };
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                if let Some(d) = draw.take() {
                    d(ui);
                }
            });
        }).textures_delta.clear();
    }

    /// The connecting screen through its phases in a headless context: a
    /// message that changes, steps that complete, a slow connection, success
    /// and the fade, and names that are far too long.
    #[test]
    fn connecting_screen_runs_through_its_phases() {
        let ctx = context();
        let mut anim = ConnectAnim::default();
        let stages = [("Connecting to App node 1…", 0), ("Securing connection to App node 1…", 1), ("Opening the shell…", 2)];
        for (i, (msg, stage)) in stages.into_iter().enumerate() {
            for f in 0..6 {
                let now = 1.0 + i as f64 + f as f64 * 0.05;
                frame_at(&ctx, now, |ui| {
                    let c = Connecting { title: "App node 1", msg, stage, started: 1.0, now, alpha: 1.0, success: 0.0 };
                    assert!(!draw_connecting(ui, SCREEN, &mut anim, &c), "nobody pressed Cancel");
                });
            }
        }
        assert_eq!(anim.reached, 2);
        assert!(anim.times[1] > 0.0 && anim.times[2] > 0.0, "the times of the steps are noted");
        // slow: the hint is drawn after seven seconds
        for now in [7.5, 9.0, 30.0] {
            frame_at(&ctx, now, |ui| {
                let c = Connecting { title: "App node 1", msg: "Opening the shell…", stage: 2, started: 1.0, now, alpha: 1.0, success: 0.0 };
                draw_connecting(ui, SCREEN, &mut anim, &c);
            });
        }
        // up: the route turns green, then the screen fades
        for (k, alpha) in [(0.0_f64, 1.0_f32), (0.1, 1.0), (0.3, 1.0), (0.45, 0.6), (0.6, 0.05)] {
            let now = 40.0 + k;
            frame_at(&ctx, now, |ui| {
                let c = Connecting { title: "App node 1", msg: "Connected", stage: 3, started: 1.0, now, alpha, success: (k / 0.4).clamp(0.0, 1.0) as f32 };
                draw_connecting(ui, SCREEN, &mut anim, &c);
            });
        }
        assert_eq!(anim.reached, 3);
        // very long names and messages are cut, not run over the screen
        let long = "x".repeat(300);
        let mut other = ConnectAnim::default();
        frame_at(&ctx, 50.0, |ui| {
            let c = Connecting { title: &long, msg: &long, stage: 0, started: 49.0, now: 50.0, alpha: 1.0, success: 0.0 };
            draw_connecting(ui, SCREEN, &mut other, &c);
        });
        // a new attempt starts the notes over
        frame_at(&ctx, 61.0, |ui| {
            let c = Connecting { title: "App node 1", msg: "Connecting…", stage: 0, started: 60.0, now: 61.0, alpha: 1.0, success: 0.0 };
            draw_connecting(ui, SCREEN, &mut anim, &c);
        });
        assert_eq!(anim.reached, 0);
        assert_eq!(anim.times[1], 0.0);
    }

    /// The failure screen at each place the connection can stop, as a failure
    /// and as an ordinary end, with and without a different raw message.
    #[test]
    fn failure_screen_covers_every_stop() {
        let ctx = context();
        for reached in 0..=3usize {
            for failed in [true, false] {
                let mut anim = ConnectAnim::default();
                anim.track(1.0, 2.0, reached, "x");
                // the first moments, and then the little repairer at work, and at rest
                for step in [0.0, 0.12, 0.3, 0.6, 1.3, 2.0, 4.0, 5.0, 12.0, 45.0] {
                    let now = 5.0 + step;
                    frame_at(&ctx, now, |ui| {
                        let f = Failure { title: "App node 1", raw: "Failed to open channel (AdministrativelyProhibited)", friendly: "TCP forwarding is switched off there.", since: 5.0, now, failed, joined: reached == 1, mascot: true, tmux_offer: true };
                        assert_eq!(draw_failure(ui, SCREEN, &anim, &f), FailAction::None, "nobody pressed anything");
                    });
                }
            }
        }
    }

    /// Shelly stands beside the break where there is room, and stays away where there is none.
    #[test]
    fn the_repairer_finds_room_beside_the_break() {
        let y = 200.0;
        let wide = [pos2(34.0, y), pos2(300.0, y), pos2(566.0, y)];
        for (stop, at) in [(0usize, pos2(180.0, y)), (1, pos2(300.0, y - 34.0)), (2, pos2(446.0, y))] {
            let feet = repair_spot(at, stop, wide).expect("room on a wide screen");
            assert_eq!(feet.y, y, "it stands on the line");
            for n in wide {
                assert!((feet.x - n.x).abs() > 70.0, "it does not stand on a node: stop {stop}, x {}", feet.x);
            }
            assert!((feet.x - at.x).abs() >= 56.0, "and not on the break itself");
        }
        // a narrow screen has no room between the nodes
        let narrow = [pos2(34.0, y), pos2(130.0, y), pos2(226.0, y)];
        assert!(repair_spot(pos2(87.0, y), 0, narrow).is_none());
    }

    #[test]
    fn step_times_read_well() {
        assert_eq!(seconds(0.0), "<0.1 s");
        assert_eq!(seconds(0.42), "0.4 s");
        assert_eq!(seconds(12.0), "12.0 s");
        let mut a = ConnectAnim::default();
        a.track(10.0, 10.0, 0, "a");
        a.track(10.0, 10.5, 1, "b");
        assert_eq!(a.duration(0, 99.0), Some(0.5));
        assert!(a.duration(2, 99.0).is_none(), "a step that was not reached has no time");
        a.track(10.0, 12.0, 3, "c");
        assert_eq!(a.duration(1, 99.0), Some(1.5), "stages that were skipped end at the same moment");
    }
}
