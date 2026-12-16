//! AI access to the hosts: `Shellport.exe --mcp` speaks the Model Context
//! Protocol over stdin/stdout for outside agents, and the assistant inside
//! Shellport (assistant.rs) uses the same tools. They can list the hosts the
//! person allowed, run commands and copy files there. Passwords and keys
//! never leave Shellport: a model only sees names, addresses and output.
//!
//! Safety rules, the same for both: off unless enabled in Settings → AI;
//! only allowed hosts; only hosts whose key is already trusted; optional
//! confirmation before every action; every action is logged.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

use russh::ChannelMsg;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::model::*;
use crate::settings::{AgentLevel, Settings};
use crate::ssh::{self, ConnectPlan, HopTarget, KeyMaterial, UiBridge};
use crate::store::Vault;

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub(crate) const MAX_OUTPUT: usize = 200 * 1024;

struct Ctx {
    rt: tokio::runtime::Runtime,
    bridge: UiBridge,
    calls: Calls,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct AgentLogEntry {
    pub at: i64,
    pub host: String,
    pub action: String,
    pub outcome: String,
    /// Who asked: "agent" (an MCP client) or "assistant" (inside Shellport).
    #[serde(default)]
    pub via: String,
}

/// Appends to the AI activity log (shown under Logs).
pub(crate) fn log_action(via: &str, host: &str, action: &str, outcome: &str) {
    let e = AgentLogEntry {
        at: now_ms(),
        host: host.into(),
        action: action.chars().take(500).collect(),
        outcome: outcome.chars().take(300).collect(),
        via: via.into(),
    };
    if let Ok(line) = serde_json::to_string(&e) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(agent_log_file()) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn agent_log_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("agent-log.jsonl")
}

pub fn read_agent_log(limit: usize) -> Vec<AgentLogEntry> {
    let Ok(text) = std::fs::read_to_string(agent_log_file()) else { return Vec::new() };
    let mut v: Vec<AgentLogEntry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    if v.len() > limit {
        v.drain(0..v.len() - limit);
    }
    v
}

/// A tool a model may call: its name, what it does, and its arguments (a
/// JSON schema).
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

/// The tools on offer (file transfers only when allowed).
pub fn tool_specs(settings: &Settings) -> Vec<ToolSpec> {
    let mut tools = vec![
        json!({
            "name": "list_hosts",
            "description": "List the SSH hosts the person allowed this agent to use (names, addresses, users, groups, tags, detected OS, jump hosts). Shellport also checks which hosts answer right now (field \"reachable\": true, false, or null when it cannot be told, for example behind a proxy), so look at it before connecting: an offline host would only make a command wait and fail. \"wake_on_lan\" says a Wake-on-LAN address is saved (see wake_host). Secrets are never included.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Optional filter on name, address or tag"},
                    "check": {"type": "boolean", "description": "Check which hosts answer (default true; false lists faster)"},
                    "only_reachable": {"type": "boolean", "description": "Only hosts that answer right now (default false)"}
                }
            }
        }),
        json!({
            "name": "run_command",
            "description": "Run a shell command on an allowed host through Shellport (it signs in with the saved credentials, via jump hosts/proxies if configured). Returns exit status, stdout and stderr. If it fails because it needs administrator rights, use run_sudo_command instead of giving up.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string", "description": "Host name (label), address or id from list_hosts"},
                    "command": {"type": "string", "description": "Command line to run"},
                    "timeout_seconds": {"type": "integer", "description": "Default 60, max 900"}
                },
                "required": ["host", "command"]
            }
        }),
        json!({
            "name": "list_snippets",
            "description": "List saved command snippets (name and script).",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "run_snippet",
            "description": "Run a saved snippet on an allowed host.",
            "inputSchema": {
                "type": "object",
                "properties": {"host": {"type": "string"}, "snippet": {"type": "string", "description": "Snippet name"}},
                "required": ["host", "snippet"]
            }
        }),
        json!({
            "name": "list_port_forwards",
            "description": "List the saved port-forwarding rules (tunnels).",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "wake_host",
            "description": "Wake a switched-off computer with Wake-on-LAN (a magic packet to its network card). Uses the address the person saved for the host, or the \"mac\" you give. Optionally waits until the host answers on its SSH port. It only works if the computer's network card listens for it and it is reachable by broadcast (usually the same network).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string", "description": "Host name (label), address or id from list_hosts"},
                    "mac": {"type": "string", "description": "MAC address, if none is saved (aa:bb:cc:dd:ee:ff)"},
                    "wait_seconds": {"type": "integer", "description": "Wait up to this long for the host to answer (default 0 = do not wait, max 180)"}
                },
                "required": ["host"]
            }
        }),
        json!({
            "name": "docker_containers",
            "description": "List the Docker containers of a host with their state (running, exited ...), image and status. Nothing is installed on the host: Shellport runs docker there as the signed-in user.",
            "inputSchema": {
                "type": "object",
                "properties": {"host": {"type": "string", "description": "Host name (label), address or id from list_hosts"}},
                "required": ["host"]
            }
        }),
        json!({
            "name": "docker_action",
            "description": "Start, stop or restart one Docker container on a host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string", "description": "Host name (label), address or id from list_hosts"},
                    "container": {"type": "string", "description": "Container name or id from docker_containers"},
                    "action": {"type": "string", "enum": ["start", "stop", "restart"]}
                },
                "required": ["host", "container", "action"]
            }
        }),
        json!({
            "name": "docker_logs",
            "description": "Read the last log lines of a Docker container on a host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string", "description": "Host name (label), address or id from list_hosts"},
                    "container": {"type": "string", "description": "Container name or id from docker_containers"},
                    "lines": {"type": "integer", "description": "How many of the last lines (default 200, max 2000)"}
                },
                "required": ["host", "container"]
            }
        }),
    ];
    if settings.agent_sudo {
        tools.push(json!({
            "name": "run_sudo_command",
            "description": "Run a shell command with administrator rights (sudo) on an allowed host. Use it when run_command fails with a permission error. The person is asked to allow EVERY single command, so explain what it does; they can decline. You never see a password: Shellport supplies the saved one, or uses passwordless sudo.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string", "description": "Host name (label), address or id from list_hosts"},
                    "command": {"type": "string", "description": "Command line to run as root (without the word sudo)"},
                    "reason": {"type": "string", "description": "Why it needs administrator rights (shown to the person)"},
                    "timeout_seconds": {"type": "integer", "description": "Default 60, max 900"}
                },
                "required": ["host", "command"]
            }
        }));
    }
    if settings.agent_files {
        tools.push(json!({
            "name": "upload_file",
            "description": "Copy a local file to an allowed host over SFTP.",
            "inputSchema": {
                "type": "object",
                "properties": {"host": {"type": "string"}, "local_path": {"type": "string"}, "remote_path": {"type": "string"}},
                "required": ["host", "local_path", "remote_path"]
            }
        }));
        tools.push(json!({
            "name": "download_file",
            "description": "Copy a file from an allowed host to this computer over SFTP.",
            "inputSchema": {
                "type": "object",
                "properties": {"host": {"type": "string"}, "remote_path": {"type": "string"}, "local_path": {"type": "string"}},
                "required": ["host", "remote_path", "local_path"]
            }
        }));
    }
    // docker may need sudo on some hosts; the person is asked for every single such command
    if settings.agent_sudo {
        for t in tools.iter_mut() {
            if t["name"].as_str().is_some_and(|n| n.starts_with("docker_")) {
                t["inputSchema"]["properties"]["use_sudo"] = json!({"type": "boolean", "description": "Run docker with sudo, when the user may not use docker (the person is asked for every single command)"});
            }
        }
    }
    tools.extend(crate::agent_more::specs(settings));
    tools
        .into_iter()
        .map(|t| ToolSpec {
            name: t["name"].as_str().unwrap_or_default().to_string(),
            description: t["description"].as_str().unwrap_or_default().to_string(),
            schema: t["inputSchema"].clone(),
        })
        .collect()
}

/// The tools in the shape of an MCP `tools/list` answer.
fn tool_list(settings: &Settings) -> Value {
    let tools: Vec<Value> = tool_specs(settings).into_iter().map(|t| json!({"name": t.name, "description": t.description, "inputSchema": t.schema})).collect();
    json!({ "tools": tools })
}

fn text_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({ "content": [{"type": "text", "text": text.into()}], "isError": is_error })
}

pub(crate) fn allowed(settings: &Settings, id: &str) -> bool {
    settings.agent_all_hosts || settings.agent_hosts.iter().any(|h| h == id)
}

pub(crate) fn find_host(vault: &Vault, settings: &Settings, needle: &str) -> Result<(Id, Host), String> {
    let n = needle.trim().to_lowercase();
    let hosts: Vec<(Id, Host)> = vault.hosts().into_iter().filter(|(id, _)| allowed(settings, id)).collect();
    let exact: Vec<&(Id, Host)> = hosts
        .iter()
        .filter(|(id, h)| id.to_lowercase() == n || h.display_label().to_lowercase() == n || h.address.to_lowercase() == n)
        .collect();
    match exact.len() {
        1 => return Ok(exact[0].clone()),
        n if n > 1 => return Err(format!("'{needle}' matches several hosts; use the id from list_hosts.")),
        _ => {}
    }
    let partial: Vec<&(Id, Host)> = hosts.iter().filter(|(_, h)| h.display_label().to_lowercase().contains(&n)).collect();
    match partial.len() {
        1 => Ok(partial[0].clone()),
        0 => Err(format!("No allowed host matches '{needle}'. Call list_hosts to see the hosts you may use.")),
        _ => Err(format!("'{needle}' matches several hosts; be more specific or use the id.")),
    }
}

fn key_material(vault: &Vault, id: &str) -> Option<KeyMaterial> {
    let k = vault.key(id)?;
    Some(KeyMaterial { label: k.label.clone(), private_key: k.private_key.clone(), passphrase: k.passphrase.clone(), certificate: k.certificate.clone() })
}

fn hop(vault: &Vault, host_id: &str) -> Option<HopTarget> {
    let host = vault.host(host_id)?;
    let cfg = vault.effective_ssh(host);
    let mut username = cfg.username.clone().unwrap_or_default();
    let mut password = cfg.password.clone().filter(|p| !p.is_empty());
    let mut keys = Vec::new();
    if let Some(k) = cfg.key_id.as_deref().and_then(|k| key_material(vault, k)) {
        keys.push(k);
    }
    if let Some(ident) = cfg.identity_id.as_deref().and_then(|i| vault.identity(i)) {
        if username.is_empty() {
            username = ident.username.clone();
        }
        if password.is_none() {
            password = ident.password.clone().filter(|p| !p.is_empty());
        }
        if let Some(k) = ident.key_id.as_deref().and_then(|k| key_material(vault, k)) {
            keys.push(k);
        }
    }
    Some(HopTarget {
        host_id: Some(host_id.to_string()),
        label: host.display_label().to_string(),
        address: host.address.clone(),
        port: cfg.port.unwrap_or(DEFAULT_SSH_PORT),
        username,
        password,
        keys,
        proxy: cfg.proxy.clone().filter(|p| !p.host.trim().is_empty()),
        strict_host_key: true,
    })
}

pub(crate) fn plan(vault: &Vault, settings: &Settings, host_id: &str) -> Option<ConnectPlan> {
    let host = vault.host(host_id)?;
    let cfg = vault.effective_ssh(host);
    let target = hop(vault, host_id)?;
    let jumps = cfg.jump_hosts.iter().filter(|j| j.as_str() != host_id).filter_map(|j| hop(vault, j)).collect();
    Some(ConnectPlan {
        jumps,
        target,
        keepalive_secs: cfg.keepalive_secs.unwrap_or(settings.keepalive_secs),
        timeout_secs: cfg.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS),
        known_hosts: vault.known_hosts().into_iter().map(|(_, k)| k).collect(),
        agent_keys: Vec::new(),
    })
}

/// How a host answers on the way to it.
pub(crate) enum Reach {
    Answers(u128),
    NoAnswer(String),
    Unknown(String),
}

/// What to knock on to find out whether a host can be reached: its own SSH port, or the port of its
/// first jump host when it is reached through one. Behind a proxy nothing can be said.
pub(crate) struct ProbeTarget {
    pub(crate) address: String,
    pub(crate) port: u16,
    pub(crate) via: Option<String>,
}

pub(crate) fn probe_target(vault: &Vault, h: &Host) -> Result<ProbeTarget, String> {
    let cfg = vault.effective_ssh(h);
    if cfg.proxy.as_ref().is_some_and(|p| !p.host.trim().is_empty()) {
        return Err("it is reached through a proxy".into());
    }
    if let Some(j) = cfg.jump_hosts.first().and_then(|j| vault.host(j)) {
        let jcfg = vault.effective_ssh(j);
        return Ok(ProbeTarget { address: j.address.trim().to_string(), port: jcfg.port.unwrap_or(DEFAULT_SSH_PORT), via: Some(j.display_label().to_string()) });
    }
    Ok(ProbeTarget { address: h.address.trim().to_string(), port: cfg.port.unwrap_or(DEFAULT_SSH_PORT), via: None })
}

/// A plain connection to the port, nothing is sent (the same test as the dot on a host card).
pub(crate) fn run_probe(t: &Result<ProbeTarget, String>, timeout: Duration) -> Reach {
    match t {
        Err(why) => Reach::Unknown(why.clone()),
        Ok(t) => match crate::ui::pages::hosts::probe_port(&t.address, t.port, timeout) {
            Ok(ms) => Reach::Answers(ms),
            Err(e) => Reach::NoAnswer(e),
        },
    }
}

/// Whether the host behind its jump hosts answers: Shellport signs in to the
/// jump hosts and asks the last one to open a connection to the host's SSH
/// port (knocking on the jump host alone says nothing about the host behind
/// it). Hosts without jump hosts are not asked again.
pub(crate) async fn reach_through_jumps(plan: &ConnectPlan, bridge: &UiBridge, wait: Duration) -> Option<Reach> {
    let last = plan.jumps.last()?.clone();
    let mut chain = plan.clone();
    chain.target = last.clone();
    chain.jumps.pop();
    chain.timeout_secs = chain.timeout_secs.min(wait.as_secs().max(3) as u32);
    let target = (plan.target.address.clone(), plan.target.port);
    let check = async {
        let conn = match ssh::connect(&chain, bridge, Arc::new(|_| {})).await {
            Ok(c) => c,
            Err(e) => return Reach::Unknown(format!("could not sign in to the jump host {}: {}", last.label, e.0)),
        };
        let r = match conn.handle.channel_open_direct_tcpip(target.0.clone(), target.1 as u32, "127.0.0.1", 0).await {
            Ok(ch) => {
                let _ = ch.close().await;
                Reach::Answers(0)
            }
            Err(russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::AdministrativelyProhibited)) => Reach::Unknown(format!("the jump host {} does not allow forwarding", last.label)),
            Err(_) => Reach::NoAnswer(format!("the jump host {} cannot reach {}:{}", last.label, target.0, target.1)),
        };
        conn.close().await;
        r
    };
    Some(match tokio::time::timeout(wait, check).await {
        Ok(r) => r,
        Err(_) => Reach::NoAnswer(format!("no answer through the jump host {} in time", last.label)),
    })
}

/// What the answer means in words, for the agent.
pub(crate) fn reach_detail(r: &Reach, t: &Result<ProbeTarget, String>) -> String {
    let via = match t {
        Ok(ProbeTarget { via: Some(v), address, port }) => format!(" (the jump host {v}, {address}:{port})"),
        Ok(ProbeTarget { address, port, .. }) => format!(" ({address}:{port})"),
        Err(_) => String::new(),
    };
    match r {
        Reach::Answers(ms) => format!("answers in {ms} ms{via}"),
        Reach::NoAnswer(why) => format!("no answer{via}: {why}"),
        Reach::Unknown(why) => format!("not checked: {why}"),
    }
}

/// A message when the host does not answer right now (so the agent does not wait for a connection
/// that cannot come), otherwise nothing. Hosts that cannot be tested are tried as usual.
pub(crate) fn offline(vault: &Vault, settings: &Settings, id: &str, host: &Host) -> Option<String> {
    let t = probe_target(vault, host);
    let r = run_probe(&t, Duration::from_secs(4));
    if !matches!(r, Reach::NoAnswer(_)) {
        return None;
    }
    let wake = if settings.wol_macs.contains_key(id) { " A Wake-on-LAN address is saved for this host, so wake_host can try to wake it." } else { "" };
    Some(format!(
        "{} does not answer right now: {}. It may be switched off, or the network or VPN to it is down. Call list_hosts to see which hosts answer.{wake}",
        host.display_label(),
        reach_detail(&r, &t)
    ))
}

/// What the person is asked before an action (when confirmation is on).
/// Goes as JSON to the window program (`--agent-ask`), which may be a newer
/// Shellport: fields it does not get keep their defaults.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Ask {
    pub host: String,
    pub address: String,
    /// The command, or what happens ("upload a → host:b").
    pub what: String,
    /// `what` says what happens (a transfer, Docker, Wake-on-LAN) instead of
    /// being a shell command.
    pub transfer: bool,
    /// Runs with administrator rights: asked every single time.
    pub sudo: bool,
    /// Why the agent wants it, when it said so.
    pub reason: Option<String>,
    /// The question is about a plugin: `what` is its script, or what changed in it.
    pub plugin: Option<PluginAsk>,
}

/// What the question says about a plugin.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PluginAsk {
    pub name: String,
    /// The action's title.
    pub title: String,
    /// The values of this run, "name: value".
    pub params: Vec<String>,
    /// The program that starts on this PC, if any.
    pub program: String,
    /// The plugin is not the version the person allowed.
    pub changed: bool,
    /// `what` shows the lines that changed in the script.
    pub script_changed: bool,
    /// Asked for by another program (`--plugin-run`), not by an AI.
    pub from_program: bool,
}

/// What the person answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Allow,
    /// Allow, and from now on without asking (offered for plugins).
    Always,
    Deny,
    /// Nobody answered in time.
    NoAnswer,
}

impl Answer {
    pub fn from_bool(allow: bool) -> Answer {
        if allow {
            Answer::Allow
        } else {
            Answer::Deny
        }
    }
}

/// What a model is told when the question timed out: not a no from the person.
pub(crate) const NO_ANSWER: &str = "Time ran out: nobody answered Shellport's question within 2 minutes, so nothing was done. The person may be away; this is not a no from them.";

/// What a tool call needs: the person's settings and vault, a runtime to
/// connect on, a bridge for the connection's questions (turned down: an
/// unknown host key is not accepted for a model), a way to ask the person
/// before an action, and who asks (for the log).
pub struct ToolEnv<'a> {
    pub settings: &'a Settings,
    pub vault: &'a Vault,
    pub rt: &'a tokio::runtime::Handle,
    pub bridge: &'a UiBridge,
    pub confirm: &'a dyn Fn(&Ask) -> Answer,
    pub via: &'a str,
    /// Set when the call was cancelled: a plugin that is running is stopped.
    pub cancel: &'a Arc<std::sync::atomic::AtomicBool>,
}

impl ToolEnv<'_> {
    /// Asks the person. When they did not allow it, the error is the answer for the
    /// model (`declined` when they said no) and the outcome for the log.
    pub(crate) fn permit(&self, ask: &Ask, declined: &str) -> Result<(), (String, &'static str)> {
        match (self.confirm)(ask) {
            Answer::Allow | Answer::Always => Ok(()),
            Answer::Deny => Err((declined.to_string(), "declined by the person")),
            Answer::NoAnswer => Err((NO_ANSWER.to_string(), "no answer from the person in time")),
        }
    }
}

/// A tool's answer for the model.
#[derive(Clone, Debug)]
pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
}

pub(crate) fn output(text: impl Into<String>, is_error: bool) -> ToolOutput {
    ToolOutput { text: text.into(), is_error }
}

/// Hosts the person allowed for a while ("10 minutes without asking"):
/// (host, address, until when). Only in this agent program's memory, so the
/// allowance ends with the agent's connection at the latest.
static GRANTS: std::sync::Mutex<Vec<(String, String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// Whether the person allowed this host for a while. Never for sudo: that
/// is asked every single time.
fn granted(grants: &[(String, String, std::time::Instant)], ask: &Ask, now: std::time::Instant) -> bool {
    !ask.sudo && grants.iter().any(|(host, address, until)| *host == ask.host && *address == ask.address && now < *until)
}

/// Where this agent program was started from, noted at its start. An update
/// puts the new Shellport there while this one keeps running (on Windows the
/// running file is moved aside, on Linux it is replaced).
static PROGRAM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The confirmation for MCP agents: Shellport's own question window, opened
/// by the Shellport installed now (so it is the newest window even when this
/// program is older), else by this program, else a plain dialog when no
/// window can open.
pub(crate) fn confirm_window(ask: &Ask) -> Answer {
    use crate::ui::agent_ask::{self, Asked, Decision};
    let now = std::time::Instant::now();
    // a plugin has its own "always"; the 10 minutes for commands say nothing about it
    if ask.plugin.is_none() {
        let mut grants = GRANTS.lock().unwrap_or_else(|e| e.into_inner());
        grants.retain(|(_, _, until)| now < *until);
        if granted(&grants, ask, now) {
            return Answer::Allow;
        }
    }
    let dialog = || Decision { allow: plain_dialog(ask), ..Decision::DENY };
    let here = || agent_ask::ask(ask).unwrap_or_else(dialog);
    let decision = match PROGRAM.get().map(|p| agent_ask::ask_in_program(p, ask)) {
        Some(Asked::Answer(d)) => d,
        Some(Asked::NoWindow) => dialog(),
        Some(Asked::Failed) | None => here(),
    };
    if !decision.allow {
        return if decision.timed_out { Answer::NoAnswer } else { Answer::Deny };
    }
    if ask.plugin.is_some() {
        return if decision.always { Answer::Always } else { Answer::Allow };
    }
    if decision.grant && !ask.sudo {
        let until = std::time::Instant::now() + crate::ui::agent_ask::GRANT_TIME;
        GRANTS.lock().unwrap_or_else(|e| e.into_inner()).push((ask.host.clone(), ask.address.clone(), until));
    }
    Answer::Allow
}

/// The question as one text, for a plain system dialog.
fn plain_question(ask: &Ask) -> String {
    let mut text = if let Some(p) = &ask.plugin {
        let mut t = format!("An AI agent wants to run the plugin \"{}\" ({}) on {} ({}).", p.name, p.title, ask.host, ask.address);
        if p.changed {
            t.push_str("\n\nThe plugin was CHANGED since you allowed it.");
        }
        for v in &p.params {
            t.push_str(&format!("\n{v}"));
        }
        if !p.program.is_empty() {
            t.push_str(&format!("\nStarts on this PC: {}", p.program));
        }
        t.push_str(&format!("\n\n{}", ask.what.chars().take(1500).collect::<String>()));
        t
    } else if ask.transfer {
        format!("An AI agent wants to {}.", ask.what)
    } else {
        format!("An AI agent wants to run this on {} ({}):\n\n{}", ask.host, ask.address, ask.what)
    };
    if ask.sudo {
        text.push_str("\n\nWith ADMINISTRATOR rights (sudo).");
    }
    if let Some(reason) = &ask.reason {
        text.push_str(&format!("\n\nIts reason: {reason}"));
    }
    if !ask.transfer && looks_destructive(&ask.what) {
        text.push_str("\n\nWARNING: this looks like it can destroy data or stop the system.");
    }
    text.push_str("\n\nAllow?");
    text
}

fn plain_dialog(ask: &Ask) -> bool {
    let r = rfd::MessageDialog::new()
        .set_title("Shellport: AI agent request")
        .set_description(plain_question(ask))
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    matches!(r, rfd::MessageDialogResult::Yes)
}

/// A bridge whose connection questions are all turned down: nobody can
/// answer them for a model (unknown host keys, missing passwords).
pub fn refusing_bridge(ctx: egui::Context) -> UiBridge {
    let (tx, rx) = std::sync::mpsc::channel::<ssh::Event>();
    std::thread::spawn(move || {
        while let Ok(ev) = rx.recv() {
            if let ssh::Event::Prompt(p) = ev {
                match p {
                    ssh::Prompt::HostKey { reply, .. } => {
                        let _ = reply.send(ssh::HostKeyDecision::Reject);
                    }
                    ssh::Prompt::Secret { reply, .. } => {
                        let _ = reply.send(None);
                    }
                    ssh::Prompt::KeyboardInteractive { reply, .. } => {
                        let _ = reply.send(None);
                    }
                }
            }
        }
    });
    UiBridge::new(tx, ctx)
}

/// The command line that runs `command` as root. With a password to hand it is read from the
/// standard input (never from the command line, so it shows up nowhere); without one only
/// passwordless sudo works (`-n`: it fails instead of waiting for a password).
pub(crate) fn sudo_command(command: &str, with_password: bool) -> String {
    let quoted = format!("'{}'", command.replace('\'', "'\\''"));
    if with_password {
        format!("sudo -S -p '' -- sh -c {quoted}")
    } else {
        format!("sudo -n -- sh -c {quoted}")
    }
}

/// Words that make a command worth a second look before it runs as root.
pub(crate) fn looks_destructive(command: &str) -> bool {
    let c = format!(" {} ", command.to_lowercase());
    [
        "rm -rf", "rm -fr", "rm -r ", " mkfs", "dd if=", "dd of=", "wipefs", "fdisk", "parted", "> /dev/sd", "> /dev/nvme", "chmod -r", "chown -r", ":(){", "shutdown", "reboot", "poweroff", " halt ", "userdel", "passwd ", "iptables -f", "ufw disable", "systemctl disable", "systemctl mask", "docker system prune", "drop database", "drop table",
    ]
    .iter()
    .any(|w| c.contains(w))
}

pub(crate) fn truncate(mut s: String) -> String {
    if s.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n…(output truncated)");
    }
    s
}

pub(crate) async fn run_remote(plan: &ConnectPlan, bridge: &UiBridge, command: &str, timeout: Duration, stdin: Option<&[u8]>) -> Result<(Option<u32>, String, String), String> {
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let result = async {
        let mut ch = conn.handle.channel_open_session().await.map_err(|e| e.to_string())?;
        ch.exec(true, command).await.map_err(|e| e.to_string())?;
        if let Some(data) = stdin {
            // a few bytes (a password line): safe to send before reading
            ch.data(data).await.map_err(|e| e.to_string())?;
            ch.eof().await.map_err(|e| e.to_string())?;
        }
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut status = None;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, ch.wait()).await {
                Err(_) => {
                    err.extend_from_slice(b"\n(timed out)");
                    break;
                }
                Ok(None) | Ok(Some(ChannelMsg::Close)) => break,
                Ok(Some(ChannelMsg::Data { data })) => {
                    if out.len() < MAX_OUTPUT * 2 {
                        out.extend_from_slice(&data);
                    }
                }
                Ok(Some(ChannelMsg::ExtendedData { data, .. })) => {
                    if err.len() < MAX_OUTPUT * 2 {
                        err.extend_from_slice(&data);
                    }
                }
                Ok(Some(ChannelMsg::ExitStatus { exit_status })) => status = Some(exit_status),
                Ok(Some(ChannelMsg::Failure)) => return Err("The server refused to run the command.".to_string()),
                Ok(Some(_)) => {}
            }
        }
        Ok((status, String::from_utf8_lossy(&out).to_string(), String::from_utf8_lossy(&err).to_string()))
    }
    .await;
    conn.close().await;
    result
}

pub(crate) async fn sftp_session(conn: &ssh::Connection) -> Result<russh_sftp::client::SftpSession, String> {
    let ch = conn.handle.channel_open_session().await.map_err(|e| e.to_string())?;
    ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
    russh_sftp::client::SftpSession::new(ch.into_stream()).await.map_err(|e| e.to_string())
}

/// Signs in and opens SFTP once (for hosts that offer no shell).
pub(crate) async fn sftp_works(plan: &ConnectPlan, bridge: &UiBridge) -> Result<(), String> {
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let r = async {
        let sftp = sftp_session(&conn).await?;
        sftp.canonicalize(".").await.map_err(|e| e.to_string())?;
        let _ = sftp.close().await;
        Ok(())
    }
    .await;
    conn.close().await;
    r
}

async fn upload(plan: &ConnectPlan, bridge: &UiBridge, local: &str, remote: &str) -> Result<u64, String> {
    let mut src = tokio::fs::File::open(local).await.map_err(|e| format!("{local}: {e}"))?;
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let r = async {
        let sftp = sftp_session(&conn).await?;
        let mut dst = sftp.create(remote.to_string()).await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            total += n as u64;
        }
        dst.shutdown().await.map_err(|e| e.to_string())?;
        let _ = sftp.close().await;
        Ok(total)
    }
    .await;
    conn.close().await;
    r
}

async fn download(plan: &ConnectPlan, bridge: &UiBridge, remote: &str, local: &str) -> Result<u64, String> {
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let r = async {
        let sftp = sftp_session(&conn).await?;
        let mut src = sftp.open(remote.to_string()).await.map_err(|e| e.to_string())?;
        let mut dst = tokio::fs::File::create(local).await.map_err(|e| format!("{local}: {e}"))?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            total += n as u64;
        }
        dst.flush().await.map_err(|e| e.to_string())?;
        let _ = sftp.close().await;
        Ok(total)
    }
    .await;
    conn.close().await;
    r
}

/// Whether a path on this PC lies in Shellport's data folder, also by way of `..` or a link.
pub(crate) fn in_data_dir(local: &str) -> bool {
    use std::path::{Path, PathBuf};
    fn real(p: &Path) -> PathBuf {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        // the longest part that exists is resolved, the rest is added back
        let mut rest = Vec::new();
        let mut cur = p.as_path();
        loop {
            if let Ok(found) = cur.canonicalize() {
                return rest.iter().rev().fold(found, |acc, part| acc.join(part));
            }
            match (cur.parent(), cur.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    cur = parent;
                }
                _ => return p.clone(),
            }
        }
    }
    let fold = |p: PathBuf| if cfg!(windows) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p };
    fold(real(Path::new(local))).starts_with(fold(real(&crate::paths::data_dir())))
}

pub(crate) fn arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("missing '{name}'"))
}

/// Answers an MCP `tools/call`: with the saved settings and vault, and the
/// confirmation window.
fn call_tool(ctx: &Ctx, name: &str, args: &Value, cancel: &Arc<std::sync::atomic::AtomicBool>) -> Value {
    let settings = Settings::load();
    if !settings.agent_access {
        return text_result("AI agent access is turned off. The person can enable it in Shellport → Settings → AI agents.", true);
    }
    let vault = match Vault::open_for_agent() {
        Ok(v) => v,
        Err(e) => return text_result(format!("The Shellport vault cannot be opened: {e}"), true),
    };
    let env = ToolEnv { settings: &settings, vault: &vault, rt: ctx.rt.handle(), bridge: &ctx.bridge, confirm: &confirm_window, via: "agent", cancel };
    let out = run_tool(&env, name, args);
    text_result(out.text, out.is_error)
}

/// Runs one tool for a model, under the rules: host access on, allowed
/// hosts only, the person's confirmation when that is on, everything logged.
pub fn run_tool(env: &ToolEnv, name: &str, args: &Value) -> ToolOutput {
    let settings = env.settings;
    let vault = env.vault;
    if !settings.agent_access {
        return output("Host access for AI is turned off. The person can enable it in Shellport → Settings → AI.", true);
    }
    if let Some(out) = crate::plugins::tool::run(env, name, args) {
        return out;
    }
    if let Some(out) = crate::agent_more::run(env, name, args) {
        return out;
    }
    match name {
        "list_hosts" => {
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let only_up = args.get("only_reachable").and_then(|v| v.as_bool()).unwrap_or(false);
            let check = args.get("check").and_then(|v| v.as_bool()).unwrap_or(true) || only_up;
            let hosts: Vec<(Id, Host)> = vault
                .hosts()
                .into_iter()
                .filter(|(id, _)| allowed(settings, id))
                .filter(|(_, h)| q.is_empty() || h.display_label().to_lowercase().contains(&q) || h.address.to_lowercase().contains(&q) || h.tags.iter().any(|t| t.to_lowercase().contains(&q)))
                .collect();
            // which of them answer right now, all asked at once
            let targets: Vec<Result<ProbeTarget, String>> = hosts.iter().map(|(_, h)| probe_target(&vault, h)).collect();
            let reach: Vec<Option<Reach>> = if check {
                std::thread::scope(|s| {
                    let joins: Vec<_> = targets.iter().map(|t| s.spawn(move || run_probe(t, Duration::from_millis(2500)))).collect();
                    joins.into_iter().map(|j| j.join().ok()).collect()
                })
            } else {
                hosts.iter().map(|_| None).collect()
            };
            // behind a jump host that answers: ask the jump host whether the host itself does
            let (rt, bridge) = (env.rt, env.bridge);
            let behind: Vec<Option<Reach>> = std::thread::scope(|s| {
                let joins: Vec<_> = hosts
                    .iter()
                    .zip(&targets)
                    .zip(&reach)
                    .map(|(((id, _), t), r)| {
                        let via_jump = matches!(t, Ok(ProbeTarget { via: Some(_), .. })) && matches!(r, Some(Reach::Answers(_)));
                        s.spawn(move || {
                            if !via_jump {
                                return None;
                            }
                            let p = plan(vault, settings, id)?;
                            rt.block_on(reach_through_jumps(&p, bridge, Duration::from_secs(8)))
                        })
                    })
                    .collect();
                joins.into_iter().map(|j| j.join().ok().flatten()).collect()
            });
            let mut list: Vec<Value> = Vec::new();
            for (i, (((id, h), r), deep)) in hosts.into_iter().zip(reach).zip(behind).enumerate() {
                let (reachable, detail) = match (&r, &deep) {
                    (Some(Reach::Answers(_)), Some(Reach::Answers(_))) => (json!(true), format!("{} and the host behind it answers", reach_detail(r.as_ref().unwrap(), &targets[i]))),
                    (Some(Reach::Answers(_)), Some(Reach::NoAnswer(why))) => (json!(false), format!("no answer: {why}")),
                    (Some(Reach::Answers(_)), Some(Reach::Unknown(why))) => (Value::Null, format!("the jump host answers, the host behind it was not checked: {why}")),
                    (Some(Reach::Answers(_)), None) => (json!(true), reach_detail(r.as_ref().unwrap(), &targets[i])),
                    (Some(Reach::NoAnswer(_)), _) => (json!(false), reach_detail(r.as_ref().unwrap(), &targets[i])),
                    (Some(Reach::Unknown(_)), _) => (Value::Null, reach_detail(r.as_ref().unwrap(), &targets[i])),
                    (None, _) => (Value::Null, "not checked".to_string()),
                };
                if only_up && reachable != json!(true) {
                    continue;
                }
                let cfg = vault.effective_ssh(&h);
                let group = vault.group_chain(h.group_id.as_deref()).into_iter().rev().map(|(_, g)| g.label).collect::<Vec<_>>().join(" / ");
                let user = cfg.username.clone().or_else(|| cfg.identity_id.as_deref().and_then(|i| vault.identity(i)).map(|i| i.username.clone())).unwrap_or_default();
                let via: Vec<String> = cfg.jump_hosts.iter().filter_map(|j| vault.host(j).map(|x| x.display_label().to_string())).collect();
                list.push(json!({
                    "id": id, "name": h.display_label(), "address": h.address, "port": cfg.port.unwrap_or(DEFAULT_SSH_PORT),
                    "reachable": reachable, "reach_detail": detail, "wake_on_lan": settings.wol_macs.contains_key(&id),
                    "user": user, "group": group, "tags": h.tags, "os": h.os, "via_jump_hosts": via,
                    "host_key_trusted": vault.known_hosts().iter().any(|(_, k)| k.matches(&h.address, cfg.port.unwrap_or(DEFAULT_SSH_PORT)))
                }));
            }
            if list.is_empty() && only_up {
                return output("No allowed host answers right now. The network or VPN may be down, or the machines are off (list_hosts without only_reachable shows all of them, and wake_host can wake some).", false);
            }
            if list.is_empty() {
                return output("No hosts are shared with AI yet. The person can tick hosts in Shellport → Settings → AI.", false);
            }
            output(serde_json::to_string_pretty(&list).unwrap_or_default(), false)
        }
        "list_snippets" => {
            let list: Vec<Value> = vault.snippets().into_iter().map(|(_, s)| json!({"name": s.display_label(), "script": s.script})).collect();
            output(serde_json::to_string_pretty(&list).unwrap_or_default(), false)
        }
        "list_port_forwards" => {
            let list: Vec<Value> = vault
                .rules()
                .into_iter()
                .map(|(_, r)| {
                    let host = r.host_id.as_deref().and_then(|h| vault.host(h)).map(|h| h.display_label().to_string()).unwrap_or_default();
                    json!({"label": r.label, "type": r.kind.label(), "host": host, "bind": r.bind_address, "port": r.local_port, "destination": format!("{}:{}", r.dest_host, r.dest_port), "description": r.describe(&host)})
                })
                .collect();
            output(serde_json::to_string_pretty(&list).unwrap_or_default(), false)
        }
        "run_command" | "run_snippet" => {
            let host_arg = match arg(args, "host") {
                Ok(h) => h,
                Err(e) => return output(e, true),
            };
            let command = if name == "run_snippet" {
                let wanted = match arg(args, "snippet") {
                    Ok(s) => s.to_lowercase(),
                    Err(e) => return output(e, true),
                };
                match vault.snippets().into_iter().find(|(_, s)| s.display_label().to_lowercase() == wanted) {
                    Some((_, s)) => {
                        if !crate::snippet_vars::placeholders(&s.script).is_empty() {
                            return output("This snippet has {{placeholders}} that only the person can fill in. Use run_command with the final command instead.", true);
                        }
                        s.script
                    }
                    None => return output(format!("No snippet named '{wanted}'."), true),
                }
            } else {
                match arg(args, "command") {
                    Ok(c) => c.to_string(),
                    Err(e) => return output(e, true),
                }
            };
            let (id, host) = match find_host(vault, settings, host_arg) {
                Ok(x) => x,
                Err(e) => return output(e, true),
            };
            let Some(plan) = plan(vault, settings, &id) else { return output("Host not found.", true) };
            // no point in asking the person, or waiting, when the host is offline
            if let Some(msg) = offline(vault, settings, &id, &host) {
                return output(msg, true);
            }
            let label = host.display_label().to_string();
            let level = crate::agent_more::level_for(vault, settings, &id);
            if level == AgentLevel::ReadOnly {
                if let Err(why) = crate::cmdcheck::read_only(&command) {
                    log_action(env.via, &label, &command, "refused: host is read only");
                    return crate::agent_more::read_only_refusal(&label, &why);
                }
            }
            let ask = Ask { host: label.clone(), address: host.address.clone(), what: command.clone(), ..Default::default() };
            if crate::agent_more::ask_needed(settings, level) {
                if let Err((msg, outcome)) = env.permit(&ask, "The person declined this command.") {
                    log_action(env.via, &label, &command, outcome);
                    return output(msg, true);
                }
            }
            let timeout = Duration::from_secs(args.get("timeout_seconds").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 900));
            let r = env.rt.block_on(run_remote(&plan, env.bridge, &command, timeout, None));
            match r {
                Ok((status, out, err)) => {
                    let st = status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into());
                    log_action(env.via, &label, &command, &format!("exit {st}"));
                    let text = truncate(format!("exit status: {st}\n--- stdout ---\n{out}\n--- stderr ---\n{err}"));
                    output(text, status.map(|s| s != 0).unwrap_or(false))
                }
                Err(e) => {
                    log_action(env.via, &label, &command, &format!("failed: {e}"));
                    output(format!("Could not run the command on {label}: {e}"), true)
                }
            }
        }
        "run_sudo_command" => {
            if !settings.agent_sudo {
                return output("Sudo requests are turned off. The person can allow them in Shellport → Settings → AI agents.", true);
            }
            let (host_arg, command) = match (arg(args, "host"), arg(args, "command")) {
                (Ok(h), Ok(c)) => (h, c),
                (Err(e), _) | (_, Err(e)) => return output(e, true),
            };
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("").trim().chars().take(300).collect::<String>();
            let (id, host) = match find_host(&vault, &settings, host_arg) {
                Ok(x) => x,
                Err(e) => return output(e, true),
            };
            let Some(plan) = plan(&vault, &settings, &id) else { return output("Host not found.", true) };
            // no point in asking the person, or waiting, when the host is offline
            if let Some(msg) = offline(&vault, &settings, &id, &host) {
                return output(msg, true);
            }
            let label = host.display_label().to_string();
            if crate::agent_more::level_for(&vault, &settings, &id) == AgentLevel::ReadOnly {
                return crate::agent_more::read_only_refusal(&label, "sudo commands are not allowed there");
            }
            let password = plan.target.password.clone().filter(|p| !p.is_empty());
            // asked every time: the confirmation setting does not apply here
            let ask = Ask {
                host: label.clone(),
                address: host.address.clone(),
                what: command.to_string(),
                sudo: true,
                reason: (!reason.is_empty()).then(|| reason.clone()),
                ..Default::default()
            };
            if let Err((msg, outcome)) = env.permit(&ask, "The person declined to run this command with sudo. Do not retry it; ask what they would like instead.") {
                log_action(env.via, &label, &format!("sudo {command}"), outcome);
                return output(msg, true);
            }
            let full = sudo_command(command, password.is_some());
            let stdin = password.as_ref().map(|p| format!("{p}\n").into_bytes());
            let timeout = Duration::from_secs(args.get("timeout_seconds").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 900));
            let r = env.rt.block_on(run_remote(&plan, env.bridge, &full, timeout, stdin.as_deref()));
            match r {
                Ok((status, out, err)) => {
                    let st = status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into());
                    log_action(env.via, &label, &format!("sudo {command}"), &format!("exit {st}"));
                    // whatever sudo printed, a password must never travel back to the agent
                    let scrub = |t: String| match &password {
                        Some(p) if p.len() >= 4 => t.replace(p.as_str(), "[password]"),
                        _ => t,
                    };
                    let text = truncate(scrub(format!("exit status: {st}\n--- stdout ---\n{out}\n--- stderr ---\n{err}")));
                    let hint = if password.is_none() && st != "0" && err.contains("password is required") {
                        "\nNote: this host has no saved password, so only passwordless sudo works. The person can save the password in the host's settings.".to_string()
                    } else {
                        String::new()
                    };
                    output(format!("{text}{hint}"), status.map(|s| s != 0).unwrap_or(false))
                }
                Err(e) => {
                    log_action(env.via, &label, &format!("sudo {command}"), &format!("failed: {e}"));
                    output(format!("Could not run the command on {label}: {e}"), true)
                }
            }
        }
        "upload_file" | "download_file" => {
            if !settings.agent_files {
                return output("File transfers are not allowed for AI (Settings → AI).", true);
            }
            let (host_arg, local, remote) = match (arg(args, "host"), arg(args, "local_path"), arg(args, "remote_path")) {
                (Ok(h), Ok(l), Ok(r)) => (h, l, r),
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return output(e, true),
            };
            if in_data_dir(local) {
                return output("That path is inside Shellport's own folder (the vault, the plugins and what the person allowed). File transfers for AI do not touch it.", true);
            }
            let (id, host) = match find_host(vault, settings, host_arg) {
                Ok(x) => x,
                Err(e) => return output(e, true),
            };
            let Some(plan) = plan(vault, settings, &id) else { return output("Host not found.", true) };
            // no point in asking the person, or waiting, when the host is offline
            if let Some(msg) = offline(vault, settings, &id, &host) {
                return output(msg, true);
            }
            let label = host.display_label().to_string();
            let level = crate::agent_more::level_for(vault, settings, &id);
            if name == "upload_file" && level == AgentLevel::ReadOnly {
                return crate::agent_more::read_only_refusal(&label, "uploading writes a file");
            }
            let what = if name == "upload_file" { format!("upload {local} → {label}:{remote}") } else { format!("download {label}:{remote} → {local}") };
            let ask = Ask { host: label.clone(), address: host.address.clone(), what: what.clone(), transfer: true, ..Default::default() };
            if crate::agent_more::ask_needed(settings, level) {
                if let Err((msg, outcome)) = env.permit(&ask, "The person declined this transfer.") {
                    log_action(env.via, &label, &what, outcome);
                    return output(msg, true);
                }
            }
            let r = if name == "upload_file" {
                env.rt.block_on(upload(&plan, env.bridge, local, remote))
            } else {
                env.rt.block_on(download(&plan, env.bridge, remote, local))
            };
            match r {
                Ok(n) => {
                    log_action(env.via, &label, &what, &format!("{n} bytes"));
                    output(format!("Done: {n} bytes."), false)
                }
                Err(e) => {
                    log_action(env.via, &label, &what, &format!("failed: {e}"));
                    output(format!("Transfer failed: {e}"), true)
                }
            }
        }
        "wake_host" => {
            let host_arg = match arg(args, "host") {
                Ok(h) => h,
                Err(e) => return output(e, true),
            };
            let (id, host) = match find_host(&vault, &settings, host_arg) {
                Ok(x) => x,
                Err(e) => return output(e, true),
            };
            let label = host.display_label().to_string();
            let mac_text = args.get("mac").and_then(|v| v.as_str()).map(str::to_string).or_else(|| settings.wol_macs.get(&id).cloned()).unwrap_or_default();
            let Some(mac) = crate::wol::parse_mac(&mac_text) else {
                return output(format!("No usable MAC address for {label}. Give one as \"mac\" (aa:bb:cc:dd:ee:ff), or the person can save it in Shellport (host menu → Wake up…)."), true);
            };
            let ask = Ask { host: label.clone(), address: host.address.clone(), what: format!("wake {label} with Wake-on-LAN (MAC {})", crate::wol::format_mac(mac)), transfer: true, ..Default::default() };
            if crate::agent_more::ask_needed(settings, crate::agent_more::level_for(vault, settings, &id)) {
                if let Err((msg, outcome)) = env.permit(&ask, "The person declined to wake this host.") {
                    log_action(env.via, &label, "wake (Wake-on-LAN)", outcome);
                    return output(msg, true);
                }
            }
            let sent = match crate::wol::send(mac, &host.address) {
                Ok(n) => n,
                Err(e) => {
                    log_action(env.via, &label, "wake (Wake-on-LAN)", &format!("failed: {e}"));
                    return output(format!("The wake packet could not be sent: {e}"), true);
                }
            };
            let wait = args.get("wait_seconds").and_then(|v| v.as_u64()).unwrap_or(0).min(180);
            if wait == 0 {
                log_action(env.via, &label, "wake (Wake-on-LAN)", "packet sent");
                return output(format!("Wake-on-LAN packet sent to {label} ({sent} ways). Starting can take a minute or two; call list_hosts to see when it answers."), false);
            }
            let target = probe_target(&vault, &host);
            let started = std::time::Instant::now();
            loop {
                if let Reach::Answers(ms) = run_probe(&target, Duration::from_secs(2)) {
                    log_action(env.via, &label, "wake (Wake-on-LAN)", "host answers");
                    return output(format!("{label} is awake and answers ({ms} ms, after {} s).", started.elapsed().as_secs()), false);
                }
                if started.elapsed() >= Duration::from_secs(wait) {
                    log_action(env.via, &label, "wake (Wake-on-LAN)", "no answer yet");
                    return output(format!("The wake packet was sent, but {label} does not answer yet after {wait} s. It may still be starting, or its network card does not listen for Wake-on-LAN."), true);
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        }
        "docker_containers" | "docker_action" | "docker_logs" => {
            let host_arg = match arg(args, "host") {
                Ok(h) => h,
                Err(e) => return output(e, true),
            };
            let (id, host) = match find_host(&vault, &settings, host_arg) {
                Ok(x) => x,
                Err(e) => return output(e, true),
            };
            let label = host.display_label().to_string();
            // what to run on the host, and how to say it to the person
            let (op, what) = match name {
                "docker_containers" => (crate::docker::DockerOp::List, "list the Docker containers".to_string()),
                "docker_action" => {
                    let (container, action) = match (arg(args, "container"), arg(args, "action")) {
                        (Ok(c), Ok(a)) => (c, a),
                        (Err(e), _) | (_, Err(e)) => return output(e, true),
                    };
                    if !matches!(action, "start" | "stop" | "restart") || !crate::docker::valid_container_ref(container) {
                        return output("The action must be start, stop or restart, and the container a name or id as docker_containers shows it.", true);
                    }
                    (crate::docker::DockerOp::Act { verb: action.to_string(), name: container.to_string() }, format!("{action} the Docker container {container}"))
                }
                _ => {
                    let container = match arg(args, "container") {
                        Ok(c) => c,
                        Err(e) => return output(e, true),
                    };
                    if !crate::docker::valid_container_ref(container) {
                        return output("The container must be a name or id as docker_containers shows it.", true);
                    }
                    (crate::docker::DockerOp::Logs { name: container.to_string() }, format!("read the Docker logs of {container}"))
                }
            };
            let use_sudo = args.get("use_sudo").and_then(|v| v.as_bool()).unwrap_or(false);
            if use_sudo && !settings.agent_sudo {
                return output("Sudo requests are turned off. The person can allow them in Shellport → Settings → AI agents.", true);
            }
            let level = crate::agent_more::level_for(vault, settings, &id);
            if level == AgentLevel::ReadOnly && (name == "docker_action" || use_sudo) {
                return crate::agent_more::read_only_refusal(&label, "starting or stopping containers, and sudo, change the host");
            }
            let Some(plan) = plan(&vault, &settings, &id) else { return output("Host not found.", true) };
            if let Some(msg) = offline(&vault, &settings, &id, &host) {
                return output(msg, true);
            }
            let password = plan.target.password.clone().filter(|p| !p.is_empty());
            let sudo = use_sudo.then(|| password.is_some());
            let command = if let (crate::docker::DockerOp::Logs { name: c }, "docker_logs") = (&op, name) {
                let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 2000) as u32;
                crate::docker::logs_command(c, lines, sudo)
            } else {
                crate::docker::docker_command(&op, sudo)
            };
            let Some(command) = command else { return output("That is not a container name Docker allows.", true) };
            let ask = Ask { host: label.clone(), address: host.address.clone(), what: format!("{what} on {label}"), transfer: true, sudo: use_sudo, ..Default::default() };
            // with sudo every single command is asked, whatever the confirmation setting says
            if use_sudo || crate::agent_more::ask_needed(settings, level) {
                if let Err((msg, outcome)) = env.permit(&ask, "The person declined this.") {
                    log_action(env.via, &label, &what, outcome);
                    return output(msg, true);
                }
            }
            let stdin = if sudo == Some(true) { password.as_ref().map(|p| format!("{p}\n").into_bytes()) } else { None };
            match env.rt.block_on(run_remote(&plan, env.bridge, &command, Duration::from_secs(60), stdin.as_deref())) {
                Ok((status, out, err)) => {
                    let out = format!("{out}{err}");
                    let ok = status == Some(0);
                    log_action(env.via, &label, &what, &format!("exit {}", status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into())));
                    match &op {
                        crate::docker::DockerOp::List => match crate::docker::parse_ps(&out) {
                            Ok(list) => {
                                let v: Vec<Value> = list.iter().map(|c| json!({"name": c.name, "id": c.id, "image": c.image, "state": c.state, "status": c.status})).collect();
                                output(if v.is_empty() { "No Docker containers on this host.".to_string() } else { serde_json::to_string_pretty(&v).unwrap_or_default() }, false)
                            }
                            Err(e) => output(e, true),
                        },
                        crate::docker::DockerOp::Act { verb, name } if ok => output(format!("Done: docker {verb} {name} on {label}."), false),
                        crate::docker::DockerOp::Logs { .. } if ok => output(truncate(crate::redact::redact(&out)), false),
                        _ => output(crate::docker::friendly_error(&out), true),
                    }
                }
                Err(e) => {
                    log_action(env.via, &label, &what, &format!("failed: {e}"));
                    output(format!("Could not reach Docker on {label}: {e}"), true)
                }
            }
        }
        other => output(format!("Unknown tool '{other}'."), true),
    }
}

/// The tools with the person's plugins added (those need the vault's key).
fn tool_list_now(settings: &Settings) -> Value {
    let mut list = tool_list(settings);
    if settings.agent_access && settings.feature_plugins {
        if let Ok(vault) = Vault::open_for_agent() {
            let grants = crate::plugins::load_grants(vault.local_key());
            if let Some(tools) = list["tools"].as_array_mut() {
                tools.extend(crate::plugins::tool::tools(settings, &grants).iter().map(|t| t.to_mcp()));
            }
        }
    }
    list
}

/// The tool call that is running, so that `notifications/cancelled` can reach it.
#[derive(Clone, Default)]
struct Calls(Arc<std::sync::Mutex<CallState>>);

#[derive(Default)]
struct CallState {
    running: Option<(Value, Arc<std::sync::atomic::AtomicBool>)>,
    /// Cancelled before their turn came.
    early: Vec<Value>,
}

impl Calls {
    fn begin(&self, id: Option<&Value>) -> Arc<std::sync::atomic::AtomicBool> {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = id {
            if let Some(i) = s.early.iter().position(|e| e == id) {
                s.early.remove(i);
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            s.running = Some((id.clone(), flag.clone()));
        }
        flag
    }

    fn end(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).running = None;
    }

    /// Takes a line from the client; true when it was a cancellation (and is dealt with).
    fn cancellation(&self, line: &str) -> bool {
        if !line.contains("notifications/cancelled") {
            return false;
        }
        let Ok(msg) = serde_json::from_str::<Value>(line.trim_start_matches('\u{feff}').trim()) else { return false };
        if msg["method"] != "notifications/cancelled" {
            return false;
        }
        let id = msg["params"]["requestId"].clone();
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match &s.running {
            Some((running, flag)) if *running == id => flag.store(true, std::sync::atomic::Ordering::Relaxed),
            _ => {
                if s.early.len() < 100 {
                    s.early.push(id);
                }
            }
        }
        true
    }
}

fn handle(ctx: &Ctx, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSIONS[0]);
            let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "shellport", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Shellport gives you access to the SSH hosts the person saved and allowed. Tools named plugin_* run a script the person set up for exactly that job: prefer them when one fits. For the state of the hosts (a status report, 'how are my servers'), call status_overview: it checks all hosts at once, read-only, and says what changed since the last run; status_config sets what may be off, ignored containers, websites and thresholds. Otherwise use list_hosts first: it also says which hosts answer right now (reachable), so pick one that does, and do not try the others. A host that is off can be woken with wake_host when a Wake-on-LAN address is saved. Then use run_command (run_on_hosts for several hosts, start_job for long work, shell_session for several steps that share a folder or variables), docker_containers, docker_action, docker_logs and docker_compose for Docker, read_file and patch_file for files. If a command needs administrator rights, use run_sudo_command: the person is asked for every single sudo command, so say why you need it. Some hosts are read only: there only reading works. You never get passwords or keys; Shellport signs in for you, and secrets in files and logs show as [redacted]. Commands may need the person's confirmation. Do not change anything the person did not ask for."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tool_list_now(&Settings::load())),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let cancel = ctx.calls.begin(id.as_ref());
            let answer = call_tool(ctx, name, &args, &cancel);
            ctx.calls.end();
            Ok(answer)
        }
        "resources/list" => Ok(json!({"resources": []})),
        "prompts/list" => Ok(json!({"prompts": []})),
        m if m.starts_with("notifications/") => return None,
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    let id = id?; // notifications get no answer
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

/// Runs the MCP server until stdin closes.
pub fn run_mcp() -> i32 {
    // now, while the path still names this program's file (on Linux it
    // reads "… (deleted)" once an update replaced it)
    if let Ok(exe) = std::env::current_exe() {
        let _ = PROGRAM.set(exe);
    }
    let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot start runtime: {e}");
            return 1;
        }
    };
    // No person is watching the connection: refuse anything that would need
    // a question (unknown host keys, missing passwords).
    let ctx = Ctx { rt, bridge: refusing_bridge(egui::Context::default()), calls: Calls::default() };
    // the input is read on a thread of its own, so a cancellation is seen while a call runs
    let (lines, incoming) = std::sync::mpsc::channel::<String>();
    let calls = ctx.calls.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if calls.cancellation(&line) {
                continue;
            }
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let mut stdout = std::io::stdout();
    for line in incoming {
        // some clients start the stream with a UTF-8 byte-order mark
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => {
                let answers: Vec<Value> = batch.iter().filter_map(|m| handle(&ctx, m)).collect();
                if answers.is_empty() {
                    None
                } else {
                    Some(Value::Array(answers))
                }
            }
            Ok(msg) => handle(&ctx, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})),
        };
        if let Some(r) = reply {
            let _ = writeln!(stdout, "{r}");
            let _ = stdout.flush();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_matching() {
        let mut v = Vault::empty();
        let a = v.put(None, ItemData::Host(Host { label: "web-1".into(), address: "10.0.0.1".into(), ..Default::default() }));
        let _b = v.put(None, ItemData::Host(Host { label: "web-2".into(), address: "10.0.0.2".into(), ..Default::default() }));
        let mut s = Settings { agent_all_hosts: true, ..Default::default() };
        assert_eq!(find_host(&v, &s, "web-1").unwrap().0, a);
        assert_eq!(find_host(&v, &s, "10.0.0.1").unwrap().0, a);
        assert!(find_host(&v, &s, "web").is_err());
        s.agent_all_hosts = false;
        assert!(find_host(&v, &s, "web-1").is_err());
        s.agent_hosts = vec![a.clone()];
        assert_eq!(find_host(&v, &s, "web").unwrap().0, a);
    }

    /// "Allow for 10 minutes" holds for that one host and only until then,
    /// and never for sudo.
    #[test]
    fn a_short_grant_holds_for_one_host_and_never_for_sudo() {
        let t0 = std::time::Instant::now();
        let until = t0 + crate::ui::agent_ask::GRANT_TIME;
        let grants = vec![("web".to_string(), "10.0.0.1".to_string(), until)];
        let ask = Ask { host: "web".into(), address: "10.0.0.1".into(), what: "uptime".into(), ..Default::default() };
        assert!(granted(&grants, &ask, t0));
        assert!(granted(&grants, &ask, until - Duration::from_secs(1)));
        assert!(!granted(&grants, &ask, until), "after 10 minutes it asks again");
        assert!(!granted(&grants, &Ask { host: "db".into(), address: "10.0.0.2".into(), ..ask.clone() }, t0), "another host");
        assert!(!granted(&grants, &Ask { address: "10.0.0.9".into(), ..ask.clone() }, t0), "same name, other address");
        assert!(!granted(&grants, &Ask { sudo: true, ..ask.clone() }, t0), "sudo is always asked");
    }

    /// The plain dialog (when no window can open) still says everything.
    #[test]
    fn the_plain_question_names_sudo_reason_and_danger() {
        let ask = Ask { host: "web".into(), address: "10.0.0.1".into(), what: "rm -rf /srv/old".into(), sudo: true, reason: Some("free disk space".into()), ..Default::default() };
        let text = plain_question(&ask);
        for part in ["web (10.0.0.1)", "rm -rf /srv/old", "ADMINISTRATOR", "free disk space", "WARNING", "Allow?"] {
            assert!(text.contains(part), "{part} missing in: {text}");
        }
    }

    #[test]
    fn sudo_commands_are_quoted_and_keep_the_password_off_the_command_line() {
        assert_eq!(sudo_command("apt update", true), "sudo -S -p '' -- sh -c 'apt update'");
        assert_eq!(sudo_command("apt update", false), "sudo -n -- sh -c 'apt update'");
        // a quote in the command cannot break out of it
        assert_eq!(sudo_command("echo 'hi'; id", false), "sudo -n -- sh -c 'echo '\\''hi'\\''; id'");
        assert!(!sudo_command("id", true).contains("pass"), "no password on the command line");
    }

    /// A host that is off is told apart from one that answers, a host behind a proxy is not
    /// judged, and a host behind a jump host is asked by way of the jump host.
    #[test]
    fn hosts_that_do_not_answer_are_noticed_before_connecting() {
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = open.local_addr().unwrap().port();
        // a port nobody listens on: taken and given back
        let closed_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

        let mut v = Vault::empty();
        let mk = |label: &str, port: u16| Host { label: label.into(), address: "127.0.0.1".into(), ssh: SshConfig { port: Some(port), ..Default::default() }, ..Default::default() };
        let up = v.put(None, ItemData::Host(mk("up", open_port)));
        let down = v.put(None, ItemData::Host(mk("down", closed_port)));
        let mut behind = mk("behind-up", closed_port);
        behind.ssh.jump_hosts = vec![up.clone()];
        let behind = v.put(None, ItemData::Host(behind));
        let mut proxied = mk("proxied", closed_port);
        proxied.ssh.proxy = Some(ProxyConfig { host: "proxy.example.org".into(), port: 3128, ..Default::default() });
        let proxied = v.put(None, ItemData::Host(proxied));

        let wait = Duration::from_secs(2);
        let t = probe_target(&v, v.host(&up).unwrap());
        assert!(matches!(run_probe(&t, wait), Reach::Answers(_)));
        let t = probe_target(&v, v.host(&down).unwrap());
        let r = run_probe(&t, wait);
        assert!(matches!(r, Reach::NoAnswer(_)));
        assert!(reach_detail(&r, &t).starts_with("no answer"));
        // through a jump host, the jump host is what is asked (it answers here)
        let t = probe_target(&v, v.host(&behind).unwrap());
        assert_eq!(t.as_ref().unwrap().via.as_deref(), Some("up"));
        let r = run_probe(&t, wait);
        assert!(matches!(r, Reach::Answers(_)));
        assert!(reach_detail(&r, &t).contains("the jump host up"));
        // through a proxy nothing can be said, so it is tried as usual
        let t = probe_target(&v, v.host(&proxied).unwrap());
        assert!(matches!(run_probe(&t, wait), Reach::Unknown(_)));
        let s = Settings { agent_all_hosts: true, ..Default::default() };
        assert!(offline(&v, &s, &proxied, v.host(&proxied).unwrap()).is_none());
        assert!(offline(&v, &s, &up, v.host(&up).unwrap()).is_none());
        let msg = offline(&v, &s, &down, v.host(&down).unwrap()).expect("a message for the offline host");
        assert!(msg.starts_with("down does not answer right now"), "{msg}");
        assert!(!msg.contains("wake_host"), "no Wake-on-LAN address saved");
        let mut s = s;
        s.wol_macs.insert(down.clone(), "aa:bb:cc:dd:ee:ff".into());
        assert!(offline(&v, &s, &down, v.host(&down).unwrap()).unwrap().contains("wake_host"));
    }

    #[test]
    fn the_tools_for_docker_and_waking_are_listed_and_sudo_is_only_offered_when_allowed() {
        let names = |s: &Settings| -> Vec<String> { tool_list(s)["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect() };
        let off = Settings { agent_sudo: false, ..Default::default() };
        for want in ["list_hosts", "wake_host", "docker_containers", "docker_action", "docker_logs"] {
            assert!(names(&off).contains(&want.to_string()), "{want}");
        }
        let has_sudo = |s: &Settings| tool_list(s)["tools"].as_array().unwrap().iter().any(|t| t["name"].as_str().is_some_and(|n| n.starts_with("docker_")) && t["inputSchema"]["properties"].get("use_sudo").is_some());
        assert!(!has_sudo(&off));
        assert!(has_sudo(&Settings { agent_sudo: true, ..Default::default() }));
        // the log command is safe to build and refuses odd container names
        assert_eq!(crate::docker::logs_command("web_1", 50, None).unwrap(), "docker logs --tail 50 'web_1' 2>&1");
        assert!(crate::docker::logs_command("a; rm -rf /", 50, None).is_none());
        assert_eq!(crate::docker::logs_command("web", 5, Some(false)).unwrap(), "sudo -n docker logs --tail 5 'web' 2>&1");
    }

    #[test]
    fn dangerous_looking_commands_are_flagged() {
        for c in ["rm -rf /var/lib/x", "dd if=/dev/zero of=/dev/sda", "mkfs.ext4 /dev/sdb1", "reboot", "systemctl disable ssh", "chmod -R 777 /etc"] {
            assert!(looks_destructive(c), "{c}");
        }
        for c in ["apt update", "systemctl restart nginx", "cat /var/log/syslog", "ls -la /root", "docker ps"] {
            assert!(!looks_destructive(c), "{c}");
        }
    }

    #[test]
    fn the_sudo_tool_is_offered_only_when_allowed() {
        let names = |s: &Settings| -> Vec<String> { tool_list(s)["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect() };
        assert!(names(&Settings { agent_sudo: true, ..Default::default() }).contains(&"run_sudo_command".to_string()));
        assert!(!names(&Settings { agent_sudo: false, ..Default::default() }).contains(&"run_sudo_command".to_string()));
    }

    #[test]
    fn protocol_basics() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let ctx = Ctx { rt: tokio::runtime::Builder::new_current_thread().build().unwrap(), bridge: UiBridge::new(tx, egui::Context::default()), calls: Calls::default() };
        let init = handle(&ctx, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(handle(&ctx, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let unknown = handle(&ctx, &json!({"jsonrpc": "2.0", "id": 2, "method": "nope"})).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        let tools = tool_list(&Settings::default());
        assert!(tools["tools"].as_array().unwrap().iter().any(|t| t["name"] == "run_command"));
    }
}
