//! Mouse reports for programs that ask for mouse events (htop, vim with
//! `set mouse=a`, tmux with mouse mode, mc ...), in the encodings xterm
//! defines: the original bytes, UTF-8 and SGR.

use vt100::MouseProtocolEncoding;

pub const LEFT: u8 = 0;
pub const MIDDLE: u8 = 1;
pub const RIGHT: u8 = 2;
/// Motion without a button held.
pub const NO_BUTTON: u8 = 3;
pub const WHEEL_UP: u8 = 64;
pub const WHEEL_DOWN: u8 = 65;

/// The button number for an egui pointer button, if programs know it.
pub fn button_code(button: egui::PointerButton) -> Option<u8> {
    match button {
        egui::PointerButton::Primary => Some(LEFT),
        egui::PointerButton::Middle => Some(MIDDLE),
        egui::PointerButton::Secondary => Some(RIGHT),
        _ => None,
    }
}

/// What happened, for one report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseEvent {
    Press(u8),
    Release(u8),
    /// The pointer moved to another cell, with this button held (or
    /// `NO_BUTTON`).
    Motion(u8),
}

/// The bytes that tell the program about `event` at `col`, `row` (both
/// counted from 0). Alt and Ctrl are passed on; Shift is not, because
/// Shift+mouse stays with the terminal (selecting text).
pub fn report(encoding: MouseProtocolEncoding, event: MouseEvent, mods: egui::Modifiers, col: u16, row: u16) -> Vec<u8> {
    let modifiers = 8 * u8::from(mods.alt) + 16 * u8::from(mods.ctrl);
    let (button, release) = match event {
        MouseEvent::Press(b) => (b, false),
        MouseEvent::Release(b) => (b, true),
        MouseEvent::Motion(b) => (b + 32, false),
    };
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    match encoding {
        MouseProtocolEncoding::Sgr => {
            let code = button + modifiers;
            format!("\x1b[<{code};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
        }
        MouseProtocolEncoding::Default | MouseProtocolEncoding::Utf8 => {
            // these encodings cannot say which button went up
            let code = if release { NO_BUTTON } else { button } + modifiers;
            let mut out = vec![0x1b, b'[', b'M', 32 + code];
            for v in [x, y] {
                let v = 32 + v;
                if encoding == MouseProtocolEncoding::Utf8 && v >= 128 {
                    let c = char::from_u32(v.min(0x7ff)).unwrap_or(' ');
                    let mut buf = [0; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                } else {
                    // one byte: positions past column 223 stay at the edge
                    out.push(v.min(255) as u8);
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    #[test]
    fn sgr_reports() {
        let r = |e, m, c, row| String::from_utf8(report(MouseProtocolEncoding::Sgr, e, m, c, row)).unwrap();
        assert_eq!(r(MouseEvent::Press(LEFT), NONE, 0, 0), "\x1b[<0;1;1M");
        assert_eq!(r(MouseEvent::Release(RIGHT), NONE, 9, 4), "\x1b[<2;10;5m");
        assert_eq!(r(MouseEvent::Motion(LEFT), NONE, 300, 2), "\x1b[<32;301;3M");
        assert_eq!(r(MouseEvent::Press(WHEEL_UP), egui::Modifiers::CTRL, 1, 1), "\x1b[<80;2;2M");
    }

    #[test]
    fn original_byte_reports() {
        let r = |e, c, row| report(MouseProtocolEncoding::Default, e, NONE, c, row);
        assert_eq!(r(MouseEvent::Press(LEFT), 0, 0), b"\x1b[M\x20\x21\x21");
        // a release does not say which button
        assert_eq!(r(MouseEvent::Release(LEFT), 2, 3), b"\x1b[M\x23\x23\x24");
        // far right: the column stays at the largest one byte can hold
        assert_eq!(r(MouseEvent::Press(LEFT), 400, 0)[4], 255);
    }

    #[test]
    fn utf8_reports_wide_positions() {
        let r = report(MouseProtocolEncoding::Utf8, MouseEvent::Press(LEFT), NONE, 199, 0);
        // column 200: 32 + 200 = 232 as a two-byte UTF-8 character
        assert_eq!(&r[4..6], "\u{e8}".as_bytes());
        assert_eq!(r[6], 33);
    }
}
