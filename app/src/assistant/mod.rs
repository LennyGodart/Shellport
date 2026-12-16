//! The assistant inside Shellport: a chat with a language model of the
//! person's choice. Local servers (Ollama, LM Studio, LocalAI, llama.cpp,
//! vLLM, Jan) and online services (OpenAI, OpenRouter, Groq, Mistral,
//! Gemini, DeepSeek, Anthropic), or any other server with an
//! OpenAI-compatible API.
//!
//! With host access on (Settings → AI) it may use the tools AI agents get
//! (agent.rs), under the same rules: only the hosts the person shared, a
//! question before each action when that is on, every action logged. The
//! model never sees passwords or keys.

pub mod provider;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::{Ask, ToolEnv};
use crate::settings::Settings;
use crate::store::Vault;

/// The two kinds of API there are: OpenAI's chat completions (which almost
/// every server speaks) and Anthropic's messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Api {
    #[default]
    OpenAi,
    Anthropic,
}

/// A provider to pick from, with its usual address.
pub struct Preset {
    pub name: &'static str,
    pub api: Api,
    pub base_url: &'static str,
    pub needs_key: bool,
    /// Runs on this computer or in the local network.
    pub local: bool,
    /// Example model names, shown in the empty field.
    pub model_hint: &'static str,
}

const fn preset(name: &'static str, api: Api, base_url: &'static str, needs_key: bool, local: bool, model_hint: &'static str) -> Preset {
    Preset { name, api, base_url, needs_key, local, model_hint }
}

/// The name of the preset for any other server.
pub const OTHER: &str = "Other (OpenAI-compatible)";

pub const PRESETS: &[Preset] = &[
    preset("Ollama", Api::OpenAi, "http://localhost:11434/v1", false, true, "qwen2.5:7b, llama3.1, mistral-nemo"),
    preset("LM Studio", Api::OpenAi, "http://localhost:1234/v1", false, true, "the model loaded in LM Studio"),
    preset("LocalAI", Api::OpenAi, "http://localhost:8080/v1", false, true, "a model installed in LocalAI"),
    preset("llama.cpp server", Api::OpenAi, "http://localhost:8080/v1", false, true, "the model llama-server runs"),
    preset("vLLM", Api::OpenAi, "http://localhost:8000/v1", false, true, "the model vLLM serves"),
    preset("Jan", Api::OpenAi, "http://localhost:1337/v1", false, true, "a model started in Jan"),
    preset("OpenAI", Api::OpenAi, "https://api.openai.com/v1", true, false, "a GPT model"),
    preset("Anthropic", Api::Anthropic, "https://api.anthropic.com/v1", true, false, "claude-sonnet-5-5"),
    preset("OpenRouter", Api::OpenAi, "https://openrouter.ai/api/v1", true, false, "provider/model"),
    preset("Groq", Api::OpenAi, "https://api.groq.com/openai/v1", true, false, "a model Groq hosts"),
    preset("Mistral", Api::OpenAi, "https://api.mistral.ai/v1", true, false, "mistral-small-latest"),
    preset("Google Gemini", Api::OpenAi, "https://generativelanguage.googleapis.com/v1beta/openai", true, false, "a Gemini model"),
    preset("DeepSeek", Api::OpenAi, "https://api.deepseek.com/v1", true, false, "deepseek-chat"),
    preset(OTHER, Api::OpenAi, "", false, false, "the model's name"),
];

pub fn preset_named(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

/// Where and what to ask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub api: Api,
    pub base_url: String,
    pub model: String,
    pub key: String,
}

impl Config {
    /// From the settings and the key saved for the provider.
    pub fn from_settings(s: &Settings) -> Config {
        Config {
            api: preset_named(&s.ai_provider).map_or(Api::OpenAi, |p| p.api),
            base_url: s.ai_base_url.trim().trim_end_matches('/').to_string(),
            model: s.ai_model.trim().to_string(),
            key: load_key(&s.ai_provider),
        }
    }

    /// Enough to ask: an address and a model.
    pub fn is_ready(&self) -> bool {
        !self.base_url.is_empty() && !self.model.is_empty()
    }
}

// ----- API keys -------------------------------------------------------------------

fn keys_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("assistant-keys.bin")
}

fn load_keys() -> std::collections::BTreeMap<String, String> {
    crate::secure::load(&keys_file()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The API key saved for a provider on this computer (empty: none). Keys
/// are protected by the system (Windows: for this user only) and not synced.
pub fn load_key(provider: &str) -> String {
    load_keys().remove(provider).unwrap_or_default()
}

pub fn save_key(provider: &str, key: &str) {
    let mut keys = load_keys();
    if key.trim().is_empty() {
        keys.remove(provider);
    } else {
        keys.insert(provider.to_string(), key.trim().to_string());
    }
    if let Ok(bytes) = serde_json::to_vec(&keys) {
        let _ = crate::secure::save(&keys_file(), &bytes);
    }
}

// ----- the conversation -------------------------------------------------------------

/// A tool the model asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// One step of a conversation, the way every provider can be told it.
#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    User(String),
    Assistant { text: String, calls: Vec<ToolCall> },
    /// What a tool answered.
    Tool { call_id: String, name: String, output: String, is_error: bool },
}

/// What a conversation running in the background reports.
pub enum Event {
    Turn(Turn),
    /// The model wants to act and the person is asked first; the answer goes
    /// back through `reply` (dropping it counts as no).
    Ask { ask: Ask, reply: Sender<bool> },
    /// Something worth knowing ("this model cannot use tools").
    Note(String),
    Failed(String),
    Done,
}

/// A conversation step running in the background.
pub struct Job {
    pub events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    /// Stops at the next chance (an answer on its way is thrown away).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Everything a step needs, handed to the background thread.
pub struct Request {
    pub config: Config,
    pub history: Vec<Turn>,
    pub settings: Settings,
    /// A copy of the vault (the window keeps the real one).
    pub vault: Vault,
    pub rt: tokio::runtime::Handle,
    /// What the person is looking at ("a terminal on web-1 (10.0.0.5)").
    pub context: String,
    pub ctx: egui::Context,
}

/// Rounds of tool use before the assistant has to answer.
const MAX_ROUNDS: usize = 12;
/// Tool output given to the model at most (small local models have little
/// room); the rest is cut.
const MAX_TOOL_OUTPUT: usize = 12_000;

/// What the model is told about itself.
pub fn system_prompt(tools: bool, context: &str) -> String {
    let mut s = String::from(
        "You are the assistant inside Shellport, an SSH client. You help with servers, shells, Linux and Unix administration, networking, containers and scripts. \
         Answer in the language the person writes in. Be brief and concrete; put commands and files in ``` code blocks (the person can paste them into a terminal from there).",
    );
    if tools {
        s.push_str(
            "\n\nYou can use tools on the SSH hosts the person shared with you: call list_hosts first, then run_command and the others. \
             Shellport signs in for you; you never see passwords or keys. The person may be asked to confirm each action and may decline it; then do not try again in another way. \
             Prefer commands that only read. Before changing anything, say what you are about to do. Never run destructive commands (deleting data, formatting, shutting down, rebooting) unless the person asked for exactly that.",
        );
    } else {
        s.push_str("\n\nYou cannot reach the person's hosts (host access for AI is off in Settings → AI). Suggest commands for the person to run instead.");
    }
    if !context.trim().is_empty() {
        s.push_str("\n\n");
        s.push_str(context.trim());
    }
    s
}

/// Cuts tool output down to what is given to the model.
pub fn clip_output(text: &str) -> String {
    if text.len() <= MAX_TOOL_OUTPUT {
        return text.to_string();
    }
    let mut cut = MAX_TOOL_OUTPUT;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n…({} more characters cut)", &text[..cut], text.len() - cut)
}

/// Starts the next step of the conversation: the model answers, uses tools
/// (asking the person through `Event::Ask`) and answers again, until it
/// has nothing more to do.
pub fn start(req: Request) -> Job {
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || run(req, tx, stop));
    Job { events: rx, cancel }
}

fn run(req: Request, tx: Sender<Event>, cancel: Arc<AtomicBool>) {
    let ctx = req.ctx.clone();
    let send = |e: Event| {
        let _ = tx.send(e);
        ctx.request_repaint();
    };
    let tools_on = req.settings.agent_access;
    let mut tools = if tools_on { crate::agent::tool_specs(&req.settings) } else { Vec::new() };
    if tools_on {
        let grants = crate::plugins::load_grants(req.vault.local_key());
        tools.extend(crate::plugins::tool::tools(&req.settings, &grants).into_iter().map(|t| t.spec));
    }
    let mut system = system_prompt(tools_on, &req.context);
    let mut history = req.history;
    let bridge = crate::agent::refusing_bridge(ctx.clone());
    for _ in 0..MAX_ROUNDS {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let turn = match provider::chat(&req.config, &system, &history, &tools) {
            Ok(t) => t,
            Err(e) if !tools.is_empty() && provider::tools_unsupported(&e) => {
                // the model cannot use tools: it can still talk
                tools.clear();
                system = system_prompt(false, &req.context);
                send(Event::Note("This model cannot use tools, so it only answers and cannot run anything itself.".into()));
                continue;
            }
            Err(e) => {
                send(Event::Failed(e));
                return;
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let calls = match &turn {
            Turn::Assistant { calls, .. } => calls.clone(),
            _ => Vec::new(),
        };
        history.push(turn.clone());
        send(Event::Turn(turn));
        if calls.is_empty() {
            send(Event::Done);
            return;
        }
        for call in calls {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let confirm = |ask: &Ask| {
                let (reply, answer) = std::sync::mpsc::channel();
                send(Event::Ask { ask: ask.clone(), reply });
                crate::agent::Answer::from_bool(answer.recv().unwrap_or(false))
            };
            let env = ToolEnv { settings: &req.settings, vault: &req.vault, rt: &req.rt, bridge: &bridge, confirm: &confirm, via: "assistant", cancel: &cancel };
            let out = if tools.iter().any(|t| t.name == call.name) {
                crate::agent::run_tool(&env, &call.name, &call.arguments)
            } else {
                crate::agent::ToolOutput { text: format!("There is no tool named '{}'.", call.name), is_error: true }
            };
            let turn = Turn::Tool { call_id: call.id.clone(), name: call.name.clone(), output: clip_output(&out.text), is_error: out.is_error };
            history.push(turn.clone());
            send(Event::Turn(turn));
        }
    }
    send(Event::Failed(format!("Stopped after {MAX_ROUNDS} rounds of tool use. Ask again to go on.")));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_sound() {
        let mut names: Vec<&str> = PRESETS.iter().map(|p| p.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PRESETS.len(), "every name once");
        for p in PRESETS {
            assert!(p.base_url.is_empty() || p.base_url.starts_with("http"), "{}", p.name);
            assert!(!p.base_url.ends_with('/'), "{}", p.name);
            // local servers need no key
            assert!(!(p.local && p.needs_key), "{}", p.name);
        }
        assert_eq!(preset_named("Anthropic").unwrap().api, Api::Anthropic);
        assert_eq!(preset_named("Ollama").unwrap().base_url, "http://localhost:11434/v1");
    }

    #[test]
    fn the_prompt_says_what_it_may_do() {
        let with = system_prompt(true, "The person is looking at a terminal on web-1.");
        assert!(with.contains("list_hosts") && with.ends_with("terminal on web-1."));
        let without = system_prompt(false, "");
        assert!(!without.contains("list_hosts") && without.contains("cannot reach"));
    }

    /// The whole round: the model asks for a tool, the tool answers, the
    /// model answers; an action the person turns down is not done.
    #[test]
    fn a_conversation_with_tools_and_a_question() {
        use crate::model::{Host, ItemData, SshConfig};
        // a host that answers on its port (an agent does not ask about a host that is off)
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = listener.local_addr().unwrap().port();
        let call = |id: &str, name: &str, args: &str| {
            format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":null,"tool_calls":[{{"id":"{id}","type":"function","function":{{"name":"{name}","arguments":{}}}}}]}}}}]}}"#, serde_json::to_string(args).unwrap())
        };
        let text = |t: &str| format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":"{t}"}}}}]}}"#);
        let (port, seen) = provider::fake::serve(vec![
            call("c1", "list_hosts", "{}"),
            call("c2", "run_command", r#"{"host":"web-1","command":"rm -rf /srv/cache"}"#),
            text("I did not clean it up, as you declined."),
        ]);
        let mut vault = Vault::empty();
        vault.put(None, ItemData::Host(Host { label: "web-1".into(), address: "127.0.0.1".into(), ssh: SshConfig { port: Some(open_port), ..Default::default() }, ..Default::default() }));
        let settings = Settings { agent_access: true, agent_all_hosts: true, agent_confirm: true, ..Default::default() };
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let job = start(Request {
            config: Config { api: Api::OpenAi, base_url: format!("http://127.0.0.1:{port}/v1"), model: "m".into(), key: String::new() },
            history: vec![Turn::User("Clean up the cache on web-1".into())],
            settings,
            vault,
            rt: rt.handle().clone(),
            context: String::new(),
            ctx: egui::Context::default(),
        });
        let mut turns = Vec::new();
        let mut asked = Vec::new();
        loop {
            match job.events.recv_timeout(std::time::Duration::from_secs(20)).expect("an event") {
                Event::Turn(t) => turns.push(t),
                Event::Ask { ask, reply } => {
                    asked.push(ask);
                    reply.send(false).unwrap();
                }
                Event::Note(n) => panic!("note: {n}"),
                Event::Failed(e) => panic!("failed: {e}"),
                Event::Done => break,
            }
        }
        assert_eq!(asked.len(), 1);
        assert_eq!((asked[0].host.as_str(), asked[0].address.as_str(), asked[0].what.as_str()), ("web-1", "127.0.0.1", "rm -rf /srv/cache"));
        assert_eq!(turns.len(), 5, "{turns:#?}");
        let Turn::Tool { output, is_error, .. } = &turns[1] else { panic!() };
        assert!(output.contains("127.0.0.1") && !is_error, "the host list: {output}");
        let Turn::Tool { output, is_error, .. } = &turns[3] else { panic!() };
        assert!(output.contains("declined") && *is_error);
        assert_eq!(turns[4], Turn::Assistant { text: "I did not clean it up, as you declined.".into(), calls: vec![] });
        // the model was told the tool results, and the question came first
        let seen = seen.lock().unwrap();
        let last: Value = serde_json::from_str(&seen[2].2).unwrap();
        let roles: Vec<&str> = last["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "tool", "assistant", "tool"]);
        assert!(last["messages"][0]["content"].as_str().unwrap().contains("list_hosts"));
        // and the log says what was turned down
        let log = crate::agent::read_agent_log(10);
        assert!(log.iter().any(|e| e.via == "assistant" && e.action == "rm -rf /srv/cache" && e.outcome.contains("declined")));
    }

    /// Against a real server: SHELLPORT_AI_URL (e.g. http://localhost:11434/v1),
    /// SHELLPORT_AI_MODEL, optionally SHELLPORT_AI_API=anthropic and
    /// SHELLPORT_AI_KEY. Run with `cargo test live_model -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_model() {
        use crate::model::{Host, ItemData};
        let (Ok(url), Ok(model)) = (std::env::var("SHELLPORT_AI_URL"), std::env::var("SHELLPORT_AI_MODEL")) else {
            eprintln!("SHELLPORT_AI_URL and SHELLPORT_AI_MODEL are not set");
            return;
        };
        let api = if std::env::var("SHELLPORT_AI_API").is_ok_and(|a| a == "anthropic") { Api::Anthropic } else { Api::OpenAi };
        let mut vault = Vault::empty();
        vault.put(None, ItemData::Host(Host { label: "nas".into(), address: "192.168.1.20".into(), ..Default::default() }));
        vault.put(None, ItemData::Host(Host { label: "web-1".into(), address: "10.0.0.5".into(), ..Default::default() }));
        let settings = Settings { agent_access: true, agent_all_hosts: true, ..Default::default() };
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let started = std::time::Instant::now();
        let job = start(Request {
            config: Config { api, base_url: url, model, key: std::env::var("SHELLPORT_AI_KEY").unwrap_or_default() },
            history: vec![Turn::User("Which of my servers can you use? Look it up with your tool, then name them.".into())],
            settings,
            vault,
            rt: rt.handle().clone(),
            context: String::new(),
            ctx: egui::Context::default(),
        });
        let mut used_tool = false;
        let mut answer = String::new();
        loop {
            match job.events.recv_timeout(std::time::Duration::from_secs(600)).expect("an event") {
                Event::Turn(t) => {
                    eprintln!("{t:?}
");
                    if let Turn::Tool { name, .. } = &t {
                        used_tool |= name == "list_hosts";
                    }
                    if let Turn::Assistant { text, calls } = &t {
                        if calls.is_empty() {
                            answer = text.clone();
                        }
                    }
                }
                Event::Ask { reply, .. } => {
                    let _ = reply.send(false);
                }
                Event::Note(n) => eprintln!("note: {n}"),
                Event::Failed(e) => panic!("failed: {e}"),
                Event::Done => break,
            }
        }
        eprintln!("took {:.1} s", started.elapsed().as_secs_f32());
        assert!(used_tool, "the model did not look up the hosts");
        assert!(answer.contains("nas") || answer.contains("web-1"), "{answer}");
    }

    #[test]
    fn long_output_is_cut() {
        assert_eq!(clip_output("short"), "short");
        let long = "ä".repeat(MAX_TOOL_OUTPUT);
        let cut = clip_output(&long);
        assert!(cut.len() < long.len() && cut.contains("more characters cut"));
    }
}
