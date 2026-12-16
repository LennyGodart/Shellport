//! Settings > Plugins: the only place where a plugin is set up, allowed or
//! removed. Also the plugins' entries in the menu of a host.

use std::time::{Duration, Instant};

use egui::{vec2, RichText, Ui};

use crate::agent::looks_destructive;
use crate::app::ShellportApp;
use crate::i18n::tr;
use crate::model::Host;
use crate::plugins::{self, Action, Grants, Plugin};
use crate::settings::AgentLevel;
use crate::ui::icons::Icon;
use crate::ui::layout::{self, Choice};
use crate::ui::{theme, widgets};

#[derive(Default)]
pub struct PluginsUi {
    /// What was read from disk last, and when.
    loaded: Option<(Instant, Vec<(String, Result<Plugin, String>)>, Grants)>,
    dialog: Option<PluginDialog>,
}

enum PluginDialog {
    /// Reading a plugin, and allowing it as it is shown. `keep`: a new version keeps what
    /// was allowed per host for the one before.
    Review { plugin: Plugin, keep: bool },
    /// On which hosts it runs without asking.
    Hosts(String),
    Remove(String),
}

/// How long what was read from disk is used before it is read again.
const FRESH: Duration = Duration::from_secs(3);

impl ShellportApp {
    fn plugins_loaded(&mut self) -> (Vec<(String, Result<Plugin, String>)>, Grants) {
        let stale = self.plugins_ui.loaded.as_ref().is_none_or(|(at, _, _)| at.elapsed() > FRESH);
        if stale {
            self.plugins_ui.loaded = Some((Instant::now(), plugins::all(), plugins::load_grants(self.vault.local_key())));
        }
        let (_, list, grants) = self.plugins_ui.loaded.as_ref().expect("just loaded");
        (list.clone(), grants.clone())
    }

    fn change_grants(&mut self, change: impl FnOnce(&mut Grants)) -> bool {
        let key = self.vault.local_key();
        let mut grants = plugins::load_grants(key);
        change(&mut grants);
        self.plugins_ui.loaded = None;
        match plugins::save_grants(key, &grants) {
            Ok(()) => true,
            Err(e) => {
                self.toast(&crate::trf!("That could not be saved: {va}", va = e));
                false
            }
        }
    }

    pub(crate) fn settings_plugins(&mut self, ui: &mut Ui) {
        let (list, grants) = self.plugins_loaded();
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "Your plugins",
                "A plugin is one fixed job for your servers, for example showing what fills the disk: a script that runs on the server and, if it wants, a program on this PC that reads the answer. Nothing is installed on the server. A plugin does nothing until you set it up here, and it asks before it runs until you allow it for a server.",
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::primary(ui, tr("Add a plugin…")).clicked() {
                    self.add_plugin();
                }
                if widgets::secondary(ui, tr("Open the plugins folder")).clicked() {
                    let dir = plugins::dir();
                    let _ = std::fs::create_dir_all(&dir);
                    if let Err(e) = crate::paths::open_with_system(&dir) {
                        self.toast(&crate::trf!("The folder could not be opened: {va}", va = e));
                    }
                }
            });
        });
        if !self.settings.agent_access {
            ui.add_space(14.0);
            layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                if layout::row_action(ui, "AI agents are switched off", "Plugins run for AI and for other programs only while AI agents are allowed.", "Open AI agents") {
                    self.open_settings_tab(6);
                }
            });
        }
        if list.is_empty() {
            ui.add_space(18.0);
            widgets::subtle(ui, tr("No plugins yet. A plugin is a folder with a plugin.json and its script."));
        }
        for (folder, loaded) in list {
            ui.add_space(14.0);
            layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                match loaded {
                    Err(why) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&folder).family(theme::bold()).size(15.5));
                            layout::chip(ui, tr("Cannot be read"), theme::ERROR);
                        });
                        ui.add(egui::Label::new(RichText::new(why).size(13.0).color(theme::TEXT_DIM)).wrap());
                        ui.add_space(6.0);
                        if widgets::secondary(ui, tr("Remove…")).clicked() {
                            self.plugins_ui.dialog = Some(PluginDialog::Remove(folder.clone()));
                        }
                    }
                    Ok(plugin) => {
                        let approval = grants.plugins.get(&plugin.manifest.id).filter(|a| !a.hash.is_empty());
                        let (state, color) = match approval {
                            None => (tr("Not set up"), theme::TEXT_DIM),
                            Some(a) if a.hash != plugin.hash => (tr("Changed since you allowed it"), theme::WARN),
                            Some(_) => (tr("Set up"), theme::OK),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&plugin.manifest.name).family(theme::bold()).size(15.5));
                            if !plugin.manifest.version.is_empty() {
                                ui.label(RichText::new(&plugin.manifest.version).size(12.5).color(theme::TEXT_FAINT));
                            }
                            layout::chip(ui, state, color);
                        });
                        if !plugin.manifest.description.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&plugin.manifest.description).size(13.0).color(theme::TEXT_DIM)).wrap());
                        }
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            let review = match approval {
                                None => widgets::primary(ui, tr("Read and set up…")),
                                Some(a) if a.hash != plugin.hash => widgets::primary(ui, tr("Look at the change…")),
                                Some(_) => widgets::secondary(ui, tr("Look at the script…")),
                            };
                            if review.clicked() {
                                self.plugins_ui.dialog = Some(PluginDialog::Review { plugin: plugin.clone(), keep: true });
                            }
                            if approval.is_some() && widgets::secondary(ui, tr("Servers…")).clicked() {
                                self.plugins_ui.dialog = Some(PluginDialog::Hosts(plugin.manifest.id.clone()));
                            }
                            if widgets::secondary(ui, tr("Remove…")).clicked() {
                                self.plugins_ui.dialog = Some(PluginDialog::Remove(plugin.manifest.id.clone()));
                            }
                        });
                    }
                }
            });
        }
    }

    fn add_plugin(&mut self) {
        let Some(folder) = rfd::FileDialog::new().set_title(tr("Folder with the plugin")).pick_folder() else { return };
        match plugins::add_from(&folder) {
            Ok(plugin) => {
                self.plugins_ui.loaded = None;
                self.plugins_ui.dialog = Some(PluginDialog::Review { plugin, keep: true });
                self.request_sync();
            }
            Err(e) => self.toast(&crate::trf!("The plugin was not added: {va}", va = e)),
        }
    }

    /// Draws the open plugin dialog, if any.
    pub(crate) fn show_plugin_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.plugins_ui.dialog.take() else { return };
        let keep = match &mut dialog {
            PluginDialog::Review { plugin, keep } => self.dlg_plugin_review(ctx, plugin, keep),
            PluginDialog::Hosts(id) => self.dlg_plugin_hosts(ctx, id),
            PluginDialog::Remove(id) => self.dlg_plugin_remove(ctx, id),
        };
        if keep && self.plugins_ui.dialog.is_none() {
            self.plugins_ui.dialog = Some(dialog);
        }
    }

    /// The plugins folder changed under the page (the sync put something there).
    pub(crate) fn plugins_changed_on_disk(&mut self) {
        self.plugins_ui.loaded = None;
    }

    fn dlg_plugin_review(&mut self, ctx: &egui::Context, plugin: &Plugin, keep: &mut bool) -> bool {
        let grants = plugins::load_grants(self.vault.local_key());
        let approved = grants.plugins.get(&plugin.manifest.id).filter(|a| !a.hash.is_empty()).cloned();
        let same = approved.as_ref().is_some_and(|a| a.hash == plugin.hash);
        // the servers something was allowed for, under the version before
        let mut allowed_on: Vec<String> = Vec::new();
        if let Some(a) = approved.as_ref().filter(|_| !same) {
            allowed_on = a.hosts.iter().filter(|(_, r)| r.always || r.read_only_ok).filter_map(|(id, _)| self.vault.host(id).map(|h| h.display_label().to_string())).collect();
            allowed_on.sort_by_key(|n| n.to_lowercase());
        }
        layout::dialog(ctx, "plugin-review", "Plugin", 600.0, |ui| {
            ui.label(RichText::new(&plugin.manifest.name).family(theme::bold()).size(16.0));
            if !plugin.manifest.description.is_empty() {
                ui.add(egui::Label::new(RichText::new(&plugin.manifest.description).size(13.0).color(theme::TEXT_DIM)).wrap());
            }
            if approved.is_some() && !same {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(tr("This plugin is not the version you allowed. Its script, its description or its program on this PC changed. If you allow the new version, every server asks again.")).size(13.0).color(theme::WARN)).wrap());
            }
            let room = (ctx.content_rect().height() - 290.0).max(160.0);
            egui::ScrollArea::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                for action in &plugin.manifest.actions {
                    let script = plugin.scripts.get(&action.script).map(String::as_str).unwrap_or_default();
                    let before = approved.as_ref().filter(|_| !same).and_then(|a| a.scripts.get(&action.script)).filter(|old| old.as_str() != script);
                    action_review(ui, action, script, before);
                }
            });
            if !allowed_on.is_empty() {
                ui.add_space(8.0);
                ui.checkbox(keep, RichText::new(crate::trf!("Keep what I allowed for {va}", va = allowed_on.join(", "))).size(13.0))
                    .on_hover_text(tr("The new version then runs there like the old one did, without asking where you chose Always."));
            }
            if same {
                ui.add_space(10.0);
                return ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| !widgets::primary(ui, tr("Done")).clicked()).inner;
            }
            let ok = if approved.is_some() { tr("Allow this version") } else { tr("Set up") };
            match layout::dialog_buttons(ui, ok, true, false) {
                Choice::Ok => {
                    // what is allowed is what was on the screen, not what the folder holds by now
                    if plugins::find(&plugin.manifest.id).map(|p| p.hash).ok().as_deref() != Some(plugin.hash.as_str()) {
                        self.toast(tr("The plugin changed while you were reading it. Look at it again."));
                    } else if self.change_grants(|g| if *keep && !allowed_on.is_empty() { g.set_up_keeping(plugin) } else { g.set_up(plugin) }) {
                        self.toast(&crate::trf!("{va} is set up. It asks before it runs.", va = plugin.manifest.name));
                    }
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    fn dlg_plugin_hosts(&mut self, ctx: &egui::Context, id: &str) -> bool {
        let (list, grants) = self.plugins_loaded();
        let Some(plugin) = list.into_iter().find_map(|(folder, p)| p.ok().filter(|_| folder == id)) else { return false };
        let approval = grants.plugins.get(id).cloned().unwrap_or_default();
        let mut hosts = self.vault.hosts();
        hosts.sort_by_cached_key(|(_, h)| h.display_label().to_lowercase());
        layout::dialog(ctx, "plugin-hosts", "Servers for this plugin", 520.0, |ui| {
            widgets::subtle(ui, tr("\"Always\" lets the plugin run on that server without asking, for AI and for other programs. It ends by itself when the plugin changes."));
            if approval.hash != plugin.hash {
                ui.add(egui::Label::new(RichText::new(tr("The plugin changed since you allowed it, so every server asks at the moment.")).size(13.0).color(theme::WARN)).wrap());
            }
            ui.add_space(6.0);
            let room = (ctx.content_rect().height() - 260.0).max(140.0);
            egui::ScrollArea::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                if hosts.is_empty() {
                    widgets::subtle(ui, tr("You have no servers yet."));
                }
                for (host_id, host) in &hosts {
                    let rule = approval.hosts.get(host_id).copied().unwrap_or_default();
                    let shared = crate::agent::allowed(&self.settings, host_id);
                    let read_only = crate::agent_more::level_for(&self.vault, &self.settings, host_id) == AgentLevel::ReadOnly;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(host.display_label()).size(14.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !shared {
                                ui.label(RichText::new(tr("not shared with AI")).size(12.5).color(theme::TEXT_FAINT));
                                return;
                            }
                            let mut value = if rule.always { "always" } else { "ask" }.to_string();
                            ui.push_id(host_id, |ui| {
                                if layout::segmented(ui, &mut value, &[("ask", "Ask every time"), ("always", "Always")]) {
                                    let always = value == "always";
                                    self.change_grants(|g| g.set_always(&plugin, host_id, always));
                                }
                            });
                        });
                    });
                    if shared && read_only {
                        let mut ok = rule.read_only_ok;
                        if ui.checkbox(&mut ok, RichText::new(tr("This server is read only for AI. Allow this plugin there anyway")).size(12.5).color(theme::TEXT_DIM)).changed() {
                            self.change_grants(|g| g.set_read_only_ok(&plugin, host_id, ok));
                        }
                    }
                    ui.add_space(4.0);
                }
            });
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| !widgets::primary(ui, tr("Done")).clicked()).inner
        })
    }

    fn dlg_plugin_remove(&mut self, ctx: &egui::Context, id: &str) -> bool {
        layout::dialog(ctx, "plugin-remove", "Remove the plugin", 460.0, |ui| {
            let folder = plugins::dir().join(id);
            widgets::subtle(ui, &crate::trf!("This deletes the folder {va} from this PC, and what you allowed for it. Your servers are not touched.", va = folder.display()));
            if self.sync.account.is_some() && self.settings.sync_plugins {
                ui.add(egui::Label::new(RichText::new(tr("Plugins are synced: it also disappears from your other devices.")).size(13.0).color(theme::WARN)).wrap());
            }
            match layout::dialog_buttons(ui, tr("Remove"), true, true) {
                Choice::Ok => {
                    match plugins::remove(id) {
                        Ok(()) => {
                            self.change_grants(|g| {
                                g.plugins.remove(id);
                            });
                            self.request_sync();
                        }
                        Err(e) => self.toast(&crate::trf!("The plugin could not be removed: {va}", va = e)),
                    }
                    self.plugins_ui.loaded = None;
                    false
                }
                Choice::Cancel => false,
                Choice::Nothing => true,
            }
        })
    }

    /// The plugins' entries in the menu of a host: every set-up action that has a program to open.
    pub(crate) fn plugin_menu(&mut self, ui: &mut Ui, host: &Host) {
        if !self.settings.feature_plugins {
            return;
        }
        let (list, grants) = self.plugins_loaded();
        for plugin in list.into_iter().filter_map(|(_, p)| p.ok()) {
            let Some(approval) = grants.plugins.get(&plugin.manifest.id).filter(|a| !a.hash.is_empty()) else { continue };
            for action in &plugin.manifest.actions {
                let Some(argv) = &action.open else { continue };
                if ui.button(&action.title).on_hover_text(&plugin.manifest.name).clicked() {
                    // checked again now: the menu may show what was read a moment ago
                    let now = plugins::find(&plugin.manifest.id).map(|p| p.hash).ok();
                    if now.as_deref() != Some(approval.hash.as_str()) {
                        self.toast(tr("This plugin changed since you allowed it. Look at it in Settings, Plugins first."));
                    } else if let Err(e) = open_program(argv, action, host.display_label()) {
                        self.toast(&crate::trf!("The program could not be started: {va}", va = e));
                    }
                    ui.close();
                }
            }
        }
    }

    /// For pictures of the settings: a sample plugin, and its review open when asked for.
    pub(crate) fn demo_plugins(&mut self, dialog: &str) {
        if self.plugins_ui.loaded.is_some() || self.plugins_ui.dialog.is_some() {
            return;
        }
        let dir = plugins::dir().join("disk");
        if !dir.exists() {
            let _ = std::fs::create_dir_all(&dir);
            let manifest = serde_json::json!({
                "id": "disk", "name": "Speicherplatz", "version": "1.0.0",
                "description": "Zeigt, was auf dem Server den Platz belegt.",
                "actions": [{"id": "scan", "title": "Speicherplatz anzeigen", "script": "scan.sh", "sudo": true, "read_only": true,
                    "params": [{"name": "path", "type": "path", "default": "/"}]}]
            });
            let _ = std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&manifest).unwrap_or_default());
            let _ = std::fs::write(dir.join("scan.sh"), "#!/bin/sh\n# the ten biggest folders below $1\ndu -x -d 1 -k \"$1\" 2>/dev/null | sort -rn | head -n 10\n");
        }
        if let Ok(p) = plugins::find("disk") {
            match dialog {
                "plugin-review" => self.plugins_ui.dialog = Some(PluginDialog::Review { plugin: p, keep: true }),
                "plugin-servers" => {
                    // some servers shared with AI, one allowed always, one read only
                    self.settings.agent_access = true;
                    self.settings.agent_all_hosts = true;
                    let mut hosts = self.vault.hosts();
                    hosts.sort_by_cached_key(|(_, h)| h.display_label().to_lowercase());
                    let mut grants = Grants::default();
                    grants.set_up(&p);
                    if let Some((id, _)) = hosts.first() {
                        grants.set_always(&p, id, true);
                    }
                    if let Some((id, _)) = hosts.get(2) {
                        self.settings.agent_levels.insert(id.clone(), AgentLevel::ReadOnly);
                    }
                    self.plugins_ui.loaded = Some((Instant::now() + Duration::from_secs(600), plugins::all(), grants));
                    self.plugins_ui.dialog = Some(PluginDialog::Hosts("disk".into()));
                }
                _ => {}
            }
        }
    }
}

fn action_review(ui: &mut Ui, action: &Action, script: &str, before: Option<&String>) {
    ui.add_space(10.0);
    egui::Frame::new().fill(theme::INSET).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(&action.title).family(theme::bold()).size(14.0));
        if !action.description.is_empty() {
            ui.add(egui::Label::new(RichText::new(&action.description).size(12.5).color(theme::TEXT_DIM)).wrap());
        }
        ui.add_space(2.0);
        let fact = |ui: &mut Ui, icon: Icon, color: egui::Color32, text: &str| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                crate::ui::icons::paint(ui.painter(), r, icon, color);
                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(color)).wrap());
            });
        };
        if action.sudo {
            fact(ui, Icon::Shield, theme::ERROR, tr("Runs on the server with administrator rights (sudo)."));
        } else {
            fact(ui, Icon::Terminal, theme::TEXT_DIM, tr("Runs on the server without administrator rights."));
        }
        if action.read_only {
            fact(ui, Icon::File, theme::TEXT_DIM, tr("It says it only reads. Shellport cannot check that: the script below is what counts."));
        }
        match &action.handler {
            Some(argv) => fact(ui, Icon::Play, theme::TEXT, &crate::trf!("Starts on this PC: {va}", va = argv.join(" "))),
            None => fact(ui, Icon::Check, theme::TEXT_DIM, tr("Starts nothing on this PC.")),
        }
        if let Some(argv) = &action.open {
            fact(ui, Icon::Play, theme::TEXT, &crate::trf!("A right click on a server can start: {va}", va = argv.join(" ")));
        }
        if looks_destructive(script) {
            fact(ui, Icon::Warning, theme::ERROR, tr("This script contains commands that can delete data or stop the system."));
        }
        ui.add_space(4.0);
        let title = if before.is_some() { crate::trf!("What changed in {va}", va = action.script) } else { action.script.clone() };
        ui.label(RichText::new(title).size(12.0).color(theme::TEXT_FAINT));
        egui::Frame::new().fill(theme::PANEL).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt(("plugin-script", &action.id)).max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
                match before {
                    Some(old) => ui.add(egui::Label::new(crate::ui::agent_ask::diff_text(&plugins::diff(old, script))).wrap().selectable(true)),
                    None => ui.add(egui::Label::new(RichText::new(script).monospace().size(12.5).color(theme::TEXT)).wrap().selectable(true)),
                };
            });
        });
    });
}

/// Starts the program behind a menu entry. The host and the path are each part of one argument;
/// no shell reads them.
fn open_program(argv: &[String], action: &Action, host: &str) -> std::io::Result<()> {
    let args = open_args(argv, action, host);
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(args);
    if let Some(dir) = std::path::Path::new(&argv[0]).parent() {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn open_args(argv: &[String], action: &Action, host: &str) -> Vec<String> {
    let path = action
        .params
        .iter()
        .find(|p| p.name == "path")
        .and_then(|p| p.default.as_ref())
        .and_then(|d| d.as_str())
        .unwrap_or("/");
    argv.iter()
        .skip(1)
        .map(|a| {
            // one pass: a host called "{path}" stays a host name
            let mut out = String::new();
            let mut rest = a.as_str();
            while let Some(i) = rest.find('{') {
                out.push_str(&rest[..i]);
                rest = &rest[i..];
                if let Some(after) = rest.strip_prefix("{host}") {
                    out.push_str(host);
                    rest = after;
                } else if let Some(after) = rest.strip_prefix("{path}") {
                    out.push_str(path);
                    rest = after;
                } else {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
            out.push_str(rest);
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_path_stay_inside_their_argument() {
        let action: Action = serde_json::from_value(serde_json::json!({"id": "scan", "title": "Scan", "script": "s.sh", "params": [{"name": "path", "type": "path", "default": "/volume1"}]})).unwrap();
        let argv: Vec<String> = ["C:/wizgui.exe", "{host}:{path}", "--fixed", "{other}"].iter().map(|s| s.to_string()).collect();
        assert_eq!(open_args(&argv, &action, "My NAS\" & calc"), ["My NAS\" & calc:/volume1", "--fixed", "{other}"]);
        assert_eq!(open_args(&argv, &action, "{path}")[0], "{path}:/volume1");
    }
}
