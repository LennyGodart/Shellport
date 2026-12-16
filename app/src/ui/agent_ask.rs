//! The window that asks the person before an AI agent (MCP) acts. The agent
//! program has no window of its own, so it opens this one for every
//! question. It is a small card in the corner of the screen. It comes
//! forward and takes the keyboard focus only once the person has stopped
//! typing for a moment, so it never swallows what they are writing, and not
//! at all over a full-screen program (a game): there a sound and the taskbar
//! tell. The command is readable, scrollable and copyable, sudo and risky
//! commands are marked, and after two minutes without an answer it says no by
//! itself.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, RichText};

use crate::agent::{looks_destructive, Ask};
use crate::i18n::tr;

use super::{icons, theme, widgets};

/// How long the window waits for an answer before it declines by itself.
pub const ANSWER_TIME: Duration = Duration::from_secs(120);

/// How long "allow this host" lasts.
pub const GRANT_TIME: Duration = Duration::from_secs(10 * 60);

/// The person's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Decision {
    pub allow: bool,
    /// Also allow this host without asking for a while (never for sudo).
    pub grant: bool,
    /// Also allow this plugin on this host from now on.
    pub always: bool,
    /// Nobody answered in time (not a no from the person).
    pub timed_out: bool,
}

impl Decision {
    pub const DENY: Decision = Decision { allow: false, grant: false, always: false, timed_out: false };
    pub const TIMED_OUT: Decision = Decision { allow: false, grant: false, always: false, timed_out: true };
}

/// What is left of the time to answer; `None` once it ran out.
pub fn time_left(opened: Instant, now: Instant) -> Option<Duration> {
    ANSWER_TIME.checked_sub(now.saturating_duration_since(opened)).filter(|d| !d.is_zero())
}

/// "1:45"
fn minutes_seconds(d: Duration) -> String {
    let s = d.as_secs_f32().ceil() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The red "with administrator rights" mark (also used by the assistant).
pub fn sudo_badge(ui: &mut egui::Ui) {
    egui::Frame::new()
        .fill(theme::ERROR.linear_multiply(0.18))
        .stroke(egui::Stroke::new(1.0_f32, theme::ERROR.linear_multiply(0.7)))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                icons::paint(ui.painter(), r, icons::Icon::Shield, theme::ERROR);
                ui.label(RichText::new(tr("With administrator rights (sudo)")).family(theme::bold()).size(12.5).color(theme::ERROR));
            });
        });
}

/// How long nothing may be typed before the card takes the keyboard focus.
const QUIET_BEFORE_FOCUS: Duration = Duration::from_secs(2);

/// What the card asks the computer about: whether someone is typing, whether a
/// full-screen program is in front, and a sound to call attention. The window
/// uses the real one (`Computer`); tests bring their own.
trait Sensor {
    /// A key is held down or was pressed since the last look.
    fn key_activity(&mut self) -> bool;
    /// A full-screen program (a game, a presentation) is in front.
    fn full_screen(&mut self) -> bool;
    /// Whether typing can be seen at all. Without it the card never takes the focus.
    fn sees_typing(&self) -> bool;
    /// The system's notification sound.
    fn beep(&mut self);
}

/// The computer the window runs on.
struct Computer;

#[cfg(windows)]
impl Sensor for Computer {
    fn key_activity(&mut self) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // every key but the mouse buttons: held down now, or pressed since the last look
        // SAFETY: GetAsyncKeyState only reads the state of a virtual key
        (0x08..=0xFE).any(|vk| (unsafe { GetAsyncKeyState(vk) } as u16) & 0x8001 != 0)
    }

    fn full_screen(&mut self) -> bool {
        use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
        let mut state = 0;
        // SAFETY: the function writes one number into the pointer
        let ok = unsafe { SHQueryUserNotificationState(&mut state) } >= 0;
        ok && matches!(state, QUNS_BUSY | QUNS_PRESENTATION_MODE | QUNS_RUNNING_D3D_FULL_SCREEN)
    }

    fn sees_typing(&self) -> bool {
        true
    }

    fn beep(&mut self) {
        use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
        // SAFETY: plays a system sound
        unsafe { MessageBeep(MB_ICONASTERISK) };
    }
}

#[cfg(not(windows))]
impl Sensor for Computer {
    fn key_activity(&mut self) -> bool {
        false
    }

    fn full_screen(&mut self) -> bool {
        false
    }

    fn sees_typing(&self) -> bool {
        false
    }

    fn beep(&mut self) {}
}

/// Sees nothing and says nothing (tests that do not care).
#[cfg(test)]
struct Quiet;

#[cfg(test)]
impl Sensor for Quiet {
    fn key_activity(&mut self) -> bool {
        false
    }

    fn full_screen(&mut self) -> bool {
        false
    }

    fn sees_typing(&self) -> bool {
        false
    }

    fn beep(&mut self) {}
}

/// The question and what the person did so far.
pub struct AskView {
    ask: Ask,
    opened: Instant,
    grant: bool,
    copied: bool,
    first_frame: bool,
    /// Frames spent moving the card to its corner (it settles in a few).
    placing: u8,
    /// Since when the window is in view (not minimized).
    in_view_since: Option<Instant>,
    /// Since when the pointer rests on the window.
    pointer_since: Option<Instant>,
    /// Since when the card has the keyboard focus.
    focused_since: Option<Instant>,
    sensor: Box<dyn Sensor>,
    /// When a key was last seen, and when the keys were last looked at.
    last_key: Instant,
    last_look: Option<Instant>,
    /// The card asked for the keyboard focus (once).
    focus_asked: bool,
    /// Set once the person answered (or the time ran out).
    pub answer: Option<Decision>,
}

/// The card's width and the height it starts with (the command scrolls when
/// it needs more).
const WIDTH: f32 = 440.0;

/// How long the window must be in view before Allow works, and how long the
/// pointer must have rested on it. The card pops up while the person is
/// doing something else: a click meant for that (a game, another program)
/// must not allow anything. Both start again whenever the window goes out of
/// view or the pointer leaves it.
///
/// For the same reason it does not bring itself back when Windows opens it
/// minimized (it does so while a full-screen program, a game, is in front):
/// it waits in the taskbar, and says no by itself when the time is up.
const ARM_TIME: Duration = Duration::from_millis(1500);
const REST_TIME: Duration = Duration::from_millis(350);

/// The room the card needs: more for sudo's and the destructive commands'
/// extra lines, and for a long command (the command box stops growing).
fn card_height(ask: &Ask) -> f32 {
    // measured in the real window: 46 characters of the command fit in a line
    let lines: f32 = ask.what.lines().map(|l| (l.chars().count() as f32 / 46.0).ceil().max(1.0)).sum();
    let command = (lines * 16.5 + 18.0).clamp(46.0, 190.0);
    let reason = ask.reason.as_ref().map_or(0.0, |r| 8.0 + 16.0 * ((r.chars().count() + 24) as f32 / 58.0).ceil());
    let risky = if !ask.transfer && looks_destructive(&ask.what) { 30.0 } else { 0.0 };
    let plugin = ask.plugin.as_ref().map_or(0.0, |p| {
        let params = if p.params.is_empty() { 0.0 } else { 4.0 + 16.0 * ((p.params.join("   ").chars().count() as f32 / 56.0).ceil()) };
        let program = if p.program.is_empty() { 0.0 } else { 4.0 + 16.0 * ((p.program.chars().count() + 20) as f32 / 56.0).ceil().min(4.0) };
        34.0 + params + program + if p.changed { 38.0 } else { 0.0 }
    });
    // the part above the command, the command, the lines below it, the part with the buttons
    116.0 + command + reason + risky + plugin + 8.0 + buttons_height(ask)
}

/// The height of the bottom part with the buttons (and the grant line). The panel gets exactly
/// this: left to itself it keeps the room of its first frame and then covers the lines above.
fn buttons_height(ask: &Ask) -> f32 {
    if ask.sudo && ask.plugin.is_none() {
        59.0
    } else {
        100.0
    }
}

impl AskView {
    /// The question as it is shown on this computer: with its sound, and taking the focus when the
    /// person stops typing.
    pub fn on_this_computer(ask: Ask, opened: Instant) -> Self {
        Self::with_sensor(ask, opened, Box::new(Computer))
    }

    /// A card that sees and says nothing (for tests that do not care about the computer).
    #[cfg(test)]
    pub fn new(ask: Ask, opened: Instant) -> Self {
        Self::with_sensor(ask, opened, Box::new(Quiet))
    }

    fn with_sensor(ask: Ask, opened: Instant, sensor: Box<dyn Sensor>) -> Self {
        AskView {
            ask,
            opened,
            grant: false,
            copied: false,
            first_frame: true,
            placing: 0,
            in_view_since: None,
            pointer_since: None,
            focused_since: None,
            sensor,
            last_key: opened,
            last_look: None,
            focus_asked: false,
            answer: None,
        }
    }

    fn risky(&self) -> bool {
        !self.ask.transfer && looks_destructive(&self.ask.what)
    }

    /// Notes whether the window is in view and the pointer is on it; leaving
    /// either starts the wait for Allow again.
    fn note_view(&mut self, ctx: &egui::Context, now: Instant) {
        let (in_view, on_it, focused) = ctx.input(|i| {
            let v = i.viewport();
            (v.visible() != Some(false) && v.minimized != Some(true), i.pointer.hover_pos().is_some(), i.focused)
        });
        if focused && in_view {
            self.focused_since.get_or_insert(now);
        } else {
            self.focused_since = None;
        }
        if in_view {
            self.in_view_since.get_or_insert(now);
        } else {
            self.in_view_since = None;
        }
        if in_view && on_it {
            self.pointer_since.get_or_insert(now);
        } else {
            self.pointer_since = None;
        }
    }

    /// Whether Allow works yet.
    fn armed(&self, now: Instant) -> bool {
        let waited = |since: Option<Instant>, time: Duration| since.is_some_and(|s| now.saturating_duration_since(s) >= time);
        waited(self.in_view_since, ARM_TIME) && waited(self.pointer_since, REST_TIME)
    }

    /// What must happen even while the window is minimized or covered, when
    /// nothing of it is drawn: the time running out, and noting that it is
    /// out of view.
    pub fn tick(&mut self, ctx: &egui::Context, now: Instant) {
        if self.answer.is_some() {
            return;
        }
        if time_left(self.opened, now).is_none() {
            self.answer = Some(Decision::TIMED_OUT);
            return;
        }
        self.note_view(ctx, now);
        self.consider_focus(ctx, now);
        ctx.request_repaint_after(self.next_look());
    }

    /// How soon to look again: often while the card waits for the person to stop typing.
    fn next_look(&self) -> Duration {
        if self.focus_asked || !self.sensor.sees_typing() {
            Duration::from_millis(500)
        } else {
            Duration::from_millis(100)
        }
    }

    /// The card takes the keyboard focus once nothing was typed for a moment, so it never swallows
    /// what the person is writing, and not over a full-screen program (a game): there it stays
    /// where it is and the sound and the taskbar tell. A card that is minimized stays so.
    fn consider_focus(&mut self, ctx: &egui::Context, now: Instant) {
        if self.focus_asked || !self.sensor.sees_typing() {
            return;
        }
        if self.last_look.is_none_or(|l| now.saturating_duration_since(l) >= Duration::from_millis(50)) {
            self.last_look = Some(now);
            if self.sensor.key_activity() {
                self.last_key = now;
            }
        }
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if minimized || now.saturating_duration_since(self.last_key) < QUIET_BEFORE_FOCUS || self.sensor.full_screen() {
            return;
        }
        self.focus_asked = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Moves the card to the bottom right corner above the taskbar, in the
    /// first frames (the window opens out of sight, so nothing flashes). The
    /// scale of the screen it first sits on may differ, so it checks where
    /// it landed.
    fn place(&mut self, ctx: &egui::Context) {
        const FRAMES: u8 = 8;
        if self.placing >= FRAMES {
            return;
        }
        self.placing += 1;
        let (size, outer, monitor, ppp) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect.map(|r| r.size()), v.outer_rect, v.monitor_size, v.native_pixels_per_point.unwrap_or_else(|| i.pixels_per_point))
        });
        let size = size.unwrap_or(vec2(WIDTH, card_height(&self.ask)));
        let (right, bottom) = screen_corner(monitor, ppp);
        let want = pos2(right - size.x - 16.0, bottom - size.y - 16.0);
        let there = outer.is_some_and(|o| (o.min - want).abs().max_elem() < 2.0);
        if !there {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(want));
            ctx.request_repaint();
        } else {
            self.placing = FRAMES;
        }
    }

    /// Draws the window's content for one frame. `now` comes from outside so
    /// the countdown can be tested.
    pub fn show(&mut self, ui: &mut egui::Ui, now: Instant) {
        let ctx = ui.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            // the sound and the blinking taskbar button tell at once; the focus follows when the
            // person has stopped typing (see `consider_focus`)
            self.sensor.beep();
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        self.place(&ctx);
        let left = time_left(self.opened, now);
        self.note_view(&ctx, now);
        self.consider_focus(&ctx, now);
        // Esc only counts once the card has had the focus for a moment: when it comes forward while
        // the person types on, a stray Esc must not decline the question
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.focused_since.is_some_and(|s| now.saturating_duration_since(s) >= ARM_TIME);
        if left.is_none() {
            self.answer.get_or_insert(Decision::TIMED_OUT);
        } else if esc {
            self.answer.get_or_insert(Decision::DENY);
        }
        if self.answer.is_some() {
            return;
        }
        let armed = self.armed(now);
        // the countdown ticks, and Allow wakes up on time
        ctx.request_repaint_after(match (self.in_view_since, self.pointer_since) {
            (Some(view), Some(rest)) if !armed => ((view + ARM_TIME).max(rest + REST_TIME)).saturating_duration_since(now).min(self.next_look()),
            _ => self.next_look(),
        });
        let danger = self.ask.sudo || self.risky();
        let tint = if danger { theme::ERROR } else { theme::ACCENT };

        egui::Panel::bottom("agent-ask-buttons")
            .exact_size(buttons_height(&self.ask))
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin { left: 20, right: 20, top: 8, bottom: 16 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let plugin = self.ask.plugin.is_some();
                let changed = self.ask.plugin.as_ref().is_some_and(|p| p.changed);
                if changed {
                    ui.label(RichText::new(tr("Allowing it for good: Settings, Plugins.")).size(12.5).color(theme::TEXT_DIM));
                    ui.add_space(8.0);
                } else if plugin {
                    ui.add_enabled_ui(armed, |ui| {
                        ui.checkbox(&mut self.grant, RichText::new(crate::trf!("Always allow this plugin on {va}", va = self.ask.host)).size(13.0))
                            .on_hover_text(tr("Until the plugin changes. You can take it back in Settings, Plugins."));
                    });
                    ui.add_space(8.0);
                } else if !self.ask.sudo {
                    ui.add_enabled_ui(armed, |ui| {
                        ui.checkbox(&mut self.grant, RichText::new(crate::trf!("Allow {va} for 10 minutes without asking", va = self.ask.host)).size(13.0))
                            .on_hover_text(tr("Only for this agent and this host. Commands with sudo are still asked every time."));
                    });
                    ui.add_space(8.0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let allow = ui.add_enabled_ui(armed, |ui| if danger { widgets::danger(ui, tr("Allow")) } else { widgets::primary(ui, tr("Allow")) }).inner;
                    if armed && allow.clicked() {
                        self.answer = Some(Decision { allow: true, grant: self.grant && !self.ask.sudo && !plugin, always: self.grant && plugin && !changed, timed_out: false });
                    }
                    if widgets::secondary(ui, tr("Deny")).clicked() {
                        self.answer = Some(Decision::DENY);
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin { left: 20, right: 20, top: 16, bottom: 4 }))
            .show(ui, |ui| {
                // rows of text only need their own height, not the one of a button
                ui.spacing_mut().interact_size.y = 18.0;
                // the top line: who asks, and how long the question waits; it also moves the card
                let head = ui.horizontal(|ui| {
                    let from = if self.ask.plugin.as_ref().is_some_and(|p| p.from_program) { tr("Request from another program") } else { tr("Request from an AI agent") };
                    ui.label(RichText::new(from).size(12.0).color(theme::TEXT_DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let rest = left.map(minutes_seconds).unwrap_or_default();
                        ui.label(RichText::new(crate::trf!("Declines by itself in {va}", va = rest)).size(12.0).color(theme::TEXT_FAINT));
                    });
                });
                let drag = ui.interact(head.response.rect, ui.scope_id().with("agent-ask-move"), egui::Sense::drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.add_space(6.0);
                // the machine, the one thing that matters most
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.ask.host).family(theme::bold()).size(17.0).color(theme::TEXT));
                    if !self.ask.address.is_empty() && self.ask.address != self.ask.host {
                        ui.label(RichText::new(&self.ask.address).size(13.0).color(theme::TEXT_DIM));
                    }
                });
                if let Some(p) = &self.ask.plugin {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&p.name).family(theme::bold()).size(13.5).color(theme::TEXT));
                        ui.add(egui::Label::new(RichText::new(format!("· {}", p.title)).size(13.0).color(theme::TEXT_DIM)).truncate());
                    });
                    if !p.params.is_empty() {
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(p.params.join("   ")).monospace().size(12.0).color(theme::TEXT_DIM)).wrap());
                    }
                    if !p.program.is_empty() {
                        ui.add_space(2.0);
                        // the whole command line: what a program does is in its arguments too
                        egui::ScrollArea::vertical().id_salt("agent-ask-program").max_height(64.0).auto_shrink([false, true]).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(crate::trf!("Starts on this PC: {va}", va = p.program)).size(12.5).color(theme::TEXT_DIM)).wrap());
                        });
                    }
                    if p.changed {
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("This plugin was changed since you allowed it.")).size(12.5).color(theme::WARN));
                    }
                }
                ui.add_space(10.0);
                // what it wants to do
                ui.horizontal(|ui| {
                    let what = match &self.ask.plugin {
                        Some(p) if p.script_changed => tr("Change"),
                        Some(_) => tr("Script"),
                        None if self.ask.transfer => tr("What happens"),
                        None => tr("Command"),
                    };
                    ui.label(RichText::new(what).size(12.5).color(theme::TEXT_DIM));
                    if self.ask.sudo {
                        ui.label(RichText::new(format!("· {}", tr("with administrator rights (sudo)"))).family(theme::bold()).size(12.5).color(theme::ERROR));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if self.copied { tr("Copied") } else { tr("Copy") };
                        if ui.add(egui::Button::new(RichText::new(label).size(12.5).color(theme::TEXT_DIM)).frame(false)).clicked() {
                            ctx.copy_text(self.ask.what.clone());
                            self.copied = true;
                        }
                    });
                });
                ui.add_space(4.0);
                // the command takes all the room that is left, and scrolls; a bar at the left shows how serious it is
                let room = (ui.available_height() - if self.risky() { 30.0 } else { 0.0 } - if self.ask.reason.is_some() { 30.0 } else { 0.0 }).max(60.0);
                let frame = egui::Frame::new().fill(theme::INSET).corner_radius(8).inner_margin(egui::Margin { left: 16, right: 10, top: 9, bottom: 9 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(room - 18.0).auto_shrink([false, true]).show(ui, |ui| {
                        let shown = if self.ask.plugin.is_some() { self.ask.what.trim_end() } else { self.ask.what.as_str() };
                        if self.ask.plugin.as_ref().is_some_and(|p| p.script_changed) {
                            ui.add(egui::Label::new(diff_text(shown)).wrap().selectable(true));
                        } else {
                            ui.add(egui::Label::new(RichText::new(shown).monospace().size(13.0).color(theme::TEXT)).wrap().selectable(true));
                        }
                    });
                });
                let bar = egui::Rect::from_min_max(frame.response.rect.min + vec2(0.0, 6.0), pos2(frame.response.rect.min.x + 3.0, frame.response.rect.max.y - 6.0));
                ui.painter().rect_filled(bar, 1.5, tint);
                if self.risky() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                        icons::paint(ui.painter(), r, icons::Icon::Warning, theme::ERROR);
                        ui.label(RichText::new(tr("This can delete data or stop the system.")).size(12.5).color(theme::ERROR));
                    });
                }
                if let Some(reason) = &self.ask.reason {
                    ui.add_space(6.0);
                    ui.label(RichText::new(crate::trf!("The agent's reason: {va}", va = reason)).size(12.5).color(theme::TEXT_DIM));
                }
            });

        // the border of the card, and how much of the time is left
        let screen = ctx.content_rect();
        ui.painter().rect_stroke(screen.shrink(0.5), 0.0, egui::Stroke::new(1.0_f32, theme::CARD_BORDER), egui::StrokeKind::Inside);
        let share = left.map_or(0.0, |d| d.as_secs_f32() / ANSWER_TIME.as_secs_f32());
        let line = egui::Rect::from_min_max(pos2(screen.left() + 1.0, screen.bottom() - 3.0), pos2(screen.left() + 1.0 + (screen.width() - 2.0) * share, screen.bottom() - 1.0));
        ui.painter().rect_filled(line, 0.0, if share < 0.2 { theme::WARN } else { tint.linear_multiply(0.7) });
    }
}

/// A script's changes with the new lines green and the removed ones red.
pub(crate) fn diff_text(diff: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for line in diff.split_inclusive('\n') {
        let color = match line.as_bytes().first() {
            Some(b'+') => theme::OK,
            Some(b'-') => theme::ERROR,
            _ => theme::TEXT_DIM,
        };
        job.append(line, 0.0, egui::TextFormat { font_id: egui::FontId::monospace(13.0), color, ..Default::default() });
    }
    job
}

/// Where the lower right corner of the usable screen is, in points: the
/// whole screen minus the taskbar. `monitor` is the size egui knows.
fn screen_corner(monitor: Option<egui::Vec2>, ppp: f32) -> (f32, f32) {
    #[cfg(windows)]
    {
        // the work area of the main screen, in pixels (the taskbar is outside it)
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: SPI_GETWORKAREA writes one RECT into the pointer
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) } != 0;
        if ok && r.right > r.left && r.bottom > r.top {
            return (r.right as f32 / ppp, r.bottom as f32 / ppp);
        }
    }
    let m = monitor.unwrap_or(vec2(1280.0, 800.0));
    (m.x, m.y - 48.0)
}

struct AskApp {
    view: AskView,
    answer: Rc<Cell<Option<Decision>>>,
    /// SHELLPORT_ASK_SHOT=<file.png>: a picture of the window for design checks, then it declines.
    shot: Option<(std::path::PathBuf, u32, std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<egui::ColorImage>>>>)>,
}

impl AskApp {
    fn close_once_answered(&self, ctx: &egui::Context) {
        if let Some(d) = self.view.answer {
            self.answer.set(Some(d));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The picture for design checks, when asked for.
    fn take_picture(&mut self, ctx: &egui::Context) {
        let Some((path, frames, slot)) = self.shot.as_mut() else { return };
        *frames += 1;
        ctx.request_repaint();
        if *frames == 30 {
            let slot = slot.clone();
            let wake = ctx.clone();
            ctx.request_screenshot(move |img| {
                if let Ok(mut s) = slot.lock() {
                    *s = Some(img);
                }
                wake.request_repaint();
            });
        }
        let got = slot.lock().ok().and_then(|mut s| s.take());
        if let Some(img) = got {
            let [w, h] = img.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for p in &img.pixels {
                bytes.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
            }
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                let _ = buf.save_with_format(&*path, image::ImageFormat::Png);
            }
            self.view.answer = Some(Decision::DENY);
        }
    }
}

impl eframe::App for AskApp {
    // also runs while the window is minimized or covered
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.view.tick(ctx, Instant::now());
        self.close_once_answered(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.view.show(ui, Instant::now());
        self.take_picture(ui.ctx());
        self.close_once_answered(ui.ctx());
    }
}

/// Opens the window and waits for the answer. Closing the window declines.
/// `None` when no window can be opened (no screen), so the caller can fall
/// back to a plain dialog.
pub fn ask(ask: &Ask) -> Option<Decision> {
    // before any text, the window title included
    let language = std::env::var("SHELLPORT_SHOT_LANG").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| crate::settings::Settings::load().language);
    crate::i18n::set(crate::i18n::resolve(&language));
    // opens out of sight and without the focus; `AskView::place` moves it into the corner
    let viewport = egui::ViewportBuilder::default()
        .with_title(tr("Shellport – request from an AI agent"))
        .with_inner_size([WIDTH, card_height(ask)])
        .with_min_inner_size([360.0, 240.0])
        .with_resizable(true)
        .with_decorations(false)
        .with_active(false)
        .with_position([-20000.0, -20000.0])
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
        .with_icon(std::sync::Arc::new(crate::icon::icon_data()))
        .with_app_id("shellport-agent");
    let options = eframe::NativeOptions { viewport, persist_window: false, run_and_return: true, ..Default::default() };
    let answer = Rc::new(Cell::new(None));
    let ask = ask.clone();
    let shared = answer.clone();
    let shot = std::env::var_os("SHELLPORT_ASK_SHOT").map(|p| (std::path::PathBuf::from(p), 0, Default::default()));
    let r = eframe::run_native(
        "Shellport agent request",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx, crate::settings::TERMINAL_FONTS[0]);
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(AskApp { view: AskView::on_this_computer(ask, Instant::now()), answer: shared, shot }))
        }),
    );
    match r {
        Ok(()) => Some(answer.get().unwrap_or(Decision::DENY)),
        Err(e) => {
            crate::paths::log(&format!("agent question window: {e}"));
            None
        }
    }
}

// The window in a program of its own. An agent program runs as long as the
// AI app that started it, often for days, and an update cannot change a
// program that is running. So it opens the window with the Shellport that is
// installed now (`--agent-ask`): after an update the next question already
// comes in the new window.

/// The window program's answer, one JSON line on stdout. `agent_ask` marks
/// it (the protocol version), so other output is never taken for an answer.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Reply {
    agent_ask: u32,
    /// The window opened (otherwise there is no screen to show it on).
    window: bool,
    #[serde(default)]
    allow: bool,
    #[serde(default)]
    grant: bool,
    #[serde(default)]
    always: bool,
    #[serde(default)]
    timed_out: bool,
}

impl Reply {
    fn new(answer: Option<Decision>) -> Reply {
        let d = answer.unwrap_or_default();
        Reply { agent_ask: 1, window: answer.is_some(), allow: d.allow, grant: d.grant, always: d.always, timed_out: d.timed_out }
    }
}

/// How asking through the installed program went.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Answer(Decision),
    /// It could not open a window (no screen): only a plain dialog is left.
    NoWindow,
    /// It did not start or gave no answer (an older Shellport that does not
    /// know the question): ask in this program instead.
    Failed,
}

/// The answer in the program's output: the last line that is one.
fn parse_reply(out: &str) -> Asked {
    match out.lines().rev().find_map(|l| serde_json::from_str::<Reply>(l.trim()).ok()) {
        Some(r) if r.window => Asked::Answer(Decision { allow: r.allow, grant: r.grant, always: r.always, timed_out: r.timed_out }),
        Some(_) => Asked::NoWindow,
        None => Asked::Failed,
    }
}

/// Asks with the Shellport at `program` and waits for the answer.
pub fn ask_in_program(program: &std::path::Path, ask: &Ask) -> Asked {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let Ok(question) = serde_json::to_string(ask) else { return Asked::Failed };
    // "--mcp" after it: a Shellport from before this question existed runs
    // as an agent program instead of opening its main window. It gets no
    // request it would answer and ends when the input closes, so this side
    // sees no answer and asks itself.
    let child = Command::new(program).args(["--agent-ask", "--mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            crate::paths::log(&format!("agent question: cannot start {}: {e}", program.display()));
            return Asked::Failed;
        }
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(question.as_bytes());
        let _ = input.write_all(b"\n");
        // dropped here: the program sees the end of the question
    }
    let Some(mut output) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Asked::Failed;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = output.read_to_string(&mut text);
        let _ = tx.send(text);
    });
    // the window says no by itself after ANSWER_TIME; the margin covers a
    // slow start
    match rx.recv_timeout(ANSWER_TIME + Duration::from_secs(60)) {
        Ok(text) => {
            let _ = child.wait();
            parse_reply(&text)
        }
        Err(_) => {
            // a window was open all that time: that is a no
            let _ = child.kill();
            let _ = child.wait();
            crate::paths::log("agent question: the window program did not answer in time");
            Asked::Answer(Decision::TIMED_OUT)
        }
    }
}

/// `Shellport --agent-ask`: reads the question (JSON) on stdin, asks in the
/// window, writes the answer on stdout. Exit code 2 for a question it cannot
/// read.
pub fn run_program() -> i32 {
    use std::io::{Read, Write};
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return 2;
    }
    // any JSON object reads as a question (missing fields have defaults),
    // but one without anything to show is none
    let question = match serde_json::from_str::<Ask>(input.trim_start_matches('\u{feff}').trim()) {
        Ok(q) if !q.what.trim().is_empty() => q,
        _ => return 2,
    };
    let reply = Reply::new(ask(&question));
    let mut out = std::io::stdout();
    match serde_json::to_string(&reply) {
        Ok(line) if writeln!(out, "{line}").and_then(|_| out.flush()).is_ok() => 0,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long_command() -> String {
        (1..=120).map(|i| format!("echo line {i} of a very long script that an agent wants to run && sleep 0")).collect::<Vec<_>>().join("\n")
    }

    /// A context where only buttons, checkboxes and the command take clicks
    /// (plain labels are not selectable), so they can be counted.
    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);
        ctx
    }

    fn screen(ask: &Ask) -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(WIDTH, card_height(ask)))
    }

    /// Draws one frame of the window at a given time, with the given key presses.
    fn frame(view: &mut AskView, ctx: &egui::Context, now: Instant, keys: &[egui::Key]) {
        let events = keys.iter().map(|k| egui::Event::Key { key: *k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).collect();
        frame_with(view, ctx, now, events, true);
    }

    /// One frame with any input, the window focused or not.
    fn frame_with(view: &mut AskView, ctx: &egui::Context, now: Instant, events: Vec<egui::Event>, focused: bool) {
        let input = egui::RawInput { screen_rect: Some(screen(&view.ask)), events, focused, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| view.show(ui, now));
        out.textures_delta.clear();
    }

    /// A spot of the window that is not a button.
    const SPOT: egui::Pos2 = egui::pos2(12.0, 12.0);

    /// The pointer comes onto the window, or leaves it.
    fn arrive(view: &mut AskView, ctx: &egui::Context, now: Instant) {
        frame_with(view, ctx, now, vec![egui::Event::PointerMoved(SPOT)], false);
    }

    fn leave(view: &mut AskView, ctx: &egui::Context, now: Instant) {
        frame_with(view, ctx, now, vec![egui::Event::PointerGone], false);
    }

    /// Draws the first frames: the window opens at `t0`, stays in view and the
    /// pointer rests on it long enough for Allow to work. Not in front: the
    /// card never takes the focus.
    fn settle(view: &mut AskView, ctx: &egui::Context, t0: Instant) {
        frame_with(view, ctx, t0, vec![], false);
        arrive(view, ctx, t0 + ARM_TIME);
        // the widgets the context reports lag one pass behind: once more, so they are the final ones
        frame_with(view, ctx, t0 + ARM_TIME + REST_TIME, vec![], false);
        frame_with(view, ctx, t0 + ARM_TIME + REST_TIME, vec![], false);
    }

    /// Where Allow is: the rightmost button of the bottom row (measured in a
    /// window of its own, where Allow already works).
    fn allow_button(ask: &Ask) -> egui::Pos2 {
        let ctx = context();
        let t0 = Instant::now();
        settle(&mut AskView::new(ask.clone(), t0), &ctx, t0);
        let clickable: Vec<egui::Rect> = ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(_, w)| w.iter()).filter(|w| w.sense.senses_click()).map(|w| w.rect).collect());
        let bottom = clickable.iter().map(|r| r.center().y).fold(f32::MIN, f32::max);
        clickable.iter().filter(|r| (r.center().y - bottom).abs() < 3.0).max_by(|a, b| a.center().x.total_cmp(&b.center().x)).unwrap().center()
    }

    /// A mouse click at `pos` (press and release, two frames).
    fn click(view: &mut AskView, ctx: &egui::Context, now: Instant, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame_with(view, ctx, now, vec![egui::Event::PointerMoved(pos), button(true)], false);
        frame_with(view, ctx, now, vec![button(false)], false);
    }

    #[test]
    fn a_click_the_moment_it_pops_up_allows_nothing() {
        let ctx = context();
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), what: "rm -rf /srv/data".into(), ..Default::default() };
        let allow = allow_button(&ask);
        let mut view = AskView::new(ask, t0);
        frame_with(&mut view, &ctx, t0, vec![], false);
        frame_with(&mut view, &ctx, t0, vec![], false);
        click(&mut view, &ctx, t0 + Duration::from_millis(300), allow);
        assert_eq!(view.answer, None, "a click meant for another program");
        // in view long enough and the pointer rests on it: now it works
        arrive(&mut view, &ctx, t0 + ARM_TIME);
        frame_with(&mut view, &ctx, t0 + ARM_TIME + REST_TIME, vec![], false);
        click(&mut view, &ctx, t0 + ARM_TIME + REST_TIME, allow);
        assert_eq!(view.answer, Some(Decision { allow: true, ..Decision::DENY }));
    }

    #[test]
    fn a_click_right_after_the_pointer_arrives_allows_nothing() {
        let ctx = context();
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), what: "ls".into(), ..Default::default() };
        let allow = allow_button(&ask);
        let mut view = AskView::new(ask, t0);
        // the card has been there for a while, but the pointer was somewhere else
        frame_with(&mut view, &ctx, t0, vec![], false);
        frame_with(&mut view, &ctx, t0 + Duration::from_secs(10), vec![], false);
        click(&mut view, &ctx, t0 + Duration::from_secs(10), allow);
        assert_eq!(view.answer, None, "the click came with the pointer, it was meant for what is below");
        // after the pointer rested on the card, it counts
        frame_with(&mut view, &ctx, t0 + Duration::from_secs(10) + REST_TIME, vec![], false);
        click(&mut view, &ctx, t0 + Duration::from_secs(10) + REST_TIME, allow);
        assert_eq!(view.answer, Some(Decision { allow: true, ..Decision::DENY }));
    }

    #[test]
    fn leaving_and_coming_back_allow_waits_again() {
        let ctx = context();
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), what: "ls".into(), ..Default::default() };
        let allow = allow_button(&ask);
        let mut view = AskView::new(ask, t0);
        settle(&mut view, &ctx, t0);
        // the pointer went away to another window and comes back with a click
        leave(&mut view, &ctx, t0 + Duration::from_secs(5));
        click(&mut view, &ctx, t0 + Duration::from_secs(6), allow);
        assert_eq!(view.answer, None);
        frame_with(&mut view, &ctx, t0 + Duration::from_secs(6) + REST_TIME, vec![], false);
        click(&mut view, &ctx, t0 + Duration::from_secs(6) + REST_TIME, allow);
        assert_eq!(view.answer, Some(Decision { allow: true, ..Decision::DENY }));
    }

    #[test]
    fn a_long_command_scrolls_and_the_buttons_stay_in_view() {
        let ctx = context();
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), address: "10.0.0.1".into(), what: long_command(), ..Default::default() };
        let screen = screen(&ask);
        let mut view = AskView::new(ask, t0);
        settle(&mut view, &ctx, t0);
        assert_eq!(view.answer, None, "nobody answered yet");
        let widgets: Vec<egui::WidgetRect> = ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(_, w)| w.iter().copied()).collect());
        // Copy, the checkbox, Deny, Allow, the selectable command and, as the
        // command is long, the scroll bar
        let clickable: Vec<_> = widgets.iter().filter(|w| w.sense.senses_click()).collect();
        assert_eq!(clickable.len(), 6);
        // all of them can be reached: none is pushed out of the window by the text
        for w in &clickable {
            assert!(screen.expand(1.0).contains_rect(w.interact_rect), "{:?} is outside the window", w.interact_rect);
        }
        // the command is taller than the window: it scrolls instead of being cut
        assert!(widgets.iter().any(|w| w.rect.height() > screen.height()), "the long command is not in a scroll area");
    }

    #[test]
    fn the_card_grows_with_the_command_but_not_without_end() {
        let short = card_height(&Ask { what: "ls".into(), ..Default::default() });
        let medium = card_height(&Ask { what: "a\nb\nc\nd".into(), ..Default::default() });
        let long = card_height(&Ask { what: long_command(), ..Default::default() });
        assert!(short < medium && medium < long);
        assert!(long < 420.0, "the card stays small on a laptop screen: {long}");
        // sudo has no grant line, a risky command has a warning line
        assert!(card_height(&Ask { what: "ls".into(), sudo: true, ..Default::default() }) < short);
        assert!(card_height(&Ask { what: "rm -rf /x".into(), ..Default::default() }) > short);
    }

    /// Every text line the window draws, with where it sits.
    fn drawn_texts(view: &mut AskView, ctx: &egui::Context, t0: Instant) -> Vec<(String, egui::Rect, egui::Rect)> {
        let input = egui::RawInput { screen_rect: Some(screen(&view.ask)), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| view.show(ui, t0));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect(), s.clip_rect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_agents_reason_and_the_warning_are_shown() {
        // with the look of the real window: its fonts and spacing change how much room the rows take
        let ctx = context();
        theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
        theme::apply(&ctx);
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), what: "sudo rm -rf /srv/old".into(), sudo: true, reason: Some("free some disk space".into()), ..Default::default() };
        let mut view = AskView::new(ask, t0);
        let texts = drawn_texts(&mut view, &ctx, t0);
        for wanted in ["free some disk space", "delete data"] {
            let found = texts.iter().find(|(t, _, _)| t.contains(wanted));
            let (_, rect, clip) = found.unwrap_or_else(|| panic!("{wanted:?} is not drawn: {texts:?}"));
            assert!(clip.expand(0.5).contains_rect(*rect), "{wanted:?} is cut off ({rect:?} not inside {clip:?}); all: {texts:?}");
        }
    }

    /// A computer the tests control: who types, whether a game is in front, what was heard.
    struct Fake {
        typing: Rc<Cell<bool>>,
        full_screen: Rc<Cell<bool>>,
        beeps: Rc<Cell<u32>>,
    }

    impl Sensor for Fake {
        fn key_activity(&mut self) -> bool {
            self.typing.get()
        }

        fn full_screen(&mut self) -> bool {
            self.full_screen.get()
        }

        fn sees_typing(&self) -> bool {
            true
        }

        fn beep(&mut self) {
            self.beeps.set(self.beeps.get() + 1);
        }
    }

    /// A card on a controllable computer, with the switches (typing, full screen) and the beep counter.
    fn on_a_fake_computer(ask: Ask, t0: Instant) -> (AskView, Rc<Cell<bool>>, Rc<Cell<bool>>, Rc<Cell<u32>>) {
        let (typing, full_screen, beeps) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
        let sensor = Fake { typing: typing.clone(), full_screen: full_screen.clone(), beeps: beeps.clone() };
        (AskView::with_sensor(ask, t0, Box::new(sensor)), typing, full_screen, beeps)
    }

    /// Whether a frame at `now` asked for the keyboard focus.
    fn asks_for_the_focus(view: &mut AskView, ctx: &egui::Context, now: Instant) -> bool {
        let input = egui::RawInput { screen_rect: Some(screen(&view.ask)), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| view.show(ui, now));
        out.textures_delta.clear();
        out.viewport_output.values().flat_map(|v| v.commands.iter()).any(|c| matches!(c, egui::ViewportCommand::Focus))
    }

    #[test]
    fn it_takes_the_focus_only_when_the_typing_has_stopped() {
        let ctx = context();
        let t0 = Instant::now();
        let secs = |s: f32| t0 + Duration::from_secs_f32(s);
        let (mut view, typing, _, _) = on_a_fake_computer(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        // the person writes on: the card waits in the corner
        typing.set(true);
        for s in 0..=5 {
            assert!(!asks_for_the_focus(&mut view, &ctx, secs(s as f32)), "it pulled the keyboard away at {s} s");
        }
        // the last key at 5 s; after a pause of two seconds it comes forward, once
        typing.set(false);
        assert!(!asks_for_the_focus(&mut view, &ctx, secs(5.5)));
        assert!(!asks_for_the_focus(&mut view, &ctx, secs(6.9)));
        assert!(asks_for_the_focus(&mut view, &ctx, secs(7.1)), "after two quiet seconds");
        assert!(!asks_for_the_focus(&mut view, &ctx, secs(8.0)), "only once");
    }

    #[test]
    fn a_quiet_person_gets_the_card_in_front_after_two_seconds() {
        let ctx = context();
        let t0 = Instant::now();
        let (mut view, _, _, _) = on_a_fake_computer(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        assert!(!asks_for_the_focus(&mut view, &ctx, t0), "not at once");
        assert!(!asks_for_the_focus(&mut view, &ctx, t0 + Duration::from_millis(1900)));
        assert!(asks_for_the_focus(&mut view, &ctx, t0 + QUIET_BEFORE_FOCUS));
    }

    #[test]
    fn a_full_screen_program_keeps_the_focus_but_the_sound_plays() {
        let ctx = context();
        let t0 = Instant::now();
        let (mut view, _, full_screen, beeps) = on_a_fake_computer(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        full_screen.set(true);
        for s in [0u64, 3, 10, 30, 90] {
            assert!(!asks_for_the_focus(&mut view, &ctx, t0 + Duration::from_secs(s)), "it took the focus from a game at {s} s");
        }
        assert_eq!(beeps.get(), 1, "one sound when the card appears, not one per frame");
        // back at the desktop it comes forward, as soon as nobody types
        full_screen.set(false);
        assert!(asks_for_the_focus(&mut view, &ctx, t0 + Duration::from_secs(91)));
    }

    #[test]
    fn it_does_not_take_the_focus_where_typing_cannot_be_seen() {
        let ctx = context();
        let t0 = Instant::now();
        // the quiet computer cannot tell whether someone types, so it never risks it
        let mut view = AskView::new(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        for s in [0u64, 5, 60] {
            assert!(!asks_for_the_focus(&mut view, &ctx, t0 + Duration::from_secs(s)));
        }
    }

    #[test]
    fn sudo_offers_no_short_grant() {
        let t0 = Instant::now();
        // the clickable widgets once the window has settled (a few frames)
        let clickable = |ask: Ask| {
            let ctx = context();
            let mut view = AskView::new(ask, t0);
            settle(&mut view, &ctx, t0);
            ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(_, w)| w.iter()).filter(|w| w.sense.senses_click()).count())
        };
        let ask = Ask { host: "web".into(), what: "apt upgrade".into(), ..Default::default() };
        let plain = clickable(ask.clone());
        assert_eq!(plain, 5);
        assert_eq!(clickable(Ask { sudo: true, ..ask }), plain - 1, "no grant checkbox for sudo");
    }

    #[test]
    fn escape_declines_once_the_card_has_had_the_focus_for_a_moment() {
        let ctx = context();
        let t0 = Instant::now();
        let mut view = AskView::new(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        // typed in another program, Esc never reaches the card
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        frame_with(&mut view, &ctx, t0, vec![esc.clone()], false);
        assert_eq!(view.answer, None);
        // the card has just come forward while the person types on: a stray Esc is not an answer
        frame(&mut view, &ctx, t0, &[]);
        frame(&mut view, &ctx, t0, &[egui::Key::Escape]);
        assert_eq!(view.answer, None, "Esc right after the card came forward");
        frame(&mut view, &ctx, t0 + ARM_TIME, &[egui::Key::Escape]);
        assert_eq!(view.answer, Some(Decision::DENY));
    }

    #[test]
    fn no_answer_in_two_minutes_declines() {
        let ctx = context();
        let t0 = Instant::now();
        let mut view = AskView::new(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        frame(&mut view, &ctx, t0 + Duration::from_secs(119), &[]);
        assert_eq!(view.answer, None);
        frame(&mut view, &ctx, t0 + ANSWER_TIME, &[]);
        assert_eq!(view.answer, Some(Decision::TIMED_OUT), "and says that nobody answered");
    }

    /// A plugin's question offers "always" instead of the 10 minutes, with sudo too.
    #[test]
    fn a_plugin_can_be_allowed_always() {
        let t0 = Instant::now();
        let ask = Ask { host: "nas".into(), what: "find \"$1\"".into(), sudo: true, plugin: Some(crate::agent::PluginAsk { name: "Disk".into(), title: "Show".into(), params: vec!["path: /volume1".into()], ..Default::default() }), ..Default::default() };
        let allow = allow_button(&ask);
        for tick in [false, true] {
            let ctx = context();
            let mut view = AskView::new(ask.clone(), t0);
            settle(&mut view, &ctx, t0);
            view.grant = tick;
            click(&mut view, &ctx, t0 + ARM_TIME + REST_TIME, allow);
            assert_eq!(view.answer, Some(Decision { allow: true, always: tick, ..Decision::DENY }));
        }
        // a plugin that changed can only be allowed this once
        let mut changed = ask.clone();
        changed.plugin.as_mut().unwrap().changed = true;
        let allow = allow_button(&changed);
        let ctx = context();
        let mut view = AskView::new(changed, t0);
        settle(&mut view, &ctx, t0);
        view.grant = true;
        click(&mut view, &ctx, t0 + ARM_TIME + REST_TIME, allow);
        assert_eq!(view.answer, Some(Decision { allow: true, ..Decision::DENY }));
    }

    #[test]
    fn countdown_text() {
        let t0 = Instant::now();
        assert_eq!(time_left(t0, t0), Some(ANSWER_TIME));
        assert_eq!(time_left(t0, t0 + Duration::from_secs(15)).map(minutes_seconds).as_deref(), Some("1:45"));
        assert_eq!(time_left(t0, t0 + ANSWER_TIME), None);
        assert_eq!(time_left(t0, t0 + Duration::from_secs(500)), None);
    }

    /// One pass while the window is minimized, when only its logic runs.
    fn minimized_pass(view: &mut AskView, ctx: &egui::Context, now: Instant) {
        let mut input = egui::RawInput::default();
        if let Some(info) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            info.minimized = Some(true);
        }
        let out = ctx.run_logic(&input, |ctx| view.tick(ctx, now));
        // it stays in the taskbar: it never brings itself back over a game
        assert!(out.viewport_commands.values().flatten().all(|c| !matches!(c, egui::ViewportCommand::Minimized(false) | egui::ViewportCommand::Focus)));
    }

    #[test]
    fn back_from_the_taskbar_allow_waits_again() {
        let ctx = context();
        let t0 = Instant::now();
        let ask = Ask { host: "web".into(), what: "ls".into(), ..Default::default() };
        let allow = allow_button(&ask);
        let mut view = AskView::new(ask, t0);
        minimized_pass(&mut view, &ctx, t0);
        minimized_pass(&mut view, &ctx, t0 + Duration::from_secs(20));
        // the person opens it from the taskbar and clicks at once
        arrive(&mut view, &ctx, t0 + Duration::from_secs(30));
        arrive(&mut view, &ctx, t0 + Duration::from_secs(30));
        click(&mut view, &ctx, t0 + Duration::from_secs(30), allow);
        assert_eq!(view.answer, None);
        arrive(&mut view, &ctx, t0 + Duration::from_secs(30) + ARM_TIME);
        click(&mut view, &ctx, t0 + Duration::from_secs(30) + ARM_TIME, allow);
        assert_eq!(view.answer, Some(Decision { allow: true, ..Decision::DENY }));
    }

    #[test]
    fn the_time_runs_out_while_the_window_is_minimized() {
        let ctx = context();
        let t0 = Instant::now();
        let mut view = AskView::new(Ask { host: "web".into(), what: "ls".into(), ..Default::default() }, t0);
        minimized_pass(&mut view, &ctx, t0 + Duration::from_secs(119));
        assert_eq!(view.answer, None);
        minimized_pass(&mut view, &ctx, t0 + ANSWER_TIME);
        assert_eq!(view.answer, Some(Decision::TIMED_OUT));
    }

    #[test]
    fn the_window_programs_answer_is_read_from_its_output() {
        let yes = Decision { allow: true, grant: true, ..Decision::DENY };
        let answered = serde_json::to_string(&Reply::new(Some(yes))).unwrap();
        let no_screen = serde_json::to_string(&Reply::new(None)).unwrap();
        assert_eq!(parse_reply(&answered), Asked::Answer(yes));
        assert_eq!(parse_reply(&no_screen), Asked::NoWindow);
        // the last answer counts
        assert_eq!(parse_reply(&format!("noise\n{no_screen}\n{answered}\n")), Asked::Answer(yes));
        // nothing else is an answer, e.g. what an older Shellport prints
        assert_eq!(parse_reply(""), Asked::Failed);
        assert_eq!(parse_reply(r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#), Asked::Failed);
        assert_eq!(parse_reply(r#"{"allow":true,"window":true}"#), Asked::Failed);
    }

    #[test]
    fn the_question_reaches_an_older_or_newer_window_program() {
        let ask = Ask { host: "web".into(), address: "10.0.0.1".into(), what: "rm -rf /tmp/x".into(), sudo: true, reason: Some("cleanup".into()), ..Default::default() };
        let back: Ask = serde_json::from_str(&serde_json::to_string(&ask).unwrap()).unwrap();
        assert_eq!(back, ask);
        // fields it does not get keep their defaults, ones it does not know are left out
        let other: Ask = serde_json::from_str(r#"{"host":"web","what":"ls","added_later":1}"#).unwrap();
        assert_eq!(other, Ask { host: "web".into(), what: "ls".into(), ..Default::default() });
    }

    #[test]
    fn without_the_program_it_asks_here() {
        let missing = std::env::temp_dir().join("shellport-missing-program").join("Shellport.exe");
        assert_eq!(ask_in_program(&missing, &Ask { what: "ls".into(), ..Default::default() }), Asked::Failed);
    }
}
