//! Draws a terminal screen and turns keyboard/mouse input into bytes.

use crate::lock::LockExt;
use crate::i18n::tr;
use egui::{pos2, vec2, Align2, Color32, FontId, Key, Rect, RichText, Sense, Ui};

use super::term_find::{self, FindOptions, Hit, Span};
use super::term_mouse::{self, MouseEvent};
use crate::model::BackspaceMode;
use crate::settings::{ColorScheme, CursorStyle, Settings};
use crate::ssh::terminal::{TermHandle, TermStatus};
use crate::ui::connect_view;

/// The find bar (Ctrl+Shift+F): what is searched for and where it was found.
#[derive(Default)]
pub struct FindBar {
    pub query: String,
    /// Match case, regular expression.
    pub options: FindOptions,
    pub matches: Vec<Hit>,
    /// The match shown and highlighted most strongly.
    pub current: usize,
    /// Why nothing could be searched for (a pattern that is not valid).
    pub error: Option<String>,
    /// What the matches were found for: query, options, last line,
    /// alternate screen.
    searched: Option<(String, FindOptions, u64, bool)>,
    searched_at: f64,
    /// Put the keyboard focus into the text field next frame.
    focus: bool,
    /// Scroll to the current match next frame.
    jump: bool,
}

impl FindBar {
    /// An open find bar already searching for `query`.
    pub fn with_query(query: String) -> Self {
        FindBar { query, ..Default::default() }
    }
}

/// A selection end: line number (see `vt100::Screen::top_line`) and the
/// column boundary in front of a cell (0 ..= columns). Line numbers stay
/// with the text while it scrolls, so a selection can reach into the
/// scrollback and survives new output.
pub type SelPoint = (u64, u16);

#[derive(Default)]
pub struct TermView {
    pub last_size: (u16, u16),
    pub scroll: usize,
    pub sel_anchor: Option<SelPoint>,
    pub sel_end: Option<SelPoint>,
    /// The selection belongs to the alternate screen (full-screen programs).
    pub sel_alt: bool,
    /// Screen size the selection was made at.
    pub sel_size: (u16, u16),
    pub selecting: bool,
    /// When dragging a selection past the top or bottom edge may scroll again.
    pub autoscroll_at: f64,
    pub find: Option<FindBar>,
    /// The web address under the pointer while Ctrl is held.
    pub hover_link: Option<Span>,
    /// Mouse reporting to programs: the button held and the last cell
    /// reported, and wheel movement not yet sent as a whole step.
    pub mouse_button: Option<u8>,
    pub mouse_cell: Option<(u16, u16)>,
    pub wheel_acc: f32,
    /// Scrolling through the history: the part of a line not scrolled yet
    /// (egui hands out a wheel movement in small pieces over a few frames).
    pub scroll_acc: f32,
    pub want_focus: bool,
    /// Whether this terminal had the keyboard focus last frame.
    pub focused: bool,
    /// How many terminals its view shows (split view: up to four; the menu
    /// then offers to take it out).
    pub panes: usize,
    /// Text waiting for the person to confirm pasting it (several lines that
    /// the shell would run one by one).
    pub pending_paste: Option<String>,
    pub bell_seen: usize,
    pub flash_until: f64,
    pub font_size: f32,
    /// The shell on the other side is a Windows one (PowerShell, cmd): the
    /// Windows console knows Ctrl+arrows only as the xterm sequences.
    pub windows_shell: bool,
    /// What is typed here goes to every tab that has this switched on.
    pub broadcast: bool,
    /// How many tabs have it switched on (the app counts them each frame).
    pub broadcast_peers: usize,
    /// Typed this frame, for the app to pass on to the other tabs.
    pub broadcast_out: Vec<u8>,
    /// An SSH session: files can be uploaded to the host.
    pub can_upload: bool,
    /// How an upload to the host is getting on, while one runs.
    pub upload_status: Option<String>,
    /// A word jump was sent: until when the shell's answer is waited for,
    /// and where the cursor was (it glides from there once it moves).
    pub glide_armed: Option<(f64, (u16, u16))>,
    /// The cursor gliding to its new place: where from, and since when.
    pub glide: Option<((u16, u16), f64)>,
    /// Where the cursor stood last frame, and since when (blinking starts
    /// over when it moves, so it is seen at once).
    pub cursor_at: (u16, u16),
    pub cursor_since: f64,
    /// Seconds until the next automatic reconnect, while one is waiting.
    pub reconnect_in: Option<f64>,
    /// Which attempt that will be.
    pub reconnect_attempt: u32,
    /// The tab's name (shown while connecting).
    pub title: String,
    /// While the connecting screen is up: since when (the app's clock).
    pub connecting_since: Option<f64>,
    /// When the connection came up (the connecting screen then fades away).
    pub connected_at: Option<f64>,
    pub last_connect_started: f64,
    /// While the failure screen is up: since when (for its entrance).
    pub failed_since: Option<f64>,
    /// What the connecting and failure screens remember between frames.
    pub anim: super::connect_view::ConnectAnim,
    /// The mouse went down in this terminal at the last frame (with several terminals in one
    /// window, the one clicked becomes the active tab).
    pub clicked: bool,
    /// When something was typed and nothing has come back since (for the "waiting for the host" note).
    pub input_at: Option<f64>,
    /// The time of the host's last output when that was typed: anything newer is the answer.
    pub input_mark: Option<std::time::Instant>,
    /// The app offers to keep this host's sessions alive with tmux (shown when the line was lost).
    pub tmux_offer: bool,
}

/// What the person asked for through the terminal (context menu, keys).
pub enum TermAction {
    None,
    Reconnect,
    Close,
    OpenSnippets,
    /// Open the tab's host in the details panel (after a failed connection).
    EditHost,
    /// Share this terminal with a helper (they join with a code).
    Share,
    /// A new session to the same place, shown to the right (split view).
    SplitRight,
    /// Show another host or open tab beside this one.
    SplitWith,
    /// Take this terminal out of its split view (it stays a tab).
    CloseSplit,
    /// Stop reconnecting by itself (after the connection broke).
    StopReconnect,
    /// Broadcast what is typed in every terminal tab.
    BroadcastAll,
    /// Stop broadcasting in every tab.
    BroadcastOff,
    /// Pick files and upload them to the host.
    UploadFiles,
    /// Ask the AI to explain what the screen shows (its text).
    Explain(String),
    /// Keep this host's sessions alive with tmux from now on (and reconnect).
    EnableTmux,
}

/// Where an upload most likely should go: the folder the shell reports
/// (OSC 7), or the one in its window title ("user@host: ~/dir", as Debian,
/// Ubuntu and Fedora set it up). `None` when neither says.
pub fn shell_dir(screen: &vt100::Screen) -> Option<String> {
    if let Some(d) = screen.current_dir().filter(|d| d.starts_with('/')) {
        return Some(d.to_string());
    }
    dir_from_title(screen.title())
}

fn dir_from_title(title: &str) -> Option<String> {
    let (who, rest) = title.split_once(':')?;
    if !who.contains('@') || who.contains(char::is_whitespace) {
        return None;
    }
    let dir = rest.trim();
    (dir.starts_with('/') || dir == "~" || dir.starts_with("~/")).then(|| dir.to_string())
}

/// Dropped files as shell words, separated by spaces (with one after the
/// last, ready for what comes next).
pub fn quote_paths(paths: &[std::path::PathBuf], windows_shell: bool) -> String {
    let mut out = String::new();
    for p in paths {
        let s = p.to_string_lossy();
        let plain = !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%=\\".contains(c));
        if plain && !(windows_shell && s.contains('%')) {
            out.push_str(&s);
        } else if windows_shell {
            // PowerShell and cmd: double quotes (a path cannot contain one)
            out.push('"');
            out.push_str(&s);
            out.push('"');
        } else {
            out.push('\'');
            out.push_str(&s.replace('\'', r"'\''"));
            out.push('\'');
        }
        out.push(' ');
    }
    out
}

fn idx_color(i: u8, scheme: &ColorScheme) -> Color32 {
    let rgb = if i < 16 {
        scheme.ansi[i as usize]
    } else if i < 232 {
        let i = i - 16;
        let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        [level(i / 36), level((i / 6) % 6), level(i % 6)]
    } else {
        let g = 8 + (i - 232) * 10;
        [g, g, g]
    };
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

fn to_color(c: vt100::Color, default: [u8; 3], scheme: &ColorScheme, bold: bool) -> Color32 {
    match c {
        vt100::Color::Default => Color32::from_rgb(default[0], default[1], default[2]),
        vt100::Color::Idx(i) => {
            let i = if bold && i < 8 { i + 8 } else { i };
            idx_color(i, scheme)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn ordered(a: SelPoint, b: SelPoint) -> (SelPoint, SelPoint) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// Whether the cell at `line`, `col` is selected.
fn in_selection(view: &TermView, line: u64, col: u16) -> bool {
    match (view.sel_anchor, view.sel_end) {
        (Some(a), Some(b)) if a != b => {
            let (s, e) = ordered(a, b);
            (line, col) >= s && (line, col) < e
        }
        _ => false,
    }
}

fn clear_selection(view: &mut TermView) {
    view.sel_anchor = None;
    view.sel_end = None;
    view.selecting = false;
}

/// Ctrl+Shift+K: the screen and the history go, and the line with the
/// cursor (the prompt and what is typed on it) moves to the top. Nothing is
/// sent to the program. A full-screen program keeps its screen; only the
/// history goes.
fn clear_terminal(parser: &mut vt100::Parser, view: &mut TermView) {
    let screen = parser.screen();
    if !screen.alternate_screen() {
        let (row, col) = screen.cursor_position();
        // to the top, delete the rows above the cursor's line (it moves up
        // with what follows it), back to the cursor's column
        let mut seq = String::from("\x1b[H");
        if row > 0 {
            seq.push_str(&format!("\x1b[{row}M"));
        }
        seq.push_str(&format!("\x1b[1;{}H", col + 1));
        parser.process(seq.as_bytes());
    }
    parser.process(b"\x1b[3J");
    view.scroll = 0;
    // the selection pointed into what is gone
    clear_selection(view);
}

/// The text between two selection ends, across scrollback and screen.
/// `None` when the ends are the same (nothing selected).
fn selection_text(screen: &vt100::Screen, a: SelPoint, b: SelPoint) -> Option<String> {
    if a == b {
        return None;
    }
    let (s, e) = ordered(a, b);
    let mut text = screen.contents_between_lines(s.0, s.1, e.0, e.1);
    // the empty rows below the last output are not worth copying
    while text.ends_with('\n') {
        text.pop();
    }
    Some(text)
}

/// Selects everything: the whole scrollback and the screen down to its
/// last row with text.
fn select_all(view: &mut TermView, screen: &vt100::Screen) {
    let (rows, cols) = screen.size();
    let first = screen.first_line();
    let last = screen.last_line();
    let screen_top = last + 1 - u64::from(rows);
    let mut end = last;
    while end > screen_top && screen.contents_between_lines(end, 0, end, cols).is_empty() {
        end -= 1;
    }
    view.sel_anchor = Some((first, 0));
    view.sel_end = Some((end.max(first), cols));
    view.sel_alt = screen.alternate_screen();
    view.sel_size = (rows, cols);
    view.selecting = false;
}

/// Keys that are not plain text, as terminal byte sequences.
fn key_bytes(key: Key, mods: egui::Modifiers, app_cursor: bool, backspace: BackspaceMode) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let ss3 = |s: &str| format!("\x1bO{s}").into_bytes();
    let modifier_code = 1 + (mods.shift as u8) + 2 * (mods.alt as u8) + 4 * (mods.ctrl as u8);
    let arrow = |c: &str| {
        if modifier_code > 1 {
            csi(&format!("1;{modifier_code}{c}"))
        } else if app_cursor {
            ss3(c)
        } else {
            csi(c)
        }
    };
    let tilde = |n: u8| {
        if modifier_code > 1 {
            csi(&format!("{n};{modifier_code}~"))
        } else {
            csi(&format!("{n}~"))
        }
    };
    Some(match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab => {
            if mods.shift {
                csi("Z")
            } else {
                b"\t".to_vec()
            }
        }
        Key::Backspace => {
            let b = match backspace {
                BackspaceMode::Del => 0x7f,
                BackspaceMode::CtrlH => 0x08,
            };
            if mods.alt {
                vec![0x1b, b]
            } else {
                vec![b]
            }
        }
        Key::Escape => b"\x1b".to_vec(),
        Key::ArrowUp => arrow("A"),
        Key::ArrowDown => arrow("B"),
        Key::ArrowRight => arrow("C"),
        Key::ArrowLeft => arrow("D"),
        Key::Home => arrow("H"),
        Key::End => arrow("F"),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::F1 => ss3("P"),
        Key::F2 => ss3("Q"),
        Key::F3 => ss3("R"),
        Key::F4 => ss3("S"),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => return None,
    })
}

/// Word keys at a command line, as every line editor knows them (bash, zsh
/// without a config of its own, fish, Python, network gear): Ctrl or Alt +
/// Left / Right a word back or forward (ESC b / ESC f), Ctrl+Backspace
/// deletes the word before the cursor (Ctrl+W), Ctrl+Delete the one after
/// it (ESC d). The xterm sequences (ESC [1;5D …) only work where they are
/// bound. Full-screen programs (the alternate screen) and Windows shells get
/// the xterm sequences.
fn word_key(key: Key, mods: egui::Modifiers, alt_screen: bool, windows_shell: bool) -> Option<&'static [u8]> {
    if mods.shift || alt_screen || windows_shell {
        return None;
    }
    // Ctrl or Alt, not both (that is AltGr)
    if mods.ctrl == mods.alt {
        return None;
    }
    match key {
        Key::ArrowLeft => Some(b"\x1bb"),
        Key::ArrowRight => Some(b"\x1bf"),
        Key::Backspace if mods.ctrl => Some(b"\x17"),
        Key::Delete if mods.ctrl => Some(b"\x1bd"),
        _ => None,
    }
}

/// How long the shell may take to move the cursor after a word jump, how
/// long the cursor glides, and how long the band it leaves stays visible.
const GLIDE_WAIT: f64 = 0.8;
const GLIDE_SECS: f64 = 0.14;
const TRAIL_SECS: f64 = 0.45;

/// A word jump (Ctrl / Alt + Left / Right) was sent: the cursor glides to
/// where the shell puts it, so the eye can follow it.
fn arm_glide(view: &mut TermView, key: Key, cursor: (u16, u16), now: f64) {
    if matches!(key, Key::ArrowLeft | Key::ArrowRight) {
        view.glide_armed = Some((now + GLIDE_WAIT, cursor));
    }
}

/// Ctrl+<key> as a control character.
fn ctrl_byte(key: Key) -> Option<u8> {
    let name = key.name();
    if name.len() == 1 {
        let c = name.as_bytes()[0].to_ascii_uppercase();
        if c.is_ascii_uppercase() {
            return Some(c - b'A' + 1);
        }
    }
    match key {
        Key::Space | Key::Num2 => Some(0),
        Key::OpenBracket => Some(0x1b),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        Key::Num6 => Some(0x1e),
        Key::Minus => Some(0x1f),
        _ => None,
    }
}

/// Opens the find bar (or puts the focus back into it), starting with the
/// selected text when that is a single line.
fn open_find(view: &mut TermView, screen: &vt100::Screen) {
    let selected = match (view.sel_anchor, view.sel_end) {
        (Some(a), Some(b)) => selection_text(screen, a, b).filter(|t| !t.is_empty() && !t.contains('\n')),
        _ => None,
    };
    let find = view.find.get_or_insert_with(FindBar::default);
    if let Some(text) = selected {
        find.query = text;
    }
    find.focus = true;
}

/// A small rounded note whose lower right corner is at `corner`.
fn corner_note(painter: &egui::Painter, corner: egui::Pos2, text: String, fill: Color32, color: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text, FontId::proportional(12.5), color);
    let size = galley.size() + vec2(20.0, 10.0);
    let r = Rect::from_min_size(corner - size, size);
    painter.rect_filled(r, 8.0, fill);
    painter.galley(r.min + vec2(10.0, 5.0), galley, color);
    r
}

/// Searches again when the query changed, or when new output arrived (at
/// most about three times a second while it keeps coming).
fn refresh_find(find: &mut FindBar, screen: &vt100::Screen, now: f64) {
    let key = (find.query.clone(), find.options, screen.last_line(), screen.alternate_screen());
    let new_query = find.searched.as_ref().is_none_or(|s| (&s.0, s.1) != (&key.0, key.1));
    // a full-screen program redraws in place without new lines
    let changed = find.searched.as_ref() != Some(&key) || key.3;
    if !new_query && !(changed && now - find.searched_at > 0.3) {
        return;
    }
    let previous = find.matches.get(find.current).copied();
    (find.matches, find.error) = match term_find::Query::new(&find.query, find.options) {
        Ok(Some(q)) => (term_find::find_all(screen, &q), None),
        Ok(None) => (Vec::new(), None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let last = find.matches.len().saturating_sub(1);
    find.current = match previous {
        // keep showing the same place while output comes in
        Some(p) if !new_query => find.matches.iter().position(|m| m.from >= p.from).unwrap_or(last),
        // a new search starts at the newest match, nearest the prompt
        _ => {
            find.jump = true;
            last
        }
    };
    find.searched = Some(key);
    find.searched_at = now;
}

/// Scrolls the history so `line` is in view (a third from the top), unless
/// it is already visible.
fn scroll_to_line(view: &mut TermView, line: u64, top_line: u64, rows: u16) {
    let rows = u64::from(rows);
    if line >= top_line && line < top_line + rows {
        return;
    }
    // the first visible line when not scrolled back at all
    let live_top = top_line + view.scroll as u64;
    let want_top = line.saturating_sub(rows / 3);
    view.scroll = live_top.saturating_sub(want_top) as usize;
}

/// `a` blended towards `b` by `t` (0 ..= 1).
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Puts the selected text on the clipboard; false when nothing is selected.
fn copy_selection(ui: &Ui, view: &TermView, screen: &vt100::Screen) -> bool {
    let (Some(a), Some(b)) = (view.sel_anchor, view.sel_end) else { return false };
    match selection_text(screen, a, b) {
        Some(text) => {
            ui.ctx().copy_text(text);
            true
        }
        None => false,
    }
}

/// Leaves what full-screen programs switch on: the alternate screen, mouse
/// reporting, a hidden cursor. Fed to our own screen (not sent anywhere).
const LEAVE_PROGRAM_MODES: &[u8] =
    b"\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?25h";

/// The card's text while it reconnects by itself: why, and when it tries.
/// How far a connection has come, from the message the connecting code
/// reports: 0 reaching the host, 1 secure connection and sign-in, 2 opening
/// the shell, 3 done.
fn connect_stage(msg: &str) -> usize {
    let m = msg.to_lowercase();
    if m.contains("shell") || m.contains("starting") && !m.contains("connect") {
        2
    } else if m.contains("securing") || m.contains("signing") || m.contains("joining") {
        1
    } else {
        0
    }
}

fn reconnect_line(reason: &str, secs: f64, attempt: u32) -> String {
    let when = match secs.ceil() as u64 {
        0 => tr("Reconnecting now…").to_string(),
        1 => tr("Reconnecting in 1 second…").to_string(),
        n => crate::trf!("Reconnecting in {n} seconds…", n = n),
    };
    if attempt > 1 {
        crate::trf!("{reason}\n{when} (attempt {attempt})", reason = reason, when = when, attempt = attempt)
    } else {
        format!("{reason}\n{when}")
    }
}

/// Whether pasting `text` waits for a confirmation: it holds several lines,
/// the shell would run each of them at once (it did not switch on bracketed
/// paste, which makes it wait for Enter), and the warning is on.
pub fn paste_needs_confirmation(text: &str, bracketed: bool, settings: &Settings) -> bool {
    settings.warn_multiline_paste && !bracketed && text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
}

pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{normalized}\x1b[201~").into_bytes()
    } else {
        normalized.into_bytes()
    }
}

/// How many lines the slow-line note has after this many seconds without an answer to typed text
/// (None: no note yet, or none any more). The second line mentions tmux.
fn slow_line_lines(since_input: f64, tmux: bool) -> Option<usize> {
    if since_input > 5.0 && since_input < 900.0 {
        Some(if since_input > 12.0 && tmux { 2 } else { 1 })
    } else {
        None
    }
}

/// Whether these input bytes are typed text (which the host echoes back), not a key sequence
/// (arrows, F keys, a bracketed paste start with Escape) and not just control keys.
fn typed_text(bytes: &[u8]) -> bool {
    bytes.first() != Some(&0x1b) && bytes.iter().any(|b| *b >= 0x20 && *b != 0x7f)
}

/// Draws the terminal into the remaining space and handles its input.
pub fn show(
    ui: &mut Ui,
    handle: &TermHandle,
    view: &mut TermView,
    settings: &Settings,
    scheme: &ColorScheme,
    backspace: BackspaceMode,
) -> TermAction {
    let mut action = TermAction::None;
    let rect = ui.available_rect_before_wrap();
    let id = ui.scope_id().with("terminal-surface");
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let font_size = if view.font_size > 0.0 { view.font_size } else { settings.font_size };
    let font = FontId::monospace(font_size);
    let (cw, ch) = ui.ctx().fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    // about 12 px at the sides and 6 px above the text
    let (pad_x, pad_y) = (12.0, 6.0);
    let fit_cols = (((rect.width() - 2.0 * pad_x) / cw).floor() as i32).clamp(10, 1000) as u16;
    let fit_rows = (((rect.height() - 2.0 * pad_y) / ch).floor() as i32).clamp(2, 500) as u16;
    let origin = pos2(rect.left() + pad_x, rect.top() + pad_y);
    let painter = ui.painter_at(rect);
    let bg = Color32::from_rgb(scheme.background[0], scheme.background[1], scheme.background[2]);
    painter.rect_filled(rect, 0.0, bg);

    if view.want_focus {
        resp.request_focus();
        view.want_focus = false;
    }
    view.clicked = resp.clicked() || resp.drag_started();
    if view.clicked {
        resp.request_focus();
    }
    let focused = resp.has_focus();
    view.focused = focused;
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }

    let mut out: Vec<u8> = Vec::new();
    let mut state = handle.state.locked();
    let (rows, cols) = if state.fixed_size {
        // a joined shared session keeps the sharing side's size
        state.parser.screen().size()
    } else {
        if (fit_cols, fit_rows) != view.last_size {
            view.last_size = (fit_cols, fit_rows);
            state.parser.set_size(fit_rows, fit_cols);
            handle.resize(fit_cols, fit_rows);
        }
        (fit_rows, fit_cols)
    };

    // a session that ended inside a full-screen program (vim, htop, less)
    // leaves its modes behind: back to the normal screen with its history
    let ended = matches!(state.status, TermStatus::Closed(_) | TermStatus::Failed(_));
    if ended
        && (state.parser.screen().alternate_screen()
            || state.parser.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None)
    {
        state.parser.process(LEAVE_PROGRAM_MODES);
    }

    // a selection made on the other screen buffer or at another size no
    // longer points at the same text
    let alt_screen = state.parser.screen().alternate_screen();
    if view.sel_anchor.is_some() && (view.sel_alt != alt_screen || view.sel_size != (rows, cols)) {
        clear_selection(view);
    }

    // a program that asked for mouse events (htop, vim, tmux ...) gets them;
    // with Shift held the mouse stays with the terminal (select, scroll)
    let mouse_mode = state.parser.screen().mouse_protocol_mode();
    let report_mouse = mouse_mode != vt100::MouseProtocolMode::None
        && !ui.input(|i| i.modifiers.shift)
        && state.status == TermStatus::Connected;
    let mut mouse_out: Vec<u8> = Vec::new();

    // scrolling through history; a program with the mouse gets the wheel
    // only on its full screen (on the normal screen a mode left over by a
    // program that ended must not take the history away)
    if resp.hovered() && !(report_mouse && alt_screen) {
        let dy = ui.input(|i| i.smooth_scroll_delta.y) * settings.scroll_speed.clamp(0.1, 10.0);
        // whole lines; the rest waits for the next piece of the movement
        view.scroll_acc += dy / ch;
        let lines = view.scroll_acc.trunc() as i64;
        view.scroll_acc -= lines as f32;
        if dy == 0.0 {
            view.scroll_acc = 0.0;
        }
        if lines != 0 {
            if alt_screen {
                // full-screen programs get arrow keys instead (not typed:
                // they stay out of a broadcast)
                let seq: &[u8] = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
                for _ in 0..lines.unsigned_abs().min(10) {
                    mouse_out.extend_from_slice(seq);
                }
                clear_selection(view);
            } else {
                let next = (view.scroll as i64 + lines).max(0) as usize;
                view.scroll = next;
            }
        }
    }
    // dragging a selection past the top or bottom edge scrolls the history,
    // faster the further out the pointer is
    if view.selecting && !alt_screen && resp.dragged_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            let text_bottom = origin.y + rows as f32 * ch;
            let beyond = if p.y < origin.y {
                origin.y - p.y
            } else if p.y > text_bottom {
                text_bottom - p.y
            } else {
                0.0
            };
            if beyond != 0.0 {
                let now = ui.input(|i| i.time);
                if now >= view.autoscroll_at {
                    let step = ((beyond.abs() / ch).ceil() as usize).clamp(1, 5);
                    view.scroll = if beyond > 0.0 { view.scroll + step } else { view.scroll.saturating_sub(step) };
                    view.autoscroll_at = now + 0.04;
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
    }

    state.parser.set_scrollback(view.scroll);
    view.scroll = state.parser.screen().scrollback();
    let top_line = state.parser.screen().top_line();

    let cell_at = |p: egui::Pos2| -> (u16, u16) {
        let c = ((p.x - origin.x) / cw).floor().clamp(0.0, cols as f32 - 1.0) as u16;
        let r = ((p.y - origin.y) / ch).floor().clamp(0.0, rows as f32 - 1.0) as u16;
        (r, c)
    };
    // the boundary between cells nearest to the pointer, as a selection end
    let point_at = |p: egui::Pos2| -> SelPoint {
        let c = ((p.x - origin.x) / cw).round().clamp(0.0, cols as f32) as u16;
        let r = ((p.y - origin.y) / ch).floor().clamp(0.0, rows as f32 - 1.0) as u16;
        (top_line + u64::from(r), c)
    };
    let shift = ui.input(|i| i.modifiers.shift);
    let ctrl = ui.input(|i| i.modifiers.command);

    if report_mouse {
        let encoding = state.parser.screen().mouse_protocol_encoding();
        // the oldest mode reports presses only, without modifier keys
        let x10 = mouse_mode == vt100::MouseProtocolMode::Press;
        let mods = |m: egui::Modifiers| if x10 { egui::Modifiers::NONE } else { m };
        let mods_now = ui.input(|i| i.modifiers);
        let events = ui.input(|i| i.events.clone());
        for ev in &events {
            match ev {
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    let Some(code) = term_mouse::button_code(*button) else { continue };
                    let (r, c) = cell_at(*pos);
                    if *pressed {
                        if !rect.contains(*pos) {
                            continue;
                        }
                        resp.request_focus();
                        view.mouse_button = Some(code);
                        view.mouse_cell = Some((r, c));
                        mouse_out.extend(term_mouse::report(encoding, MouseEvent::Press(code), mods(*modifiers), c, r));
                    } else if view.mouse_button == Some(code) {
                        view.mouse_button = None;
                        if !x10 {
                            mouse_out.extend(term_mouse::report(encoding, MouseEvent::Release(code), mods(*modifiers), c, r));
                        }
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    let held = view.mouse_button;
                    let wanted = match mouse_mode {
                        vt100::MouseProtocolMode::ButtonMotion => held.is_some(),
                        vt100::MouseProtocolMode::AnyMotion => held.is_some() || rect.contains(*pos),
                        _ => false,
                    };
                    let cell = cell_at(*pos);
                    if wanted && view.mouse_cell != Some(cell) {
                        view.mouse_cell = Some(cell);
                        let button = held.unwrap_or(term_mouse::NO_BUTTON);
                        mouse_out.extend(term_mouse::report(encoding, MouseEvent::Motion(button), mods(mods_now), cell.1, cell.0));
                    }
                }
                egui::Event::MouseWheel { unit, delta, modifiers, .. } if resp.hovered() && alt_screen => {
                    view.wheel_acc += match unit {
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Point => delta.y / ch,
                        egui::MouseWheelUnit::Page => delta.y * rows as f32,
                    };
                    let (r, c) = cell_at(resp.hover_pos().unwrap_or(rect.center()));
                    let mut steps = 0;
                    while view.wheel_acc.abs() >= 1.0 && steps < 10 {
                        let up = view.wheel_acc > 0.0;
                        view.wheel_acc -= if up { 1.0 } else { -1.0 };
                        let wheel = if up { term_mouse::WHEEL_UP } else { term_mouse::WHEEL_DOWN };
                        mouse_out.extend(term_mouse::report(encoding, MouseEvent::Press(wheel), mods(*modifiers), c, r));
                        steps += 1;
                    }
                }
                _ => {}
            }
        }
    } else {
        view.mouse_button = None;
        view.mouse_cell = None;
    }
    // the terminal's own mouse handling, unless a program has the mouse
    let own_mouse = !report_mouse;
    // a link under the pointer: one a program marked (OSC 8, its text can
    // differ from the address), else a web address written out
    let link_at = |p: egui::Pos2| -> Option<(Span, String)> {
        let (r, c) = cell_at(p);
        let line = top_line + u64::from(r);
        let screen = state.parser.screen();
        let marked = |col: u16| screen.cell(r, col).map(vt100::Cell::link).unwrap_or(0);
        let id = marked(c);
        if let Some(uri) = screen.link_uri(id) {
            let mut start = c;
            while start > 0 && marked(start - 1) == id {
                start -= 1;
            }
            let mut end = c + 1;
            while end < cols && marked(end) == id {
                end += 1;
            }
            return Some((Span { line, start, end }, uri.to_string()));
        }
        let chars = screen.line_chars(line)?;
        term_find::link_at(line, &chars, c)
    };

    // links: underlined under the pointer while Ctrl is held, with the real
    // address shown; Ctrl+click opens web addresses (only those: a program
    // could hide a file or another kind of target behind harmless text)
    view.hover_link = None;
    let mut hover_url = None;
    if own_mouse && ctrl && resp.hovered() {
        if let Some((span, url)) = resp.hover_pos().and_then(link_at) {
            view.hover_link = Some(span);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            hover_url = Some(url);
        }
    }
    if let Some(url) = hover_url {
        let text = if term_find::is_web_address(&url) { url } else { crate::trf!("{url}\n(only web addresses open from the terminal)", url = url) };
        resp.clone().on_hover_text_at_pointer(text);
    }
    let mut opened_link = false;
    if own_mouse && ctrl && resp.clicked_by(egui::PointerButton::Primary) {
        if let Some((_, url)) = resp.interact_pointer_pos().and_then(link_at) {
            if term_find::is_web_address(&url) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            opened_link = true;
        }
    }

    // mouse selection; Shift extends the current selection
    if own_mouse && resp.drag_started_by(egui::PointerButton::Primary) {
        let start = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
        if let Some(p) = start {
            if !(shift && view.sel_anchor.is_some()) {
                view.sel_anchor = Some(point_at(p));
            }
            view.sel_end = Some(point_at(p));
            view.sel_alt = alt_screen;
            view.sel_size = (rows, cols);
            view.selecting = true;
        }
    }
    if view.selecting && resp.dragged_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            view.sel_end = Some(point_at(p));
        }
    }
    if view.selecting && resp.drag_stopped() {
        view.selecting = false;
        if settings.copy_on_select {
            copy_selection(ui, view, state.parser.screen());
        }
    }
    if own_mouse && resp.clicked_by(egui::PointerButton::Primary) && !opened_link {
        if let Some(p) = resp.interact_pointer_pos() {
            if shift && view.sel_anchor.is_some() {
                // click, scroll, Shift+click: selects everything in between
                view.sel_end = Some(point_at(p));
                if settings.copy_on_select {
                    copy_selection(ui, view, state.parser.screen());
                }
            } else {
                // a plain click selects nothing but marks where a
                // Shift+click selection starts
                view.sel_anchor = Some(point_at(p));
                view.sel_end = view.sel_anchor;
                view.sel_alt = alt_screen;
                view.sel_size = (rows, cols);
            }
        }
    }
    if own_mouse && resp.double_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let (r, c) = cell_at(p);
            let line = top_line + u64::from(r);
            let screen = state.parser.screen();
            let is_word = |col: u16| {
                screen
                    .cell(r, col)
                    .map(|x| {
                        let s = x.contents();
                        !s.is_empty() && s.chars().all(|ch| ch.is_alphanumeric() || "-_./~:@".contains(ch))
                    })
                    .unwrap_or(false)
            };
            if is_word(c) {
                let mut s = c;
                while s > 0 && is_word(s - 1) {
                    s -= 1;
                }
                let mut e = c;
                while e + 1 < cols && is_word(e + 1) {
                    e += 1;
                }
                view.sel_anchor = Some((line, s));
                view.sel_end = Some((line, e + 1));
                view.sel_alt = alt_screen;
                view.sel_size = (rows, cols);
                if settings.copy_on_select {
                    copy_selection(ui, view, state.parser.screen());
                }
            }
        }
    }
    // a triple click selects the whole line, with the rows it wraps over
    if own_mouse && resp.triple_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let (r, _) = cell_at(p);
            let screen = state.parser.screen();
            let mut first = r;
            while first > 0 && screen.row_wrapped(first - 1) {
                first -= 1;
            }
            let mut last = r;
            while last + 1 < rows && screen.row_wrapped(last) {
                last += 1;
            }
            view.sel_anchor = Some((top_line + u64::from(first), 0));
            view.sel_end = Some((top_line + u64::from(last), cols));
            view.sel_alt = alt_screen;
            view.sel_size = (rows, cols);
            if settings.copy_on_select {
                copy_selection(ui, view, state.parser.screen());
            }
        }
    }
    if own_mouse && ((resp.secondary_clicked() && settings.right_click_paste) || (resp.middle_clicked() && settings.middle_click_paste)) {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(text) = cb.get_text() {
                let bracketed = state.parser.screen().bracketed_paste();
                if paste_needs_confirmation(&text, bracketed, settings) {
                    view.pending_paste = Some(text);
                } else {
                    out.extend(paste_bytes(&text, bracketed));
                }
            }
        }
    }

    // keyboard
    if focused {
        let app_cursor = state.parser.screen().application_cursor();
        let bracketed = state.parser.screen().bracketed_paste();
        let events = ui.input(|i| i.events.clone());
        let mods_now = ui.input(|i| i.modifiers);
        let key_time = ui.input(|i| i.time);
        for ev in events {
            // a paste waiting for its confirmation: Enter pastes, Esc drops it,
            // nothing else reaches the shell meanwhile
            if view.pending_paste.is_some() {
                if let egui::Event::Key { key, pressed: true, .. } = ev {
                    if key == Key::Enter {
                        if let Some(text) = view.pending_paste.take() {
                            out.extend(paste_bytes(&text, bracketed));
                        }
                    } else if key == Key::Escape {
                        view.pending_paste = None;
                    }
                }
                continue;
            }
            match ev {
                egui::Event::Text(t) => {
                    if mods_now.alt && !mods_now.ctrl {
                        out.push(0x1b);
                    }
                    out.extend_from_slice(t.as_bytes());
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    // Ctrl+Shift+V / C are handled as paste / copy events
                    if modifiers.ctrl && !modifiers.alt {
                        if modifiers.shift && (key == Key::C || key == Key::V) {
                            continue;
                        }
                        // find in the history
                        if modifiers.shift && key == Key::F {
                            open_find(view, state.parser.screen());
                            continue;
                        }
                        // clear the screen and the history
                        if modifiers.shift && key == Key::K {
                            clear_terminal(&mut state.parser, view);
                            continue;
                        }
                        // select all: Ctrl+Shift+A always, Ctrl+A unless
                        // the person wants it to reach the shell
                        if key == Key::A && (modifiers.shift || settings.ctrl_a_selects_all) {
                            select_all(view, state.parser.screen());
                            if settings.copy_on_select {
                                copy_selection(ui, view, state.parser.screen());
                            }
                            continue;
                        }
                        // zoom: Ctrl + plus / minus / 0
                        if matches!(key, Key::Plus | Key::Equals) {
                            view.font_size = (font_size + 1.0).min(40.0);
                            continue;
                        }
                        if key == Key::Minus {
                            view.font_size = (font_size - 1.0).max(4.0);
                            continue;
                        }
                        if key == Key::Num0 {
                            view.font_size = settings.font_size;
                            continue;
                        }
                        if let Some(b) = word_key(key, modifiers, alt_screen, view.windows_shell) {
                            out.extend_from_slice(b);
                            arm_glide(view, key, state.parser.screen().cursor_position(), key_time);
                            continue;
                        }
                        if let Some(b) = key_bytes(key, modifiers, app_cursor, backspace) {
                            out.extend(b);
                        } else if let Some(c) = ctrl_byte(key) {
                            out.push(c);
                        }
                        continue;
                    }
                    if modifiers.ctrl && modifiers.alt {
                        // AltGr on European keyboards: the text event carries the character
                        if let Some(b) = key_bytes(key, egui::Modifiers::NONE, app_cursor, backspace) {
                            if matches!(key, Key::Enter | Key::Backspace | Key::Tab | Key::Escape) {
                                out.extend(b);
                            }
                        }
                        continue;
                    }
                    if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) {
                        let page = rows as usize;
                        view.scroll = if key == Key::PageUp { view.scroll + page } else { view.scroll.saturating_sub(page) };
                        continue;
                    }
                    if let Some(b) = word_key(key, modifiers, alt_screen, view.windows_shell) {
                        out.extend_from_slice(b);
                        arm_glide(view, key, state.parser.screen().cursor_position(), key_time);
                        continue;
                    }
                    if let Some(b) = key_bytes(key, modifiers, app_cursor, backspace) {
                        out.extend(b);
                    }
                }
                egui::Event::Copy => {
                    if !copy_selection(ui, view, state.parser.screen()) {
                        out.push(0x03);
                    } else if settings.clear_selection_on_copy {
                        clear_selection(view);
                    }
                }
                egui::Event::Cut => out.push(0x18),
                egui::Event::Paste(text) => {
                    if paste_needs_confirmation(&text, bracketed, settings) {
                        view.pending_paste = Some(text);
                    } else {
                        out.extend(paste_bytes(&text, bracketed));
                    }
                }
                _ => {}
            }
        }
    }

    // draw cells
    let screen = state.parser.screen();
    let fg_default = scheme.foreground;
    let sel_color = Color32::from_rgb(scheme.selection[0], scheme.selection[1], scheme.selection[2]);
    let bold_font = FontId::new(font_size, super::theme::term_bold());
    let ppp = ui.ctx().pixels_per_point();
    let top_line = screen.top_line();
    let now = ui.input(|i| i.time);
    if let Some(find) = view.find.as_mut() {
        refresh_find(find, screen, now);
    }
    // the matches on screen (they are sorted by line) and the current one
    let (visible_matches, current_match) = match &view.find {
        Some(find) => {
            // a match may begin above the screen and go on into it
            let from = find.matches.partition_point(|m| m.to.0 < top_line);
            let to = find.matches.partition_point(|m| m.from.0 < top_line + u64::from(rows));
            (&find.matches[from..to], find.matches.get(find.current).copied())
        }
        None => (&[][..], None),
    };
    let match_color = Color32::from_rgb(0xe6, 0xb4, 0x3c);
    let current_color = Color32::from_rgb(0xff, 0x8c, 0x1a);
    let link_color = Color32::from_rgb(0x4a, 0x8f, 0xff);
    for row in 0..rows {
        let y = origin.y + row as f32 * ch;
        let line = top_line + u64::from(row);
        let row_matches: Vec<&Hit> = visible_matches.iter().filter(|m| m.from.0 <= line && line <= m.to.0).collect();
        let mut col = 0u16;
        while col < cols {
            let Some(cell) = screen.cell(row, col) else { break };
            if cell.is_wide_continuation() {
                col += 1;
                continue;
            }
            let width = if cell.is_wide() { 2 } else { 1 };
            let mut fg = to_color(cell.fgcolor(), fg_default, scheme, cell.bold());
            let mut bgc = to_color(cell.bgcolor(), scheme.background, scheme, false);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bgc);
            }
            if in_selection(view, line, col) {
                bgc = sel_color;
            } else if let Some(m) = row_matches.iter().find(|m| m.contains(line, col)) {
                let current = current_match == Some(**m);
                bgc = mix(bgc, if current { current_color } else { match_color }, if current { 0.8 } else { 0.45 });
            }
            let hovered_link = view.hover_link.is_some_and(|l| l.contains(line, col));
            let x = origin.x + col as f32 * cw;
            if bgc != bg {
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), vec2(cw * width as f32 + 0.5, ch + 0.5)),
                    0.0,
                    bgc,
                );
            }
            let text = cell.contents();
            if !text.is_empty() && text != " " {
                let mut chars = text.chars();
                let first = chars.next().unwrap_or(' ');
                let cell_rect = Rect::from_min_size(pos2(x, y), vec2(cw * width as f32, ch));
                // lines, blocks and braille are drawn as shapes so they join
                // across cells; everything else comes from the font
                let drawn = chars.next().is_none()
                    && super::term_glyphs::is_special(first)
                    && super::term_glyphs::draw(&painter, cell_rect, first, fg, ppp);
                if !drawn {
                    let f = if cell.bold() { bold_font.clone() } else { font.clone() };
                    painter.text(pos2(x, y), Align2::LEFT_TOP, &text, f, fg);
                }
            }
            if cell.underline() || hovered_link {
                painter.line_segment(
                    [pos2(x, y + ch - 1.5), pos2(x + cw * width as f32, y + ch - 1.5)],
                    egui::Stroke::new(1.0_f32, if hovered_link { link_color } else { fg }),
                );
            }
            col += width;
        }
    }

    // cursor
    let live = state.status == TermStatus::Connected;
    if view.scroll == 0 && !screen.hide_cursor() && live {
        let (cr, cc) = screen.cursor_position();
        let x = origin.x + cc as f32 * cw;
        let y = origin.y + cr as f32 * ch;
        let cursor = Color32::from_rgb(scheme.cursor[0], scheme.cursor[1], scheme.cursor[2]);
        let t = ui.input(|i| i.time);
        // the cursor moved: blinking starts over, and after a word jump it
        // glides from where it was
        if (cr, cc) != view.cursor_at {
            view.cursor_at = (cr, cc);
            view.cursor_since = t;
            if let Some((until, from)) = view.glide_armed.take() {
                if t <= until && settings.animations {
                    view.glide = Some((from, t));
                }
            }
        }
        if view.glide_armed.is_some_and(|(until, _)| t > until) {
            view.glide_armed = None;
        }
        let mut at = pos2(x, y);
        let mut gliding = false;
        if let Some((from, start)) = view.glide {
            let a = pos2(origin.x + from.1 as f32 * cw, origin.y + from.0 as f32 * ch);
            let p = ((t - start) / GLIDE_SECS) as f32;
            if p < 1.0 {
                // fast at first, slowing down as it arrives
                at = a + (at - a) * (1.0 - (1.0 - p.max(0.0)).powi(3));
                gliding = true;
            }
            // a band over the words it jumped across, fading out
            let fade = 1.0 - ((t - start) / TRAIL_SECS) as f32;
            if fade > 0.0 {
                if from.0 == cr && focused {
                    let band = Rect::from_min_max(pos2(a.x.min(at.x), y), pos2(a.x.max(at.x) + cw, y + ch));
                    painter.rect_filled(band, 3.0, cursor.gamma_multiply(0.3 * fade));
                }
                ui.ctx().request_repaint();
            } else {
                view.glide = None;
            }
        }
        let visible = !settings.cursor_blink || !focused || gliding || ((t - view.cursor_since) * 1.9) as i64 % 2 == 0;
        let (x, y) = (at.x, at.y);
        let cell_rect = Rect::from_min_size(at, vec2(cw, ch));
        if !focused {
            painter.rect_stroke(cell_rect, 0.0, egui::Stroke::new(1.0_f32, cursor), egui::StrokeKind::Inside);
        } else if visible {
            match settings.cursor_style {
                CursorStyle::Block => {
                    painter.rect_filled(cell_rect, 0.0, cursor);
                    // the character under it once it stands still
                    if let Some(cell) = screen.cell(cr, cc).filter(|_| !gliding) {
                        let s = cell.contents();
                        if !s.is_empty() {
                            painter.text(pos2(x, y), Align2::LEFT_TOP, s, font.clone(), bg);
                        }
                    }
                }
                CursorStyle::Underline => {
                    painter.rect_filled(Rect::from_min_size(pos2(x, y + ch - 2.5), vec2(cw, 2.5)), 0.0, cursor);
                }
                CursorStyle::Bar => {
                    painter.rect_filled(Rect::from_min_size(pos2(x, y), vec2(2.0, ch)), 0.0, cursor);
                }
            }
        }
        if settings.cursor_blink && focused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(260));
        }
    }

    // bell flash
    let bells = screen.audible_bell_count() + screen.visual_bell_count();
    if bells != view.bell_seen {
        view.bell_seen = bells;
        if settings.bell_flash {
            view.flash_until = ui.input(|i| i.time) + 0.15;
        }
    }
    if ui.input(|i| i.time) < view.flash_until {
        painter.rect_filled(rect, 0.0, Color32::from_white_alpha(18));
        ui.ctx().request_repaint();
    }

    // scrolled-back hint
    if view.scroll > 0 {
        let label = crate::trf!("{va} lines up — scroll down or press a key", va = view.scroll);
        let r = painter.text(
            pos2(rect.right() - 16.0, rect.top() + 12.0),
            Align2::RIGHT_TOP,
            label,
            FontId::proportional(12.0),
            Color32::from_rgb(fg_default[0], fg_default[1], fg_default[2]),
        );
        painter.rect_stroke(r.expand(5.0), 6.0, egui::Stroke::new(1.0_f32, Color32::from_white_alpha(40)), egui::StrokeKind::Outside);
    }

    // notes in the lower right corner, where a prompt rarely reaches:
    // broadcasting (with a frame in the accent colour) and an upload
    let mut corner = pos2(rect.right() - 12.0, rect.bottom() - 10.0);
    // in a split view a thin frame shows which terminal gets the keys
    if view.panes > 1 && focused && !view.broadcast {
        painter.rect_stroke(rect.shrink(0.5), 0.0, egui::Stroke::new(1.0_f32, Color32::from_white_alpha(70)), egui::StrokeKind::Inside);
    }
    if view.broadcast {
        painter.rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(2.0_f32, super::theme::ACCENT), egui::StrokeKind::Inside);
        let label = if view.broadcast_peers > 1 {
            crate::trf!("Broadcast: typing goes to {va} tabs", va = view.broadcast_peers)
        } else {
            tr("Broadcast: switch it on in another tab too (Ctrl+Shift+B)").to_string()
        };
        let r = corner_note(&painter, corner, label, super::theme::ACCENT, Color32::WHITE);
        corner.y = r.top() - 6.0;
    }
    if let Some(s) = &view.upload_status {
        corner_note(&painter, corner, s.clone(), super::theme::PANEL, super::theme::TEXT);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }

    // status overlay
    let status = state.status.clone();
    let joined = state.fixed_size;
    let bracketed_now = state.parser.screen().bracketed_paste();
    drop(state);
    let now_t = ui.input(|i| i.time);
    match &status {
        TermStatus::Connecting(msg) => {
            let now = now_t;
            let started = *view.connecting_since.get_or_insert(now);
            view.connected_at = None;
            view.failed_since = None;
            let c = connect_view::Connecting { title: &view.title, msg, stage: connect_stage(msg), started, now, alpha: 1.0, success: 0.0 };
            if connect_view::draw_connecting(ui, rect, &mut view.anim, &c) {
                action = TermAction::Close;
            }
        }
        // no automatic reconnect waiting: a full screen with the route to the host, broken where
        // it stopped, the steps with the reason under the one that failed, and what can be done next
        TermStatus::Failed(msg) | TermStatus::Closed(msg) if view.reconnect_in.is_none() => {
            let now = now_t;
            view.connecting_since = None;
            let since = *view.failed_since.get_or_insert(now);
            let failed = matches!(status, TermStatus::Failed(_));
            let friendly = super::widgets::friendly_reason(msg);
            let f = connect_view::Failure { title: &view.title, raw: msg, friendly: &friendly, since, now, failed, joined, mascot: settings.mascot, tmux_offer: view.tmux_offer };
            match connect_view::draw_failure(ui, rect, &view.anim, &f) {
                connect_view::FailAction::Reconnect => action = TermAction::Reconnect,
                connect_view::FailAction::EditHost => action = TermAction::EditHost,
                connect_view::FailAction::Close => action = TermAction::Close,
                connect_view::FailAction::Tmux => action = TermAction::EnableTmux,
                connect_view::FailAction::None => {}
            }
        }
        TermStatus::Failed(msg) | TermStatus::Closed(msg) => {
            // a card in the middle: what happened, in plain words, and what
            // can be done next
            let failed = matches!(status, TermStatus::Failed(_));
            let waiting = view.reconnect_in;
            let theme = super::theme::TEXT;
            let w = 470.0_f32.min(rect.width() - 40.0).max(260.0);
            let mut text = super::widgets::friendly_reason(msg);
            if let Some(secs) = waiting {
                text = reconnect_line(&text, secs, view.reconnect_attempt);
            }
            let body = ui.painter().layout(text.clone(), FontId::proportional(14.0), theme, w - 44.0);
            let h = 132.0 + body.size().y;
            let r = Rect::from_center_size(rect.center(), vec2(w, h));
            let accent = if waiting.is_some() {
                super::theme::ACCENT
            } else if failed {
                super::theme::ERROR
            } else {
                super::theme::TEXT_DIM
            };
            // the card glides up a little as it fades in
            let kind = u64::from(failed) * 2 + u64::from(waiting.is_some());
            let t = super::anim::appear(ui.ctx(), id.with("status-card"), kind, super::anim::PANEL);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.translate(vec2(0.0, (1.0 - t) * 10.0))).layout(egui::Layout::top_down(egui::Align::Min)));
            if t < 1.0 {
                child.multiply_opacity(0.25 + 0.75 * t);
            }
            egui::Frame::new()
                .fill(super::theme::PANEL)
                .stroke(egui::Stroke::new(1.0_f32, accent.linear_multiply(0.55)))
                .corner_radius(12)
                .inner_margin(egui::Margin::same(20))
                .show(&mut child, |ui| {
                    ui.set_width(w - 40.0);
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                        ui.painter().circle_filled(ir.center(), 13.0, accent);
                        if waiting.is_some() {
                            // an open circle: it goes round again
                            let pts: Vec<egui::Pos2> = (0..=20)
                                .map(|k| {
                                    let a = -1.0 + k as f32 / 20.0 * 4.8;
                                    ir.center() + vec2(a.cos(), a.sin()) * 6.5
                                })
                                .collect();
                            ui.painter().add(egui::Shape::line(pts, egui::Stroke::new(2.2_f32, super::theme::PANEL)));
                        } else {
                            let mark = if failed { "!" } else { "×" };
                            ui.painter().text(ir.center(), Align2::CENTER_CENTER, mark, FontId::new(16.0, super::theme::bold()), super::theme::PANEL);
                        }
                        let title = match (joined, failed) {
                            _ if waiting.is_some() => tr("Connection lost"),
                            (false, true) => tr("Connection failed"),
                            (false, false) => tr("Session ended"),
                            (true, true) => tr("Could not join"),
                            (true, false) => tr("Sharing ended"),
                        };
                        ui.label(RichText::new(title).family(super::theme::bold()).size(17.0));
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new(text).size(14.0).color(super::theme::TEXT_DIM));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if waiting.is_some() {
                            if super::widgets::primary(ui, tr("Reconnect now")).clicked() {
                                action = TermAction::Reconnect;
                            }
                            if super::widgets::secondary(ui, tr("Stop")).clicked() {
                                action = TermAction::StopReconnect;
                            }
                        } else if super::widgets::primary(ui, if joined { tr("Join again") } else { tr("Reconnect") }).clicked() {
                            action = TermAction::Reconnect;
                        }
                        if !joined && waiting.is_none() && super::widgets::secondary(ui, tr("Edit host")).clicked() {
                            action = TermAction::EditHost;
                        }
                        if super::widgets::secondary(ui, tr("Close tab")).clicked() {
                            action = TermAction::Close;
                        }
                    });
                });
        }
        TermStatus::Connected => {
            // the route turns green, a ring spreads from the host, and then the
            // screen fades away (so the moment of success is seen)
            let now = now_t;
            view.failed_since = None;
            view.anim.reached = 3;
            if let Some(started) = view.connecting_since.take() {
                view.connected_at = Some(now);
                view.last_connect_started = started;
            }
            if let Some(at) = view.connected_at {
                let k = (now - at) as f32;
                const HOLD: f32 = 0.35;
                const FADE: f32 = 0.3;
                if k < HOLD + FADE {
                    let alpha = if k < HOLD { 1.0 } else { 1.0 - egui::emath::easing::cubic_in((k - HOLD) / FADE) };
                    let c = connect_view::Connecting { title: &view.title, msg: "Connected", stage: 3, started: view.last_connect_started, now, alpha, success: (k / 0.4).clamp(0.0, 1.0) };
                    connect_view::draw_connecting(ui, rect, &mut view.anim, &c);
                } else {
                    view.connected_at = None;
                }
            }
        }
    }

    // find bar: Enter goes to the older match, Shift+Enter to the newer one,
    // Esc closes it
    let mut jump_to = None;
    let mut close_find = false;
    if let Some(find) = view.find.as_mut() {
        let w = 470.0_f32.min(rect.width() - 24.0).max(300.0);
        // the bar slides down into place as it opens
        let t = super::anim::appear(ui.ctx(), id.with("find-bar"), 0, super::anim::PANEL);
        let bar = Rect::from_min_size(pos2(rect.right() - w - 12.0, rect.top() + 8.0 - (1.0 - t) * 10.0), vec2(w, 38.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if t < 1.0 {
            child.multiply_opacity(0.25 + 0.75 * t);
        }
        let mut step = 0i64;
        egui::Frame::new()
            .fill(super::theme::PANEL)
            .stroke(egui::Stroke::new(1.0_f32, super::theme::SIDEBAR_BORDER))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(&mut child, |ui| {
                ui.horizontal(|ui| {
                    // Alt+C and Alt+R switch the options while typing
                    let field_id = ui.scope_id().with("find-field");
                    if ui.memory(|m| m.has_focus(field_id)) {
                        let (case, regex) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::ALT, Key::C), i.consume_key(egui::Modifiers::ALT, Key::R)));
                        find.options.match_case ^= case;
                        find.options.regex ^= regex;
                    }
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut find.query)
                            .id(field_id)
                            .hint_text(if find.options.regex { tr("Find (regular expression)") } else { tr("Find in history") })
                            .desired_width(w - 300.0),
                    );
                    if find.focus {
                        field.request_focus();
                        find.focus = false;
                    }
                    if field.lost_focus() {
                        if ui.input(|i| i.key_pressed(Key::Enter)) {
                            step = if ui.input(|i| i.modifiers.shift) { 1 } else { -1 };
                            field.request_focus();
                        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                            close_find = true;
                        }
                    }
                    let option = |ui: &mut egui::Ui, on: &mut bool, label: &str, tip: &str| {
                        let text = RichText::new(label).size(12.0).family(super::theme::bold());
                        if ui.add(egui::Button::new(text).selected(*on).min_size(vec2(24.0, 22.0))).on_hover_text(tip).clicked() {
                            *on = !*on;
                            field.request_focus();
                        }
                    };
                    option(ui, &mut find.options.match_case, tr("Aa"), tr("Match case (Alt+C)"));
                    option(ui, &mut find.options.regex, ".*", tr("Regular expression (Alt+R)"));
                    let (count, color) = if let Some(e) = &find.error {
                        (e.clone(), super::theme::ERROR)
                    } else if find.query.is_empty() {
                        (String::new(), super::theme::TEXT_DIM)
                    } else if find.matches.is_empty() {
                        (tr("No matches").into(), super::theme::TEXT_DIM)
                    } else {
                        let more = if find.matches.len() >= term_find::MAX_MATCHES { "+" } else { "" };
                        (crate::trf!("{va} of {vb}{more}", va = find.current + 1, vb = find.matches.len(), more = more), super::theme::TEXT_DIM)
                    };
                    let label = ui.add_sized(vec2(96.0, 20.0), egui::Label::new(RichText::new(count).size(12.0).color(color)).truncate());
                    if let Some(e) = &find.error {
                        label.on_hover_text(e);
                    }
                    if super::icons::button(ui, super::icons::Icon::Up, 24.0, tr("Older match (Enter)")).clicked() {
                        step = -1;
                    }
                    if super::icons::button(ui, super::icons::Icon::Down, 24.0, tr("Newer match (Shift+Enter)")).clicked() {
                        step = 1;
                    }
                    if super::icons::button(ui, super::icons::Icon::Close, 24.0, tr("Close (Esc)")).clicked() {
                        close_find = true;
                    }
                });
            });
        if step != 0 && !find.matches.is_empty() {
            let n = find.matches.len() as i64;
            find.current = (find.current as i64 + step).rem_euclid(n) as usize;
            find.jump = true;
        }
        if find.jump {
            find.jump = false;
            jump_to = find.matches.get(find.current).map(|m| m.from.0);
        }
    }
    if let Some(line) = jump_to {
        if !alt_screen {
            scroll_to_line(view, line, top_line, rows);
        }
        ui.ctx().request_repaint();
    }
    if close_find {
        view.find = None;
        view.want_focus = true;
    }

    // a paste of several lines waiting for its confirmation
    let mut paste_choice = None;
    if let Some(text) = &view.pending_paste {
        let lines: Vec<&str> = text.trim_end_matches(['\r', '\n']).lines().collect();
        let w = 470.0_f32.min(rect.width() - 40.0).max(260.0);
        let t = super::anim::appear(ui.ctx(), id.with("paste-card"), 0, super::anim::PANEL);
        let r = Rect::from_center_size(rect.center() + vec2(0.0, (1.0 - t) * 10.0), vec2(w, 190.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)));
        if t < 1.0 {
            child.multiply_opacity(0.25 + 0.75 * t);
        }
        egui::Frame::new()
            .fill(super::theme::PANEL)
            .stroke(egui::Stroke::new(1.0_f32, super::theme::WARN.linear_multiply(0.55)))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(18))
            .show(&mut child, |ui| {
                ui.set_width(w - 36.0);
                ui.label(RichText::new(crate::trf!("Paste {va} lines?", va = lines.len())).family(super::theme::bold()).size(16.0));
                ui.label(RichText::new(tr("The shell runs each line as a command as soon as it arrives.")).size(13.0).color(super::theme::TEXT_DIM));
                ui.add_space(6.0);
                for line in lines.iter().take(3) {
                    let shown: String = line.chars().take(64).collect();
                    ui.label(RichText::new(shown).monospace().size(12.5));
                }
                if lines.len() > 3 {
                    ui.label(RichText::new(crate::trf!("… and {va} more", va = lines.len() - 3)).size(12.5).color(super::theme::TEXT_DIM));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if super::widgets::primary(ui, tr("Paste (Enter)")).clicked() {
                        paste_choice = Some(true);
                    }
                    if super::widgets::secondary(ui, tr("Cancel (Esc)")).clicked() {
                        paste_choice = Some(false);
                    }
                });
            });
    }
    match paste_choice {
        Some(true) => {
            if let Some(text) = view.pending_paste.take() {
                out.extend(paste_bytes(&text, bracketed_now));
            }
        }
        Some(false) => view.pending_paste = None,
        None => {}
    }

    // context menu (with a program that has the mouse: Shift+right click)
    if own_mouse {
        resp.context_menu(|ui| {
            if ui.button(tr("Find…")).clicked() {
                let state = handle.state.locked();
                open_find(view, state.parser.screen());
                ui.close();
            }
            if ui.button(tr("Select all")).clicked() {
                let state = handle.state.locked();
                select_all(view, state.parser.screen());
                if settings.copy_on_select {
                    copy_selection(ui, view, state.parser.screen());
                }
                ui.close();
            }
            if ui.button(tr("Copy")).clicked() {
                let state = handle.state.locked();
                copy_selection(ui, view, state.parser.screen());
                ui.close();
            }
            if ui.button(tr("Paste")).clicked() {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(text) = cb.get_text() {
                        let bracketed = handle.state.locked().parser.screen().bracketed_paste();
                        if paste_needs_confirmation(&text, bracketed, settings) {
                            view.pending_paste = Some(text);
                        } else {
                            out.extend(paste_bytes(&text, bracketed));
                        }
                    }
                }
                ui.close();
            }
            if ui.button(tr("Snippets…")).on_hover_text("Ctrl+Shift+S").clicked() {
                action = TermAction::OpenSnippets;
                ui.close();
            }
            if view.can_upload && ui.button(tr("Upload files…")).on_hover_text(tr("Or drop files onto the terminal")).clicked() {
                action = TermAction::UploadFiles;
                ui.close();
            }
            if settings.feature_broadcast {
                ui.separator();
                let label = if view.broadcast { tr("Stop broadcasting in this tab") } else { tr("Broadcast input from this tab") };
                if ui.button(label).on_hover_text("Ctrl+Shift+B").clicked() {
                    view.broadcast = !view.broadcast;
                    ui.close();
                }
                if ui.button(tr("Broadcast input in all tabs")).clicked() {
                    action = TermAction::BroadcastAll;
                    ui.close();
                }
                if view.broadcast_peers > 0 && ui.button(tr("Stop broadcasting everywhere")).clicked() {
                    action = TermAction::BroadcastOff;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr("Clear terminal")).on_hover_text("Ctrl+Shift+K").clicked() {
                clear_terminal(&mut handle.state.locked().parser, view);
                ui.close();
            }
            if ui.button(tr("Clear scrollback")).clicked() {
                // only the history; the screen and the program's modes stay
                handle.state.locked().parser.process(b"\x1b[3J");
                view.scroll = 0;
                clear_selection(view);
                ui.close();
            }
            if ui
                .button(tr("Reset terminal"))
                .on_hover_text(tr("Leaves what a full-screen program left switched on (its own screen, mouse mode), so the history scrolls again"))
                .clicked()
            {
                handle.state.locked().parser.process(LEAVE_PROGRAM_MODES);
                view.scroll = 0;
                clear_selection(view);
                ui.close();
            }
            if settings.feature_share && !handle.state.locked().fixed_size && ui.button(tr("Share this session…")).clicked() {
                action = TermAction::Share;
                ui.close();
            }
            if settings.feature_assistant
                && ui
                .button(tr("Explain what is on screen (AI)"))
                .on_hover_text(tr("Sends the text the terminal shows to the AI assistant and asks what it means and what to do"))
                .clicked()
            {
                let text = crate::ai::screen_context(handle.state.locked().parser.screen());
                action = TermAction::Explain(text);
                ui.close();
            }
            if settings.feature_split || view.panes > 1 {
                ui.separator();
                let room = view.panes < crate::app::MAX_PANES;
                let hint = if room { "Ctrl+Shift+D" } else { tr("At most six sessions fit side by side.") };
                if ui.add_enabled(room, egui::Button::new(tr("Split: the same again beside it"))).on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                    action = TermAction::SplitRight;
                    ui.close();
                }
                if ui.add_enabled(room, egui::Button::new(tr("Split: another host or tab beside it…"))).on_disabled_hover_text(hint).clicked() {
                    action = TermAction::SplitWith;
                    ui.close();
                }
                if view.panes > 1 && ui.button(tr("Take out of the split view")).clicked() {
                    action = TermAction::CloseSplit;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr("Reconnect")).clicked() {
                action = TermAction::Reconnect;
                ui.close();
            }
            if ui.button(tr("Close")).clicked() {
                action = TermAction::Close;
                ui.close();
            }
        });
    }

    // typed, and nothing comes back: the line is slow or stuck. A note says so, so the window
    // is not mistaken for frozen, and what keeps a running update safe.
    if status == TermStatus::Connected && settings.line_hint {
        if let Some(t) = view.input_at {
            let since_input = now_t - t;
            // any output that came after the typing is the answer, however fast it was
            let answered = view.input_mark.is_none_or(|mark| handle.state.locked().last_output > mark);
            if answered {
                view.input_at = None;
                view.input_mark = None;
            } else {
                if let Some(n) = slow_line_lines(since_input, settings.feature_tmux) {
                    let lines = n;
                    let w = 330.0_f32.min(rect.width() - 24.0);
                    let r = Rect::from_min_size(pos2(rect.right() - w - 14.0, rect.top() + 12.0), vec2(w, 14.0 + 17.0 * lines as f32));
                    painter.rect_filled(r, 8.0, crate::ui::theme::INSET);
                    painter.rect_stroke(r, 8.0, egui::Stroke::new(1.0, crate::ui::theme::WARN.gamma_multiply(0.7)), egui::StrokeKind::Inside);
                    painter.text(pos2(r.left() + 10.0, r.top() + 15.0), Align2::LEFT_CENTER, format!("{} {} s", tr("No answer from the host for"), since_input as i64), FontId::proportional(13.0), crate::ui::theme::WARN);
                    if lines == 2 {
                        painter.text(pos2(r.left() + 10.0, r.top() + 32.0), Align2::LEFT_CENTER, tr("A bad line. tmux (host menu) keeps a running update safe."), FontId::proportional(12.0), crate::ui::theme::TEXT_DIM);
                    }
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
    }

    // typing brings the view back to the prompt and ends a selection;
    // mouse reports to a program do neither
    if !out.is_empty() {
        view.scroll = 0;
        clear_selection(view);
        // only typed text counts: the host echoes it at once, so silence is a sign of a bad line.
        // Arrow keys, shortcuts, a lone Enter (a command may take its time), full-screen programs and
        // password prompts must not raise the alarm
        if status == TermStatus::Connected && settings.line_hint && !alt_screen && typed_text(&out) {
            // an answer still unseen from an earlier key keeps its older time
            if view.input_at.is_none_or(|old| now_t - old > 900.0) {
                view.input_at = Some(now_t);
                view.input_mark = Some(handle.state.locked().last_output);
            }
        }
        // the app passes it on to the other tabs that broadcast
        if view.broadcast && status == TermStatus::Connected {
            view.broadcast_out.extend_from_slice(&out);
        }
    }
    mouse_out.extend(out);
    if !mouse_out.is_empty() && status == TermStatus::Connected {
        handle.send(mouse_out);
    }
    action
}

#[cfg(test)]
mod line_hint_tests {
    #[test]
    fn the_note_comes_late_and_only_without_an_answer() {
        assert_eq!(super::slow_line_lines(2.0, true), None);
        assert_eq!(super::slow_line_lines(6.0, true), Some(1));
        assert_eq!(super::slow_line_lines(13.0, true), Some(2));
        assert_eq!(super::slow_line_lines(13.0, false), Some(1));
        assert_eq!(super::slow_line_lines(901.0, true), None);
    }

    #[test]
    fn only_typed_text_starts_the_slow_line_timer() {
        assert!(super::typed_text(b"ls -la"));
        assert!(super::typed_text("ä".as_bytes()));
        // keys that need not be echoed: arrows, a lone Enter, control keys, a paste start
        assert!(!super::typed_text(b"\x1b[A"));
        assert!(!super::typed_text(b"\r"));
        assert!(!super::typed_text(b"\x03"));
        assert!(!super::typed_text(b"\x1b[200~pasted"));
        assert!(!super::typed_text(b""));
    }
}

#[cfg(test)]
mod reconnect_card_tests {
    #[test]
    fn says_why_and_when() {
        assert_eq!(super::reconnect_line("It broke.", 4.2, 1), "It broke.\nReconnecting in 5 seconds…");
        assert_eq!(super::reconnect_line("It broke.", 0.4, 3), "It broke.\nReconnecting in 1 second… (attempt 3)");
        assert_eq!(super::reconnect_line("It broke.", 0.0, 2), "It broke.\nReconnecting now… (attempt 2)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_stage_follows_the_messages() {
        assert_eq!(connect_stage("Connecting to 10.0.0.5:22…"), 0);
        assert_eq!(connect_stage("Securing connection to App node 1…"), 1);
        assert_eq!(connect_stage("Joining the shared session…"), 1);
        assert_eq!(connect_stage("Opening the shell…"), 2);
    }

    #[test]
    fn the_shell_says_which_folder_it_is_in() {
        let dir = |out: &str| {
            let mut p = vt100::Parser::new(5, 40, 0);
            p.process(out.as_bytes());
            shell_dir(p.screen())
        };
        // OSC 7, percent-encoded, with BEL or ST at the end
        assert_eq!(dir("\x1b]7;file://box/home/ana/My%20Files\x07").as_deref(), Some("/home/ana/My Files"));
        assert_eq!(dir("\x1b]7;file:///srv\x1b\\").as_deref(), Some("/srv"));
        // the window title Debian, Ubuntu and Fedora set
        assert_eq!(dir("\x1b]0;ana@box: ~/www\x07").as_deref(), Some("~/www"));
        assert_eq!(dir("\x1b]2;root@nas:/mnt/tank\x07").as_deref(), Some("/mnt/tank"));
        // titles that say nothing about a folder
        assert_eq!(dir("\x1b]0;vim notes.txt\x07"), None);
        assert_eq!(dir("\x1b]0;htop: ana@box\x07"), None);
        assert_eq!(dir(""), None);
        // OSC 7 wins over the title
        assert_eq!(dir("\x1b]0;ana@box: ~\x07\x1b]7;file://box/tmp\x07").as_deref(), Some("/tmp"));
    }

    #[test]
    fn dropped_paths_become_shell_words() {
        use std::path::PathBuf;
        let p = |s: &[&str]| s.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(quote_paths(&p(&["/home/ana/notes.txt"]), false), "/home/ana/notes.txt ");
        assert_eq!(quote_paths(&p(&["/tmp/My File.txt", "/tmp/it's"]), false), "'/tmp/My File.txt' '/tmp/it'\\''s' ");
        assert_eq!(quote_paths(&p(&[r"C:\Users\Ana\My File.txt"]), true), "\"C:\\Users\\Ana\\My File.txt\" ");
        assert_eq!(quote_paths(&p(&[r"C:\temp\a.txt"]), true), "C:\\temp\\a.txt ");
    }

    /// A 10 × 40 terminal with lines "line 1" to "line 100"; "line n" has
    /// line number n - 1 and the bottom screen row is empty.
    fn hundred_lines(scrollback: usize) -> vt100::Parser {
        let mut p = vt100::Parser::new(10, 40, scrollback);
        for n in 1..=100 {
            p.process(format!("line {n}\r\n").as_bytes());
        }
        p
    }

    fn lines(from: u32, to: u32) -> String {
        (from..=to).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn selection_reaches_into_scrollback() {
        let p = hundred_lines(1000);
        let s = p.screen();
        assert_eq!(s.first_line(), 0);
        assert_eq!(s.top_line(), 91);
        assert_eq!(selection_text(s, (4, 0), (94, 40)).unwrap(), lines(5, 95));
        // dragged upwards: same text
        assert_eq!(selection_text(s, (94, 40), (4, 0)).unwrap(), lines(5, 95));
        // part of one line, and an empty selection
        assert_eq!(selection_text(s, (9, 2), (9, 6)).unwrap(), "ne 1");
        assert_eq!(selection_text(s, (9, 2), (9, 2)), None);
    }

    #[test]
    fn line_numbers_stay_with_the_text() {
        let mut p = hundred_lines(1000);
        assert_eq!(p.screen().contents_between_lines(49, 0, 49, 40), "line 50");
        for n in 101..=120 {
            p.process(format!("line {n}\r\n").as_bytes());
        }
        assert_eq!(p.screen().contents_between_lines(49, 0, 49, 40), "line 50");
        assert_eq!(p.screen().top_line(), 111);
    }

    #[test]
    fn scrolled_view_maps_rows_to_lines() {
        let mut p = hundred_lines(1000);
        p.set_scrollback(30);
        let s = p.screen();
        assert_eq!(s.top_line(), 61);
        assert_eq!(s.contents_between(0, 0, 0, 40), "line 62");
        assert_eq!(s.contents_between_lines(s.top_line(), 0, s.top_line(), 40), "line 62");
    }

    #[test]
    fn select_all_takes_the_whole_history() {
        let p = hundred_lines(1000);
        let mut view = TermView::default();
        select_all(&mut view, p.screen());
        assert_eq!(view.sel_anchor, Some((0, 0)));
        // the empty bottom row is left out
        assert_eq!(view.sel_end, Some((99, 40)));
        let text = selection_text(p.screen(), view.sel_anchor.unwrap(), view.sel_end.unwrap()).unwrap();
        assert_eq!(text, lines(1, 100));
    }

    #[test]
    fn dropped_lines_are_left_out() {
        // 20 lines of scrollback: "line 1" to "line 71" are gone
        let p = hundred_lines(20);
        let s = p.screen();
        assert_eq!(s.first_line(), 71);
        assert_eq!(selection_text(s, (3, 5), (75, 40)).unwrap(), lines(72, 76));
        assert_eq!(selection_text(s, (0, 0), (10, 5)).unwrap(), "");
        assert_eq!(selection_text(s, (500, 0), (600, 5)).unwrap(), "");
    }

    #[test]
    fn wrapped_rows_join_in_the_scrollback() {
        let mut p = vt100::Parser::new(5, 10, 100);
        p.process(b"abcdefghijKLMNO\r\n");
        for n in 0..10 {
            p.process(format!("{n}\r\n").as_bytes());
        }
        let s = p.screen();
        assert!(s.top_line() > 1, "the wrapped line has scrolled away");
        assert_eq!(s.contents_between_lines(0, 0, 2, 1), "abcdefghijKLMNO\n0");
    }

    #[test]
    fn alternate_screen_has_its_own_lines() {
        let mut p = hundred_lines(1000);
        p.process(b"\x1b[?1049h\x1b[Hfull screen");
        let s = p.screen();
        assert!(s.alternate_screen());
        assert_eq!((s.first_line(), s.top_line()), (0, 0));
        let mut view = TermView::default();
        select_all(&mut view, s);
        assert!(view.sel_alt);
        let text = selection_text(s, view.sel_anchor.unwrap(), view.sel_end.unwrap()).unwrap();
        assert_eq!(text, "full screen");
    }
}

/// The terminal as a person uses it: egui input events in, the bytes the
/// program receives and the clipboard / browser commands out (no window).
#[cfg(test)]
mod ui_tests {
    use super::*;
    use crate::lock::LockExt;
    use crate::ssh::terminal::{TermInput, TermState};
    use std::sync::{Arc, Mutex};

    struct Harness {
        ctx: egui::Context,
        handle: TermHandle,
        rx: tokio::sync::mpsc::UnboundedReceiver<TermInput>,
        view: TermView,
        settings: Settings,
        commands: Vec<egui::OutputCommand>,
        cell: (f32, f32),
    }

    impl Harness {
        fn new(output: &str) -> Self {
            let mut state = TermState::new(24, 80, 1000, None);
            state.status = TermStatus::Connected;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let handle = TermHandle { state: Arc::new(Mutex::new(state)), input: tx };
            let ctx = egui::Context::default();
            super::super::theme::install_fonts(&ctx, crate::settings::TERMINAL_FONTS[0]);
            let settings = Settings::default();
            let font = FontId::monospace(settings.font_size);
            let mut h = Harness {
                ctx,
                handle,
                rx,
                view: TermView { want_focus: true, ..Default::default() },
                settings,
                commands: Vec::new(),
                cell: (0.0, 0.0),
            };
            // two frames: the size is settled and the terminal has the focus
            h.frame(vec![]);
            h.frame(vec![]);
            h.cell = h.ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
            h.handle.state.locked().feed(output.as_bytes());
            h.frame(vec![]);
            h.sent();
            h.commands.clear();
            h
        }

        fn frame_with(&mut self, modifiers: egui::Modifiers, events: Vec<egui::Event>) {
            // the keys held come as an event and stay until the next one
            let mut all = vec![egui::Event::ModifiersChanged(modifiers)];
            all.extend(events);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                events: all,
                ..Default::default()
            };
            let scheme = crate::settings::scheme(&self.settings.color_scheme);
            let mut out = self.ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                    show(ui, &self.handle, &mut self.view, &self.settings, scheme, BackspaceMode::Del);
                });
            });
            // nothing draws the frame here
            out.textures_delta.clear();
            self.commands.extend(out.platform_output.commands);
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_with(egui::Modifiers::NONE, events);
        }

        /// The middle of the cell at `col`, `row`.
        fn at(&self, col: u16, row: u16) -> egui::Pos2 {
            pos2(12.0 + (col as f32 + 0.5) * self.cell.0, 6.0 + (row as f32 + 0.5) * self.cell.1)
        }

        fn click(&mut self, modifiers: egui::Modifiers, col: u16, row: u16) {
            let pos = self.at(col, row);
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
            self.frame_with(modifiers, vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame_with(modifiers, vec![button(false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: egui::Modifiers) {
            let ev = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
            self.frame_with(modifiers, vec![ev(true), ev(false)]);
        }

        /// What the program received since the last call.
        fn sent(&mut self) -> String {
            let mut out = Vec::new();
            while let Ok(m) = self.rx.try_recv() {
                if let TermInput::Data(d) = m {
                    out.extend(d);
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        }

        fn copied(&self) -> Option<String> {
            self.commands.iter().rev().find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
        }
    }

    // press/release reporting with the SGR encoding, as htop and vim use it
    const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1006h";

    #[test]
    fn a_fast_answer_ends_the_wait_for_the_host() {
        let mut h = Harness::new("$ ");
        h.frame(vec![egui::Event::Text("l".into())]);
        assert!(h.view.input_at.is_some(), "typed text starts the wait");
        // the host echoes it a moment later, as fast as a local network does
        h.handle.state.locked().feed(b"l");
        h.frame(vec![]);
        assert!(h.view.input_at.is_none(), "any answer ends it, however fast");
    }

    #[test]
    fn keys_without_an_echo_start_no_wait() {
        let mut h = Harness::new("$ ");
        h.frame(vec![egui::Event::Key { key: Key::ArrowUp, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        h.frame(vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert!(h.view.input_at.is_none());
    }

    #[test]
    fn clicks_go_to_a_program_that_wants_the_mouse() {
        let mut h = Harness::new(MOUSE_ON);
        h.click(egui::Modifiers::NONE, 4, 2);
        assert_eq!(h.sent(), "\x1b[<0;5;3M\x1b[<0;5;3m");
    }

    #[test]
    fn shift_keeps_the_mouse_with_the_terminal() {
        let mut h = Harness::new(MOUSE_ON);
        h.click(egui::Modifiers::SHIFT, 4, 2);
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn the_wheel_goes_to_the_program() {
        // a full-screen program (alternate screen) with the mouse on
        let mut h = Harness::new(&format!("\x1b[?1049h{MOUSE_ON}"));
        let pos = h.at(1, 1);
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 2.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE };
        h.frame(vec![egui::Event::PointerMoved(pos), wheel]);
        assert_eq!(h.sent(), "\x1b[<64;2;2M\x1b[<64;2;2M");
    }

    #[test]
    fn without_mouse_mode_a_click_sends_nothing() {
        let mut h = Harness::new("hello\r\n");
        h.click(egui::Modifiers::NONE, 2, 0);
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn ctrl_a_selects_and_ctrl_c_copies_everything() {
        let mut lines = String::new();
        for n in 1..=60 {
            lines.push_str(&format!("line {n}\r\n"));
        }
        let mut h = Harness::new(&lines);
        h.settings.ctrl_a_selects_all = true;
        h.key(Key::A, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "", "Ctrl+A stays in the terminal");
        h.frame(vec![egui::Event::Copy]);
        assert_eq!(h.sent(), "", "with a selection Ctrl+C copies instead of interrupting");
        let expected: Vec<String> = (1..=60).map(|n| format!("line {n}")).collect();
        assert_eq!(h.copied().as_deref(), Some(expected.join("\n").as_str()));
        // nothing selected any more: now Ctrl+C interrupts
        h.frame(vec![egui::Event::Copy]);
        assert_eq!(h.sent(), "\x03");
    }

    #[test]
    fn ctrl_a_reaches_the_shell_when_switched_off() {
        let mut h = Harness::new("$ ");
        h.settings.ctrl_a_selects_all = false;
        h.key(Key::A, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x01");
        h.key(Key::A, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        assert_eq!(h.sent(), "", "Ctrl+Shift+A always selects");
        assert!(h.view.sel_anchor.is_some());
    }

    #[test]
    fn ctrl_arrows_jump_words_at_the_prompt() {
        let mut h = Harness::new("$ echo one two");
        h.key(Key::ArrowLeft, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1bb");
        h.key(Key::ArrowRight, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1bf");
        // Alt does the same
        h.key(Key::ArrowLeft, egui::Modifiers::ALT);
        assert_eq!(h.sent(), "\x1bb");
        h.key(Key::ArrowRight, egui::Modifiers::ALT);
        assert_eq!(h.sent(), "\x1bf");
        // with Shift it stays the xterm sequence
        h.key(Key::ArrowLeft, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        assert_eq!(h.sent(), "\x1b[1;6D");
        // plain arrows are unchanged
        h.key(Key::ArrowLeft, egui::Modifiers::NONE);
        assert_eq!(h.sent(), "\x1b[D");
    }

    #[test]
    fn the_cursor_glides_after_a_word_jump() {
        let mut h = Harness::new("$ echo one two");
        h.key(Key::ArrowLeft, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1bb");
        assert!(h.view.glide.is_none(), "it waits for the shell to move the cursor");
        // the shell puts the cursor back on "two"
        h.handle.state.locked().feed(b"\x1b[3D");
        h.frame(vec![]);
        assert_eq!(h.view.glide.map(|g| g.0), Some((0, 14)), "from where it stood");
        assert!(h.view.glide_armed.is_none());
    }

    #[test]
    fn typing_and_switched_off_animations_do_not_glide() {
        let mut h = Harness::new("$ ");
        h.frame(vec![egui::Event::Text("abc".into())]);
        h.handle.state.locked().feed(b"abc");
        h.frame(vec![]);
        assert!(h.view.glide.is_none(), "the echo of typed text");
        h.settings.animations = false;
        h.key(Key::ArrowLeft, egui::Modifiers::CTRL);
        h.handle.state.locked().feed(b"\x1b[3D");
        h.frame(vec![]);
        assert!(h.view.glide.is_none());
    }

    #[test]
    fn ctrl_backspace_and_delete_remove_words_at_the_prompt() {
        let mut h = Harness::new("$ echo one two");
        h.key(Key::Backspace, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x17");
        h.key(Key::Delete, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1bd");
        // without Ctrl a single character
        h.key(Key::Backspace, egui::Modifiers::NONE);
        assert_eq!(h.sent(), "\x7f");
        // a full-screen program gets the plain keys
        let mut h = Harness::new("\x1b[?1049h");
        h.key(Key::Backspace, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x7f");
        h.key(Key::Delete, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1b[3;5~");
    }

    #[test]
    fn a_broadcasting_tab_hands_on_what_is_typed() {
        let mut h = Harness::new("$ ");
        h.frame(vec![egui::Event::Text("ls".into())]);
        assert!(h.view.broadcast_out.is_empty(), "not broadcasting");
        h.sent();
        h.view.broadcast = true;
        h.frame(vec![egui::Event::Text("uptime".into())]);
        h.key(Key::Enter, egui::Modifiers::NONE);
        assert_eq!(h.sent(), "uptime\r", "its own session gets it as well");
        assert_eq!(String::from_utf8_lossy(&h.view.broadcast_out), "uptime\r");
        h.frame(vec![egui::Event::Paste("df -h".into())]);
        assert!(String::from_utf8_lossy(&h.view.broadcast_out).ends_with("df -h"), "pasting counts as typing");
    }

    #[test]
    fn the_wheel_in_a_program_is_not_broadcast() {
        let mut h = Harness::new("\x1b[?1049h");
        h.view.broadcast = true;
        let pos = h.at(1, 1);
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 2.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE };
        h.frame(vec![egui::Event::PointerMoved(pos), wheel]);
        assert!(h.sent().contains("\x1b[A"), "the program still scrolls");
        assert!(h.view.broadcast_out.is_empty());
    }

    #[test]
    fn ctrl_arrows_stay_xterm_in_programs_and_windows_shells() {
        // a full-screen program (vim, nano, tmux) gets the xterm sequence
        let mut h = Harness::new("\x1b[?1049h");
        h.key(Key::ArrowLeft, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1b[1;5D");
        // so does PowerShell or cmd
        let mut h = Harness::new("PS C:\\> ");
        h.view.windows_shell = true;
        h.key(Key::ArrowRight, egui::Modifiers::CTRL);
        assert_eq!(h.sent(), "\x1b[1;5C");
    }

    #[test]
    fn ctrl_click_opens_a_link() {
        let mut h = Harness::new("docs at https://example.com/help now\r\n");
        // on Windows and Linux the window layer reports Ctrl as both
        h.click(egui::Modifiers::CTRL | egui::Modifiers::COMMAND, 12, 0);
        let opened = h.commands.iter().find_map(|c| match c {
            egui::OutputCommand::OpenUrl(u) => Some(u.url.clone()),
            _ => None,
        });
        assert_eq!(opened.as_deref(), Some("https://example.com/help"));
        assert_eq!(h.sent(), "");
    }

    fn opened(h: &Harness) -> Option<String> {
        h.commands.iter().find_map(|c| match c {
            egui::OutputCommand::OpenUrl(u) => Some(u.url.clone()),
            _ => None,
        })
    }

    #[test]
    fn ctrl_click_opens_a_marked_link() {
        // OSC 8: the text "the manual" links to an address it does not show
        let mut h = Harness::new("read \x1b]8;;https://example.com/manual\x1b\\the manual\x1b]8;;\x1b\\ first\r\n");
        h.click(egui::Modifiers::CTRL | egui::Modifiers::COMMAND, 8, 0);
        assert_eq!(opened(&h).as_deref(), Some("https://example.com/manual"));
    }

    #[test]
    fn a_marked_link_to_a_file_is_not_opened() {
        let mut h = Harness::new("\x1b]8;;file:///C:/Windows/System32/cmd.exe\x1b\\harmless text\x1b]8;;\x1b\\\r\n");
        h.click(egui::Modifiers::CTRL | egui::Modifiers::COMMAND, 3, 0);
        assert_eq!(opened(&h), None);
    }

    #[test]
    fn ctrl_shift_k_clears_and_keeps_the_prompt() {
        let mut lines = String::new();
        for n in 1..=80 {
            lines.push_str(&format!("output {n}\r\n"));
        }
        lines.push_str("\x1b[1;32m$\x1b[0m git sta");
        let mut h = Harness::new(&lines);
        h.key(Key::K, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        let state = h.handle.state.locked();
        let screen = state.parser.screen();
        // the prompt with what was typed is the top row, nothing else is left
        assert_eq!(screen.contents().trim_end(), "$ git sta");
        assert_eq!(screen.cursor_position(), (0, 9));
        assert!(screen.cell(0, 0).unwrap().fgcolor() != vt100::Color::Default, "the prompt keeps its colour");
        assert_eq!(screen.first_line(), screen.top_line(), "no history left");
        drop(state);
        // and nothing went to the program
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn ctrl_shift_k_leaves_a_full_screen_program_alone() {
        let mut lines = String::new();
        for n in 1..=50 {
            lines.push_str(&format!("old {n}\r\n"));
        }
        lines.push_str("\x1b[?1049h\x1b[Hvim screen");
        let mut h = Harness::new(&lines);
        h.key(Key::K, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        let state = h.handle.state.locked();
        assert!(state.parser.screen().contents().starts_with("vim screen"));
        assert_eq!(state.parser.screen().first_line(), state.parser.screen().top_line());
    }

    #[test]
    fn ctrl_shift_f_finds_in_the_history() {
        let mut lines = String::new();
        for n in 1..=80 {
            lines.push_str(&format!("{} {n}\r\n", if n % 20 == 0 { "needle" } else { "hay" }));
        }
        let mut h = Harness::new(&lines);
        h.key(Key::F, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        assert!(h.view.find.is_some());
        h.view.find.as_mut().unwrap().query = "NEEDLE".into();
        h.frame(vec![]);
        h.frame(vec![]);
        let find = h.view.find.as_ref().unwrap();
        assert_eq!(find.matches.len(), 4);
        // the newest match is current; the oldest is far up in the scrollback
        assert_eq!(find.current, 3);
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn the_find_bar_matches_case_and_patterns() {
        let mut h = Harness::new("Error 500
error 404
ok 200
ERROR 503
");
        h.key(Key::F, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        h.view.find.as_mut().unwrap().query = "error".into();
        h.frame(vec![]);
        assert_eq!(h.view.find.as_ref().unwrap().matches.len(), 3);
        // Alt+C in the field: only "error" itself
        h.key(Key::C, egui::Modifiers::ALT);
        h.frame(vec![]);
        let find = h.view.find.as_ref().unwrap();
        assert!(find.options.match_case);
        assert_eq!(find.matches.len(), 1);
        // Alt+R: a pattern for the 5xx codes, any case
        h.key(Key::C, egui::Modifiers::ALT);
        h.key(Key::R, egui::Modifiers::ALT);
        h.view.find.as_mut().unwrap().query = r"error 5\d\d".into();
        h.frame(vec![]);
        let find = h.view.find.as_ref().unwrap();
        assert!(find.options.regex && !find.options.match_case);
        assert_eq!(find.matches.len(), 2);
        // a broken pattern says why
        h.view.find.as_mut().unwrap().query = "5(".into();
        h.frame(vec![]);
        assert_eq!(h.view.find.as_ref().unwrap().error.as_deref(), Some("Invalid pattern"));
        // the keys went to the find bar, not to the program
        assert_eq!(h.sent(), "");
    }

    fn numbered(n: u32) -> String {
        (1..=n).map(|i| format!("line {i}\r\n")).collect()
    }

    fn wheel(h: &mut Harness, unit: egui::MouseWheelUnit, dy: f32) {
        let pos = h.at(5, 5);
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel { unit, delta: vec2(0.0, dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE },
        ]);
    }

    /// Lets egui's smooth scrolling hand out what is left.
    fn settle(h: &mut Harness) {
        let pos = h.at(5, 5);
        for _ in 0..40 {
            h.frame(vec![egui::Event::PointerMoved(pos)]);
        }
    }

    #[test]
    fn small_wheel_steps_add_up() {
        // a touchpad: many small movements, each less than a line per frame
        let mut h = Harness::new(&numbered(200));
        for _ in 0..12 {
            wheel(&mut h, egui::MouseWheelUnit::Point, 4.0);
        }
        settle(&mut h);
        assert!(h.view.scroll >= 2, "scrolled {} lines", h.view.scroll);
    }

    #[test]
    fn history_comes_back_when_a_session_ends_in_a_full_screen_program() {
        // the connection drops while vim (alternate screen, mouse on) runs
        let mut h = Harness::new(&format!("{}\x1b[?1049h{MOUSE_ON}", numbered(200)));
        h.handle.state.locked().status = TermStatus::Closed("connection lost".into());
        h.frame(vec![]);
        wheel(&mut h, egui::MouseWheelUnit::Line, 3.0);
        settle(&mut h);
        assert!(h.view.scroll > 0, "the history can be scrolled again");
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn a_left_over_mouse_mode_does_not_block_scrolling() {
        // a program switched mouse reporting on and ended without switching
        // it off; the normal screen with its history is back
        let mut h = Harness::new(&format!("{}{MOUSE_ON}", numbered(200)));
        wheel(&mut h, egui::MouseWheelUnit::Line, 3.0);
        settle(&mut h);
        assert!(h.view.scroll > 0, "the wheel scrolls the history");
        assert_eq!(h.sent(), "");
    }

    fn paste(h: &mut Harness, text: &str) {
        h.frame(vec![egui::Event::Paste(text.into())]);
    }

    #[test]
    fn several_lines_wait_for_a_confirmation() {
        let mut h = Harness::new("$ ");
        paste(&mut h, "cd /tmp\nrm -rf build\n");
        assert_eq!(h.sent(), "", "nothing runs before the person agrees");
        assert!(h.view.pending_paste.is_some());
        // typing meanwhile does not reach the shell either
        h.frame(vec![egui::Event::Text("x".into())]);
        assert_eq!(h.sent(), "");
        h.key(Key::Enter, egui::Modifiers::NONE);
        assert_eq!(h.sent(), "cd /tmp\rrm -rf build\r");
        assert!(h.view.pending_paste.is_none());
    }

    #[test]
    fn escape_drops_the_paste() {
        let mut h = Harness::new("$ ");
        paste(&mut h, "one\ntwo");
        h.key(Key::Escape, egui::Modifiers::NONE);
        assert!(h.view.pending_paste.is_none());
        assert_eq!(h.sent(), "");
    }

    #[test]
    fn no_question_when_the_shell_waits_for_enter_anyway() {
        // bracketed paste on: the shell takes the lines as one paste
        let mut h = Harness::new("\x1b[?2004h$ ");
        paste(&mut h, "one\ntwo");
        assert_eq!(h.sent(), "\x1b[200~one\rtwo\x1b[201~");
    }

    #[test]
    fn one_line_or_the_warning_off_pastes_at_once() {
        let mut h = Harness::new("$ ");
        paste(&mut h, "ls -la\n");
        assert_eq!(h.sent(), "ls -la\r", "a single line with its Enter");
        h.settings.warn_multiline_paste = false;
        paste(&mut h, "one\ntwo");
        assert_eq!(h.sent(), "one\rtwo");
    }

    /// How long one frame of a full, busy screen takes (layout, drawing and
    /// tessellation, without the GPU). Not a pass/fail test:
    /// cargo test --release drawing_time -- --ignored --nocapture
    #[test]
    #[ignore = "a measurement; run it in a release build"]
    fn drawing_time() {
        // htop-like: text in every cell, the colour changing every few cells
        let screen = |seed: usize| -> String {
            let mut s = String::from("\x1b[H");
            for row in 0..70 {
                for col in 0..240 {
                    if col % 4 == 0 {
                        s.push_str(&format!("\x1b[3{}m", (row + col / 4 + seed) % 8));
                    }
                    s.push((b'a' + ((row * 7 + col + seed) % 26) as u8) as char);
                }
                s.push_str("\r\n");
            }
            s
        };
        let mut h = Harness::new("");
        let (w, hgt) = (1920.0, 1080.0);
        let frame = |h: &mut Harness| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, hgt))), ..Default::default() };
            let scheme = crate::settings::scheme(&h.settings.color_scheme);
            let mut out = h.ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                    show(ui, &h.handle, &mut h.view, &h.settings, scheme, BackspaceMode::Del);
                });
            });
            out.textures_delta.clear();
            h.ctx.tessellate(out.shapes, out.pixels_per_point).len()
        };
        frame(&mut h);
        let (rows, cols) = h.handle.state.locked().parser.screen().size();
        // the screen changes completely every frame (the worst case)
        let n = 60;
        let start = std::time::Instant::now();
        for i in 0..n {
            h.handle.state.locked().feed(screen(i).as_bytes());
            frame(&mut h);
        }
        let changing = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
        // the same screen again (the usual case between updates)
        let start = std::time::Instant::now();
        for _ in 0..n {
            frame(&mut h);
        }
        let still = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
        println!("{cols}x{rows} cells: {changing:.2} ms per frame when everything changes, {still:.2} ms when nothing does");
    }
}

/// Resizing keeps the text (vt100's `resize_reflow`).
#[cfg(test)]
mod resize_tests {
    fn visible(p: &vt100::Parser) -> Vec<String> {
        let (_, cols) = p.screen().size();
        p.screen().rows(0, cols).collect()
    }

    #[test]
    fn narrow_then_wide_brings_a_long_line_back() {
        let long = "0123456789abcdefghijklmnopqrstuvwxyzAB";
        let mut p = vt100::Parser::new(6, 40, 100);
        p.process(format!("{long}\r\n$ ").as_bytes());
        p.set_size(6, 10);
        assert_eq!(&visible(&p)[..5], ["0123456789", "abcdefghij", "klmnopqrst", "uvwxyzAB", "$ "]);
        assert_eq!(p.screen().cursor_position(), (4, 2));
        p.set_size(6, 40);
        assert_eq!(&visible(&p)[..2], [long, "$ "]);
        assert_eq!(p.screen().cursor_position(), (1, 2));
    }

    #[test]
    fn a_lower_window_keeps_the_newest_lines() {
        let mut p = vt100::Parser::new(10, 30, 100);
        for n in 1..=8 {
            p.process(format!("line {n}\r\n").as_bytes());
        }
        p.process(b"$ ");
        p.set_size(4, 30);
        assert_eq!(visible(&p), ["line 6", "line 7", "line 8", "$ "]);
        // the rest went into the scrollback
        let s = p.screen();
        assert_eq!(s.contents_between_lines(s.first_line(), 0, s.first_line(), 30), "line 1");
        // typing goes on behind the prompt
        p.process(b"ls");
        assert_eq!(visible(&p)[3], "$ ls");
    }

    #[test]
    fn the_cursor_stays_in_its_text_when_the_prompt_wraps() {
        let mut p = vt100::Parser::new(5, 30, 100);
        p.process(b"me@host:~/src$ echo hello");
        p.set_size(5, 10);
        assert_eq!(&visible(&p)[..3], ["me@host:~/", "src$ echo ", "hello"]);
        assert_eq!(p.screen().cursor_position(), (2, 5));
        p.process(b"X");
        assert_eq!(visible(&p)[2], "helloX");
    }

    #[test]
    fn wide_characters_survive_odd_widths() {
        let text = "日本語のテキスト";
        let mut p = vt100::Parser::new(4, 20, 100);
        p.process(format!("{text}\r\n").as_bytes());
        p.set_size(4, 7);
        p.set_size(4, 20);
        assert_eq!(visible(&p)[0], text);
    }

    #[test]
    fn the_normal_screen_is_rewrapped_behind_a_full_screen_program() {
        let long = "0123456789abcdefghijklmnopqrstuvwxyzAB";
        let mut p = vt100::Parser::new(6, 40, 100);
        p.process(format!("{long}\r\n$ ").as_bytes());
        p.process(b"\x1b[?1049hfull screen");
        p.set_size(6, 10);
        p.set_size(6, 40);
        p.process(b"\x1b[?1049l");
        assert_eq!(visible(&p)[0], long);
    }

    #[test]
    fn a_full_history_stays_within_its_limit() {
        let mut p = vt100::Parser::new(5, 20, 10);
        for n in 1..=40 {
            p.process(format!("a long line number {n} that wraps\r\n").as_bytes());
        }
        p.set_size(5, 8);
        p.set_size(3, 30);
        let s = p.screen();
        assert!(s.last_line() - s.first_line() < 10 + 3, "scrollback limit kept");
    }
}

/// OSC 8 hyperlinks in vt100.
#[cfg(test)]
mod link_tests {
    #[test]
    fn cells_carry_their_link() {
        let mut p = vt100::Parser::new(3, 40, 10);
        // a colour reset inside the link does not end it; a ';' in the
        // address survives the parser splitting the sequence
        p.process(b"\x1b]8;id=1;https://example.com/a;b\x07x\x1b[0my\x1b]8;;\x07z");
        let s = p.screen();
        let id = s.cell(0, 0).unwrap().link();
        assert_ne!(id, 0);
        assert_eq!(s.cell(0, 1).unwrap().link(), id);
        assert_eq!(s.cell(0, 2).unwrap().link(), 0, "the link ended");
        assert_eq!(s.link_uri(id), Some("https://example.com/a;b"));
        assert_eq!(s.link_uri(0), None);
    }

    #[test]
    fn the_same_address_gets_the_same_number() {
        let mut p = vt100::Parser::new(3, 40, 10);
        p.process(b"\x1b]8;;https://a.example\x07one\x1b]8;;\x07 \x1b]8;;https://a.example\x07two\x1b]8;;\x07");
        let s = p.screen();
        assert_eq!(s.cell(0, 0).unwrap().link(), s.cell(0, 4).unwrap().link());
    }

    #[test]
    fn a_cell_does_not_grow() {
        // the link number fills padding the cell already had
        assert_eq!(std::mem::size_of::<vt100::Cell>(), 36);
    }
}
