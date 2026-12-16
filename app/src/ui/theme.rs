//! Colours, fonts and widget styling (dark navy look).

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};

pub const TITLEBAR: Color32 = Color32::from_rgb(0x14, 0x17, 0x29);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x28, 0x2b, 0x3d);
pub const SIDEBAR_BORDER: Color32 = Color32::from_rgb(0x32, 0x36, 0x4a);
pub const SELECTED: Color32 = Color32::from_rgb(0x3e, 0x42, 0x57);
pub const MAIN_BG: Color32 = Color32::from_rgb(0x1d, 0x20, 0x33);
pub const HEADER_BG: Color32 = Color32::from_rgb(0x28, 0x2b, 0x3d);
/// Text fields sit a little deeper than the card around them.
pub const FIELD_BG: Color32 = Color32::from_rgb(0x19, 0x1c, 0x2c);
pub const CARD: Color32 = Color32::from_rgb(0x28, 0x2b, 0x3d);
pub const CARD_HOVER: Color32 = Color32::from_rgb(0x31, 0x35, 0x4a);
pub const BUTTON: Color32 = Color32::from_rgb(0x3e, 0x42, 0x57);
pub const BUTTON_HOVER: Color32 = Color32::from_rgb(0x4a, 0x4f, 0x67);
pub const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf3, 0xf7);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x89, 0x8d, 0xa1);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x5a, 0x5e, 0x6d);
pub const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x7c, 0xf6);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x4a, 0x8f, 0xff);
pub const GROUP_TILE: Color32 = Color32::from_rgb(0x00, 0x48, 0x78);
pub const OK: Color32 = Color32::from_rgb(0x3c, 0xc6, 0x8c);
pub const WARN: Color32 = Color32::from_rgb(0xf2, 0xb7, 0x5b);
pub const ERROR: Color32 = Color32::from_rgb(0xec, 0x5f, 0x67);
pub const PANEL: Color32 = Color32::from_rgb(0x23, 0x26, 0x39);
/// A row inside a settings card (a little lighter than the card).
pub const ROW: Color32 = Color32::from_rgb(0x2f, 0x33, 0x48);
/// The hairline around settings cards.
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x36, 0x3a, 0x50);
/// The dark inset of code boxes and segmented controls.
pub const INSET: Color32 = Color32::from_rgb(0x1a, 0x1d, 0x2e);

pub const SIDEBAR_WIDTH: f32 = 185.0;
/// The details panel is about 340 px wide.
pub const EDITOR_WIDTH: f32 = 340.0;

/// Tile colour for a detected operating system.
pub fn os_color(os: &str) -> Color32 {
    match os {
        "ubuntu" => Color32::from_rgb(0xe9, 0x54, 0x20),
        "debian" | "raspbian" => Color32::from_rgb(0xd7, 0x0a, 0x53),
        "centos" | "rhel" | "rocky" | "almalinux" | "fedora" => Color32::from_rgb(0x29, 0x4f, 0xb8),
        "alpine" => Color32::from_rgb(0x0d, 0x59, 0x7f),
        "arch" | "manjaro" => Color32::from_rgb(0x17, 0x93, 0xd1),
        "opensuse" | "suse" | "opensuse-leap" | "opensuse-tumbleweed" => Color32::from_rgb(0x30, 0xa8, 0x5e),
        "freebsd" | "openbsd" => Color32::from_rgb(0xab, 0x2b, 0x28),
        "macos" => Color32::from_rgb(0x6e, 0x74, 0x80),
        "windows" => Color32::from_rgb(0x00, 0x78, 0xd4),
        "linuxmint" | "mint" => Color32::from_rgb(0x69, 0xa8, 0x3d),
        "pop" => Color32::from_rgb(0x48, 0xb9, 0xc7),
        "kali" => Color32::from_rgb(0x26, 0x7d, 0xc3),
        "gentoo" | "nixos" | "void" => Color32::from_rgb(0x54, 0x4f, 0x8f),
        "linux" => Color32::from_rgb(0x3a, 0x3f, 0x52),
        _ => GROUP_TILE,
    }
}

/// The operating system's logo in the bundled Nerd Font ("Font Logos"
/// glyphs), for the OS ids the connection reports.
pub fn os_glyph(os: &str) -> Option<char> {
    let cp = match os {
        "debian" => 0xF306,
        "ubuntu" => 0xF31B,
        "fedora" => 0xF30A,
        "centos" => 0xF304,
        "rhel" | "redhat" => 0xF316,
        "rocky" => 0xF32B,
        "almalinux" => 0xF31D,
        "alpine" => 0xF300,
        "arch" | "archarm" => 0xF303,
        "manjaro" | "manjaro-arm" => 0xF312,
        "opensuse" | "suse" | "sles" | "opensuse-leap" | "opensuse-tumbleweed" => 0xF314,
        "raspbian" => 0xF315,
        "linuxmint" | "mint" => 0xF30E,
        "pop" => 0xF32A,
        "kali" => 0xF327,
        "gentoo" => 0xF30D,
        "nixos" => 0xF313,
        "void" => 0xF32E,
        "freebsd" => 0xF30C,
        "openbsd" => 0xF328,
        "macos" => 0xF302,
        "windows" => 0xF17A,
        "linux" => 0xF31A,
        _ => return None,
    };
    char::from_u32(cp)
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Bold cells in the terminal.
pub fn term_bold() -> FontFamily {
    FontFamily::Name("term-bold".into())
}

/// Source Code Pro (Nerd Font patch, SIL Open Font License; see
/// assets/fonts/NOTICE.md), the default terminal font.
static TERM_REGULAR: &[u8] = include_bytes!("../../assets/fonts/SauceCodeProNerdFontMono-Regular.ttf");
static TERM_BOLD: &[u8] = include_bytes!("../../assets/fonts/SauceCodeProNerdFontMono-Bold.ttf");

fn try_font(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

/// Uses the system UI fonts on Windows when present, else egui's defaults.
/// The terminal font is the bundled Source Code Pro unless another one is
/// chosen (and installed).
pub fn install_fonts(ctx: &egui::Context, terminal_font: &str) {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let f = |name: &str| format!("{windir}\\Fonts\\{name}");
    let regular = try_font(&[&f("segoeui.ttf")]);
    let semibold = try_font(&[&f("seguisb.ttf"), &f("segoeuib.ttf")]);
    let (mono, mono_bold) = match terminal_font {
        "Cascadia Mono" => (try_font(&[&f("CascadiaMono.ttf")]), None),
        "Consolas" => (try_font(&[&f("consola.ttf")]), try_font(&[&f("consolab.ttf")])),
        _ => (None, None),
    };
    let symbols = try_font(&[&f("seguisym.ttf")]);

    if let Some(r) = regular {
        fonts.font_data.insert("ui".into(), FontData::from_owned(r).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    }
    let mut bold_list: Vec<String> = Vec::new();
    if let Some(b) = semibold {
        fonts.font_data.insert("ui-bold".into(), FontData::from_owned(b).into());
        bold_list.push("ui-bold".into());
    }
    bold_list.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(bold(), bold_list);

    // terminal: the chosen font first, Source Code Pro behind it for the
    // characters (Nerd Font icons, box drawing) a system font lacks
    fonts.font_data.insert("term".into(), FontData::from_static(TERM_REGULAR).into());
    fonts.font_data.insert("term-bold".into(), FontData::from_static(TERM_BOLD).into());
    let mut mono_list: Vec<String> = Vec::new();
    let mut bold_mono_list: Vec<String> = Vec::new();
    if let Some(m) = mono {
        fonts.font_data.insert("mono-system".into(), FontData::from_owned(m).into());
        mono_list.push("mono-system".into());
        match mono_bold {
            Some(b) => {
                fonts.font_data.insert("mono-system-bold".into(), FontData::from_owned(b).into());
                bold_mono_list.push("mono-system-bold".into());
            }
            None => bold_mono_list.push("mono-system".into()),
        }
    }
    mono_list.push("term".into());
    bold_mono_list.push("term-bold".into());
    let egui_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    mono_list.extend(egui_mono.iter().cloned());
    bold_mono_list.extend(egui_mono);
    fonts.families.insert(FontFamily::Monospace, mono_list);
    fonts.families.insert(term_bold(), bold_mono_list);

    if let Some(s) = symbols {
        fonts.font_data.insert("symbols".into(), FontData::from_owned(s).into());
        for fam in [FontFamily::Proportional, FontFamily::Monospace, bold(), term_bold()] {
            fonts.families.entry(fam).or_default().push("symbols".into());
        }
    }
    // the window's text last of all falls back to Source Code Pro, which
    // has the arrows (← ↑) egui's own fonts lack (Linux has no Segoe UI)
    for (fam, face) in [(FontFamily::Proportional, "term"), (bold(), "term-bold")] {
        fonts.families.entry(fam).or_default().push(face.into());
    }
    ctx.set_fonts(fonts);
}

/// Blends two colours (`t` 0 = a, 1 = b), alpha included.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A switch that eases between 0 and 1 in `secs` (short: 0.1-0.2 s, so
/// things feel alive without making anyone wait).
pub fn fade(ctx: &egui::Context, id: egui::Id, on: bool, secs: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, secs, egui::emath::easing::cubic_out)
}

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    // panels and menus that slide or fade take this long
    style.animation_time = 0.14;
    style.text_styles = [
        (TextStyle::Heading, FontId::new(17.0, bold())),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(11.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.text_edit_width = 260.0;
    style.spacing.combo_width = 260.0;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = MAIN_BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0_f32, SIDEBAR_BORDER);
    v.window_corner_radius = 12.into();
    // menus and drop-down lists: a soft card with room around its rows (see ui/menu.rs)
    v.menu_corner_radius = 11.into();
    style.spacing.menu_margin = egui::Margin::same(6);
    v.extreme_bg_color = FIELD_BG;
    v.faint_bg_color = CARD;
    v.code_bg_color = FIELD_BG;
    v.hyperlink_color = ACCENT_HOVER;
    v.selection.bg_fill = ACCENT.linear_multiply(0.6);
    // the field being typed in gets an accent edge
    v.selection.stroke = Stroke::new(1.5_f32, ACCENT_HOVER);
    v.override_text_color = Some(TEXT);
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(120) };
    v.window_shadow = egui::epaint::Shadow { offset: [0, 14], blur: 40, spread: 2, color: Color32::from_black_alpha(150) };

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = CARD;
    w.noninteractive.weak_bg_fill = CARD;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, SIDEBAR_BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.corner_radius = 8.into();
    w.inactive.bg_fill = BUTTON;
    w.inactive.weak_bg_fill = BUTTON;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, CARD_BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.corner_radius = 8.into();
    w.hovered.bg_fill = BUTTON_HOVER;
    w.hovered.weak_bg_fill = BUTTON_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x4c, 0x52, 0x70));
    w.hovered.fg_stroke = Stroke::new(1.5_f32, TEXT);
    w.hovered.corner_radius = 8.into();
    w.active.bg_fill = SELECTED;
    w.active.weak_bg_fill = SELECTED;
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.active.fg_stroke = Stroke::new(1.5_f32, TEXT);
    w.active.corner_radius = 8.into();
    w.open.bg_fill = SELECTED;
    w.open.weak_bg_fill = SELECTED;
    w.open.corner_radius = 8.into();
    ctx.set_global_style(style);
}
