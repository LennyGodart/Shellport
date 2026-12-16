//! Settings > Terminal and Keyboard.

use egui::{vec2, Color32, Ui};

use crate::app::ShellportApp;
use crate::ui::{layout, widgets};

use super::settings_dialogs::SettingsDialog;

impl ShellportApp {
    /// Settings > Terminal: how the terminal looks, how it behaves, which shell it starts.
    pub(super) fn settings_terminal(&mut self, ui: &mut Ui) {
        // the look
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Look", "");
            layout::row_with(ui, "Font", "", |ui| {
                let before = self.settings.terminal_font.clone();
                egui::ComboBox::from_id_salt("terminal-font-setting").selected_text(self.settings.terminal_font.clone()).show_ui(ui, |ui| {
                    for f in crate::settings::TERMINAL_FONTS {
                        ui.selectable_value(&mut self.settings.terminal_font, f.to_string(), *f);
                    }
                });
                if self.settings.terminal_font != before {
                    crate::ui::theme::install_fonts(ui.ctx(), &self.settings.terminal_font);
                }
            });
            layout::row_with(ui, "Font size", "", |ui| {
                // the original's range: 4 to 40
                ui.add(egui::Slider::new(&mut self.settings.font_size, 4.0..=40.0).step_by(1.0));
            });
            layout::row_with(ui, "Color scheme", "68 themes, light and dark", |ui| {
                egui::ComboBox::from_id_salt("scheme-setting").selected_text(self.settings.color_scheme.clone()).width(200.0).show_ui(ui, |ui| {
                    for s in crate::settings::COLOR_SCHEMES {
                        ui.selectable_value(&mut self.settings.color_scheme, s.name.to_string(), s.name);
                    }
                });
            });
            // a strip of the scheme: background and the sixteen colours
            let scheme = crate::settings::scheme(&self.settings.color_scheme);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 8.0, Color32::from_rgb(scheme.background[0], scheme.background[1], scheme.background[2]));
            let step = ((rect.width() - 24.0) / 16.0).min(30.0);
            for (i, c) in scheme.ansi.iter().enumerate() {
                let r = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0 + i as f32 * step, rect.top() + 12.0), vec2((step - 8.0).max(8.0), 20.0));
                ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
            }
            ui.add_space(8.0);
            layout::row_with(ui, "Cursor", "", |ui| {
                // right to left: the last one added is the leftmost
                for (s, l) in [
                    (crate::settings::CursorStyle::Bar, "Bar"),
                    (crate::settings::CursorStyle::Underline, "Underline"),
                    (crate::settings::CursorStyle::Block, "Block"),
                ] {
                    ui.selectable_value(&mut self.settings.cursor_style, s, crate::lang::tr(l));
                }
            });
            layout::row_toggle(ui, "Blinking cursor", "", &mut self.settings.cursor_blink);
        });
        ui.add_space(14.0);

        // behaviour
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Behaviour", "");
            layout::row_with(ui, "Scrollback lines", "How much of the output stays to scroll back through.", |ui| {
                ui.add(egui::DragValue::new(&mut self.settings.scrollback_lines).range(1000..=200_000).speed(500));
            });
            layout::row_toggle(ui, "Flash on bell", "The screen flashes briefly when a program rings the bell.", &mut self.settings.bell_flash);
            layout::row_toggle(ui, "Record sessions", "Keep a text copy of every session in the logs folder", &mut self.settings.session_logs);
        });
        ui.add_space(14.0);

        // the shell
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Shell", "For terminals on this computer and what is told to the host.");
            widgets::field(ui, "Local shell", &mut self.settings.local_shell, "PowerShell (default), cmd.exe, pwsh.exe, wsl.exe…");
            widgets::field(ui, "Terminal type", &mut self.settings.term_type, "xterm-256color");
            ui.add_space(4.0);
            widgets::subtle(ui, "Shortcuts and mouse options are under Keyboard.");
        });
    }

    /// Settings > Keyboard: shortcuts, copy and paste, the mouse, and the table of all shortcuts.
    pub(super) fn settings_keyboard(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Shortcuts", "");
            layout::row_toggle(
                ui,
                "Ctrl+A selects all text",
                "Off: Ctrl+A goes to the shell (\"start of line\"). Ctrl+Shift+A always selects all.",
                &mut self.settings.ctrl_a_selects_all,
            );
            layout::row_toggle(
                ui,
                "Tab and search shortcuts",
                "Ctrl+Shift+T new terminal, Ctrl+Shift+W close tab, Ctrl+Shift+F search, Ctrl+Tab next tab, Alt+1…9 jump to a tab",
                &mut self.settings.tab_shortcuts,
            );
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Copy and paste", "");
            layout::row_toggle(ui, "Copy text when selected", "Selected text goes to the clipboard right away", &mut self.settings.copy_on_select);
            layout::row_toggle(ui, "Selection ends after copying", "Ctrl+C removes the highlight", &mut self.settings.clear_selection_on_copy);
            layout::row_toggle(
                ui,
                "Ask before pasting several lines",
                "A shell that is not in bracketed-paste mode runs each pasted line at once. Shellport shows what you are about to paste first.",
                &mut self.settings.warn_multiline_paste,
            );
            layout::row_toggle(ui, "Right click pastes", "Instead of opening the menu", &mut self.settings.right_click_paste);
            layout::row_toggle(ui, "Middle click pastes", "Like on Linux terminals", &mut self.settings.middle_click_paste);
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Mouse", "");
            layout::row_with(ui, "Scroll speed", "How far the wheel scrolls the output.", |ui| {
                ui.add(egui::Slider::new(&mut self.settings.scroll_speed, 0.25..=4.0).step_by(0.25).suffix("×"));
            });
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "All shortcuts", "");
            if layout::row_action(ui, "Keyboard shortcuts", "Every shortcut of the terminal, the tabs and the find bar.", "Show…") {
                self.open_settings_dialog(SettingsDialog::Shortcuts);
            }
        });
    }
}
