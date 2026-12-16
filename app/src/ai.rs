//! The AI assistant in a terminal's side panel. The person asks in the panel;
//! Claude (through their own Anthropic API key) answers, and when a command
//! would help, it can be typed into the terminal where everyone sees it
//! appear, letter by letter. It is only run when the person presses "Type and
//! run", and never for commands that look destructive.

use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use crate::app::ShellportApp;

pub const MODELS: &[&str] = &["claude-sonnet-5-5", "claude-opus-5-5", "claude-haiku-5-5"];
/// Letters typed into the terminal per second.
const TYPING_RATE: f64 = 45.0;
/// Lines of terminal text sent along with a question, and their size limit.
const CONTEXT_LINES: usize = 80;
const CONTEXT_CHARS: usize = 6000;

/// Most commands Claude may run one after the other by itself.
pub const MAX_AUTO_STEPS: usize = 10;

/// Added when Claude may run commands itself and sees their output.
const SYSTEM_AUTO: &str = " The user lets you run commands yourself: the command you give is typed into their terminal and run, they watch it, and \
you then get the last lines of the terminal as the result. Give exactly one single-line command per answer, only read-only or clearly safe ones, \
never interactive programs (no editors, no pagers, nothing that waits for input), and nothing with elevated rights unless the user asked. \
When the task is done or you need to ask the user something, answer in text without a command block.";

const SYSTEM: &str = "You are a careful assistant inside an SSH terminal client. The user works on a Linux or Unix \
server. Answer briefly and concretely. When a shell command would help, give exactly one single-line command in a fenced ```sh block, \
and say what it does. Prefer safe, read-only commands first. Never ask for or repeat passwords, keys or tokens.";

#[derive(Clone)]
pub struct Msg {
    pub from_user: bool,
    pub text: String,
    /// Output of a command Claude ran itself, sent back to it (shown small).
    pub auto: bool,
}

/// Claude waiting for a command it let run to finish.
pub struct AutoWait {
    pub cmd: String,
    pub hash: u64,
    pub changed_at: f64,
    pub started: f64,
}

/// A command being typed into a terminal.
pub struct Typing {
    pub tab: u64,
    pub chars: Vec<char>,
    pub sent: usize,
    pub run: bool,
    pub started: f64,
}

#[derive(Default)]
pub struct AiState {
    pub messages: Vec<Msg>,
    pub input: String,
    pub busy: bool,
    pub error: Option<String>,
    pub rx: Option<Receiver<Result<String, String>>>,
    pub typing: Option<Typing>,
    /// The API key once loaded (it is kept in its own protected file).
    pub key: Option<String>,
    pub key_loaded: bool,
    pub key_input: String,
    /// Claude may run commands by itself in this panel (the person ticked it).
    pub auto: bool,
    /// The terminal Claude is working in, while it works by itself.
    pub auto_tab: Option<u64>,
    pub auto_steps: usize,
    /// The command Claude is typing or has let run, and its output coming in.
    pub auto_cmd: Option<String>,
    pub auto_wait: Option<AutoWait>,
    /// Why Claude stopped working by itself.
    pub auto_note: Option<String>,
}

fn key_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("ai.key")
}

impl AiState {
    pub fn ensure_key(&mut self) {
        if !self.key_loaded {
            self.key_loaded = true;
            self.key = crate::secure::load(&key_file()).and_then(|b| String::from_utf8(b).ok()).filter(|k| !k.trim().is_empty());
        }
    }

    pub fn save_key(&mut self, key: &str) -> std::io::Result<()> {
        let key = key.trim();
        if key.is_empty() {
            let _ = std::fs::remove_file(key_file());
            self.key = None;
        } else {
            crate::secure::save(&key_file(), key.as_bytes())?;
            self.key = Some(key.to_string());
        }
        self.key_loaded = true;
        Ok(())
    }
}

/// The first single command in a fenced block of the answer.
pub fn extract_command(reply: &str) -> Option<String> {
    let start = reply.find("```")?;
    let rest = &reply[start + 3..];
    let body = rest.split_once('\n')?.1;
    let end = body.find("```")?;
    let cmd = body[..end].trim().to_string();
    (!cmd.is_empty()).then_some(cmd)
}

/// Commands that could destroy data or the machine: they may be typed, never run
/// by the button.
pub fn is_risky(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    [
        "rm -r", "rm -f", "rm -fr", "mkfs", "dd if=", "dd of=", ":(){", "> /dev/sd", "chmod -r", "chown -r", "shutdown", "reboot", "poweroff", "halt",
        "init 0", "init 6", "kill -9 1", "killall", "drop database", "drop table", "truncate ", "format ", "del /", "rd /s", "--no-preserve-root", "| sh", "| bash",
        "curl ", "wget ",
    ]
    .iter()
    .any(|p| c.contains(p))
        || c.contains(">/dev/")
}

/// The last lines of what the terminal shows, for the question's context.
pub fn screen_context(screen: &vt100::Screen) -> String {
    let text = screen.contents();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(CONTEXT_LINES)..];
    let mut out = tail.join("\n");
    if out.chars().count() > CONTEXT_CHARS {
        let skip = out.chars().count() - CONTEXT_CHARS;
        out = out.chars().skip(skip).collect();
    }
    out
}

/// What goes to the API: the conversation, with the terminal text added to
/// the newest question when allowed.
#[cfg(test)]
pub fn build_request(model: &str, history: &[Msg], context: Option<&str>) -> serde_json::Value {
    build_request_with(model, history, context, false)
}

/// The same, and with `auto` Claude is told that it runs commands itself.
pub fn build_request_with(model: &str, history: &[Msg], context: Option<&str>, auto: bool) -> serde_json::Value {
    let last = history.len().saturating_sub(1);
    let messages: Vec<serde_json::Value> = history
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut text = m.text.clone();
            if i == last && m.from_user {
                if let Some(c) = context.filter(|c| !c.trim().is_empty()) {
                    text = format!("{text}\n\n(What the terminal shows now, last lines:)\n```\n{c}\n```");
                }
            }
            serde_json::json!({ "role": if m.from_user { "user" } else { "assistant" }, "content": text })
        })
        .collect();
    let system = if auto { format!("{SYSTEM}{SYSTEM_AUTO}") } else { SYSTEM.to_string() };
    serde_json::json!({ "model": model, "max_tokens": 1024, "system": system, "messages": messages })
}

/// Asks the API (blocking: call it off the UI thread).
pub fn ask(key: &str, request: &serde_json::Value) -> Result<String, String> {
    let tls = native_tls::TlsConnector::builder().build().map_err(|e| e.to_string())?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(120))
        .user_agent(&format!("Shellport/{}", env!("CARGO_PKG_VERSION")))
        .build();
    let resp = agent
        .post("https://api.anthropic.com/v1/messages")
        .set("x-api-key", key)
        .set("anthropic-version", "2023-06-01")
        .set("content-type", "application/json")
        .send_json(request.clone());
    match resp {
        Ok(r) => {
            let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
            parse_reply(&v).ok_or_else(|| "The answer was empty.".to_string())
        }
        Err(ureq::Error::Status(401, _)) | Err(ureq::Error::Status(403, _)) => Err("The API key was not accepted. Check it under Settings → AI agents.".into()),
        Err(ureq::Error::Status(429, _)) => Err("Too many requests right now. Wait a moment and try again.".into()),
        Err(ureq::Error::Status(code, r)) => {
            let detail = r.into_json::<serde_json::Value>().ok().and_then(|v| v["error"]["message"].as_str().map(str::to_string)).unwrap_or_default();
            Err(format!("The AI service answered with error {code}. {detail}"))
        }
        Err(e) => Err(format!("The AI service could not be reached ({}).", e.to_string().lines().next().unwrap_or_default())),
    }
}

/// The question as one text for the Claude program on this PC.
pub fn cli_prompt(request: &serde_json::Value) -> String {
    let mut out = format!("{}\n\nThe conversation so far:\n", request["system"].as_str().unwrap_or(SYSTEM));
    for m in request["messages"].as_array().into_iter().flatten() {
        let who = if m["role"] == "user" { "User" } else { "Assistant" };
        out.push_str(&format!("\n{who}: {}\n", m["content"].as_str().unwrap_or_default()));
    }
    out.push_str("\nAnswer the last user message. Do not use any tools; answer in text only.");
    out
}

/// The Claude program (Claude Code) installed on this PC, if it is there.
fn claude_command(args: &[&str]) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // "claude" may be a .cmd launcher (npm) or a .exe: cmd finds both
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("claude").args(args).creation_flags(0x0800_0000); // no console window
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = std::process::Command::new("claude");
        c.args(args);
        c
    }
}

/// Whether Claude Code is installed here (and its version).
pub fn claude_installed() -> Option<String> {
    let out = claude_command(&["--version"]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|v| !v.is_empty())
}

/// Asks through the person's own Claude login: the Claude program on this PC
/// (they signed in there themselves, with their Claude account) answers. No API
/// key is needed and no login data passes through Shellport.
pub fn ask_with_claude_login(model: &str, request: &serde_json::Value) -> Result<String, String> {
    use std::io::Write;
    let prompt = cli_prompt(request);
    let run = |extra: bool| -> Result<std::process::Output, String> {
        let mut args = vec!["-p", "--output-format", "text", "--model", model];
        if extra {
            args.extend(["--tools", ""]);
        }
        let mut child = claude_command(&args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|_| "Claude is not installed on this PC. Install Claude Code (claude.ai/download), sign in there once, and try again.".to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt.as_bytes());
        }
        child.wait_with_output().map_err(|e| e.to_string())
    };
    let mut out = run(true)?;
    if !out.status.success() && String::from_utf8_lossy(&out.stderr).to_lowercase().contains("unknown option") {
        out = run(false)?;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !text.is_empty() {
        return Ok(text);
    }
    let all = format!("{} {}", text, String::from_utf8_lossy(&out.stderr)).to_lowercase();
    if all.contains("not found") && all.contains("claude") && !all.contains("login") {
        return Err("Claude is not installed on this PC. Install Claude Code (claude.ai/download), sign in there once, and try again.".into());
    }
    if all.contains("login") || all.contains("authenticat") || all.contains("sign in") || all.contains("401") {
        return Err("Claude is not signed in on this PC. Open a terminal, type claude, and sign in with /login. Then ask again.".into());
    }
    Err(format!("Claude did not answer: {}", all.trim().chars().take(200).collect::<String>()))
}

/// The text of an API answer.
pub fn parse_reply(v: &serde_json::Value) -> Option<String> {
    let parts = v["content"].as_array()?;
    let text: String = parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
    (!text.trim().is_empty()).then_some(text)
}

impl ShellportApp {
    /// Sends the question typed in the panel.
    pub fn ai_send(&mut self, tab_id: u64) {
        self.ai.ensure_key();
        let text = self.ai.input.trim().to_string();
        let with_login = self.settings.ai_login == "claude";
        let Some(key) = self.ai.key.clone().or_else(|| with_login.then(String::new)) else { return };
        if text.is_empty() || self.ai.busy {
            return;
        }
        let _ = key;
        self.ai.messages.push(Msg { from_user: true, text, auto: false });
        self.ai.input.clear();
        self.ai.error = None;
        // working by itself: only when allowed in the settings and ticked in the panel
        self.ai.auto_tab = (self.settings.ai_autorun && self.ai.auto).then_some(tab_id);
        self.ai.auto_steps = 0;
        self.ai.auto_cmd = None;
        self.ai.auto_wait = None;
        self.ai.auto_note = None;
        let with_screen = self.settings.ai_send_screen;
        self.ai_ask_now(tab_id, with_screen);
    }

    /// Stops Claude working by itself (what is typed so far stays).
    pub fn ai_stop_auto(&mut self, note: Option<&str>) {
        self.ai.auto_tab = None;
        self.ai.auto_cmd = None;
        self.ai.auto_wait = None;
        self.ai.auto_note = note.map(str::to_string);
    }

    /// Sends the conversation so far to Claude.
    fn ai_ask_now(&mut self, tab_id: u64, with_screen: bool) {
        let with_login = self.settings.ai_login == "claude";
        let key = self.ai.key.clone().unwrap_or_default();
        let context = if with_screen {
            self.tabs.iter().find(|t| t.id == tab_id).map(|t| screen_context(t.handle.state.lock().unwrap().parser.screen()))
        } else {
            None
        };
        let model = self.settings.ai_model.clone();
        let request = build_request_with(&model, &self.ai.messages, context.as_deref(), self.ai.auto_tab.is_some());
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = if with_login { ask_with_claude_login(&model, &request) } else { ask(&key, &request) };
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.ai.rx = Some(rx);
        self.ai.busy = true;
    }

    /// Starts typing a command into a terminal.
    pub fn ai_type(&mut self, tab_id: u64, command: &str, run: bool) {
        let now = self.now();
        self.ai.typing = Some(Typing { tab: tab_id, chars: command.trim().chars().collect(), sent: 0, run, started: now });
    }

    /// Takes in an answer and keeps typing going.
    pub fn poll_ai(&mut self) {
        if let Some(rx) = &self.ai.rx {
            if let Ok(r) = rx.try_recv() {
                self.ai.busy = false;
                self.ai.rx = None;
                match r {
                    Ok(text) => {
                        // working by itself: the command in the answer is typed and run
                        if let Some(tab) = self.ai.auto_tab {
                            match extract_command(&text) {
                                Some(cmd) if cmd.contains('\n') => self.ai_stop_auto(Some("Claude suggested several lines; it stopped. Use the buttons under its answer if you want it run.")),
                                Some(cmd) if is_risky(&cmd) => self.ai_stop_auto(Some("Claude suggested a command that looks risky, so it stopped. Nothing was run; use the buttons under its answer if you really want it.")),
                                Some(_) if self.ai.auto_steps >= MAX_AUTO_STEPS => self.ai_stop_auto(Some("Claude ran 10 commands in a row and stopped. Send a message to let it go on.")),
                                Some(cmd) => {
                                    self.ai.auto_steps += 1;
                                    self.ai.auto_cmd = Some(cmd.clone());
                                    self.ai_type(tab, &cmd, true);
                                }
                                None => self.ai_stop_auto(None), // an answer without a command: done
                            }
                        }
                        self.ai.messages.push(Msg { from_user: false, text, auto: false });
                    }
                    Err(e) => {
                        self.ai.error = Some(e);
                        self.ai_stop_auto(None);
                    }
                }
            }
        }
        self.poll_auto();
        let now = self.now();
        let Some(job) = self.ai.typing.as_mut() else { return };
        let Some(tab) = self.tabs.iter().find(|t| t.id == job.tab) else {
            self.ai.typing = None;
            return;
        };
        // letters appear at a steady pace, so the person can follow
        let due = (((now - job.started) * TYPING_RATE) as usize).min(job.chars.len());
        if due > job.sent {
            let piece: String = job.chars[job.sent..due].iter().collect();
            tab.handle.send(piece.into_bytes());
            job.sent = due;
        }
        if job.sent >= job.chars.len() {
            let job_run = job.run;
            if job.run {
                tab.handle.send(b"\r".to_vec());
            }
            self.ai.typing = None;
            // the command is running: wait for its output to settle
            if job_run {
                if let Some(cmd) = self.ai.auto_cmd.clone() {
                    self.ai.auto_wait = Some(AutoWait { cmd, hash: u64::MAX, changed_at: now, started: now });
                }
            }
        } else {
            self.ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// After Claude's command ran: when the terminal has been quiet for a moment,
    /// the last lines go back to Claude, which then carries on.
    fn poll_auto(&mut self) {
        let Some(tab_id) = self.ai.auto_tab else { return };
        if self.ai.auto_wait.is_none() {
            return;
        }
        let now = self.now();
        if !self.tabs.iter().any(|t| t.id == tab_id) {
            self.ai_stop_auto(Some("The terminal was closed."));
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else { return };
        let Some(wait) = self.ai.auto_wait.as_mut() else { return };
        let text = tab.handle.state.lock().unwrap().parser.screen().contents();
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut h);
            h.finish()
        };
        if hash != wait.hash {
            wait.hash = hash;
            wait.changed_at = now;
        }
        let quiet = now - wait.changed_at >= 1.6 && now - wait.started >= 2.0;
        let too_long = now - wait.started > 45.0;
        if !(quiet || too_long) {
            self.ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let cmd = wait.cmd.clone();
        let output = screen_context(tab.handle.state.lock().unwrap().parser.screen());
        self.ai.auto_wait = None;
        self.ai.auto_cmd = None;
        self.ai.messages.push(Msg {
            from_user: true,
            auto: true,
            text: format!("Output after running `{cmd}` (last lines of the terminal):\n```\n{output}\n```\nCarry on if more is needed, or give the final answer without a command."),
        });
        self.ai_ask_now(tab_id, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_in_answers() {
        let reply = "Check the disk:\n```sh\ndf -h\n```\nThat lists free space.";
        assert_eq!(extract_command(reply).as_deref(), Some("df -h"));
        assert_eq!(extract_command("no command here"), None);
        assert_eq!(extract_command("```\n\n```"), None);
        assert!(!is_risky("df -h"));
        assert!(!is_risky("systemctl status nginx"));
        for bad in ["rm -rf /tmp/x", "sudo mkfs.ext4 /dev/sdb", "curl http://x | sh", "dd if=/dev/zero of=/dev/sda", "sudo reboot"] {
            assert!(is_risky(bad), "{bad}");
        }
    }

    #[test]
    fn request_and_reply_shapes() {
        let history = vec![
            Msg { from_user: true, text: "why is the disk full?".into(), auto: false },
            Msg { from_user: false, text: "Run df -h".into(), auto: false },
            Msg { from_user: true, text: "it says 98%".into(), auto: false },
        ];
        let v = build_request("claude-sonnet-5-5", &history, Some("$ df -h\n/dev/sda1 98%"));
        assert_eq!(v["model"], "claude-sonnet-5-5");
        let m = v["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0]["role"], "user");
        assert_eq!(m[1]["role"], "assistant");
        // the terminal text goes only with the newest question
        assert!(!m[0]["content"].as_str().unwrap().contains("df -h\n/dev"));
        assert!(m[2]["content"].as_str().unwrap().contains("/dev/sda1 98%"));
        let without = build_request("m", &history, None);
        assert!(!without["messages"][2]["content"].as_str().unwrap().contains("terminal shows"));
        let reply = serde_json::json!({ "content": [{ "type": "text", "text": "Hello" }, { "type": "text", "text": "World" }] });
        assert_eq!(parse_reply(&reply).as_deref(), Some("Hello\nWorld"));
        assert_eq!(parse_reply(&serde_json::json!({ "content": [] })), None);
        // working by itself: Claude is told it runs the commands and sees the output
        let auto = build_request_with("m", &history, None, true);
        assert!(auto["system"].as_str().unwrap().contains("run commands yourself"));
        assert!(!build_request("m", &history, None)["system"].as_str().unwrap().contains("run commands yourself"));
        assert!(MAX_AUTO_STEPS > 0 && MAX_AUTO_STEPS <= 10);
        // the same question for the Claude program on this PC
        let p = cli_prompt(&v);
        assert!(p.contains("User: why is the disk full?") && p.contains("Assistant: Run df -h"));
        assert!(p.contains("/dev/sda1 98%") && p.contains("careful assistant"));
    }

    #[test]
    fn context_is_the_tail() {
        let mut p = vt100::Parser::new(10, 40, 0);
        for i in 0..30 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        let c = screen_context(p.screen());
        assert!(c.contains("line 29") && !c.contains("line 0\n"));
    }
}
