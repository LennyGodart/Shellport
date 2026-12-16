//! Settings: the page shell (navigation with a search) and the pages General, Features, Updates,
//! About and the AI topics. Sync, Server, Terminal, Keyboard and Security have files of their own.

use egui::{vec2, Color32, RichText, Ui};

use crate::app::ShellportApp;
use crate::i18n::tr;
use crate::lock::LockExt;
use crate::ui::icons::Icon;
use crate::ui::{layout, theme, widgets};

use super::settings_dialogs::SettingsDialog;

/// A topic of the settings: name, a line saying what is in it, an icon, and words the search
/// also finds it by. The numbers are stored (the AI panel's "Connect Claude" button opens 5, the
/// sync badge 3, the assistant's gear 10, the server notices 11), so new topics go at the end.
struct Topic {
    name: &'static str,
    hint: &'static str,
    icon: Icon,
    words: &'static str,
}

const TOPICS: &[Topic] = &[
    Topic { name: "General", hint: "Language, device name, hosts page, connections, downloads", icon: Icon::Gear, words: "language device name hosts list cards reconnect keepalive close tab download folder files detect os" },
    Topic { name: "Terminal", hint: "Font, colours, cursor, scrollback, shell", icon: Icon::Prompt, words: "font size colour color scheme theme cursor blink scrollback bell shell local term type record logs" },
    Topic { name: "Keyboard", hint: "Shortcuts, copy and paste, mouse", icon: Icon::Keyboard, words: "shortcut keys ctrl copy paste mouse scroll right click middle select tab" },
    Topic { name: "Sync", hint: "Your account and what is synced", icon: Icon::Cloud, words: "account sign in sign up password devices sync automatic secrets log out delete e-mail email" },
    Topic { name: "Security", hint: "App password, locking, certificates, backup", icon: Icon::Shield, words: "password lock unlock hello fingerprint certificate backup export import encrypted vault" },
    Topic { name: "Claude in the terminal", hint: "Claude in the side panel of a terminal", icon: Icon::Spark, words: "claude ai terminal panel api key model" },
    Topic { name: "AI agents", hint: "Let an AI agent use your hosts", icon: Icon::Chain, words: "agent mcp ai hosts sudo files confirm cursor codex" },
    Topic { name: "Updates", hint: "Updates of Shellport", icon: Icon::Download, words: "update version channel beta stable signing key check install" },
    Topic { name: "About", hint: "Version, folders, installation, reset", icon: Icon::File, words: "about version folder install uninstall reset defaults data" },
    Topic { name: "Features", hint: "Switch features on or off", icon: Icon::Squares, words: "features switch share docker wake on lan split view mascot favorites recent animations assistant octopus tmux quick switcher palette broadcast hint slow line" },
    Topic { name: "AI assistant", hint: "Ask questions in a panel, with the model you choose", icon: Icon::Sparkle, words: "assistant ai model provider ollama openai key local" },
    Topic { name: "Server", hint: "Set up, update or remove your own server", icon: Icon::Hosts, words: "server docker setup install update https domain proxy nginx caddy truenas remove publish nas" },
    Topic { name: "Plugins", hint: "Fixed jobs for your servers, for you, your programs and AI", icon: Icon::Grid, words: "plugin plugins script skript extension erweiterung job mcp agent" },
];

/// The plugins topic.
const PLUGINS: usize = 12;

/// The groups of the navigation: heading and the topics in it.
const GROUPS: &[(&str, &[usize])] = &[
    ("App", &[0, 9, 1, 2]),
    ("Sync & server", &[3, 11]),
    ("Security", &[4]),
    ("Artificial intelligence", &[10, 5, 6, PLUGINS]),
    ("Shellport", &[7, 8]),
];

/// Below this width the topics are a row of buttons above the page, as
/// before, so narrow windows keep their room.
const NAV_MIN_WIDTH: f32 = 780.0;

/// Whether a topic fits what was typed in the search (name, hint and words, also in German).
fn topic_matches(i: usize, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let t = &TOPICS[i];
    format!("{} {} {} {} {}", t.name, t.hint, crate::lang::tr(t.name), crate::lang::tr(t.hint), t.words).to_lowercase().contains(&q)
}

/// A topic button of the settings page.
fn settings_pill(ui: &mut Ui, text: &str, active: bool) -> egui::Response {
    let font = egui::FontId::new(14.0, if active { theme::bold() } else { egui::FontFamily::Proportional });
    let galley = ui.painter().layout_no_wrap(crate::lang::tr(text).to_string(), font, theme::TEXT);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, 32.0), egui::Sense::click());
    // fades between resting, hovered and chosen
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let on = ui.ctx().animate_bool_with_time(resp.id.with("on"), active, 0.15);
    let base = Color32::from_rgb(0x28, 0x2b, 0x3d);
    let fill = theme_mix(theme_mix(Color32::TRANSPARENT, base, hover), theme::ACCENT, on);
    ui.painter().rect_filled(rect, 16.0, fill);
    let text_color = if active { Color32::WHITE } else { theme::TEXT_DIM.gamma_multiply(1.0 + hover * 0.4) };
    ui.painter().galley(egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0), galley, text_color);
    resp
}

fn theme_mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

impl ShellportApp {
    pub fn page_settings(&mut self, ui: &mut Ui) {
        self.poll_server_setup();
        if self.server_setup.running {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
        // one topic at a time instead of one long page
        let tab_id = egui::Id::unique("settings-tab");
        let search_id = egui::Id::unique("settings-search");
        let mut tab: usize = ui.data(|m| m.get_temp(tab_id).unwrap_or(0)).min(TOPICS.len() - 1);
        let mut query: String = ui.data(|m| m.get_temp(search_id).unwrap_or_default());
        let wide = ui.available_width() >= NAV_MIN_WIDTH;
        // searching: the topics that fit; the open one jumps to the first of them when it does not
        let plugins_on = self.settings.feature_plugins;
        let shown = |i: usize| i != PLUGINS || plugins_on;
        if !shown(tab) {
            tab = 0;
        }
        let found: Vec<usize> = (0..TOPICS.len()).filter(|&i| shown(i) && topic_matches(i, &query)).collect();
        if !query.trim().is_empty() && !found.contains(&tab) {
            if let Some(&first) = found.first() {
                tab = first;
            }
        }
        if wide {
            // the navigation stays in place while the page scrolls
            egui::Panel::left("settings-nav")
                .exact_size(244.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 10, top: 20, bottom: 12 }))
                .show(ui, |ui| {
                    ui.label(RichText::new(crate::lang::tr("Settings")).family(theme::bold()).size(26.0));
                    ui.add_space(10.0);
                    search_field(ui, &mut query);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        if query.trim().is_empty() {
                            for (group, topics) in GROUPS {
                                layout::nav_header(ui, group);
                                for &i in topics.iter().filter(|&&i| shown(i)) {
                                    if layout::nav_item(ui, TOPICS[i].icon, TOPICS[i].name, tab == i).on_hover_text(crate::lang::tr(TOPICS[i].hint)).clicked() {
                                        tab = i;
                                    }
                                }
                            }
                        } else {
                            ui.add_space(10.0);
                            if found.is_empty() {
                                ui.label(RichText::new(tr("Nothing found.")).color(theme::TEXT_DIM));
                            }
                            for &i in &found {
                                if layout::nav_item(ui, TOPICS[i].icon, TOPICS[i].name, tab == i).on_hover_text(crate::lang::tr(TOPICS[i].hint)).clicked() {
                                    tab = i;
                                }
                            }
                        }
                    });
                });
        }
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let margin = if wide {
                    egui::Margin { left: 10, right: 30, top: 24, bottom: 30 }
                } else {
                    egui::Margin { left: 30, right: 30, top: 20, bottom: 30 }
                };
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    // set_max_width can widen the area, so never past what is there
                    ui.set_max_width(ui.available_width().min(if wide { 760.0 } else { 860.0 }));
                    let topic = &TOPICS[tab];
                    if wide {
                        ui.label(RichText::new(crate::lang::tr(topic.name)).family(theme::bold()).size(24.0));
                        ui.add_space(1.0);
                        widgets::subtle(ui, topic.hint);
                    } else {
                        ui.label(RichText::new(crate::lang::tr("Settings")).family(theme::bold()).size(26.0));
                        ui.add_space(10.0);
                        search_field(ui, &mut query);
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            // in the order of the navigation, not by index
                            for i in GROUPS.iter().flat_map(|(_, t)| t.iter().copied()).filter(|i| found.contains(i)) {
                                if settings_pill(ui, TOPICS[i].name, tab == i).on_hover_text(crate::lang::tr(TOPICS[i].hint)).clicked() {
                                    tab = i;
                                }
                            }
                        });
                    }
                    ui.add_space(16.0);
                    match tab {
                        0 => self.settings_general(ui),
                        1 => self.settings_terminal(ui),
                        2 => self.settings_keyboard(ui),
                        3 => self.settings_sync(ui),
                        4 => self.settings_security(ui),
                        5 => self.settings_ai_assistant(ui),
                        6 => self.settings_agents(ui),
                        7 => self.settings_updates(ui),
                        8 => self.settings_about(ui),
                        9 => self.settings_features(ui),
                        10 => self.settings_assistant(ui),
                        PLUGINS => self.settings_plugins(ui),
                        _ => self.settings_server(ui),
                    }
                });
            });
        });
        ui.data_mut(|m| {
            m.insert_temp(tab_id, tab);
            m.insert_temp(search_id, query);
        });
    }

    /// Settings > General.
    fn settings_general(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Language and device", "");
            layout::row_with(ui, "Language", "The language of menus and messages. Texts without a translation stay English.", |ui| {
                let before = self.settings.language.clone();
                let shown = crate::lang::LANGUAGES.iter().find(|(c, _)| *c == self.settings.language).map(|(_, n)| *n).unwrap_or("English");
                egui::ComboBox::from_id_salt("language").selected_text(shown).show_ui(ui, |ui| {
                    for (code, name) in crate::lang::LANGUAGES {
                        ui.selectable_value(&mut self.settings.language, code.to_string(), *name);
                    }
                });
                if self.settings.language != before {
                    crate::lang::set(&self.settings.language);
                }
            });
            layout::row_with(ui, "Device name", "Shown in your server's device list, so you can tell your computers apart.", |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.settings.device_name).hint_text("Shellport on my PC").desired_width(210.0).margin(vec2(10.0, 7.0)));
            });
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Hosts", "");
            layout::row_toggle(ui, "Show hosts as a list", "Instead of cards", &mut self.settings.hosts_as_list);
            layout::row_toggle(ui, "Detect the host's operating system", "Shows its logo on the host card (Debian, Ubuntu, Fedora…)", &mut self.settings.detect_os);
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Connections", "");
            layout::row_toggle(ui, "Ask before closing a running session", "A tab with a live connection asks first", &mut self.settings.confirm_close_tab);
            layout::row_toggle(
                ui,
                "Reconnect automatically",
                "When the line to a host breaks, Shellport connects again by itself (up to 5 tries). A session you ended with exit stays ended.",
                &mut self.settings.auto_reconnect,
            );
            layout::row_with(ui, "Keepalive", "Seconds between signs of life that keep idle connections from being dropped by routers and firewalls. 0 = off.", |ui| {
                ui.add(egui::DragValue::new(&mut self.settings.keepalive_secs).range(0..=3600).suffix(" s"));
            });
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "Files",
                "Downloads in SFTP go to this folder. Empty: the system's Downloads folder. Pasting on the left side (Ctrl+V) puts files into the folder open there.",
            );
            let system = {
                let mut s = self.settings.clone();
                s.download_dir.clear();
                s.download_folder()
            };
            ui.horizontal(|ui| {
                let w = ui.available_width() - 230.0;
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.download_dir)
                        .hint_text(RichText::new(system.display().to_string()).color(theme::TEXT_FAINT))
                        .margin(vec2(10.0, 7.0))
                        .desired_width(w.max(160.0)),
                );
                if widgets::secondary(ui, "Choose…").clicked() {
                    let start = self.settings.download_folder();
                    if let Some(dir) = rfd::FileDialog::new().set_title(tr("Download folder")).set_directory(&start).pick_folder() {
                        self.settings.download_dir = dir.display().to_string();
                    }
                }
                if !self.settings.download_dir.trim().is_empty() && widgets::secondary(ui, "Default").clicked() {
                    self.settings.download_dir.clear();
                }
            });
        });
    }

    /// Settings > Features: one switch per feature, everything on by default; what is off
    /// disappears.
    fn settings_features(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "Features",
                "Everything is on by default. Switch off what you do not use: its buttons and menu entries disappear. Nothing is deleted, and it comes back when you switch it on again.",
            );
            layout::row_toggle(ui, "Share a session", "Let a helper join a terminal with a code or a link, also in a browser. Off: no share buttons and no joining.", &mut self.settings.feature_share);
            layout::row_toggle(ui, "AI assistant", "The assistant panel and \"Explain what is on screen\" in the terminal menu.", &mut self.settings.feature_assistant);
            layout::row_toggle(ui, "Docker", "The Docker view of a host: containers, start, stop, logs.", &mut self.settings.feature_docker);
            layout::row_toggle(ui, "Wake-on-LAN", "Waking a host that is switched off, from the host menu.", &mut self.settings.feature_wol);
            layout::row_toggle(ui, "Split view", "Several sessions side by side in one window.", &mut self.settings.feature_split);
            layout::row_toggle(ui, "Plugins", "Fixed jobs for your servers that you set up yourself. Off: no plugin page, no entries in the host menu, and no plugin runs for AI or other programs.", &mut self.settings.feature_plugins);
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Terminal and sessions", "");
            layout::row_toggle(
                ui,
                "tmux",
                "The tmux entry in the host menu, the offer after a lost line, and attaching tmux at login, so a running command survives a dropped line. Off: Shellport never starts tmux (the hosts you marked keep it for when you switch this on again).",
                &mut self.settings.feature_tmux,
            );
            layout::row_toggle(ui, "Quick switcher", "Ctrl+K on the pages and Ctrl+Shift+P everywhere: one search field for hosts, tabs, snippets and pages.", &mut self.settings.feature_palette);
            layout::row_toggle(ui, "Type into several tabs at once", "Ctrl+Shift+B and the terminal menu: what you type goes to every tab that takes part, with a red warning bar.", &mut self.settings.feature_broadcast);
            layout::row_toggle(ui, "Note when the line is slow", "A small note in the corner of the terminal when you type and nothing comes back for a few seconds. Not shown in full-screen programs.", &mut self.settings.line_hint);
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Hosts page and look", "");
            layout::row_toggle(ui, "Recently connected", "A row with the hosts you connected to last, at the top of the Hosts page.", &mut self.settings.show_recent_hosts);
            layout::row_toggle(ui, "Favorites", "A row with your favourite hosts (right click a host to add it).", &mut self.settings.show_favorite_hosts);
            layout::row_toggle(ui, "Hosts inside group cards", "The first hosts of a group are listed on its card.", &mut self.settings.show_group_previews);
            layout::row_toggle(
                ui,
                "Show which hosts answer",
                "While the Hosts page is open, Shellport tries every 45 seconds to connect to each host's SSH port (nothing is sent) and shows a small dot: green answers, red does not. Hosts behind a jump host or proxy are skipped.",
                &mut self.settings.host_status_dots,
            );
            layout::row_toggle(ui, "Offer the last session's tabs", "At start, Shellport asks whether to reopen the hosts that were open when you closed it. It never connects by itself.", &mut self.settings.restore_tabs);
            layout::row_toggle(ui, "Animations", "Short transitions for pages, panels, dialogs and hover colours. Off: everything switches instantly.", &mut self.settings.animations);
            layout::row_toggle(ui, "Shelly, the little octopus", "Lives at the bottom of the Hosts page when there is room: walks around, types, sleeps. Click it, pick it up and carry it around. Off: it stays away.", &mut self.settings.mascot);
            if self.settings.mascot {
                layout::row_toggle(ui, "Shelly: calm", "Only quiet things and long pauses, no flying and no shooting.", &mut self.settings.mascot_calm);
            }
        });
    }

    /// The assistant of the window: any model, local or online, chosen by provider.
    fn settings_assistant(&mut self, ui: &mut Ui) {
        use crate::assistant;
        // the model list asked for in the background
        if let Some(rx) = &self.assistant.models_job {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.assistant.models_status = Some(Ok(if list.is_empty() { tr("The server offers no models yet.").into() } else { crate::trf!("{va} model(s) found: pick one below.", va = list.len()) }));
                    self.assistant.models = list;
                    self.assistant.models_job = None;
                }
                Ok(Err(e)) => {
                    self.assistant.models_status = Some(Err(e));
                    self.assistant.models.clear();
                    self.assistant.models_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(200)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.assistant.models_job = None,
            }
        }
        // the chosen provider's key, read once
        if self.assistant.key_input.as_ref().map(|(p, _)| p) != Some(&self.settings.ai_provider) {
            let key = assistant::load_key(&self.settings.ai_provider);
            self.assistant.key_input = Some((self.settings.ai_provider.clone(), key));
        }
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_title(ui, tr("AI assistant"));
            widgets::subtle(
                ui,
                tr("Ask about servers, error messages and commands in the assistant's panel (Ctrl+Shift+I, or the star in the window bar). The answers come from the model you choose here: one on your computer or network, or an online service."),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(tr("Provider"));
                egui::ComboBox::from_id_salt("ai-provider").selected_text(self.settings.ai_provider.clone()).width(260.0).show_ui(ui, |ui| {
                    for p in assistant::PRESETS {
                        let label = if p.local { format!("{}  · local", p.name) } else { p.name.to_string() };
                        if ui.selectable_label(self.settings.ai_provider == p.name, label).clicked() && self.settings.ai_provider != p.name {
                            self.settings.ai_provider = p.name.to_string();
                            if !p.base_url.is_empty() {
                                self.settings.ai_base_url = p.base_url.to_string();
                            }
                            self.settings.ai_model.clear();
                            self.assistant.models.clear();
                            self.assistant.models_status = None;
                        }
                    }
                });
            });
            let preset = assistant::preset_named(&self.settings.ai_provider);
            widgets::field(ui, tr("Address"), &mut self.settings.ai_base_url, "http://localhost:11434/v1");
            let needs_key = preset.is_none_or(|p| p.needs_key);
            let other = preset.is_none_or(|p| p.name == assistant::OTHER);
            if needs_key || other {
                if let Some((provider, key)) = self.assistant.key_input.as_mut() {
                    ui.label(RichText::new(if needs_key { tr("API key") } else { tr("API key (if the server wants one)") }).color(theme::TEXT_DIM));
                    let r = ui.add(
                        egui::TextEdit::singleline(key)
                            .password(true)
                            .hint_text(RichText::new(tr("kept on this computer only, protected by Windows")).color(theme::TEXT_FAINT))
                            .desired_width(f32::INFINITY),
                    );
                    if r.changed() {
                        assistant::save_key(provider, key);
                    }
                }
            }
            ui.label(RichText::new(tr("Model")).color(theme::TEXT_DIM));
            ui.horizontal(|ui| {
                let hint = preset.map_or("", |p| p.model_hint);
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.ai_model)
                        .hint_text(RichText::new(hint).color(theme::TEXT_FAINT))
                        .desired_width((ui.available_width() - 120.0).max(120.0)),
                );
                let busy = self.assistant.models_job.is_some();
                if ui.add_enabled(!busy, egui::Button::new(tr("Load models"))).on_hover_text(tr("Asks the server which models it has (this also checks the address and the key)")).clicked() {
                    let cfg = assistant::Config::from_settings(&self.settings);
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(assistant::provider::list_models(&cfg));
                        ctx.request_repaint();
                    });
                    self.assistant.models_job = Some(rx);
                    self.assistant.models_status = None;
                }
                if busy {
                    ui.spinner();
                }
            });
            if !self.assistant.models.is_empty() {
                let shown = if self.settings.ai_model.is_empty() { "Pick a model…".to_string() } else { self.settings.ai_model.clone() };
                egui::ComboBox::from_id_salt("ai-models").selected_text(shown).width(320.0).height(320.0).show_ui(ui, |ui| {
                    for m in &self.assistant.models {
                        if ui.selectable_label(self.settings.ai_model == *m, m).clicked() {
                            self.settings.ai_model = m.clone();
                        }
                    }
                });
            }
            match &self.assistant.models_status {
                Some(Ok(t)) => {
                    ui.label(RichText::new(t).color(theme::OK).size(13.0));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(theme::ERROR).size(13.0));
                }
                None => {}
            }
            if preset.is_some_and(|p| p.local) {
                widgets::subtle(
                    ui,
                    tr("Local models need no key. To let the assistant work on your hosts, pick one that can use tools (Qwen 2.5 or 3, Llama 3.1 or newer, Mistral Nemo …); others can only answer."),
                );
            }
        });
    }

    /// Claude in the terminal panel: how to sign in, the model and what it may do.
    fn settings_ai_assistant(&mut self, ui: &mut Ui) {
        self.ai.ensure_key();
        let found = ui.data(|m| m.get_temp::<Option<String>>(egui::Id::unique("claude-found")));
        let status: (&str, Color32) = if self.settings.ai_login == "claude" {
            match &found {
                Some(Some(_)) => ("Connected: Claude account", theme::OK),
                Some(None) => ("Claude Code not found", theme::ERROR),
                None => ("Claude account", theme::ACCENT_HOVER),
            }
        } else if self.ai.key.is_some() {
            ("Ready: API key saved", theme::OK)
        } else {
            ("No key saved yet", theme::WARN)
        };
        layout::hero(
            ui,
            Icon::Spark,
            theme::ACCENT,
            "Claude in your terminal",
            "Talk to Claude in the side panel of a terminal (the star button). It sees what you allow and suggests commands; nothing runs unless you press \"Type and run\", and risky commands are never run for you.",
            Some(status),
        );
        ui.add_space(14.0);

        // how to sign in
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Connection", "Sign in with your Claude account, or use an Anthropic API key.");
            layout::segmented(ui, &mut self.settings.ai_login, &[("claude", "Claude account"), ("key", "API key")]);
            ui.add_space(10.0);
            if self.settings.ai_login == "claude" {
                widgets::subtle(
                    ui,
                    "No key needed. Shellport asks the Claude program (Claude Code) on this PC, where you sign in with your own Claude account once. Your login stays there; Shellport never sees it.",
                );
                ui.add_space(6.0);
                match &found {
                    Some(Some(v)) => {
                        ui.label(RichText::new(format!("Claude Code found ({v}). If it asks for a login when you use it, open a terminal, type claude and sign in with /login.")).color(theme::OK));
                    }
                    Some(None) => {
                        ui.label(RichText::new("Claude Code was not found on this PC. Install it (claude.ai/download), sign in there once, then check again.").color(theme::ERROR));
                    }
                    None => {}
                }
                ui.add_space(6.0);
                if widgets::secondary(ui, "Check for Claude on this PC").clicked() {
                    let v = crate::ai::claude_installed();
                    ui.data_mut(|m| m.insert_temp(egui::Id::unique("claude-found"), v));
                }
            } else {
                let mut show = ui.data(|m| m.get_temp::<bool>(egui::Id::unique("ai-key-show")).unwrap_or(false));
                let hint = if self.ai.key.is_some() { "a key is saved (type a new one to replace it)" } else { "sk-ant-…" };
                widgets::password_field(ui, "API key", &mut self.ai.key_input, hint, &mut show);
                ui.data_mut(|m| m.insert_temp(egui::Id::unique("ai-key-show"), show));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.ai.key_input.trim().is_empty(), egui::Button::new(RichText::new("Save key").color(Color32::WHITE).family(theme::bold())).fill(theme::ACCENT).corner_radius(8).min_size(vec2(0.0, 32.0))).clicked() {
                        let key = std::mem::take(&mut self.ai.key_input);
                        match self.ai.save_key(&key) {
                            Ok(()) => self.toast("API key saved."),
                            Err(e) => self.toast_err(&format!("The key could not be saved: {e}")),
                        }
                    }
                    if self.ai.key.is_some() && widgets::secondary(ui, "Remove key").clicked() {
                        let _ = self.ai.save_key("");
                        self.toast("API key removed.");
                    }
                });
                ui.add_space(4.0);
                widgets::subtle(ui, "The key stays on this computer in a protected file.");
            }
        });
        ui.add_space(14.0);

        // the model and what the assistant may do
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Behaviour", "Which model answers, what it sees and whether it may act.");
            layout::row_with(ui, "Model", "The Claude model that answers your questions.", |ui| {
                egui::ComboBox::from_id_salt("ai-model").selected_text(self.settings.ai_model.clone()).show_ui(ui, |ui| {
                    for m in crate::ai::MODELS {
                        ui.selectable_value(&mut self.settings.ai_model, m.to_string(), *m);
                    }
                });
            });
            layout::row_toggle(
                ui,
                "Allow Claude to run commands by itself",
                "Adds a tick box \"Let Claude run commands itself\" to the panel. When ticked, Claude types its commands into the terminal, you watch them run, it reads the output and carries on (at most 10 in a row; risky commands are never run; Stop ends it). The output on screen is sent to the AI service. Off by default.",
                &mut self.settings.ai_autorun,
            );
            layout::row_toggle(
                ui,
                "Send the terminal text along",
                "Adds the last lines of the terminal to each question, so answers fit what you see. Whatever is on screen is sent to the AI service.",
                &mut self.settings.ai_send_screen,
            );
        });
    }

    fn settings_agents(&mut self, ui: &mut Ui) {
        let on = self.settings.agent_access;
        let status: (&str, Color32) = if on { ("On", theme::OK) } else { ("Off", theme::TEXT_DIM) };
        layout::hero(
            ui,
            Icon::Chain,
            Color32::from_rgb(0x6a, 0x4f, 0xd8),
            "Let agents use your hosts",
            "Let an AI agent (Claude Code, Codex, Cursor or any MCP client) use your saved hosts: it can list them, run commands and copy files. Passwords and keys stay inside Shellport; the agent only sees names and addresses.",
            Some(status),
        );
        ui.add_space(14.0);

        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Access", "Who may do what, and with which hosts.");
            layout::row_toggle(ui, "Allow AI agents", "Off by default", &mut self.settings.agent_access);
            if self.app_password_set && self.settings.agent_access {
                if self.settings.agent_after_close {
                    widgets::subtle(ui, "With an app password, agents can work once you have unlocked Shellport, even after you close it or it locks itself. Restarting the PC or locking Shellport yourself stops them at once.");
                } else {
                    widgets::subtle(ui, "With an app password, agents can work while Shellport is open and unlocked. Locking or closing Shellport stops them at once.");
                }
                ui.add_space(6.0);
                layout::row_toggle(
                    ui,
                    "Let agents go on after Shellport is closed",
                    "After you unlock Shellport once, agents keep working even when it is closed or locks itself when idle, until you restart the PC or lock Shellport yourself. The key then stays on this PC, protected by Windows for your user only.",
                    &mut self.settings.agent_after_close,
                );
            }
            if self.settings.agent_access {
                layout::row_toggle(
                    ui,
                    "Ask me before every command",
                    "Shows a confirmation window with the host and command",
                    &mut self.settings.agent_confirm,
                );
                layout::row_toggle(ui, "All hosts", "Otherwise only the hosts ticked below", &mut self.settings.agent_all_hosts);
                if !self.settings.agent_all_hosts {
                    egui::Frame::new().fill(theme::INSET).corner_radius(9).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (id, h) in self.vault.hosts() {
                            let mut on = self.settings.agent_hosts.contains(&id);
                            if ui.checkbox(&mut on, format!("{}  ({})", h.display_label(), h.address)).changed() {
                                if on {
                                    self.settings.agent_hosts.push(id.clone());
                                } else {
                                    self.settings.agent_hosts.retain(|x| *x != id);
                                }
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
                layout::row_toggle(ui, "Allow file transfers", "Upload and download through SFTP", &mut self.settings.agent_files);
                layout::row_toggle(
                    ui,
                    "Allow sudo requests",
                    "An agent can ask to run one command with administrator rights (sudo). You are asked for every single command, even when the confirmation above is off, and the agent never sees a password.",
                    &mut self.settings.agent_sudo,
                );
            }
        });

        if self.settings.agent_access {
            ui.add_space(14.0);
            layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                layout::card_title(
                    ui,
                    "Rights per host",
                    "Read only: agents can only look (status, logs, files, commands that only read). Normal: they can change things, and ask first when the confirmation above is on. Full: they do not ask (sudo is still asked every time). A host follows its group unless it has its own setting.",
                );
                let groups = self.vault.groups();
                let hosts: Vec<(String, crate::model::Host)> = self.vault.hosts().into_iter().filter(|(id, _)| self.settings.agent_all_hosts || self.settings.agent_hosts.contains(id)).collect();
                if groups.is_empty() && hosts.is_empty() {
                    widgets::subtle(ui, "No hosts are shared with agents yet.");
                }
                // what each would follow without a setting of its own
                let group_rows: Vec<(String, String, crate::settings::AgentLevel)> =
                    groups.iter().map(|(gid, g)| (gid.clone(), g.label.clone(), crate::agent_more::group_level(&self.vault, &self.settings.agent_levels, g.parent_id.as_deref()))).collect();
                let host_rows: Vec<(String, String, crate::settings::AgentLevel)> = hosts
                    .iter()
                    .map(|(hid, h)| (hid.clone(), crate::trf!("{va}  ({vb})", va = h.display_label(), vb = h.address), crate::agent_more::group_level(&self.vault, &self.settings.agent_levels, h.group_id.as_deref())))
                    .collect();
                let levels = &mut self.settings.agent_levels;
                let mut level_row = |ui: &mut Ui, key: &str, label: &str, inherited: crate::settings::AgentLevel| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).color(theme::TEXT).size(13.5));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let cur = levels.get(key).copied();
                            let inherited_text = crate::trf!("Inherited ({va})", va = tr(inherited.label()));
                            let text = match cur {
                                Some(l) => tr(l.label()).to_string(),
                                None => inherited_text.clone(),
                            };
                            egui::ComboBox::from_id_salt(("agent-level", key.to_string())).selected_text(text).width(170.0).show_ui(ui, |ui| {
                                if ui.selectable_label(cur.is_none(), inherited_text).clicked() {
                                    levels.remove(key);
                                }
                                for l in [crate::settings::AgentLevel::ReadOnly, crate::settings::AgentLevel::Normal, crate::settings::AgentLevel::Full] {
                                    if ui.selectable_label(cur == Some(l), tr(l.label())).clicked() {
                                        levels.insert(key.to_string(), l);
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(4.0);
                };
                if !group_rows.is_empty() {
                    ui.label(RichText::new(tr("Groups")).family(theme::bold()).size(13.5));
                    ui.add_space(4.0);
                    for (gid, label, inherited) in &group_rows {
                        level_row(ui, gid, label, *inherited);
                    }
                    ui.add_space(8.0);
                }
                if !host_rows.is_empty() {
                    ui.label(RichText::new(tr("Hosts")).family(theme::bold()).size(13.5));
                    ui.add_space(4.0);
                    for (hid, label, inherited) in &host_rows {
                        level_row(ui, hid, label, *inherited);
                    }
                }
            });
        }

        if self.settings.agent_access {
            ui.add_space(14.0);
            layout::settings_card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                layout::card_title(ui, "Connect your agent", "Copy the line for your agent, or the JSON for other MCP clients.");
                let exe = if crate::install::is_installed() { crate::install::installed_exe() } else { crate::paths::exe_path() };
                let exe_s = exe.display().to_string();
                // `--scope user`: without it Claude Code knows the server only in the folder the line was run in
                let cli = format!("claude mcp add --scope user shellport -- \"{exe_s}\" --mcp");
                let json = format!(
                    "{{\n  \"mcpServers\": {{\n    \"shellport\": {{ \"command\": \"{}\", \"args\": [\"--mcp\"] }}\n  }}\n}}",
                    exe_s.replace('\\', "\\\\")
                );
                ui.label(RichText::new("Claude Code").family(theme::bold()).size(13.5));
                ui.add_space(4.0);
                layout::code_box(ui, &cli);
                ui.add_space(12.0);
                ui.label(RichText::new("Claude Desktop and other MCP clients (JSON config)").family(theme::bold()).size(13.5));
                ui.add_space(4.0);
                if let Some(dir) = dirs::config_dir() {
                    let file = dir.join("Claude").join("claude_desktop_config.json").display().to_string();
                    widgets::subtle(ui, &crate::trf!("The Claude Desktop app does not see what Claude Code has added. Quit it completely, add this to {va} (keep what is already there), then start it again.", va = file));
                    ui.add_space(4.0);
                }
                layout::code_box(ui, &json);
                ui.add_space(10.0);
                widgets::subtle(ui, "Agent commands are listed under Logs (protocol \"agent\"). Hosts need a saved host key: connect once yourself first.");
            });
        }
    }

    /// Settings > Updates: the updates of Shellport itself.
    fn settings_updates(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Shellport updates", &crate::trf!("Installed version {va}", va = crate::update::CURRENT_VERSION));
            layout::row_toggle(ui, "Check for updates automatically", "Every few hours, from your update server (your sync server unless set below)", &mut self.settings.check_updates);
            if self.settings.check_updates {
                layout::row_toggle(
                    ui,
                    "Install updates by itself",
                    "A found update is installed right after Shellport starts, before any session is open. Otherwise the Update button appears at the top.",
                    &mut self.settings.auto_install_updates,
                );
            }
            layout::row_with(ui, "Channel", "Beta gets new versions earlier.", |ui| {
                layout::segmented(ui, &mut self.settings.update_channel, &[("stable", "Stable"), ("beta", "Beta")]);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.update.checking, egui::Button::new(crate::lang::tr("Check now"))).clicked() {
                    self.check_updates(true);
                }
                if self.update.checking {
                    ui.spinner();
                }
                if let Some(m) = self.update.available.clone() {
                    let b = egui::Button::new(RichText::new(crate::trf!("Install {va}", va = m.version)).color(Color32::WHITE)).fill(theme::ACCENT);
                    if ui.add_enabled(!self.update.downloading, b).clicked() {
                        self.download_update();
                    }
                }
            });
            if !self.update.status.is_empty() {
                widgets::subtle(ui, &self.update.status.clone());
            }
            if let Some(m) = &self.update.available {
                if !m.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(m.notes.clone()).size(13.0));
                }
            }
            if self.update.downloading {
                let (d, t) = *self.update.progress.locked();
                ui.add(egui::ProgressBar::new(if t > 0 { d as f32 / t as f32 } else { 0.0 }).show_percentage());
            }
        });
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Advanced", "");
            if layout::row_action(ui, "Update server and signature", "Only if you run your own update server or sign your releases.", "Change…") {
                self.open_settings_dialog(SettingsDialog::UpdateAdvanced);
            }
        });
    }

    /// Settings > About.
    fn settings_about(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(
                ui,
                "Shellport",
                "SSH, SFTP, tunnels, jump hosts, console sharing and end-to-end encrypted sync with your own server. No subscriptions, no limits.",
            );
            ui.label(RichText::new(crate::trf!("Version {va}", va = crate::update::CURRENT_VERSION)).family(theme::bold()));
            ui.add_space(8.0);
            let dir = crate::paths::data_dir();
            layout::row_with(ui, "Data folder", &dir.display().to_string(), |ui| {
                if widgets::secondary(ui, "Open").clicked() {
                    let _ = crate::paths::open_with_system(&dir);
                }
            });
        });
        ui.add_space(14.0);
        self.settings_install(ui);
        ui.add_space(14.0);
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Reset", "");
            if layout::row_action_danger(ui, "Reset settings", "Puts every setting back to how it was at the first start. Hosts, keys and your account stay.", "Reset…") {
                self.open_settings_dialog(SettingsDialog::ResetSettings);
            }
        });
    }

    /// Installing and uninstalling (About).
    fn settings_install(&mut self, ui: &mut Ui) {
        layout::settings_card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            layout::card_title(ui, "Installation", "");
            if !cfg!(windows) {
                ui.label(format!("Running from {}", crate::paths::exe_path().display()));
                widgets::subtle(
                    ui,
                    "On Linux, Shellport comes as a .deb package (Debian, Ubuntu, Mint), an .rpm (Fedora) or as a folder with install.sh for other distributions. Remove it with your package manager or uninstall.sh.",
                );
                return;
            }
            if crate::install::running_installed() {
                ui.label(format!("Installed in {}", crate::install::install_dir().display()));
                widgets::subtle(ui, "Remove Shellport from Windows Settings → Apps, or here.");
                if widgets::danger(ui, "Uninstall Shellport…").clicked() {
                    let _ = std::process::Command::new(crate::install::installed_exe()).arg("--uninstall").spawn();
                }
            } else {
                ui.label("Shellport runs without installation from this folder.");
                widgets::subtle(ui, "Installing adds it to the Start menu, keeps it up to date and lists it under Apps (no administrator rights needed).");
                if widgets::primary(ui, "Install on this computer").clicked() {
                    let opts = crate::install::InstallOptions { desktop_shortcut: true, start_menu_shortcut: true };
                    match crate::install::install(&opts) {
                        Ok(p) => {
                            self.toast(&format!("Installed to {}", p.display()));
                            self.save_all();
                            crate::install::launch_installed();
                            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => self.toast_err(&format!("Installation failed: {e}")),
                    }
                }
            }
        });
    }
}

/// The search field above the topics.
fn search_field(ui: &mut Ui, query: &mut String) {
    ui.add(
        egui::TextEdit::singleline(query)
            .hint_text(RichText::new(tr("Search settings")).color(theme::TEXT_FAINT))
            .margin(vec2(10.0, 7.0))
            .desired_width(f32::INFINITY),
    );
}
