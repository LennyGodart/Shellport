//! Small windows for installing and uninstalling.

use egui::{vec2, Color32, RichText};
use crate::i18n::tr;

use super::{icons, theme, widgets};

pub enum SetupMode {
    Install,
    Uninstall,
}

enum Stage {
    Ask,
    Done(String),
    Failed(String),
}

pub struct SetupApp {
    mode: SetupMode,
    desktop: bool,
    start_menu: bool,
    launch: bool,
    remove_data: bool,
    stage: Stage,
    icon: Option<egui::TextureHandle>,
}

impl SetupApp {
    pub fn new(cc: &eframe::CreationContext<'_>, mode: SetupMode) -> Self {
        crate::i18n::set(crate::i18n::resolve(&crate::settings::Settings::load().language));
        theme::install_fonts(&cc.egui_ctx, crate::settings::TERMINAL_FONTS[0]);
        theme::apply(&cc.egui_ctx);
        let img = egui::ColorImage::from_rgba_unmultiplied([96, 96], &crate::icon::render(96));
        let icon = Some(cc.egui_ctx.load_texture("setup-icon", img, egui::TextureOptions::LINEAR));
        SetupApp { mode, desktop: true, start_menu: true, launch: true, remove_data: false, stage: Stage::Ask, icon }
    }
}

impl eframe::App for SetupApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::MAIN_BG).inner_margin(egui::Margin::same(28)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(t) = &self.icon {
                        ui.add(egui::Image::new(t).fit_to_exact_size(vec2(56.0, 56.0)));
                    }
                    ui.vertical(|ui| {
                        let title = match self.mode {
                            SetupMode::Install => tr("Install Shellport"),
                            SetupMode::Uninstall => tr("Uninstall Shellport"),
                        };
                        ui.label(RichText::new(title).family(theme::bold()).size(24.0));
                        ui.label(RichText::new(format!("Version {}", crate::update::CURRENT_VERSION)).color(theme::TEXT_DIM));
                    });
                });
                ui.add_space(18.0);
                match &self.stage {
                    Stage::Ask => match self.mode {
                        SetupMode::Install => {
                            ui.label(tr("SSH client with tabs, SFTP, tunnels, jump hosts and end-to-end encrypted sync with your own server."));
                            ui.add_space(6.0);
                            ui.label(RichText::new(crate::trf!("Installs for your user into {va}", va = crate::install::install_dir().display())).color(theme::TEXT_DIM).size(13.0));
                            ui.add_space(12.0);
                            ui.checkbox(&mut self.start_menu, tr("Start menu entry"));
                            ui.checkbox(&mut self.desktop, tr("Desktop shortcut"));
                            ui.checkbox(&mut self.launch, tr("Start Shellport when done"));
                            ui.add_space(18.0);
                            ui.horizontal(|ui| {
                                if widgets::primary(ui, tr("Install")).clicked() {
                                    let opts = crate::install::InstallOptions { desktop_shortcut: self.desktop, start_menu_shortcut: self.start_menu };
                                    self.stage = match crate::install::install(&opts) {
                                        Ok(p) => {
                                            if self.launch {
                                                crate::install::launch_installed();
                                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                            }
                                            Stage::Done(crate::trf!("Shellport is installed in {va}.", va = p.parent().map(|x| x.display().to_string()).unwrap_or_default()))
                                        }
                                        Err(e) => Stage::Failed(e.to_string()),
                                    };
                                }
                                if widgets::secondary(ui, tr("Cancel")).clicked() {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            });
                        }
                        SetupMode::Uninstall => {
                            ui.label(tr("Removes Shellport, its shortcuts and its entry in Installed apps."));
                            ui.add_space(10.0);
                            ui.checkbox(&mut self.remove_data, tr("Also delete my vault, settings and logs on this computer"));
                            if self.remove_data {
                                ui.label(RichText::new(tr("Data synced to your server stays there.")).color(theme::WARN).size(13.0));
                            }
                            ui.add_space(18.0);
                            ui.horizontal(|ui| {
                                if ui.add(egui::Button::new(RichText::new(tr("Uninstall")).color(Color32::WHITE)).fill(theme::ERROR).min_size(vec2(110.0, 34.0))).clicked() {
                                    self.stage = match crate::install::uninstall(self.remove_data) {
                                        Ok(()) => Stage::Done(tr("Shellport was removed.").into()),
                                        Err(e) => Stage::Failed(e.to_string()),
                                    };
                                }
                                if widgets::secondary(ui, tr("Cancel")).clicked() {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            });
                        }
                    },
                    Stage::Done(msg) => {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
                            icons::paint(ui.painter(), r, icons::Icon::Check, theme::OK);
                            ui.label(RichText::new(msg).size(16.0));
                        });
                        ui.add_space(14.0);
                        if widgets::primary(ui, tr("Close")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    Stage::Failed(msg) => {
                        ui.label(RichText::new(msg).color(theme::ERROR));
                        ui.add_space(14.0);
                        if widgets::secondary(ui, tr("Close")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                }
            });
    }
}
