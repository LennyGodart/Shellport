//! The assistant's panel (Ctrl+Shift+I, or the button in the window bar):
//! the conversation, the question before an action, and the field to write
//! in. Commands in its answers can be copied or pasted into the terminal.

use std::sync::mpsc::{Receiver, Sender};
use crate::i18n::tr;

use egui::text::LayoutJob;
use egui::{vec2, Color32, FontId, Key, RichText, TextFormat, Ui};

use crate::agent::Ask;
use crate::lock::LockExt;
use crate::app::{Screen, ShellportApp, TabSource};
use crate::assistant::{self, Config, Event, Job, ToolCall, Turn};
use crate::ui::icons::{self, Icon};
use crate::ui::{theme, widgets};

/// What the panel lists: the conversation, and notes between its turns.
pub enum Entry {
    Turn(Turn),
    Note(String),
    Error(String),
}

#[derive(Default)]
pub struct AssistantUi {
    pub open: bool,
    pub entries: Vec<Entry>,
    pub input: String,
    pub job: Option<Job>,
    /// An action waiting for the person's yes or no.
    pub pending: Option<(Ask, Sender<bool>)>,
    pub focus_input: bool,
    // the settings page: the key being edited (provider, key), the models
    // the server offers and how asking for them went
    pub key_input: Option<(String, String)>,
    pub models: Vec<String>,
    pub models_job: Option<Receiver<Result<Vec<String>, String>>>,
    pub models_status: Option<Result<String, String>>,
}

impl AssistantUi {
    /// The conversation as the model is told it.
    pub fn history(&self) -> Vec<Turn> {
        self.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Turn(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    /// Stops what runs and forgets the question (it counts as no).
    pub fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
        self.pending = None;
    }
}

/// What the person did in the panel.
enum Action {
    Send,
    Stop,
    Clear,
    Settings,
    Close,
    Answer(bool),
    Paste(String),
}

/// A text in pieces: prose, and code between ``` fences (with the language
/// named after the opening fence).
#[derive(Debug, PartialEq)]
pub enum Block {
    Text(String),
    Code { lang: String, code: String },
}

pub fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut prose = String::new();
    let mut code: Option<(String, String)> = None;
    for line in text.lines() {
        let fence = line.trim_start().strip_prefix("```");
        match (&mut code, fence) {
            (None, Some(lang)) => {
                if !prose.trim().is_empty() {
                    out.push(Block::Text(prose.trim_end().to_string()));
                }
                prose.clear();
                code = Some((lang.trim().to_string(), String::new()));
            }
            (Some(_), Some(_)) => {
                let (lang, body) = code.take().unwrap_or_default();
                out.push(Block::Code { lang, code: body.trim_end_matches('\n').to_string() });
            }
            (Some((_, body)), None) => {
                body.push_str(line);
                body.push('\n');
            }
            (None, None) => {
                prose.push_str(line);
                prose.push('\n');
            }
        }
    }
    // an answer cut off inside a code block still shows the code
    if let Some((lang, body)) = code {
        out.push(Block::Code { lang, code: body.trim_end_matches('\n').to_string() });
    }
    if !prose.trim().is_empty() {
        out.push(Block::Text(prose.trim_end().to_string()));
    }
    out
}

/// One line of prose with **bold** and `code`; "# " headings are bold and
/// "- " items get a bullet.
fn prose_job(text: &str, width: f32) -> LayoutJob {
    let mut job = LayoutJob { wrap: egui::text::TextWrapping { max_width: width, ..Default::default() }, ..Default::default() };
    let plain = TextFormat { font_id: FontId::proportional(14.0), color: theme::TEXT, ..Default::default() };
    let bold = TextFormat { font_id: FontId::new(14.0, theme::bold()), color: theme::TEXT, ..Default::default() };
    let code = TextFormat { font_id: FontId::monospace(13.0), color: Color32::from_rgb(0xe6, 0xc0, 0x7b), background: Color32::from_rgb(0x16, 0x18, 0x28), ..Default::default() };
    for (n, raw) in text.lines().enumerate() {
        if n > 0 {
            job.append("\n", 0.0, plain.clone());
        }
        let trimmed = raw.trim_start();
        let (line, heading) = match trimmed.strip_prefix('#') {
            Some(rest) => (rest.trim_start_matches('#').trim_start(), true),
            None => (raw, false),
        };
        let line = match line.trim_start().strip_prefix("- ").or_else(|| line.trim_start().strip_prefix("* ")) {
            Some(item) => {
                job.append("•  ", 0.0, plain.clone());
                item
            }
            None => line,
        };
        // split at ** and `
        let mut is_bold = heading;
        let mut is_code = false;
        let mut piece = String::new();
        let mut chars = line.chars().peekable();
        let flush = |job: &mut LayoutJob, piece: &mut String, b: bool, c: bool| {
            if !piece.is_empty() {
                job.append(piece, 0.0, if c { code.clone() } else if b { bold.clone() } else { plain.clone() });
                piece.clear();
            }
        };
        while let Some(ch) = chars.next() {
            if ch == '`' {
                flush(&mut job, &mut piece, is_bold, is_code);
                is_code = !is_code;
            } else if ch == '*' && !is_code && chars.peek() == Some(&'*') {
                chars.next();
                flush(&mut job, &mut piece, is_bold, is_code);
                is_bold = !is_bold;
            } else {
                piece.push(ch);
            }
        }
        flush(&mut job, &mut piece, is_bold, is_code);
    }
    job
}

/// A tool call in a few words.
pub fn describe_call(c: &ToolCall) -> String {
    let a = |k: &str| c.arguments.get(k).and_then(|v| v.as_str()).unwrap_or("?").to_string();
    match c.name.as_str() {
        "list_hosts" => tr("Looks at the shared hosts").into(),
        "list_snippets" => tr("Looks at the snippets").into(),
        "list_port_forwards" => tr("Looks at the port forwarding rules").into(),
        "run_command" => crate::trf!("Runs on {va}: {vb}", va = a("host"), vb = a("command")),
        "run_snippet" => crate::trf!("Runs the snippet {va} on {vb}", va = a("snippet"), vb = a("host")),
        "upload_file" => crate::trf!("Uploads {va} to {vb}:{vc}", va = a("local_path"), vb = a("host"), vc = a("remote_path")),
        "download_file" => crate::trf!("Downloads {va}:{vb} to {vc}", va = a("host"), vb = a("remote_path"), vc = a("local_path")),
        other => crate::trf!("Uses {other}", other = other),
    }
}

/// The first words of a tool's answer, for its folded header.
fn output_summary(output: &str, is_error: bool) -> String {
    let first = output.lines().next().unwrap_or_default();
    if first.starts_with("exit status:") {
        first.replace("exit status:", "exit")
    } else if output.contains("declined") {
        "declined".into()
    } else if is_error {
        tr("did not work").into()
    } else {
        "answer".into()
    }
}

const CODE_BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x28);

fn code_block(ui: &mut Ui, lang: &str, code: &str, can_paste: bool, actions: &mut Vec<Action>) {
    egui::Frame::new().fill(CODE_BG).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !lang.is_empty() {
            ui.label(RichText::new(lang).size(11.0).color(theme::TEXT_FAINT));
        }
        ui.add(egui::Label::new(RichText::new(code).monospace().size(12.5).color(theme::TEXT)).wrap().selectable(true));
        ui.horizontal(|ui| {
            if ui.small_button(tr("Copy")).clicked() {
                ui.ctx().copy_text(code.to_string());
            }
            if can_paste && ui.small_button(tr("Paste into terminal")).on_hover_text(tr("Into the open terminal, without Enter")).clicked() {
                actions.push(Action::Paste(code.to_string()));
            }
        });
    });
}

impl ShellportApp {
    /// What the assistant is told about where the person is.
    fn assistant_context(&self) -> String {
        let Screen::Tab(id) = self.screen else { return String::new() };
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return String::new() };
        let place = match &tab.source {
            TabSource::Host { host_id, .. } => self.vault.host(host_id).map(|h| crate::trf!("{va} ({vb})", va = h.display_label(), vb = h.address)),
            TabSource::Quick(t) => Some(crate::trf!("{va} ({vb})", va = t.label, vb = t.address)),
            // told to the model, in English like the rest of its prompt
            TabSource::Local => Some("this computer's own shell".into()),
            _ => None,
        };
        place.map(|p| format!("The person is looking at a terminal on {p}.")).unwrap_or_default()
    }

    fn assistant_send(&mut self, ctx: &egui::Context) {
        let text = self.assistant.input.trim().to_string();
        if text.is_empty() || self.assistant.job.is_some() {
            return;
        }
        let config = Config::from_settings(&self.settings);
        if !config.is_ready() {
            self.assistant.entries.push(Entry::Error(tr("Choose a provider and a model in Settings → AI first.").into()));
            return;
        }
        self.assistant.input.clear();
        self.assistant.entries.push(Entry::Turn(Turn::User(text)));
        let req = assistant::Request {
            config,
            history: self.assistant.history(),
            settings: self.settings.clone(),
            vault: self.vault.snapshot(),
            rt: self.rt.handle().clone(),
            context: self.assistant_context(),
            ctx: ctx.clone(),
        };
        self.assistant.job = Some(assistant::start(req));
    }

    /// Takes in what the conversation in the background reports.
    pub fn poll_assistant(&mut self) {
        let Some(job) = &self.assistant.job else { return };
        let mut finished = false;
        while let Ok(ev) = job.events.try_recv() {
            match ev {
                Event::Turn(t) => self.assistant.entries.push(Entry::Turn(t)),
                Event::Note(n) => self.assistant.entries.push(Entry::Note(n)),
                Event::Ask { ask, reply } => {
                    self.assistant.pending = Some((ask, reply));
                    // a question needs the panel
                    self.assistant.open = true;
                }
                Event::Failed(e) => {
                    self.assistant.entries.push(Entry::Error(e));
                    finished = true;
                }
                Event::Done => finished = true,
            }
        }
        if finished {
            self.assistant.job = None;
            self.assistant.pending = None;
        }
    }

    /// Pastes text into the terminal with the keyboard focus, the way a
    /// paste from the clipboard goes (asking first for several lines).
    pub fn paste_into_terminal(&mut self, text: String) {
        let Some(id) = self.focused_tab() else {
            self.toast_err(tr("Open a terminal first."));
            return;
        };
        let settings = self.settings.clone();
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            let bracketed = tab.handle.state.locked().parser.screen().bracketed_paste();
            if crate::ui::terminal_view::paste_needs_confirmation(&text, bracketed, &settings) {
                tab.view.pending_paste = Some(text);
            } else {
                tab.handle.send(crate::ui::terminal_view::paste_bytes(&text, bracketed));
            }
            tab.view.want_focus = true;
        }
    }

    pub fn assistant_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let mut actions: Vec<Action> = Vec::new();
        let config = Config::from_settings(&self.settings);
        let can_paste = self.focused_tab().is_some();
        let access = if !self.settings.agent_access {
            tr("No access to your hosts (Settings → AI)").to_string()
        } else {
            let hosts = if self.settings.agent_all_hosts { tr("all hosts").to_string() } else { crate::trf!("{va} shared host(s)", va = self.settings.agent_hosts.len()) };
            crate::trf!("Uses {hosts}{va}", hosts = hosts, va = if self.settings.agent_confirm { tr(", asks before each action") } else { "" })
        };
        egui::Panel::right("assistant-panel")
            .resizable(true)
            .default_size(380.0)
            .size_range(300.0..=680.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 10 }))
            .show(ui, |ui| {
                // the panel stands at once; its content fades in
                let t = crate::ui::anim::appear(ui.ctx(), egui::Id::unique("assistant-panel"), 0, crate::ui::anim::PANEL);
                if t < 1.0 {
                    ui.multiply_opacity(0.3 + 0.7 * t);
                }
                let a = &mut self.assistant;
                // header
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Sparkle, theme::ACCENT_HOVER);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(tr("Assistant")).family(theme::bold()).size(16.0));
                        let model = if config.model.is_empty() { tr("no model chosen").to_string() } else { format!("{} · {}", self.settings.ai_provider, config.model) };
                        ui.label(RichText::new(model).size(11.5).color(theme::TEXT_DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::button(ui, Icon::Close, 26.0, tr("Close (Ctrl+Shift+I)")).clicked() {
                            actions.push(Action::Close);
                        }
                        if icons::button(ui, Icon::Gear, 26.0, tr("Provider and model")).clicked() {
                            actions.push(Action::Settings);
                        }
                        if icons::button(ui, Icon::Plus, 26.0, tr("New conversation")).clicked() {
                            actions.push(Action::Clear);
                        }
                    });
                });
                ui.add_space(6.0);

                // the field at the bottom
                egui::Panel::bottom("assistant-input").frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })).show_separator_line(false).show(ui, |ui| {
                    let id = ui.scope_id().with("assistant-field");
                    // Enter sends, Shift+Enter starts a new line
                    if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                        actions.push(Action::Send);
                    }
                    let field = ui.add(
                        egui::TextEdit::multiline(&mut a.input)
                            .id(id)
                            .hint_text(RichText::new(tr("Ask about your servers… (Enter sends)")).color(theme::TEXT_FAINT))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .margin(vec2(10.0, 8.0)),
                    );
                    if a.focus_input {
                        field.request_focus();
                        a.focus_input = false;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&access).size(11.5).color(theme::TEXT_DIM));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if a.job.is_some() {
                                if widgets::secondary(ui, tr("Stop")).clicked() {
                                    actions.push(Action::Stop);
                                }
                            } else if widgets::primary(ui, tr("Send")).clicked() {
                                actions.push(Action::Send);
                            }
                        });
                    });
                });

                // the conversation
                egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                        let width = ui.available_width();
                        if a.entries.is_empty() {
                            ui.add_space(20.0);
                            if config.is_ready() {
                                ui.label(RichText::new(tr("Ask about a server, an error message or a command.")).color(theme::TEXT_DIM));
                                ui.add_space(6.0);
                                for example in [tr("Why is the disk on my web server full?"), tr("Write a systemd service for a Node.js app"), tr("Which ports are open on the NAS?")] {
                                    if ui.add(egui::Button::new(RichText::new(example).size(13.0)).fill(theme::CARD)).clicked() {
                                        a.input = example.to_string();
                                        a.focus_input = true;
                                    }
                                }
                            } else {
                                ui.label(tr("Choose where the answers come from: a local model (Ollama, LM Studio, LocalAI, llama.cpp, vLLM, Jan) or a service (OpenAI, Anthropic, OpenRouter …)."));
                                ui.add_space(8.0);
                                if widgets::primary(ui, "Choose a model").clicked() {
                                    actions.push(Action::Settings);
                                }
                            }
                        }
                        for (i, entry) in a.entries.iter().enumerate() {
                            match entry {
                                Entry::Turn(Turn::User(text)) => {
                                    ui.add_space(6.0);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                        egui::Frame::new().fill(theme::SELECTED).corner_radius(10).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                                            ui.set_max_width(width * 0.85);
                                            ui.add(egui::Label::new(RichText::new(text).size(14.0)).wrap().selectable(true));
                                        });
                                    });
                                }
                                Entry::Turn(Turn::Assistant { text, calls }) => {
                                    ui.add_space(6.0);
                                    for block in blocks(text) {
                                        match block {
                                            Block::Text(t) => {
                                                ui.add(egui::Label::new(prose_job(&t, width)).wrap().selectable(true));
                                            }
                                            Block::Code { lang, code } => code_block(ui, &lang, &code, can_paste, &mut actions),
                                        }
                                    }
                                    for c in calls {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(RichText::new("▸").color(theme::ACCENT_HOVER));
                                            ui.label(RichText::new(describe_call(c)).size(12.5).color(theme::TEXT_DIM));
                                        });
                                    }
                                }
                                Entry::Turn(Turn::Tool { output, is_error, name, .. }) => {
                                    let color = if *is_error { theme::WARN } else { theme::TEXT_DIM };
                                    egui::CollapsingHeader::new(RichText::new(format!("{name}: {}", output_summary(output, *is_error))).size(12.0).color(color))
                                        .id_salt(("assistant-output", i))
                                        .default_open(false)
                                        .show(ui, |ui| {
                                            egui::ScrollArea::vertical().id_salt(("assistant-output-scroll", i)).max_height(220.0).show(ui, |ui| {
                                                ui.add(egui::Label::new(RichText::new(output).monospace().size(11.5)).wrap().selectable(true));
                                            });
                                        });
                                }
                                Entry::Note(n) => {
                                    ui.label(RichText::new(n).size(12.5).italics().color(theme::TEXT_DIM));
                                }
                                Entry::Error(e) => {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(e).size(13.0).color(theme::ERROR));
                                }
                            }
                        }
                        // the question before an action
                        if let Some((ask, _)) = &a.pending {
                            ui.add_space(8.0);
                            egui::Frame::new()
                                .fill(theme::CARD)
                                .stroke(egui::Stroke::new(1.0_f32, theme::WARN.linear_multiply(0.6)))
                                .corner_radius(10)
                                .inner_margin(egui::Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let title = if ask.transfer { tr("Allow this transfer?").to_string() } else { crate::trf!("Run this on {va}?", va = ask.host) };
                                    ui.label(RichText::new(title).family(theme::bold()).size(14.5));
                                    if !ask.transfer {
                                        ui.label(RichText::new(&ask.address).size(12.0).color(theme::TEXT_DIM));
                                    }
                                    if let Some(p) = &ask.plugin {
                                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", p.name, p.title)).family(theme::bold()).size(13.0)).wrap());
                                        if !p.params.is_empty() {
                                            ui.add(egui::Label::new(RichText::new(p.params.join("   ")).monospace().size(12.0).color(theme::TEXT_DIM)).wrap());
                                        }
                                        if !p.program.is_empty() {
                                            ui.add(egui::Label::new(RichText::new(crate::trf!("Starts on this PC: {va}", va = p.program)).size(12.5).color(theme::TEXT_DIM)).wrap());
                                        }
                                        if p.changed {
                                            ui.add(egui::Label::new(RichText::new(tr("This plugin was changed since you allowed it.")).size(12.5).color(theme::WARN)).wrap());
                                        }
                                    }
                                    if ask.sudo {
                                        super::agent_ask::sudo_badge(ui);
                                    }
                                    egui::Frame::new().fill(CODE_BG).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        egui::ScrollArea::vertical().id_salt("assistant-ask-what").max_height(260.0).show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            if ask.plugin.as_ref().is_some_and(|p| p.script_changed) {
                                                ui.add(egui::Label::new(super::agent_ask::diff_text(&ask.what)).wrap());
                                            } else {
                                                ui.add(egui::Label::new(RichText::new(&ask.what).monospace().size(12.5)).wrap());
                                            }
                                        });
                                    });
                                    if let Some(reason) = &ask.reason {
                                        ui.label(RichText::new(crate::trf!("The agent's reason: {va}", va = reason)).size(12.5).color(theme::TEXT_DIM));
                                    }
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        if widgets::primary(ui, tr("Allow")).clicked() {
                                            actions.push(Action::Answer(true));
                                        }
                                        if widgets::secondary(ui, tr("Deny")).clicked() {
                                            actions.push(Action::Answer(false));
                                        }
                                    });
                                });
                        } else if a.job.is_some() {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr("Thinking…")).color(theme::TEXT_DIM));
                            });
                        }
                        ui.add_space(4.0);
                    });
                });
            });
        for action in actions {
            match action {
                Action::Send => self.assistant_send(ctx),
                Action::Stop => {
                    self.assistant.stop();
                    self.assistant.entries.push(Entry::Note(tr("Stopped.").into()));
                }
                Action::Clear => {
                    self.assistant.stop();
                    self.assistant.entries.clear();
                    self.assistant.focus_input = true;
                }
                Action::Settings => {
                    self.open_settings_tab(10);
                    self.editor = None;
                }
                Action::Close => self.assistant.open = false,
                Action::Answer(yes) => {
                    if let Some((_, reply)) = self.assistant.pending.take() {
                        let _ = reply.send(yes);
                    }
                }
                Action::Paste(text) => self.paste_into_terminal(text),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_split_into_prose_and_code() {
        let text = "Check the disk:\n\n```bash\ndf -h /\ndu -sh /var/*\n```\nThen tell me.\n```\nunclosed";
        assert_eq!(
            blocks(text),
            vec![
                Block::Text("Check the disk:".into()),
                Block::Code { lang: "bash".into(), code: "df -h /\ndu -sh /var/*".into() },
                Block::Text("Then tell me.".into()),
                Block::Code { lang: String::new(), code: "unclosed".into() },
            ]
        );
        assert_eq!(blocks("just text"), vec![Block::Text("just text".into())]);
        assert!(blocks("").is_empty());
    }

    #[test]
    fn tool_calls_in_a_few_words() {
        let call = |name: &str, args: serde_json::Value| ToolCall { id: "1".into(), name: name.into(), arguments: args };
        assert_eq!(describe_call(&call("run_command", serde_json::json!({"host": "web-1", "command": "uptime"}))), "Runs on web-1: uptime");
        assert_eq!(describe_call(&call("list_hosts", serde_json::json!({}))), "Looks at the shared hosts");
        assert_eq!(output_summary("exit status: 0\n--- stdout ---", false), "exit 0");
        assert_eq!(output_summary("The person declined this command.", true), "declined");
    }

    #[test]
    fn prose_keeps_its_words() {
        let job = prose_job("# Disk\n- **78 %** used on `/`", 300.0);
        assert_eq!(job.text, "Disk\n•  78 % used on /");
    }
}
