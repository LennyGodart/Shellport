//! The keyboard shortcuts as a table with the keys drawn as caps (shown under Settings > Keyboard).

use egui::{vec2, FontId, RichText, Sense, Ui};

use crate::app::ShellportApp;
use crate::i18n::tr;
use crate::ui::{theme, widgets};

/// A key as a small cap ("Strg", "K").
fn keycap(ui: &mut Ui, key: &'static str) {
    let galley = ui.painter().layout_no_wrap(tr(key).to_string(), FontId::new(12.5, theme::bold()), theme::TEXT);
    let size = vec2(galley.size().x + 14.0, 23.0);
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect(r, 5.0, theme::BUTTON, egui::Stroke::new(1.0_f32, theme::SIDEBAR_BORDER), egui::StrokeKind::Inside);
    // a thicker lower edge, as on a key
    p.hline(r.x_range().shrink(4.0), r.bottom() - 1.5, egui::Stroke::new(2.0_f32, theme::SIDEBAR_BORDER));
    p.galley(r.center() - galley.size() / 2.0 - vec2(0.0, 1.0), galley, theme::TEXT);
}

type Combo = &'static [&'static str];
/// A group of shortcuts: its title and its rows (what, which keys).
type ShortcutGroup = (&'static str, Vec<(&'static str, Vec<Combo>)>);

impl ShellportApp {
    /// The keyboard shortcuts, grouped, with their keys as caps.
    pub(super) fn settings_shortcuts(&mut self, ui: &mut Ui) {
        let groups: Vec<ShortcutGroup> = vec![
            (
                tr("In the terminal"),
                vec![
                    (tr("Copy the selected text"), vec![&["Ctrl", "C"], &["Ctrl", "Shift", "C"]]),
                    (tr("Paste"), vec![&["Ctrl", "V"], &["Ctrl", "Shift", "V"]]),
                    (tr("A word back or forward in the command"), vec![&["Ctrl", "←"], &["Ctrl", "→"]]),
                    (tr("Delete the word before or after the cursor"), vec![&["Ctrl", "Backspace"], &["Ctrl", "Del"]]),
                    (tr("Pick a snippet"), vec![&["Ctrl", "Shift", "S"]]),
                    (tr("Broadcast typing to other tabs, or stop"), vec![&["Ctrl", "Shift", "B"]]),
                    (tr("Upload files to the host (SSH)"), vec![&["Drop files"]]),
                    (tr("Select everything (with the history)"), vec![&["Ctrl", "A"], &["Ctrl", "Shift", "A"]]),
                    (tr("Find in the history"), vec![&["Ctrl", "Shift", "F"]]),
                    (tr("Clear the screen and the history"), vec![&["Ctrl", "Shift", "K"]]),
                    (tr("Open a link"), vec![&["Ctrl", "Click"]]),
                    (tr("Extend the selection"), vec![&["Shift", "Click"]]),
                    (tr("Select while a program uses the mouse"), vec![&["Shift", "Drag"]]),
                    (tr("Bigger, smaller, normal text"), vec![&["Ctrl", "Plus"], &["Ctrl", "Minus"], &["Ctrl", "0"]]),
                    (tr("Scroll a page"), vec![&["Shift", "Page Up"], &["Shift", "Page Down"]]),
                ],
            ),
            (
                tr("Tabs and window"),
                vec![
                    (tr("Next or previous tab"), vec![&["Ctrl", "Tab"], &["Ctrl", "Shift", "Tab"]]),
                    (tr("New connection"), vec![&["Ctrl", "Shift", "T"]]),
                    (tr("Close the tab"), vec![&["Ctrl", "Shift", "W"]]),
                    (tr("New session beside it (up to 6 side by side)"), vec![&["Ctrl", "Shift", "D"]]),
                    (tr("Show a tab beside the others, or take it out again"), vec![&["Drag the tab"]]),
                    (tr("Go to tab 1 to 9"), vec![&["Ctrl", "Shift", "1…9"]]),
                    (tr("Open or close the assistant"), vec![&["Ctrl", "Shift", "I"]]),
                    (tr("Quick switcher for hosts, tabs, snippets and pages"), vec![&["Ctrl", "K"], &["Ctrl", "Shift", "P"]]),
                ],
            ),
            (
                tr("In the find bar"),
                vec![
                    (tr("Older or newer match"), vec![&["Enter"], &["Shift", "Enter"]]),
                    (tr("Match case, regular expression"), vec![&["Alt", "C"], &["Alt", "R"]]),
                    (tr("Close the find bar"), vec![&["Esc"]]),
                ],
            ),
        ];
        for (title, rows) in groups {
            crate::ui::layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::section_title(ui, title);
                egui::Grid::new(("shortcuts", title)).num_columns(2).spacing(vec2(28.0, 9.0)).min_col_width(240.0).show(ui, |ui| {
                    for (action, combos) in rows {
                        ui.label(RichText::new(action).size(14.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (i, combo) in combos.iter().enumerate() {
                                if i > 0 {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(tr("or")).size(12.5).color(theme::TEXT_DIM));
                                    ui.add_space(4.0);
                                }
                                for (k, key) in combo.iter().enumerate() {
                                    if k > 0 {
                                        ui.label(RichText::new("+").size(12.5).color(theme::TEXT_FAINT));
                                    }
                                    keycap(ui, key);
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
            });
            ui.add_space(14.0);
        }
        widgets::subtle(ui, tr("Ctrl+A goes to the shell when that is switched off under Keyboard."));
    }
}
