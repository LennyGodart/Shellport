//! Small vector icons drawn with the painter (simple generic shapes).

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

/// The whole set, drawn below; a few are not used by any page yet.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Hosts,
    Key,
    Forward,
    Snippet,
    Shield,
    Clock,
    Gear,
    Plus,
    ChevronDown,
    ChevronRight,
    ChevronLeft,
    Terminal,
    Serial,
    Folder,
    File,
    Vault,
    Cloud,
    CloudOff,
    Bell,
    Search,
    Tag,
    Grid,
    List,
    Trash,
    Pencil,
    Play,
    Stop,
    Copy,
    /// Cut: scissors.
    Cut,
    /// Paste: a clipboard.
    Paste,
    Upload,
    Download,
    Refresh,
    Up,
    Down,
    Close,
    Check,
    Warning,
    Chain,
    User,
    Prompt,
    Squares,
    Menu,
    Link,
    Lock,
    /// Joining someone's shared terminal: an arrow going into a screen.
    Join,
    /// The AI assistant: a four-pointed star.
    Spark,
    /// A favourite: a five-pointed star.
    Star,
    /// The assistant: a four-pointed star and a small one.
    Sparkle,
    /// Keyboard shortcuts.
    Keyboard,
    /// About: an i in a circle.
    Info,
}

fn line(p: &Painter, pts: &[Pos2], s: Stroke) {
    p.add(Shape::line(pts.to_vec(), s));
}

/// The sidebar's solid icons (our own simple shapes); `bg` is the colour
/// behind them, used for holes and clock hands. Other icons fall back to
/// the outline set.
/// An icon as the settings show it: the server rack for Hosts, the other icons as they are.
pub fn paint_topic(p: &Painter, rect: Rect, icon: Icon, color: Color32, bg: Color32) {
    if matches!(icon, Icon::Hosts) {
        paint_nav(p, rect, icon, color, bg);
    } else {
        paint(p, rect, icon, color);
    }
}

pub fn paint_nav(p: &Painter, rect: Rect, icon: Icon, color: Color32, bg: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    let at = |x: f32, y: f32| pos2(c.x + x * r, c.y + y * r);
    match icon {
        Icon::Hosts => {
            // two stacked server units with status lights
            for top in [-0.9_f32, 0.08] {
                let unit = Rect::from_min_max(at(-0.95, top), at(0.95, top + 0.82));
                p.rect_filled(unit, r * 0.18, color);
                let y = unit.center().y;
                p.circle_filled(pos2(unit.left() + r * 0.35, y), r * 0.12, bg);
                p.rect_filled(Rect::from_center_size(pos2(unit.left() + r * 1.05, y), vec2(r * 0.6, r * 0.14)), 1.0, bg);
            }
        }
        Icon::Key => {
            // round head with a hole, shaft and two teeth, pointing down
            p.circle_filled(at(0.0, -0.45), r * 0.5, color);
            p.circle_filled(at(0.0, -0.55), r * 0.16, bg);
            p.rect_filled(Rect::from_min_max(at(-0.13, -0.1), at(0.13, 0.98)), 1.0, color);
            p.rect_filled(Rect::from_min_max(at(0.1, 0.45), at(0.42, 0.6)), 1.0, color);
            p.rect_filled(Rect::from_min_max(at(0.1, 0.75), at(0.32, 0.9)), 1.0, color);
        }
        Icon::Forward => {
            // a bent arrow: from lower left, up and to the right
            let s = Stroke::new(r * 0.32, color);
            line(p, &[at(-0.85, 0.85), at(-0.85, 0.15), at(0.2, 0.15)], s);
            p.add(Shape::convex_polygon(vec![at(0.1, -0.45), at(0.95, 0.15), at(0.1, 0.75)], color, Stroke::NONE));
        }
        Icon::Snippet => {
            p.text(c, egui::Align2::CENTER_CENTER, "{ }", egui::FontId::new(r * 1.7, egui::FontFamily::Name("bold".into())), color);
        }
        Icon::Shield => {
            // a fingerprint: nested arcs
            let s = Stroke::new((r * 0.14).max(1.2), color);
            for (k, rad) in [0.25_f32, 0.5, 0.75, 1.0].iter().enumerate() {
                let start = if k % 2 == 0 { 200.0_f32 } else { 190.0 };
                let end = if k % 2 == 0 { 340.0_f32 } else { 395.0 };
                let pts: Vec<Pos2> = (0..=16)
                    .map(|i| {
                        let a = (start + (end - start) * i as f32 / 16.0).to_radians();
                        pos2(c.x + a.cos() * rad * r, c.y + 0.25 * r + a.sin() * rad * r)
                    })
                    .collect();
                line(p, &pts, s);
            }
            line(p, &[at(0.0, 0.25), at(0.0, 0.95)], s);
        }
        Icon::Clock => {
            p.circle_filled(c, r * 0.95, color);
            let s = Stroke::new((r * 0.16).max(1.2), bg);
            line(p, &[c, at(0.0, -0.55)], s);
            line(p, &[c, at(0.4, 0.2)], s);
        }
        other => paint(p, rect, other, color),
    }
}

/// Paints `icon` centred in `rect`.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    let w = (r * 0.16).max(1.3);
    let s = Stroke::new(w, color);
    let at = |x: f32, y: f32| pos2(c.x + x * r, c.y + y * r);
    match icon {
        Icon::Hosts | Icon::Grid => {
            let g = r * 0.42;
            let gap = r * 0.14;
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let center = pos2(c.x + dx * (g * 0.5 + gap * 0.5), c.y + dy * (g * 0.5 + gap * 0.5));
                p.rect_filled(Rect::from_center_size(center, vec2(g, g)), 2.0, color);
            }
        }
        Icon::Squares => {
            // tile glyph used on group cards
            let g = r * 0.5;
            p.rect_filled(Rect::from_min_size(at(-0.62, -0.62), vec2(g, g)), 1.5, color);
            p.rect_filled(Rect::from_min_size(at(0.06, -0.62), vec2(g, g)), 1.5, color.linear_multiply(0.75));
            p.rect_filled(Rect::from_min_size(at(-0.62, 0.06), vec2(g, g)), 1.5, color.linear_multiply(0.75));
            p.rect_filled(Rect::from_min_size(at(0.06, 0.06), vec2(g, g)), 1.5, color);
        }
        Icon::Key => {
            p.circle_stroke(at(-0.35, -0.35), r * 0.38, s);
            line(p, &[at(-0.08, -0.08), at(0.75, 0.75)], s);
            line(p, &[at(0.45, 0.45), at(0.2, 0.7)], s);
            line(p, &[at(0.65, 0.65), at(0.45, 0.85)], s);
        }
        Icon::Forward => {
            line(p, &[at(-0.85, 0.35), at(0.6, 0.35)], s);
            line(p, &[at(0.25, 0.0), at(0.62, 0.35), at(0.25, 0.7)], s);
            line(p, &[at(0.85, -0.35), at(-0.6, -0.35)], s);
            line(p, &[at(-0.25, -0.7), at(-0.62, -0.35), at(-0.25, 0.0)], s);
        }
        Icon::Snippet => {
            line(p, &[at(-0.3, -0.85), at(-0.55, -0.7), at(-0.55, -0.15), at(-0.8, 0.0), at(-0.55, 0.15), at(-0.55, 0.7), at(-0.3, 0.85)], s);
            line(p, &[at(0.3, -0.85), at(0.55, -0.7), at(0.55, -0.15), at(0.8, 0.0), at(0.55, 0.15), at(0.55, 0.7), at(0.3, 0.85)], s);
        }
        Icon::Shield => {
            line(
                p,
                &[at(0.0, -0.9), at(0.72, -0.6), at(0.65, 0.2), at(0.0, 0.9), at(-0.65, 0.2), at(-0.72, -0.6), at(0.0, -0.9)],
                s,
            );
            line(p, &[at(-0.32, 0.02), at(-0.06, 0.3), at(0.36, -0.22)], s);
        }
        Icon::Clock => {
            p.circle_stroke(c, r * 0.85, s);
            line(p, &[at(0.0, -0.5), at(0.0, 0.0), at(0.38, 0.25)], s);
        }
        Icon::Gear => {
            p.circle_stroke(c, r * 0.32, s);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (sa, ca) = a.sin_cos();
                line(p, &[pos2(c.x + ca * r * 0.55, c.y + sa * r * 0.55), pos2(c.x + ca * r * 0.88, c.y + sa * r * 0.88)], Stroke::new(w * 1.4, color));
            }
            p.circle_stroke(c, r * 0.6, s);
        }
        Icon::Plus => {
            line(p, &[at(-0.7, 0.0), at(0.7, 0.0)], s);
            line(p, &[at(0.0, -0.7), at(0.0, 0.7)], s);
        }
        Icon::ChevronDown => line(p, &[at(-0.5, -0.2), at(0.0, 0.3), at(0.5, -0.2)], s),
        Icon::ChevronRight => line(p, &[at(-0.2, -0.5), at(0.3, 0.0), at(-0.2, 0.5)], s),
        Icon::ChevronLeft => line(p, &[at(0.2, -0.5), at(-0.3, 0.0), at(0.2, 0.5)], s),
        Icon::Terminal | Icon::Prompt => {
            if icon == Icon::Terminal {
                p.rect_stroke(Rect::from_center_size(c, vec2(r * 1.8, r * 1.5)), 2.5, s, egui::StrokeKind::Inside);
            }
            let k = if icon == Icon::Terminal { 0.75 } else { 1.0 };
            line(p, &[at(-0.5 * k, -0.3 * k), at(-0.1 * k, 0.05 * k), at(-0.5 * k, 0.4 * k)], s);
            line(p, &[at(0.05 * k, 0.42 * k), at(0.55 * k, 0.42 * k)], s);
        }
        Icon::Serial => {
            p.rect_stroke(Rect::from_center_size(at(0.0, 0.15), vec2(r * 1.6, r * 0.9)), 3.0, s, egui::StrokeKind::Inside);
            for x in [-0.45f32, -0.15, 0.15, 0.45] {
                p.circle_filled(at(x, 0.15), w * 0.8, color);
            }
            line(p, &[at(-0.3, -0.3), at(-0.3, -0.75)], s);
            line(p, &[at(0.3, -0.3), at(0.3, -0.75)], s);
        }
        Icon::Folder => {
            let body = Rect::from_min_max(at(-0.85, -0.45), at(0.85, 0.7));
            p.rect_filled(body, 2.5, color);
            p.rect_filled(Rect::from_min_max(at(-0.85, -0.7), at(-0.15, -0.35)), 2.0, color);
        }
        Icon::File => {
            line(p, &[at(-0.55, -0.85), at(0.25, -0.85), at(0.6, -0.5), at(0.6, 0.85), at(-0.55, 0.85), at(-0.55, -0.85)], s);
            line(p, &[at(0.25, -0.85), at(0.25, -0.5), at(0.6, -0.5)], s);
        }
        Icon::Vault | Icon::Lock => {
            if icon == Icon::Vault {
                p.rect_stroke(Rect::from_center_size(c, vec2(r * 1.7, r * 1.6)), 3.0, s, egui::StrokeKind::Inside);
                p.circle_stroke(c, r * 0.38, s);
                line(p, &[at(0.0, -0.38), at(0.0, -0.15)], s);
            } else {
                p.rect_filled(Rect::from_min_max(at(-0.6, -0.1), at(0.6, 0.8)), 2.0, color);
                p.add(Shape::line(
                    (0..=12)
                        .map(|i| {
                            let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 12.0;
                            pos2(c.x + a.cos() * r * 0.4, c.y - 0.1 * r + a.sin() * r * 0.5)
                        })
                        .collect(),
                    s,
                ));
            }
        }
        Icon::Cloud | Icon::CloudOff => {
            p.circle_stroke(at(-0.35, 0.15), r * 0.38, s);
            p.circle_stroke(at(0.1, -0.12), r * 0.48, s);
            p.circle_stroke(at(0.5, 0.2), r * 0.32, s);
            if icon == Icon::CloudOff {
                line(p, &[at(-0.8, -0.8), at(0.8, 0.8)], s);
            }
        }
        Icon::Bell => {
            line(p, &[at(-0.6, 0.45), at(-0.45, 0.2), at(-0.45, -0.2), at(-0.25, -0.55), at(0.0, -0.65), at(0.25, -0.55), at(0.45, -0.2), at(0.45, 0.2), at(0.6, 0.45), at(-0.6, 0.45)], s);
            p.circle_filled(at(0.0, 0.65), w * 1.2, color);
        }
        Icon::Search => {
            p.circle_stroke(at(-0.15, -0.15), r * 0.52, s);
            line(p, &[at(0.24, 0.24), at(0.75, 0.75)], s);
        }
        Icon::Tag => {
            line(p, &[at(-0.8, -0.8), at(0.0, -0.8), at(0.8, 0.0), at(0.0, 0.8), at(-0.8, 0.0), at(-0.8, -0.8)], s);
            p.circle_filled(at(-0.4, -0.4), w, color);
        }
        Icon::List => {
            for y in [-0.5f32, 0.0, 0.5] {
                line(p, &[at(-0.75, y), at(0.75, y)], s);
            }
        }
        Icon::Trash => {
            line(p, &[at(-0.7, -0.55), at(0.7, -0.55)], s);
            line(p, &[at(-0.25, -0.55), at(-0.2, -0.8), at(0.2, -0.8), at(0.25, -0.55)], s);
            line(p, &[at(-0.5, -0.45), at(-0.4, 0.8), at(0.4, 0.8), at(0.5, -0.45)], s);
        }
        Icon::Pencil => {
            line(p, &[at(-0.65, 0.65), at(-0.55, 0.3), at(0.35, -0.6), at(0.6, -0.35), at(-0.3, 0.55), at(-0.65, 0.65)], s);
        }
        Icon::Play => {
            p.add(Shape::convex_polygon(vec![at(-0.4, -0.6), at(0.6, 0.0), at(-0.4, 0.6)], color, Stroke::NONE));
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, vec2(r * 1.0, r * 1.0)), 2.0, color);
        }
        Icon::Copy => {
            p.rect_stroke(Rect::from_min_max(at(-0.6, -0.3), at(0.3, 0.8)), 2.0, s, egui::StrokeKind::Inside);
            line(p, &[at(-0.3, -0.6), at(0.6, -0.6), at(0.6, 0.5)], s);
        }
        Icon::Cut => {
            // two blades crossing, two finger rings below
            line(p, &[at(-0.45, -0.85), at(0.3, 0.25)], s);
            line(p, &[at(0.45, -0.85), at(-0.3, 0.25)], s);
            p.circle_stroke(at(-0.45, 0.55), r * 0.3, s);
            p.circle_stroke(at(0.45, 0.55), r * 0.3, s);
        }
        Icon::Paste => {
            // a board with a clip at the top
            p.rect_stroke(Rect::from_min_max(at(-0.65, -0.6), at(0.65, 0.85)), 2.0, s, egui::StrokeKind::Inside);
            p.rect_filled(Rect::from_min_max(at(-0.3, -0.85), at(0.3, -0.45)), 1.5, color);
            line(p, &[at(-0.3, 0.05), at(0.3, 0.05)], s);
            line(p, &[at(-0.3, 0.4), at(0.15, 0.4)], s);
        }
        Icon::Upload | Icon::Download | Icon::Up | Icon::Down => {
            let down = matches!(icon, Icon::Download | Icon::Down);
            let (a, b) = if down { (-0.7, 0.4) } else { (0.4, -0.7) };
            line(p, &[at(0.0, a), at(0.0, b)], s);
            let dir = if down { 1.0 } else { -1.0 };
            line(p, &[at(-0.4, b - 0.4 * dir), at(0.0, b), at(0.4, b - 0.4 * dir)], s);
            if matches!(icon, Icon::Upload | Icon::Download) {
                line(p, &[at(-0.75, 0.8), at(0.75, 0.8)], s);
            }
        }
        Icon::Refresh => {
            p.add(Shape::line(
                (0..=20)
                    .map(|i| {
                        let a = 0.4 + i as f32 * 5.0 / 20.0;
                        pos2(c.x + a.cos() * r * 0.65, c.y + a.sin() * r * 0.65)
                    })
                    .collect(),
                s,
            ));
            let end = pos2(c.x + 0.4f32.cos() * r * 0.65, c.y + 0.4f32.sin() * r * 0.65);
            line(p, &[pos2(end.x + r * 0.05, end.y - r * 0.4), end, pos2(end.x + r * 0.4, end.y + r * 0.05)], s);
        }
        Icon::Close => {
            line(p, &[at(-0.55, -0.55), at(0.55, 0.55)], s);
            line(p, &[at(0.55, -0.55), at(-0.55, 0.55)], s);
        }
        Icon::Check => line(p, &[at(-0.6, 0.0), at(-0.15, 0.45), at(0.65, -0.45)], s),
        Icon::Warning => {
            line(p, &[at(0.0, -0.8), at(0.85, 0.7), at(-0.85, 0.7), at(0.0, -0.8)], s);
            line(p, &[at(0.0, -0.3), at(0.0, 0.2)], s);
            p.circle_filled(at(0.0, 0.45), w * 0.8, color);
        }
        Icon::Spark => {
            let k = 0.28_f32;
            let pts = vec![at(0.0, -1.0), at(k, -k), at(1.0, 0.0), at(k, k), at(0.0, 1.0), at(-k, k), at(-1.0, 0.0), at(-k, -k)];
            p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
            p.circle_filled(at(0.62, -0.62), r * 0.14, color);
        }
        Icon::Star => {
            // a five-pointed star, filled (ten small triangles keep every piece convex)
            let pts: Vec<Pos2> = (0..10)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                    let rad = if i % 2 == 0 { 1.0 } else { 0.45 };
                    at(a.cos() * rad, a.sin() * rad)
                })
                .collect();
            for i in 0..10 {
                p.add(Shape::convex_polygon(vec![c, pts[i], pts[(i + 1) % 10]], color, Stroke::NONE));
            }
        }
        Icon::Keyboard => {
            p.rect_stroke(Rect::from_center_size(c, vec2(r * 1.9, r * 1.25)), r * 0.22, s, egui::StrokeKind::Inside);
            for (y, xs) in [(-0.28_f32, [-0.58_f32, -0.29, 0.0, 0.29, 0.58]), (0.02, [-0.58, -0.29, 0.0, 0.29, 0.58])] {
                for x in xs {
                    p.circle_filled(at(x, y), w * 0.8, color);
                }
            }
            line(p, &[at(-0.38, 0.32), at(0.38, 0.32)], s);
        }
        Icon::Info => {
            p.circle_stroke(c, r * 0.85, s);
            p.circle_filled(at(0.0, -0.4), w * 0.9, color);
            line(p, &[at(0.0, -0.12), at(0.0, 0.45)], s);
        }
        Icon::Sparkle => {
            let star = |cx: f32, cy: f32, k: f32| {
                let q = k * 0.26;
                vec![at(cx, cy - k), at(cx + q, cy - q), at(cx + k, cy), at(cx + q, cy + q), at(cx, cy + k), at(cx - q, cy + q), at(cx - k, cy), at(cx - q, cy - q), at(cx, cy - k)]
            };
            p.add(Shape::convex_polygon(star(-0.18, 0.14, 0.78), color, Stroke::NONE));
            p.add(Shape::convex_polygon(star(0.58, -0.56, 0.36), color, Stroke::NONE));
        }
        Icon::Join => {
            // a screen on its stand, and an arrow going into it
            p.rect_stroke(Rect::from_min_max(at(-0.3, -0.8), at(0.95, 0.38)), r * 0.16, s, egui::StrokeKind::Inside);
            line(p, &[at(0.33, 0.38), at(0.33, 0.72)], s);
            line(p, &[at(0.0, 0.78), at(0.66, 0.78)], s);
            line(p, &[at(-0.95, -0.2), at(0.4, -0.2)], s);
            line(p, &[at(0.08, -0.5), at(0.4, -0.2), at(0.08, 0.1)], s);
        }
        Icon::Chain | Icon::Link => {
            p.rect_stroke(Rect::from_center_size(at(-0.32, 0.0), vec2(r * 0.95, r * 0.6)), r * 0.3, s, egui::StrokeKind::Inside);
            p.rect_stroke(Rect::from_center_size(at(0.32, 0.0), vec2(r * 0.95, r * 0.6)), r * 0.3, s, egui::StrokeKind::Inside);
        }
        Icon::User => {
            p.circle_stroke(at(0.0, -0.35), r * 0.35, s);
            p.add(Shape::line(
                (0..=16)
                    .map(|i| {
                        let a = std::f32::consts::PI + i as f32 * std::f32::consts::PI / 16.0;
                        pos2(c.x + a.cos() * r * 0.7, c.y + r * 0.75 + a.sin() * r * 0.6)
                    })
                    .collect(),
                s,
            ));
        }
        Icon::Menu => {
            for y in [-0.45f32, 0.0, 0.45] {
                line(p, &[at(-0.7, y), at(0.7, y)], s);
            }
        }
    }
}

/// An icon-only button; returns the response.
pub fn button(ui: &mut egui::Ui, icon: Icon, size: f32, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), egui::Sense::click());
    let t = super::anim::hover(ui.ctx(), resp.id, resp.hovered());
    if t > 0.0 {
        ui.painter().rect_filled(rect, 6.0, super::theme::BUTTON_HOVER.gamma_multiply(t));
    }
    let color = super::anim::mix(super::theme::TEXT_DIM, super::theme::TEXT, t);
    paint(ui.painter(), rect.shrink(size * 0.26), icon, color);
    if tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tooltip)
    }
}
