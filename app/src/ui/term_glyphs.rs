//! Box-drawing lines, block elements and braille dots drawn as shapes
//! instead of font glyphs, so borders join seamlessly from cell to cell and
//! graphs (btop, htop) look right whatever the font has.

use egui::epaint::{QuadraticBezierShape, Shape};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Stroke};

/// Line weight of one arm: none, light, heavy or double.
#[derive(Clone, Copy, PartialEq, Eq)]
enum W {
    N,
    L,
    H,
    D,
}

use W::{D, H, L, N};

/// Arms (left, right, up, down) of U+2500..U+257F, or None for the
/// characters drawn another way (dashes, arcs, diagonals).
fn arms(c: u32) -> Option<[W; 4]> {
    Some(match c {
        0x2500 => [L, L, N, N],
        0x2501 => [H, H, N, N],
        0x2502 => [N, N, L, L],
        0x2503 => [N, N, H, H],
        0x250c => [N, L, N, L],
        0x250d => [N, H, N, L],
        0x250e => [N, L, N, H],
        0x250f => [N, H, N, H],
        0x2510 => [L, N, N, L],
        0x2511 => [H, N, N, L],
        0x2512 => [L, N, N, H],
        0x2513 => [H, N, N, H],
        0x2514 => [N, L, L, N],
        0x2515 => [N, H, L, N],
        0x2516 => [N, L, H, N],
        0x2517 => [N, H, H, N],
        0x2518 => [L, N, L, N],
        0x2519 => [H, N, L, N],
        0x251a => [L, N, H, N],
        0x251b => [H, N, H, N],
        0x251c => [N, L, L, L],
        0x251d => [N, H, L, L],
        0x251e => [N, L, H, L],
        0x251f => [N, L, L, H],
        0x2520 => [N, L, H, H],
        0x2521 => [N, H, H, L],
        0x2522 => [N, H, L, H],
        0x2523 => [N, H, H, H],
        0x2524 => [L, N, L, L],
        0x2525 => [H, N, L, L],
        0x2526 => [L, N, H, L],
        0x2527 => [L, N, L, H],
        0x2528 => [L, N, H, H],
        0x2529 => [H, N, H, L],
        0x252a => [H, N, L, H],
        0x252b => [H, N, H, H],
        0x252c => [L, L, N, L],
        0x252d => [H, L, N, L],
        0x252e => [L, H, N, L],
        0x252f => [H, H, N, L],
        0x2530 => [L, L, N, H],
        0x2531 => [H, L, N, H],
        0x2532 => [L, H, N, H],
        0x2533 => [H, H, N, H],
        0x2534 => [L, L, L, N],
        0x2535 => [H, L, L, N],
        0x2536 => [L, H, L, N],
        0x2537 => [H, H, L, N],
        0x2538 => [L, L, H, N],
        0x2539 => [H, L, H, N],
        0x253a => [L, H, H, N],
        0x253b => [H, H, H, N],
        0x253c => [L, L, L, L],
        0x253d => [H, L, L, L],
        0x253e => [L, H, L, L],
        0x253f => [H, H, L, L],
        0x2540 => [L, L, H, L],
        0x2541 => [L, L, L, H],
        0x2542 => [L, L, H, H],
        0x2543 => [H, L, H, L],
        0x2544 => [L, H, H, L],
        0x2545 => [H, L, L, H],
        0x2546 => [L, H, L, H],
        0x2547 => [H, H, H, L],
        0x2548 => [H, H, L, H],
        0x2549 => [H, L, H, H],
        0x254a => [L, H, H, H],
        0x254b => [H, H, H, H],
        0x2550 => [D, D, N, N],
        0x2551 => [N, N, D, D],
        0x2552 => [N, D, N, L],
        0x2553 => [N, L, N, D],
        0x2554 => [N, D, N, D],
        0x2555 => [D, N, N, L],
        0x2556 => [L, N, N, D],
        0x2557 => [D, N, N, D],
        0x2558 => [N, D, L, N],
        0x2559 => [N, L, D, N],
        0x255a => [N, D, D, N],
        0x255b => [D, N, L, N],
        0x255c => [L, N, D, N],
        0x255d => [D, N, D, N],
        0x255e => [N, D, L, L],
        0x255f => [N, L, D, D],
        0x2560 => [N, D, D, D],
        0x2561 => [D, N, L, L],
        0x2562 => [L, N, D, D],
        0x2563 => [D, N, D, D],
        0x2564 => [D, D, N, L],
        0x2565 => [L, L, N, D],
        0x2566 => [D, D, N, D],
        0x2567 => [D, D, L, N],
        0x2568 => [L, L, D, N],
        0x2569 => [D, D, D, N],
        0x256a => [D, D, L, L],
        0x256b => [L, L, D, D],
        0x256c => [D, D, D, D],
        0x2574 => [L, N, N, N],
        0x2575 => [N, N, L, N],
        0x2576 => [N, L, N, N],
        0x2577 => [N, N, N, L],
        0x2578 => [H, N, N, N],
        0x2579 => [N, N, H, N],
        0x257a => [N, H, N, N],
        0x257b => [N, N, N, H],
        0x257c => [L, H, N, N],
        0x257d => [N, N, L, H],
        0x257e => [H, L, N, N],
        0x257f => [N, N, H, L],
        _ => return None,
    })
}

/// Whether `draw` handles this character.
pub fn is_special(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259f | 0x2800..=0x28ff)
}

/// Draws `c` into the cell `r`; false when it is not one of ours.
pub fn draw(p: &Painter, r: Rect, c: char, color: Color32, ppp: f32) -> bool {
    let cp = c as u32;
    match cp {
        0x2500..=0x257f => box_drawing(p, r, cp, color, ppp),
        0x2580..=0x259f => block(p, r, cp, color),
        0x2800..=0x28ff => braille(p, r, cp - 0x2800, color),
        _ => return false,
    }
    true
}

/// Rounds to whole physical pixels so 1-pixel lines stay sharp.
fn snap(v: f32, ppp: f32) -> f32 {
    (v * ppp).round() / ppp
}

fn box_drawing(p: &Painter, r: Rect, cp: u32, color: Color32, ppp: f32) {
    let light = snap((r.width() / 8.0).max(1.0 / ppp), ppp).max(1.0 / ppp);
    let heavy = light * 2.0;
    let cx = snap(r.center().x, ppp);
    let cy = snap(r.center().y, ppp);
    let gap = (light * 1.5).max(2.0 / ppp);
    let fill = |x0: f32, y0: f32, x1: f32, y1: f32| {
        p.rect_filled(Rect::from_min_max(pos2(x0.min(x1), y0.min(y1)), pos2(x0.max(x1), y0.max(y1))), 0.0, color);
    };

    if let Some([wl, wr, wu, wd]) = arms(cp) {
        let thick = |w: W| if w == H { heavy } else { light };
        // the half-thickness of the crossing line, so arms meet without gaps
        let vert_half = [wu, wd].iter().map(|&w| if w == N { 0.0 } else { thick(w) / 2.0 }).fold(0.0, f32::max);
        let hor_half = [wl, wr].iter().map(|&w| if w == N { 0.0 } else { thick(w) / 2.0 }).fold(0.0, f32::max);
        let vert_double = wu == D || wd == D;
        let hor_double = wl == D || wr == D;
        for (i, w) in [wl, wr, wu, wd].into_iter().enumerate() {
            if w == N {
                continue;
            }
            let t = thick(w);
            let horizontal = i < 2;
            let extend = if horizontal {
                if vert_double { gap + light / 2.0 } else { vert_half }
            } else if hor_double {
                gap + light / 2.0
            } else {
                hor_half
            };
            let offsets: &[f32] = if w == D { &[-gap, gap] } else { &[0.0] };
            for &o in offsets {
                match i {
                    0 => fill(r.left(), cy + o - t / 2.0, cx + extend, cy + o + t / 2.0),
                    1 => fill(cx - extend, cy + o - t / 2.0, r.right(), cy + o + t / 2.0),
                    2 => fill(cx + o - t / 2.0, r.top(), cx + o + t / 2.0, cy + extend),
                    _ => fill(cx + o - t / 2.0, cy - extend, cx + o + t / 2.0, r.bottom()),
                }
            }
        }
        return;
    }

    match cp {
        // dashed lines: (segments, heavy, horizontal)
        0x2504..=0x250b | 0x254c..=0x254f => {
            let (n, heavy_line, horizontal) = match cp {
                0x2504 => (3, false, true),
                0x2505 => (3, true, true),
                0x2506 => (3, false, false),
                0x2507 => (3, true, false),
                0x2508 => (4, false, true),
                0x2509 => (4, true, true),
                0x250a => (4, false, false),
                0x250b => (4, true, false),
                0x254c => (2, false, true),
                0x254d => (2, true, true),
                0x254e => (2, false, false),
                _ => (2, true, false),
            };
            let t = if heavy_line { heavy } else { light };
            let len = if horizontal { r.width() } else { r.height() };
            let step = len / n as f32;
            for k in 0..n {
                let a = k as f32 * step + step * 0.15;
                let b = (k + 1) as f32 * step - step * 0.15;
                if horizontal {
                    fill(r.left() + a, cy - t / 2.0, r.left() + b, cy + t / 2.0);
                } else {
                    fill(cx - t / 2.0, r.top() + a, cx + t / 2.0, r.top() + b);
                }
            }
        }
        // rounded corners
        0x256d..=0x2570 => {
            let (a, b) = match cp {
                0x256d => (pos2(cx, r.bottom()), pos2(r.right(), cy)),
                0x256e => (pos2(cx, r.bottom()), pos2(r.left(), cy)),
                0x256f => (pos2(cx, r.top()), pos2(r.left(), cy)),
                _ => (pos2(cx, r.top()), pos2(r.right(), cy)),
            };
            let shape = QuadraticBezierShape::from_points_stroke(
                [a, pos2(cx, cy), b],
                false,
                Color32::TRANSPARENT,
                Stroke::new(light, color),
            );
            p.add(Shape::QuadraticBezier(shape));
        }
        // diagonals
        0x2571..=0x2573 => {
            let s = Stroke::new(light, color);
            if cp != 0x2572 {
                p.line_segment([r.right_top(), r.left_bottom()], s);
            }
            if cp != 0x2571 {
                p.line_segment([r.left_top(), r.right_bottom()], s);
            }
        }
        _ => {}
    }
}

fn block(p: &Painter, r: Rect, cp: u32, color: Color32) {
    let (w, h) = (r.width(), r.height());
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::from_min_max(pos2(r.left() + w * x0, r.top() + h * y0), pos2(r.left() + w * x1, r.top() + h * y1))
    };
    let shade = |alpha: f32| {
        let [cr, cg, cb, _] = color.to_array();
        Color32::from_rgba_unmultiplied(cr, cg, cb, (alpha * 255.0) as u8)
    };
    let mut fills: Vec<(Rect, Color32)> = Vec::new();
    match cp {
        0x2580 => fills.push((part(0.0, 0.0, 1.0, 0.5), color)),
        0x2581..=0x2588 => {
            let eighths = (cp - 0x2580) as f32;
            fills.push((part(0.0, 1.0 - eighths / 8.0, 1.0, 1.0), color));
        }
        0x2589..=0x258f => {
            let eighths = (0x2590 - cp) as f32;
            fills.push((part(0.0, 0.0, eighths / 8.0, 1.0), color));
        }
        0x2590 => fills.push((part(0.5, 0.0, 1.0, 1.0), color)),
        0x2591 => fills.push((r, shade(0.25))),
        0x2592 => fills.push((r, shade(0.5))),
        0x2593 => fills.push((r, shade(0.75))),
        0x2594 => fills.push((part(0.0, 0.0, 1.0, 0.125), color)),
        0x2595 => fills.push((part(0.875, 0.0, 1.0, 1.0), color)),
        _ => {
            // quadrants: upper-left, upper-right, lower-left, lower-right
            let q = match cp {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259a => [true, false, false, true],
                0x259b => [true, true, true, false],
                0x259c => [true, true, false, true],
                0x259d => [false, true, false, false],
                0x259e => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let rects = [part(0.0, 0.0, 0.5, 0.5), part(0.5, 0.0, 1.0, 0.5), part(0.0, 0.5, 0.5, 1.0), part(0.5, 0.5, 1.0, 1.0)];
            for (on, rr) in q.into_iter().zip(rects) {
                if on {
                    fills.push((rr, color));
                }
            }
        }
    }
    for (rr, c) in fills {
        // a hair wider so neighbouring blocks leave no seams
        p.rect_filled(rr.expand2(vec2(0.25, 0.25)), 0.0, c);
    }
}

/// Braille: 2 columns x 4 rows of dots; bit n is dot n+1 in the Unicode
/// numbering (dots 1-3 and 7 on the left, 4-6 and 8 on the right).
fn braille(p: &Painter, r: Rect, bits: u32, color: Color32) {
    const DOTS: [(usize, usize); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
    let cw = r.width() / 2.0;
    let rh = r.height() / 4.0;
    // large dots, so graphs read as lines as they do with braille fonts
    let size = (cw.min(rh) * 0.8).max(1.0);
    for (bit, (col, row)) in DOTS.iter().enumerate() {
        if bits & (1 << bit) != 0 {
            let c: Pos2 = pos2(r.left() + cw * (*col as f32 + 0.5), r.top() + rh * (*row as f32 + 0.5));
            p.rect_filled(Rect::from_center_size(c, vec2(size, size)), size * 0.25, color);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn covers_the_ranges_btop_uses() {
        for c in ['─', '│', '┌', '┐', '└', '┘', '├', '┤', '┬', '┴', '┼', '╭', '╮', '╯', '╰', '▀', '▄', '█', '⣿', '⠁'] {
            assert!(super::is_special(c), "{c}");
        }
        assert!(!super::is_special('a'));
        assert!(super::arms(0x2500).is_some());
        assert!(super::arms(0x256d).is_none());
    }
}
