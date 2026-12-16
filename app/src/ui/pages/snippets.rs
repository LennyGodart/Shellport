//! Snippets and snippet packages.

use egui::{vec2, Color32, RichText, Ui};
use crate::i18n::tr;

use crate::app::{Dialog, Editor, ShellportApp};
use crate::model::*;
use crate::ui::icons::{self, Icon};
use crate::ui::{anim, theme, widgets};

impl ShellportApp {
    pub fn page_snippets(&mut self, ui: &mut Ui) {
        self.page_header(ui, tr("Search snippets..."), false, |app, ui| {
            let (main, arrow) = widgets::split_button(ui, Icon::Plus, tr("New snippet"));
            if main.clicked() {
                app.editor = Some(Editor::Snippet { id: None, draft: Snippet { package_id: app.snippet_package_filter.clone(), ..Default::default() } });
            }
            let popup = ui.make_persistent_id("snippet-menu");
            egui::Popup::from_toggle_button_response(&arrow).id(popup).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                ui.set_min_width(200.0);
                if ui.button(tr("New snippet")).clicked() {
                    app.editor = Some(Editor::Snippet { id: None, draft: Snippet::default() });
                }
                if ui.button(tr("New package")).clicked() {
                    app.editor = Some(Editor::Package { id: None, draft: SnippetPackage::default() });
                }
                if ui.button("Add starter snippets").on_hover_text("A few useful ones: update the system safely in tmux, disk space, Docker, logs").clicked() {
                    app.add_starter_snippets();
                }
            });
        });
        let q = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 30, right: 30, top: 10, bottom: 24 }).show(ui, |ui| {
                let packages = self.vault.packages();
                if !packages.is_empty() {
                    widgets::section_title(ui, tr("Packages"));
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(self.snippet_package_filter.is_none(), tr("All")).clicked() {
                            self.snippet_package_filter = None;
                        }
                        for (pid, p) in &packages {
                            let r = ui.selectable_label(self.snippet_package_filter.as_deref() == Some(pid), &p.label);
                            if r.clicked() {
                                self.snippet_package_filter = Some(pid.clone());
                            }
                            let (pid2, p2) = (pid.clone(), p.clone());
                            r.context_menu(|ui| {
                                if ui.button(tr("Rename")).clicked() {
                                    self.editor = Some(Editor::Package { id: Some(pid2.clone()), draft: p2.clone() });
                                    ui.close();
                                }
                                if ui.button(tr("Delete")).clicked() {
                                    self.dialog = Some(Dialog::ConfirmDelete { id: pid2.clone(), what: crate::trf!("package \"{va}\"", va = p2.label) });
                                    ui.close();
                                }
                            });
                        }
                    });
                    ui.add_space(16.0);
                }
                widgets::section_title(ui, tr("Snippets"));
                let snippets: Vec<(Id, Snippet)> = self
                    .vault
                    .snippets()
                    .into_iter()
                    .filter(|(_, s)| self.snippet_package_filter.is_none() || s.package_id == self.snippet_package_filter)
                    .filter(|(_, s)| q.is_empty() || s.display_label().to_lowercase().contains(&q) || s.script.to_lowercase().contains(&q))
                    .collect();
                if snippets.is_empty() {
                    widgets::empty_state(ui, Icon::Snippet, tr("No snippets yet"), tr("Save commands you use often and run them on one or many hosts."));
                }
                let width = ui.available_width();
                let cols = (((width + 15.0) / 385.0).floor() as usize).max(1);
                let w = (width - 15.0 * (cols as f32 - 1.0)) / cols as f32;
                for row in snippets.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 15.0;
                        for (id, s) in row {
                            let first = s.script.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                            let r = widgets::card(ui, w, Color32::from_rgb(0x2b, 0x5d, 0x8a), Icon::Snippet, &s.display_label(), &first, None);
                            let run_rect = egui::Rect::from_center_size(egui::pos2(r.rect.right() - 24.0, r.rect.center().y), vec2(30.0, 30.0));
                            let run = ui.interact(run_rect, ui.scope_id().with(("run-snippet", id)), egui::Sense::click());
                            let shown = anim::hover(ui.ctx(), run.id.with("shown"), r.hovered() || run.hovered());
                            if shown > 0.0 {
                                ui.painter().rect_filled(run_rect, 7.0, anim::hover_fill(ui, &run, theme::BUTTON, theme::ACCENT).gamma_multiply(shown));
                                icons::paint(ui.painter(), run_rect.shrink(9.0), Icon::Play, Color32::WHITE.gamma_multiply(shown));
                            }
                            if run.clicked() {
                                self.dialog = Some(Dialog::RunSnippet { snippet_id: id.clone(), hosts: s.run_on.clone() });
                            } else if r.clicked() {
                                self.editor = Some(Editor::Snippet { id: Some(id.clone()), draft: s.clone() });
                            }
                        }
                    });
                    ui.add_space(11.0);
                }
            });
        });
    }

    pub fn snippet_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Snippet { id, draft }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut close = false;
        let mut save = false;
        let mut run = false;
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Edit snippet") } else { tr("New snippet") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Name"), &mut d.label, tr("Update packages"));
        ui.label(RichText::new(tr("Package")).color(theme::TEXT_DIM).size(13.0));
        let pkgs = self.vault.packages();
        let pl = d.package_id.as_deref().and_then(|p| pkgs.iter().find(|(i, _)| i == p)).map(|(_, p)| p.label.clone()).unwrap_or_else(|| tr("No package").into());
        egui::ComboBox::from_id_salt("snippet-pkg")
            .selected_text(pl)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut d.package_id, None, tr("No package"));
                for (pid, p) in &pkgs {
                    ui.selectable_value(&mut d.package_id, Some(pid.clone()), &p.label);
                }
            });
        ui.label(RichText::new(tr("Script")).color(theme::TEXT_DIM).size(13.0));
        ui.add(
            egui::TextEdit::multiline(&mut d.script)
                .font(egui::TextStyle::Monospace)
                .desired_rows(10)
                .desired_width(f32::INFINITY)
                .hint_text(tr("sudo apt update && sudo apt upgrade -y")),
        );
        widgets::subtle(ui, tr("Runs line by line in the remote shell, as if typed."));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            widgets::subtle(ui, "Write {{name}} (or {{name:default}}) where Shellport should ask for a value before the snippet runs.");
            let valid = !d.script.trim().is_empty();
            if ui.add_enabled(valid, egui::Button::new(RichText::new(tr("Save")).color(Color32::WHITE)).fill(theme::ACCENT).min_size(vec2(80.0, 34.0))).clicked() {
                save = true;
            }
            if ui.add_enabled(valid, egui::Button::new(tr("Save and run on…")).min_size(vec2(0.0, 34.0))).clicked() {
                save = true;
                run = true;
            }
            if id.is_some() && widgets::danger(ui, tr("Delete")).clicked() {
                delete = true;
            }
        });
        if let Some(Editor::Snippet { draft, .. }) = self.editor.as_mut() {
            *draft = d.clone();
        }
        if save {
            let hosts = d.run_on.clone();
            let sid = self.vault.put(id, ItemData::Snippet(d));
            self.editor = None;
            if run {
                self.dialog = Some(Dialog::RunSnippet { snippet_id: sid, hosts });
            }
        } else if delete {
            if let Some(i) = id {
                self.dialog = Some(Dialog::ConfirmDelete { id: i, what: tr("this snippet").into() });
            }
        } else if close {
            self.editor = None;
        }
    }

    pub fn package_editor(&mut self, ui: &mut Ui) {
        let Some(Editor::Package { id, draft }) = self.editor.as_mut() else { return };
        let id = id.clone();
        let mut d = draft.clone();
        let mut close = false;
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(if id.is_some() { tr("Rename package") } else { tr("New package") }).family(theme::bold()).size(21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 30.0, tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(8.0);
        widgets::field(ui, tr("Name"), &mut d.label, tr("Maintenance"));
        ui.add_space(12.0);
        if ui.add_enabled(!d.label.trim().is_empty(), egui::Button::new(RichText::new(tr("Save")).color(Color32::WHITE)).fill(theme::ACCENT).min_size(vec2(80.0, 34.0))).clicked() {
            save = true;
        }
        if let Some(Editor::Package { draft, .. }) = self.editor.as_mut() {
            *draft = d.clone();
        }
        if save {
            self.vault.put(id, ItemData::Package(d));
            self.editor = None;
        } else if close {
            self.editor = None;
        }
    }
}
