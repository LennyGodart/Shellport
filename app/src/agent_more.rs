//! More tools for AI agents, beside those in agent.rs: the status overview,
//! website checks, a command on several hosts, background jobs, reading and
//! patching files, Docker Compose, shell sessions that keep their state, and
//! the activity log. The same rules hold: allowed hosts only, the person's
//! rights per host (read only, normal, full), confirmation when it is on,
//! everything logged, and secrets hidden in what an agent reads.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::agent::{self, arg, log_action, output, Ask, ToolEnv, ToolOutput};
use crate::model::*;
use crate::settings::{AgentLevel, Settings};
use crate::ssh::{self, ConnectPlan, UiBridge};
use crate::store::Vault;

// ----- rights ----------------------------------------------------------------------------

/// The person's rights for a host: its own entry, else the nearest group's,
/// else normal.
pub fn level_for(vault: &Vault, settings: &Settings, host_id: &str) -> AgentLevel {
    if let Some(l) = settings.agent_levels.get(host_id) {
        return *l;
    }
    let group = vault.host(host_id).and_then(|h| h.group_id.clone());
    group_level(vault, &settings.agent_levels, group.as_deref())
}

/// The rights a group passes on: its own setting, else its parents', else normal.
pub fn group_level(vault: &Vault, levels: &HashMap<String, AgentLevel>, group_id: Option<&str>) -> AgentLevel {
    for (gid, _) in vault.group_chain(group_id) {
        if let Some(l) = levels.get(&gid) {
            return *l;
        }
    }
    AgentLevel::Normal
}

/// Whether the person is asked before an action on a host with these rights.
pub fn ask_needed(settings: &Settings, level: AgentLevel) -> bool {
    settings.agent_confirm && level != AgentLevel::Full
}

pub fn read_only_refusal(label: &str, why: &str) -> ToolOutput {
    output(format!("{label} is set to read only for AI agents ({why}). Only reading tools work there: status_overview, docker_containers, docker_logs, read_file, and run_command with commands that only read. The person can change this in Shellport → Settings → AI agents."), true)
}

fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn rand_hex(n: usize) -> String {
    (0..n).map(|_| format!("{:x}", rand::random::<u8>() % 16)).collect()
}

/// A host ready to work on: allowed, found, answering.
struct Target {
    id: Id,
    host: Host,
    label: String,
    plan: ConnectPlan,
    level: AgentLevel,
}

fn target(env: &ToolEnv, args: &Value) -> Result<Target, ToolOutput> {
    let host_arg = arg(args, "host").map_err(|e| output(e, true))?;
    let (id, host) = agent::find_host(env.vault, env.settings, host_arg).map_err(|e| output(e, true))?;
    let plan = agent::plan(env.vault, env.settings, &id).ok_or_else(|| output("Host not found.", true))?;
    if let Some(msg) = agent::offline(env.vault, env.settings, &id, &host) {
        return Err(output(msg, true));
    }
    let level = level_for(env.vault, env.settings, &id);
    Ok(Target { label: host.display_label().to_string(), id, host, plan, level })
}

/// Asks the person when the rights say so; a "no" is logged.
fn confirm(env: &ToolEnv, t: &Target, what: &str, log_text: &str) -> Result<(), ToolOutput> {
    if !ask_needed(env.settings, t.level) {
        return Ok(());
    }
    let ask = Ask { host: t.label.clone(), address: t.host.address.clone(), what: what.to_string(), transfer: true, ..Default::default() };
    env.permit(&ask, "The person declined this.").map_err(|(msg, outcome)| {
        log_action(env.via, &t.label, log_text, outcome);
        output(msg, true)
    })
}

fn str_list(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    }
}

// ----- the tools on offer -------------------------------------------------------------

pub fn specs(settings: &Settings) -> Vec<Value> {
    let mut v = vec![
        crate::status::spec(),
        crate::status::config_spec(),
        json!({
            "name": "http_check",
            "description": "Check websites from this computer: HTTP status, answer time, TLS certificate end (warning under 14 days) and, through RDAP, when the domain runs out. It can also read the names a host's web server answers for (nginx server_name, Apache ServerName/ServerAlias, Caddyfile, and folders you name, e.g. Nginx Proxy Manager's data/nginx) and save them as websites for status_overview. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "urls": {"type": "array", "items": {"type": "string"}, "description": "Addresses to check (https:// is assumed when none is given)"},
                    "discover_from": {"type": "string", "description": "A host whose web server configuration names the sites to check"},
                    "discover_paths": {"type": "array", "items": {"type": "string"}, "description": "More folders on that host to look for server_name in"},
                    "save": {"type": "boolean", "description": "Add the checked addresses to the websites status_overview checks (default false)"},
                    "domain_expiry": {"type": "boolean", "description": "Also ask when the domains run out (default true, remembered for a day)"}
                }
            }
        }),
        json!({
            "name": "run_on_hosts",
            "description": "Run the same shell command on several allowed hosts at once (in parallel). The person is asked once for all of them (when confirmation is on). Hosts that do not answer are skipped; hosts set to read only only take commands that only read. Returns exit status, stdout and stderr per host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "hosts": {"type": "array", "items": {"type": "string"}, "description": "Host names or ids"},
                    "group": {"type": "string", "description": "All hosts of this group"},
                    "tags": {"type": "array", "items": {"type": "string"}, "description": "All hosts with one of these tags"},
                    "all": {"type": "boolean", "description": "All allowed hosts (only when meant)"},
                    "command": {"type": "string"},
                    "timeout_seconds": {"type": "integer", "description": "Default 60, max 900"}
                },
                "required": ["command"]
            }
        }),
        json!({
            "name": "start_job",
            "description": "Start a long command on a host in the background (it keeps running after the connection ends, e.g. a backup, an update or a big download). Returns a job id at once; follow it with job_status and job_output, stop it with cancel_job. Output goes to ~/.shellport-jobs on the host.",
            "inputSchema": {
                "type": "object",
                "properties": {"host": {"type": "string"}, "command": {"type": "string"}},
                "required": ["host", "command"]
            }
        }),
        json!({
            "name": "job_status",
            "description": "Whether a background job is still running, its exit status when done, and its last output lines. Without a job id: the jobs started so far.",
            "inputSchema": {"type": "object", "properties": {"job": {"type": "string", "description": "Job id from start_job (empty: list the jobs)"}}}
        }),
        json!({
            "name": "job_output",
            "description": "Read a background job's output: the last lines, or everything from a byte position on (to follow it).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job": {"type": "string"},
                    "lines": {"type": "integer", "description": "The last N lines (default 200, max 5000)"},
                    "from_byte": {"type": "integer", "description": "Instead: everything from this byte on (job_status says the size)"}
                },
                "required": ["job"]
            }
        }),
        json!({
            "name": "cancel_job",
            "description": "Stop a background job (and the programs it started).",
            "inputSchema": {"type": "object", "properties": {"job": {"type": "string"}}, "required": ["job"]}
        }),
        json!({
            "name": "docker_compose",
            "description": "Docker Compose in a project folder on a host: ls (the projects and their folders), ps, logs, pull, up (detached), down (volumes are kept), restart. Optionally only some services.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string"},
                    "action": {"type": "string", "enum": ["ls", "ps", "logs", "pull", "up", "down", "restart"]},
                    "project_dir": {"type": "string", "description": "The folder with the compose file (not needed for ls)"},
                    "services": {"type": "array", "items": {"type": "string"}},
                    "lines": {"type": "integer", "description": "logs: the last N lines per service (default 200, max 2000)"}
                },
                "required": ["host", "action"]
            }
        }),
        json!({
            "name": "shell_session",
            "description": "A shell on a host that keeps its state between commands (working folder, variables), for work in several steps. action open (gives a session id), run (a command; returns its output and exit status, or what came so far when it takes longer than timeout_seconds), read (more output of a command still running), close, list. Sessions close after 30 idle minutes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["open", "run", "read", "close", "list"]},
                    "host": {"type": "string", "description": "open: the host"},
                    "session": {"type": "string", "description": "run, read, close: the session id"},
                    "command": {"type": "string", "description": "run: the command"},
                    "timeout_seconds": {"type": "integer", "description": "run/read: wait at most this long (default 60, max 600)"}
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "read_audit_log",
            "description": "What AI agents and the assistant did on the hosts (time, host, action, result), newest first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {"type": "integer", "description": "Default 50, max 500"},
                    "host": {"type": "string", "description": "Only this host"},
                    "since_hours": {"type": "integer", "description": "Only the last N hours"}
                }
            }
        }),
    ];
    if settings.agent_files {
        v.push(json!({
            "name": "read_file",
            "description": "Read a text file on a host (over SFTP, up to 1 MB). Passwords, tokens and keys in it are shown as [redacted]. Optionally only some lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string"},
                    "path": {"type": "string"},
                    "start_line": {"type": "integer", "description": "First line (1 = the start)"},
                    "max_lines": {"type": "integer", "description": "How many lines (default all, up to the size limit)"}
                },
                "required": ["host", "path"]
            }
        }));
        v.push(json!({
            "name": "patch_file",
            "description": "Change a text file on a host with exact replacements: each old_string must be found exactly once (or set replace_all). The person sees the diff before it is written (when confirmation is on); a copy of the old file is kept next to it (.shellport-<time>.bak). An empty old_string creates a new file. Read the file first with read_file. Files only root may write need run_sudo_command instead.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {"type": "string"},
                    "path": {"type": "string"},
                    "edits": {"type": "array", "items": {"type": "object", "properties": {"old_string": {"type": "string"}, "new_string": {"type": "string"}, "replace_all": {"type": "boolean"}}, "required": ["old_string", "new_string"]}},
                    "backup": {"type": "boolean", "description": "Keep a copy of the old file (default true)"}
                },
                "required": ["host", "path", "edits"]
            }
        }));
    }
    if settings.agent_sudo {
        for t in v.iter_mut().filter(|t| t["name"] == "docker_compose") {
            t["inputSchema"]["properties"]["use_sudo"] = json!({"type": "boolean", "description": "Run docker with sudo (the person is asked every time)"});
        }
    }
    v
}

/// Runs one of these tools; None when the name is not one of them.
pub fn run(env: &ToolEnv, name: &str, args: &Value) -> Option<ToolOutput> {
    Some(match name {
        "status_overview" => crate::status::run(env, args),
        "status_config" => crate::status::run_config(env, args),
        "http_check" => http_check(env, args),
        "run_on_hosts" => run_on_hosts(env, args),
        "start_job" => start_job(env, args),
        "job_status" => job_status(env, args),
        "job_output" => job_output(env, args),
        "cancel_job" => cancel_job(env, args),
        "docker_compose" => docker_compose(env, args),
        "shell_session" => shell_session(env, args),
        "read_audit_log" => read_audit_log(args),
        "read_file" | "patch_file" if !env.settings.agent_files => output("File access is not allowed for AI (Settings → AI agents → Allow file transfers).", true),
        "read_file" => read_file(env, args),
        "patch_file" => patch_file(env, args),
        _ => return None,
    })
}

// ----- http_check --------------------------------------------------------------------------

fn http_check(env: &ToolEnv, args: &Value) -> ToolOutput {
    let mut urls: Vec<String> = str_list(args, "urls").into_iter().map(|u| if u.contains("://") { u } else { format!("https://{u}") }).collect();
    let mut found_note = String::new();
    if let Some(h) = args.get("discover_from").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        let t = match target(env, &json!({"host": h})) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let cmd = format!("sh -c {}", q(&crate::webcheck::discover_command(&str_list(args, "discover_paths"))));
        match env.rt.block_on(agent::run_remote(&t.plan, env.bridge, &cmd, Duration::from_secs(30), None)) {
            Ok((_, out, _)) => {
                let names = crate::webcheck::parse_discovered(&out);
                log_action(env.via, &t.label, "http_check: read the web server's site names", &format!("{} found", names.len()));
                found_note = format!("{} site name(s) found on {}.", names.len(), t.label);
                for n in names {
                    let u = format!("https://{n}");
                    if !urls.contains(&u) {
                        urls.push(u);
                    }
                }
            }
            Err(e) => return output(format!("Could not read the web server configuration on {}: {e}", t.label), true),
        }
    }
    if urls.is_empty() {
        return output(format!("No addresses to check. {found_note}"), true);
    }
    for u in &urls {
        if let Err(e) = crate::status::valid_url(u) {
            return output(e, true);
        }
    }
    if urls.len() > 200 {
        return output("At most 200 addresses at once.", true);
    }
    let domain = args.get("domain_expiry").and_then(|v| v.as_bool()).unwrap_or(true);
    let results = crate::status::check_websites(&urls, domain);
    let cfg = crate::status::StatusConfig::load();
    let findings: Vec<crate::status::Finding> = results.iter().flat_map(|w| crate::status::web_findings(w, &cfg.thresholds)).collect();
    let mut saved = String::new();
    if args.get("save").and_then(|v| v.as_bool()).unwrap_or(false) {
        let mut cfg = cfg.clone();
        let before = cfg.http_urls.len();
        for u in &urls {
            if !cfg.http_urls.contains(u) {
                cfg.http_urls.push(u.clone());
            }
        }
        match cfg.save() {
            Ok(()) => saved = format!("{} address(es) added to the websites of status_overview.", cfg.http_urls.len() - before),
            Err(e) => saved = format!("Could not save: {e}"),
        }
    }
    let bad = findings.iter().filter(|f| f.severity >= crate::status::Severity::Warn).count();
    let text = json!({
        "summary": format!("{} checked, {bad} problem(s). {found_note} {saved}", results.len()).trim().to_string(),
        "problems": findings,
        "results": results,
    });
    output(serde_json::to_string_pretty(&text).unwrap_or_default(), false)
}

// ----- run_on_hosts --------------------------------------------------------------------------

fn run_on_hosts(env: &ToolEnv, args: &Value) -> ToolOutput {
    let command = match arg(args, "command") {
        Ok(c) => c.to_string(),
        Err(e) => return output(e, true),
    };
    let names = str_list(args, "hosts");
    let tags = str_list(args, "tags");
    let group = args.get("group").and_then(|v| v.as_str()).unwrap_or("");
    let all = args.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
    if names.is_empty() && group.trim().is_empty() && tags.is_empty() && !all {
        return output("Say which hosts: hosts, group, tags, or all: true.", true);
    }
    let (hosts, unknown) = crate::status::select_hosts(env.vault, env.settings, None, &names, group, &tags);
    if !unknown.is_empty() {
        return output(unknown.join(" "), true);
    }
    if hosts.is_empty() {
        return output("No allowed host matches.", true);
    }
    let read_only_ok = crate::cmdcheck::read_only(&command);
    let blocked: Vec<String> = hosts.iter().filter(|(id, _)| level_for(env.vault, env.settings, id) == AgentLevel::ReadOnly && read_only_ok.is_err()).map(|(_, h)| h.display_label().to_string()).collect();
    if !blocked.is_empty() {
        return output(
            format!("{} {} set to read only for AI agents and this command does not only read ({}). Leave them out, or use a command that only reads.", blocked.join(", "), if blocked.len() == 1 { "is" } else { "are" }, read_only_ok.err().unwrap_or_default()),
            true,
        );
    }
    // which answer, all asked at once
    let (vault, settings, via) = (env.vault, env.settings, env.via);
    let reach: Vec<Option<String>> = std::thread::scope(|s| {
        let joins: Vec<_> = hosts.iter().map(|(id, h)| s.spawn(move || agent::offline(vault, settings, id, h))).collect();
        joins.into_iter().map(|j| j.join().ok().flatten()).collect()
    });
    let up: Vec<&(Id, Host)> = hosts.iter().zip(&reach).filter(|(_, r)| r.is_none()).map(|(h, _)| h).collect();
    let down: Vec<String> = hosts.iter().zip(&reach).filter(|(_, r)| r.is_some()).map(|((_, h), _)| h.display_label().to_string()).collect();
    if up.is_empty() {
        return output(format!("None of the hosts answers right now ({}).", down.join(", ")), true);
    }
    let labels: Vec<String> = up.iter().map(|(_, h)| h.display_label().to_string()).collect();
    if up.iter().any(|(id, _)| ask_needed(env.settings, level_for(env.vault, env.settings, id))) {
        let mut what = format!("run this on {} host(s): {}\n\n{command}", up.len(), labels.join(", "));
        if agent::looks_destructive(&command) {
            what.push_str("\n\nWARNING: this looks like it can destroy data or stop the system.");
        }
        let ask = Ask { host: labels.join(", "), address: String::new(), what, transfer: true, ..Default::default() };
        if let Err((msg, outcome)) = env.permit(&ask, "The person declined this command.") {
            for l in &labels {
                log_action(env.via, l, &command, outcome);
            }
            return output(msg, true);
        }
    }
    let timeout = Duration::from_secs(args.get("timeout_seconds").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 900));
    let ctx = crate::status::HostCtx::of(env);
    let per_host = (agent::MAX_OUTPUT / up.len().max(1)).max(4 * 1024);
    let results: Vec<Value> = std::thread::scope(|s| {
        let joins: Vec<_> = up
            .iter()
            .map(|(id, h)| {
                let command = command.clone();
                s.spawn(move || {
                    let label = h.display_label().to_string();
                    let Some(plan) = agent::plan(ctx.vault, ctx.settings, id) else { return json!({"host": label, "error": "host not found"}) };
                    match ctx.rt.block_on(agent::run_remote(&plan, ctx.bridge, &command, timeout, None)) {
                        Ok((status, out, err)) => {
                            let st = status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into());
                            log_action(via, &label, &command, &format!("exit {st}"));
                            json!({"host": label, "exit_status": status, "stdout": cut(out, per_host), "stderr": cut(err, per_host / 4)})
                        }
                        Err(e) => {
                            log_action(via, &label, &command, &format!("failed: {e}"));
                            json!({"host": label, "error": e})
                        }
                    }
                })
            })
            .collect();
        joins.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    let failed = results.iter().filter(|r| r.get("error").is_some() || r["exit_status"].as_u64().is_some_and(|s| s != 0)).count();
    let mut out = json!({"summary": format!("{} host(s) ran it, {failed} with an error or exit status other than 0.", results.len()), "results": results});
    if !down.is_empty() {
        out["not_answering"] = json!(down);
    }
    output(serde_json::to_string_pretty(&out).unwrap_or_default(), failed > 0 && failed == up.len())
}

fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut c = max;
        while !s.is_char_boundary(c) {
            c -= 1;
        }
        s.truncate(c);
        s.push_str("\n…(cut)");
    }
    s
}

// ----- background jobs ----------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Job {
    id: String,
    host_id: String,
    host: String,
    command: String,
    pid: u32,
    started: i64,
}

fn jobs_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("agent-jobs.json")
}

fn load_jobs() -> Vec<Job> {
    std::fs::read_to_string(jobs_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_jobs(jobs: &[Job]) {
    let keep = &jobs[jobs.len().saturating_sub(100)..];
    if let Ok(t) = serde_json::to_string_pretty(keep) {
        let _ = std::fs::write(jobs_file(), t);
    }
}

/// The shell line that starts `command` detached from the connection and
/// prints its process id.
fn job_launcher(id: &str, command: &str) -> String {
    let inner = format!("sh -c {} ; echo $? > \"$HOME/.shellport-jobs/{id}.rc\"", q(command));
    let launch = format!(
        "mkdir -p \"$HOME/.shellport-jobs\" && cd \"$HOME\" && if command -v setsid >/dev/null 2>&1; then S=setsid; else S=nohup; fi; $S sh -c {} > \"$HOME/.shellport-jobs/{id}.log\" 2>&1 < /dev/null & echo $!",
        q(&inner)
    );
    format!("sh -c {}", q(&launch))
}

fn valid_job(id: &str) -> bool {
    id.len() == 9 && id.starts_with('j') && id[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn start_job(env: &ToolEnv, args: &Value) -> ToolOutput {
    let command = match arg(args, "command") {
        Ok(c) => c.to_string(),
        Err(e) => return output(e, true),
    };
    let t = match target(env, args) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if t.level == AgentLevel::ReadOnly {
        if let Err(why) = crate::cmdcheck::read_only(&command) {
            return read_only_refusal(&t.label, &why);
        }
    }
    let mut what = format!("start this in the background on {} ({}):\n\n{command}", t.label, t.host.address);
    if agent::looks_destructive(&command) {
        what.push_str("\n\nWARNING: this looks like it can destroy data or stop the system.");
    }
    if let Err(e) = confirm(env, &t, &what, &format!("job: {command}")) {
        return e;
    }
    let id = format!("j{}", rand_hex(8));
    match env.rt.block_on(agent::run_remote(&t.plan, env.bridge, &job_launcher(&id, &command), Duration::from_secs(30), None)) {
        Ok((_, out, err)) => {
            let Some(pid) = out.trim().lines().last().and_then(|l| l.trim().parse::<u32>().ok()) else {
                log_action(env.via, &t.label, &format!("job: {command}"), "did not start");
                return output(format!("The job did not start: {}{}", out.trim(), err.trim()), true);
            };
            let mut jobs = load_jobs();
            jobs.push(Job { id: id.clone(), host_id: t.id.clone(), host: t.label.clone(), command: command.clone(), pid, started: now_ms() });
            save_jobs(&jobs);
            log_action(env.via, &t.label, &format!("job {id}: {command}"), &format!("started, pid {pid}"));
            output(format!("Started job {id} on {} (process {pid}). Follow it with job_status / job_output.", t.label), false)
        }
        Err(e) => {
            log_action(env.via, &t.label, &format!("job: {command}"), &format!("failed: {e}"));
            output(format!("Could not start the job on {}: {e}", t.label), true)
        }
    }
}

fn find_job(env: &ToolEnv, args: &Value) -> Result<(Job, ConnectPlan), ToolOutput> {
    let id = arg(args, "job").map_err(|e| output(e, true))?.trim().to_string();
    let job = load_jobs().into_iter().find(|j| j.id == id).ok_or_else(|| output(format!("No job '{id}'. job_status without a job lists them."), true))?;
    if !agent::allowed(env.settings, &job.host_id) {
        return Err(output("That job's host is no longer shared with AI.", true));
    }
    let plan = agent::plan(env.vault, env.settings, &job.host_id).ok_or_else(|| output("The job's host no longer exists.", true))?;
    if let Some(h) = env.vault.host(&job.host_id) {
        if let Some(msg) = agent::offline(env.vault, env.settings, &job.host_id, h) {
            return Err(output(msg, true));
        }
    }
    Ok((job, plan))
}

fn job_status(env: &ToolEnv, args: &Value) -> ToolOutput {
    if args.get("job").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
        let list: Vec<Value> = load_jobs().iter().rev().take(30).map(|j| json!({"job": j.id, "host": j.host, "command": j.command, "started": j.started})).collect();
        return output(if list.is_empty() { "No jobs started yet.".to_string() } else { serde_json::to_string_pretty(&list).unwrap_or_default() }, false);
    }
    let (job, plan) = match find_job(env, args) {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !valid_job(&job.id) {
        return output("Bad job id.", true);
    }
    let id = &job.id;
    let script = format!(
        "d=\"$HOME/.shellport-jobs\"; if [ -f \"$d/{id}.rc\" ]; then echo \"state=done\"; echo \"exit=$(cat \"$d/{id}.rc\")\"; elif kill -0 {pid} 2>/dev/null; then echo state=running; else echo state=gone; fi; echo \"size=$(wc -c < \"$d/{id}.log\" 2>/dev/null)\"; echo @@tail; tail -n 15 \"$d/{id}.log\" 2>/dev/null",
        pid = job.pid
    );
    match env.rt.block_on(agent::run_remote(&plan, env.bridge, &format!("sh -c {}", q(&script)), Duration::from_secs(30), None)) {
        Ok((_, out, _)) => {
            let (head, tail) = out.split_once("@@tail\n").unwrap_or((&out, ""));
            let get = |k: &str| head.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").trim().to_string();
            let state = get("state");
            let mut v = json!({"job": id, "host": job.host, "command": job.command, "state": if state == "gone" { "ended without an exit status (stopped or the host restarted)".to_string() } else { state }, "output_bytes": get("size").parse::<u64>().unwrap_or(0), "last_lines": crate::redact::redact(tail)});
            let exit = get("exit");
            if !exit.is_empty() {
                v["exit_status"] = json!(exit.parse::<i64>().map(Value::from).unwrap_or(Value::String(exit)));
            }
            output(serde_json::to_string_pretty(&v).unwrap_or_default(), false)
        }
        Err(e) => output(format!("Could not ask {}: {e}", job.host), true),
    }
}

fn job_output(env: &ToolEnv, args: &Value) -> ToolOutput {
    let (job, plan) = match find_job(env, args) {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !valid_job(&job.id) {
        return output("Bad job id.", true);
    }
    let log = format!("\"$HOME/.shellport-jobs/{}.log\"", job.id);
    let script = match args.get("from_byte").and_then(|v| v.as_u64()) {
        Some(b) => format!("tail -c +{} {log} 2>/dev/null | head -c {}", b + 1, agent::MAX_OUTPUT),
        None => format!("tail -n {} {log} 2>/dev/null", args.get("lines").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 5000)),
    };
    match env.rt.block_on(agent::run_remote(&plan, env.bridge, &format!("sh -c {}", q(&script)), Duration::from_secs(30), None)) {
        Ok((_, out, _)) => output(agent::truncate(crate::redact::redact(&out)), false),
        Err(e) => output(format!("Could not read the output on {}: {e}", job.host), true),
    }
}

fn cancel_job(env: &ToolEnv, args: &Value) -> ToolOutput {
    let (job, plan) = match find_job(env, args) {
        Ok(x) => x,
        Err(e) => return e,
    };
    if !valid_job(&job.id) {
        return output("Bad job id.", true);
    }
    let level = level_for(env.vault, env.settings, &job.host_id);
    if level == AgentLevel::ReadOnly {
        return read_only_refusal(&job.host, "stopping a job changes the host");
    }
    let Some(host) = env.vault.host(&job.host_id).cloned() else { return output("The job's host no longer exists.", true) };
    let t = Target { id: job.host_id.clone(), label: job.host.clone(), host, plan: plan.clone(), level };
    if let Err(e) = confirm(env, &t, &format!("stop the background job {} on {}:\n\n{}", job.id, job.host, job.command), &format!("cancel job {}", job.id)) {
        return e;
    }
    let script = format!("kill -TERM -- -{pid} 2>/dev/null || kill -TERM {pid} 2>/dev/null; r=$?; f=\"$HOME/.shellport-jobs/{id}.rc\"; [ -f \"$f\" ] || echo 143 > \"$f\"; exit $r", pid = job.pid, id = job.id);
    match env.rt.block_on(agent::run_remote(&plan, env.bridge, &format!("sh -c {}", q(&script)), Duration::from_secs(30), None)) {
        Ok((status, _, _)) => {
            log_action(env.via, &job.host, &format!("cancel job {}", job.id), &format!("exit {}", status.unwrap_or(1)));
            output(if status == Some(0) { format!("Job {} stopped.", job.id) } else { format!("Job {} was not running any more.", job.id) }, false)
        }
        Err(e) => output(format!("Could not reach {}: {e}", job.host), true),
    }
}

// ----- files -----------------------------------------------------------------------------

const MAX_FILE: u64 = 1024 * 1024;

async fn read_remote(plan: &ConnectPlan, bridge: &UiBridge, path: &str, max: u64) -> Result<(Vec<u8>, u64), String> {
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let r = async {
        let sftp = agent::sftp_session(&conn).await?;
        let size = sftp.metadata(path.to_string()).await.map_err(|e| e.to_string())?.len();
        let mut f = sftp.open(path.to_string()).await.map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        while (data.len() as u64) < max {
            let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
        }
        data.truncate(max as usize);
        let _ = sftp.close().await;
        Ok((data, size))
    }
    .await;
    conn.close().await;
    r
}

/// Writes the new text, after checking the file is still what was read, and
/// keeps a copy of the old one.
async fn write_remote(plan: &ConnectPlan, bridge: &UiBridge, path: &str, expected: Option<&[u8]>, new: &[u8], backup: Option<&str>) -> Result<(), String> {
    use russh_sftp::protocol::OpenFlags;
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
    let r = async {
        let sftp = agent::sftp_session(&conn).await?;
        match expected {
            Some(old) => {
                let now = sftp.read(path.to_string()).await.map_err(|e| e.to_string())?;
                if now != old {
                    return Err("the file changed since it was read; read it again".to_string());
                }
                if let Some(b) = backup {
                    let mut f = sftp.open_with_flags(b.to_string(), OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE).await.map_err(|e| format!("the backup copy: {e}"))?;
                    f.write_all(old).await.map_err(|e| e.to_string())?;
                    f.shutdown().await.map_err(|e| e.to_string())?;
                }
                // the same file is written again, so its owner and rights stay
                let mut f = sftp.open_with_flags(path.to_string(), OpenFlags::WRITE | OpenFlags::TRUNCATE).await.map_err(|e| e.to_string())?;
                f.write_all(new).await.map_err(|e| e.to_string())?;
                f.shutdown().await.map_err(|e| e.to_string())?;
            }
            None => {
                let mut f = sftp.open_with_flags(path.to_string(), OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE).await.map_err(|e| e.to_string())?;
                f.write_all(new).await.map_err(|e| e.to_string())?;
                f.shutdown().await.map_err(|e| e.to_string())?;
            }
        }
        let _ = sftp.close().await;
        Ok(())
    }
    .await;
    conn.close().await;
    r
}

fn valid_path(p: &str) -> Result<(), String> {
    if p.trim().is_empty() || p.len() > 1024 || p.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        Err("The path is not valid.".into())
    } else {
        Ok(())
    }
}

fn read_file(env: &ToolEnv, args: &Value) -> ToolOutput {
    let path = match arg(args, "path") {
        Ok(p) => p.to_string(),
        Err(e) => return output(e, true),
    };
    if let Err(e) = valid_path(&path) {
        return output(e, true);
    }
    let t = match target(env, args) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if let Err(e) = confirm(env, &t, &format!("read the file {path} on {}", t.label), &format!("read {path}")) {
        return e;
    }
    match env.rt.block_on(read_remote(&t.plan, env.bridge, &path, MAX_FILE)) {
        Ok((data, size)) => {
            log_action(env.via, &t.label, &format!("read {path}"), &format!("{size} bytes"));
            if data.iter().take(8192).any(|b| *b == 0) {
                return output(format!("{path} is a binary file ({size} bytes); it cannot be shown as text."), true);
            }
            let text = String::from_utf8_lossy(&data).to_string();
            let start = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
            let max = args.get("max_lines").and_then(|v| v.as_u64()).map(|m| m as usize);
            let total = text.lines().count();
            let body: String = if start > 1 || max.is_some() {
                text.lines().skip(start - 1).take(max.unwrap_or(usize::MAX)).collect::<Vec<_>>().join("\n")
            } else {
                text
            };
            let note = if size > MAX_FILE { format!(" (only the first {} KB of {size} bytes)", MAX_FILE / 1024) } else { String::new() };
            let range = if start > 1 || max.is_some() { format!(", lines {start}–{}", (start - 1 + max.unwrap_or(total)).min(total)) } else { String::new() };
            output(agent::truncate(format!("{path} on {}: {total} lines{range}{note}\n---\n{}", t.label, crate::redact::redact(&body))), false)
        }
        Err(e) => {
            log_action(env.via, &t.label, &format!("read {path}"), &format!("failed: {e}"));
            let hint = if e.to_lowercase().contains("permission") { " Only root may read it: run_sudo_command with cat can." } else { "" };
            output(format!("Could not read {path} on {}: {e}.{hint}", t.label), true)
        }
    }
}

fn patch_file(env: &ToolEnv, args: &Value) -> ToolOutput {
    let path = match arg(args, "path") {
        Ok(p) => p.to_string(),
        Err(e) => return output(e, true),
    };
    if let Err(e) = valid_path(&path) {
        return output(e, true);
    }
    let edits: Vec<crate::textpatch::Edit> = match args.get("edits").and_then(|v| v.as_array()) {
        Some(a) if !a.is_empty() => a
            .iter()
            .map(|e| crate::textpatch::Edit {
                old: e.get("old_string").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                new: e.get("new_string").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                all: e.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false),
            })
            .collect(),
        _ => return output("Give the changes as edits: [{old_string, new_string}].", true),
    };
    let t = match target(env, args) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if t.level == AgentLevel::ReadOnly {
        return read_only_refusal(&t.label, "patch_file writes a file");
    }
    // the file as it is now (a missing file only for a new one)
    let creating = edits.len() == 1 && edits[0].old.is_empty();
    let (old_bytes, exists) = match env.rt.block_on(read_remote(&t.plan, env.bridge, &path, MAX_FILE * 2)) {
        Ok((_, size)) if size > MAX_FILE * 2 => return output(format!("{path} is too big to patch ({size} bytes)."), true),
        Ok((d, _)) => (d, true),
        Err(e) if creating && (e.to_lowercase().contains("no such file") || e.to_lowercase().contains("not found")) => (Vec::new(), false),
        Err(e) => return output(format!("Could not read {path} on {}: {e}", t.label), true),
    };
    if old_bytes.iter().take(8192).any(|b| *b == 0) {
        return output(format!("{path} is a binary file."), true);
    }
    let old = match String::from_utf8(old_bytes.clone()) {
        Ok(s) => s,
        Err(_) => return output(format!("{path} is not UTF-8 text; it cannot be patched safely."), true),
    };
    let new = match crate::textpatch::apply(&old, &edits) {
        Ok(n) => n,
        Err(e) => return output(e, true),
    };
    let diff = crate::textpatch::unified_diff(&old, &new, &path);
    let shown: String = {
        let lines: Vec<&str> = diff.lines().collect();
        if lines.len() > 60 {
            format!("{}\n… ({} more lines)", lines[..60].join("\n"), lines.len() - 60)
        } else {
            diff.clone()
        }
    };
    if let Err(e) = confirm(env, &t, &format!("{} the file {path} on {} ({}):\n\n{shown}", if exists { "change" } else { "create" }, t.label, t.host.address), &format!("patch {path}")) {
        return e;
    }
    let backup = (exists && args.get("backup").and_then(|v| v.as_bool()).unwrap_or(true)).then(|| format!("{path}.shellport-{}.bak", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let r = env.rt.block_on(write_remote(&t.plan, env.bridge, &path, exists.then_some(old_bytes.as_slice()), new.as_bytes(), backup.as_deref()));
    match r {
        Ok(()) => {
            log_action(env.via, &t.label, &format!("patch {path}"), &format!("written ({} bytes)", new.len()));
            let kept = backup.map(|b| format!(" The old file is kept as {b}.")).unwrap_or_default();
            output(agent::truncate(format!("{} {path} on {}.{kept}\n{}", if exists { "Changed" } else { "Created" }, t.label, crate::redact::redact(&diff))), false)
        }
        Err(e) => {
            log_action(env.via, &t.label, &format!("patch {path}"), &format!("failed: {e}"));
            let hint = if e.to_lowercase().contains("permission") { " Only root may write it: use run_sudo_command (for example with sed or tee) instead." } else { "" };
            output(format!("Could not write {path} on {}: {e}.{hint}", t.label), true)
        }
    }
}

// ----- docker compose ----------------------------------------------------------------------

/// The compose command line (run in the project folder with docker compose
/// or the older docker-compose); None for a bad service name.
pub fn compose_script(action: &str, dir: &str, services: &[String], lines: u32) -> Option<String> {
    if !services.iter().all(|s| crate::docker::valid_container_ref(s)) {
        return None;
    }
    let svc: String = services.iter().map(|s| format!(" {}", q(s))).collect();
    let pick = "if docker compose version >/dev/null 2>&1; then set -- docker compose; elif command -v docker-compose >/dev/null 2>&1; then set -- docker-compose; else echo 'Docker Compose is not installed on this host.' >&2; exit 127; fi";
    let args = match action {
        "ls" => return Some(format!("{pick}; \"$@\" ls --all 2>&1")),
        "ps" => format!("ps -a{svc}"),
        "logs" => format!("logs --no-color --tail {lines}{svc}"),
        "pull" => format!("pull{svc}"),
        "up" => format!("up -d{svc}"),
        "down" if services.is_empty() => "down".to_string(),
        "down" => format!("rm -s -f{svc}"),
        "restart" => format!("restart{svc}"),
        _ => return None,
    };
    Some(format!("cd {} || exit 1; {pick}; \"$@\" {args} 2>&1", q(dir)))
}

fn docker_compose(env: &ToolEnv, args: &Value) -> ToolOutput {
    let action = match arg(args, "action") {
        Ok(a) => a.to_string(),
        Err(e) => return output(e, true),
    };
    let dir = args.get("project_dir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if action != "ls" {
        if dir.is_empty() {
            return output("Give project_dir, the folder with the compose file (action ls lists the projects).", true);
        }
        if let Err(e) = valid_path(&dir) {
            return output(e, true);
        }
    }
    let services = str_list(args, "services");
    let lines = args.get("lines").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 2000) as u32;
    let Some(script) = compose_script(&action, &dir, &services, lines) else { return output("Unknown action or a service name Docker does not allow.", true) };
    let t = match target(env, args) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let changes = matches!(action.as_str(), "pull" | "up" | "down" | "restart");
    if changes && t.level == AgentLevel::ReadOnly {
        return read_only_refusal(&t.label, &format!("docker compose {action} changes the host"));
    }
    let use_sudo = args.get("use_sudo").and_then(|v| v.as_bool()).unwrap_or(false);
    if use_sudo && !env.settings.agent_sudo {
        return output("Sudo requests are turned off. The person can allow them in Shellport → Settings → AI agents.", true);
    }
    let password = t.plan.target.password.clone().filter(|p| !p.is_empty());
    let command = if use_sudo { agent::sudo_command(&script, password.is_some()) } else { format!("sh -c {}", q(&script)) };
    let what = format!("docker compose {action}{} in {} on {}{}", if services.is_empty() { String::new() } else { format!(" ({})", services.join(", ")) }, if dir.is_empty() { "-" } else { &dir }, t.label, if use_sudo { " with SUDO (administrator rights)" } else { "" });
    if use_sudo {
        let ask = Ask { host: t.label.clone(), address: t.host.address.clone(), what: what.clone(), transfer: true, ..Default::default() };
        if let Err((msg, outcome)) = env.permit(&ask, "The person declined this.") {
            log_action(env.via, &t.label, &what, outcome);
            return output(msg, true);
        }
    } else if let Err(e) = confirm(env, &t, &what, &what) {
        return e;
    }
    let stdin = if use_sudo { password.as_ref().map(|p| format!("{p}\n").into_bytes()) } else { None };
    let timeout = Duration::from_secs(if matches!(action.as_str(), "pull" | "up") { 900 } else { 120 });
    match env.rt.block_on(agent::run_remote(&t.plan, env.bridge, &command, timeout, stdin.as_deref())) {
        Ok((status, out, err)) => {
            log_action(env.via, &t.label, &what, &format!("exit {}", status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into())));
            let mut text = format!("{out}{err}");
            if let Some(p) = password.as_ref().filter(|p| p.len() >= 4) {
                text = text.replace(p.as_str(), "[password]");
            }
            let text = crate::redact::redact(&text);
            let ok = status == Some(0);
            output(agent::truncate(if ok { text } else { format!("exit status {}\n{}", status.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into()), crate::docker::friendly_error(&text)) }), !ok)
        }
        Err(e) => {
            log_action(env.via, &t.label, &what, &format!("failed: {e}"));
            output(format!("Could not run docker compose on {}: {e}", t.label), true)
        }
    }
}

// ----- shell sessions ----------------------------------------------------------------------

struct SessBuf {
    data: Vec<u8>,
    /// Where the output not yet handed out starts.
    consumed: usize,
    closed: bool,
    /// The end mark of the command still running.
    pending: Option<String>,
}

struct Session {
    id: String,
    host_id: String,
    host: String,
    conn: ssh::Connection,
    writer: russh::ChannelWriteHalf<russh::client::Msg>,
    buf: Arc<Mutex<SessBuf>>,
    last_used: Mutex<Instant>,
    opened: i64,
}

fn sessions() -> &'static Mutex<HashMap<String, Arc<Session>>> {
    static S: OnceLock<Mutex<HashMap<String, Arc<Session>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);

/// Closes sessions idle for too long, and those whose connection ended.
fn sweep(rt: &tokio::runtime::Handle) {
    let stale: Vec<Arc<Session>> = {
        let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = map
            .iter()
            .filter(|(_, s)| s.last_used.lock().map(|t| t.elapsed() > SESSION_IDLE).unwrap_or(true) || s.buf.lock().map(|b| b.closed).unwrap_or(true))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| map.remove(id)).collect()
    };
    for s in stale {
        rt.block_on(s.conn.close());
    }
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Splits what came after `from` at the end mark: (output, exit status, end of the mark).
fn find_mark(data: &[u8], from: usize, nonce: &str) -> Option<(String, String, usize)> {
    let hay = &data[from.min(data.len())..];
    let mark = format!("__SP_DONE_{nonce}_");
    let at = find_bytes(hay, mark.as_bytes())?;
    let rest = &hay[at + mark.len()..];
    let close = find_bytes(rest, b"__")?;
    let status = String::from_utf8_lossy(&rest[..close]).to_string();
    let mut end = at + mark.len() + close + 2;
    if hay.get(end) == Some(&b'\n') {
        end += 1;
    }
    // the line break printed before the mark, and the command's own last one
    let mut out = &hay[..at];
    while out.last() == Some(&b'\n') {
        out = &out[..out.len() - 1];
    }
    Some((String::from_utf8_lossy(out).to_string(), status, from + end))
}

/// Waits up to `wait` for the command's end mark; what came meanwhile is handed out.
fn collect(s: &Session, wait: Duration) -> (String, Option<String>, bool) {
    let deadline = Instant::now() + wait;
    loop {
        {
            let mut b = s.buf.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(nonce) = b.pending.clone() {
                if let Some((out, status, end)) = find_mark(&b.data, b.consumed, &nonce) {
                    b.consumed = end;
                    b.pending = None;
                    return (out, Some(status), false);
                }
            }
            if b.closed || Instant::now() >= deadline {
                let tail = &b.data[b.consumed..];
                // keep back what may be the start of an end mark still arriving
                let keep_at = if b.closed || b.pending.is_none() { tail.len() } else { find_bytes(tail, b"__SP_DONE_").unwrap_or(tail.len().saturating_sub(64)) };
                let handed = String::from_utf8_lossy(&tail[..keep_at]).to_string();
                b.consumed += keep_at;
                return (handed, None, b.closed);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn shell_session(env: &ToolEnv, args: &Value) -> ToolOutput {
    sweep(env.rt);
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("list");
    let get = |args: &Value| -> Result<Arc<Session>, ToolOutput> {
        let id = arg(args, "session").map_err(|e| output(e, true))?;
        let s = sessions().lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned().ok_or_else(|| output(format!("No open session '{id}' (closed, or idle for 30 minutes). Open a new one."), true))?;
        if !agent::allowed(env.settings, &s.host_id) {
            return Err(output("That session's host is no longer shared with AI.", true));
        }
        if let Ok(mut t) = s.last_used.lock() {
            *t = Instant::now();
        }
        Ok(s)
    };
    let wait = Duration::from_secs(args.get("timeout_seconds").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 600));
    match action {
        "list" => {
            let list: Vec<Value> = sessions().lock().unwrap_or_else(|e| e.into_inner()).values().map(|s| json!({"session": s.id, "host": s.host, "opened": s.opened, "busy": s.buf.lock().map(|b| b.pending.is_some()).unwrap_or(false)})).collect();
            output(if list.is_empty() { "No open sessions.".to_string() } else { serde_json::to_string_pretty(&list).unwrap_or_default() }, false)
        }
        "open" => {
            if sessions().lock().map(|m| m.len()).unwrap_or(0) >= 8 {
                return output("Eight sessions are open already; close one first.", true);
            }
            let t = match target(env, args) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let opened = env.rt.block_on(async {
                let conn = ssh::connect(&t.plan, env.bridge, Arc::new(|_| {})).await.map_err(|e| e.0)?;
                let ch = match conn.handle.channel_open_session().await {
                    Ok(c) => c,
                    Err(e) => {
                        conn.close().await;
                        return Err(e.to_string());
                    }
                };
                if let Err(e) = ch.exec(true, "sh -c 'if command -v bash >/dev/null 2>&1; then exec bash --noprofile --norc; else exec sh; fi'").await {
                    conn.close().await;
                    return Err(e.to_string());
                }
                Ok((conn, ch))
            });
            let (conn, ch) = match opened {
                Ok(x) => x,
                Err(e) => return output(format!("Could not open a shell on {}: {e}", t.label), true),
            };
            let (mut reader, writer) = ch.split();
            let buf = Arc::new(Mutex::new(SessBuf { data: Vec::new(), consumed: 0, closed: false, pending: None }));
            let b2 = buf.clone();
            env.rt.spawn(async move {
                loop {
                    match reader.wait().await {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                            let mut b = b2.lock().unwrap_or_else(|e| e.into_inner());
                            b.data.extend_from_slice(&data);
                            // keep memory in bounds: drop what was handed out long ago
                            if b.data.len() > 8 * 1024 * 1024 && b.consumed > 1024 * 1024 {
                                let cut = b.consumed;
                                b.data.drain(..cut);
                                b.consumed = 0;
                            }
                        }
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                            b2.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
                            break;
                        }
                        _ => {}
                    }
                }
            });
            let setup = b"cd ~ 2>/dev/null; export TERM=dumb PAGER=cat SYSTEMD_PAGER= GIT_PAGER=cat\n";
            let _ = env.rt.block_on(writer.data(&setup[..]));
            let id = format!("s{}", rand_hex(8));
            let s = Arc::new(Session { id: id.clone(), host_id: t.id.clone(), host: t.label.clone(), conn, writer, buf, last_used: Mutex::new(Instant::now()), opened: now_ms() });
            sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), s);
            log_action(env.via, &t.label, "shell session opened", &id);
            output(format!("Session {id} is open on {} (bash or sh, starting in the home folder). Run commands with action run.", t.label), false)
        }
        "run" => {
            let s = match get(args) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let command = match arg(args, "command") {
                Ok(c) => c.to_string(),
                Err(e) => return output(e, true),
            };
            if s.buf.lock().map(|b| b.pending.is_some()).unwrap_or(false) {
                return output("The previous command is still running: use action read to wait for it, or close the session.", true);
            }
            let level = level_for(env.vault, env.settings, &s.host_id);
            if level == AgentLevel::ReadOnly {
                if let Err(why) = crate::cmdcheck::read_only(&command) {
                    return read_only_refusal(&s.host, &why);
                }
            }
            if ask_needed(env.settings, level) {
                let address = env.vault.host(&s.host_id).map(|h| h.address.clone()).unwrap_or_default();
                let ask = Ask { host: s.host.clone(), address, what: command.clone(), transfer: false, ..Default::default() };
                if let Err((msg, outcome)) = env.permit(&ask, "The person declined this command.") {
                    log_action(env.via, &s.host, &command, outcome);
                    return output(msg, true);
                }
            }
            let nonce = rand_hex(12);
            let payload = format!("eval {} </dev/null 2>&1; printf '\\n__SP_DONE_{nonce}_%s__\\n' \"$?\"\n", q(&command));
            s.buf.lock().unwrap_or_else(|e| e.into_inner()).pending = Some(nonce);
            if let Err(e) = env.rt.block_on(s.writer.data(payload.as_bytes())) {
                return output(format!("The session has ended: {e}"), true);
            }
            let (out, status, closed) = collect(&s, wait);
            log_action(env.via, &s.host, &command, &status.as_ref().map(|st| format!("exit {st}")).unwrap_or_else(|| if closed { "session ended".into() } else { "still running".into() }));
            let out = agent::truncate(crate::redact::redact(&out));
            match status {
                Some(st) => output(format!("exit status: {st}\n{out}"), st != "0"),
                None if closed => output(format!("The shell ended.\n{out}"), true),
                None => output(format!("Still running after {} s. Output so far:\n{out}\n(use action read to wait for more)", wait.as_secs()), false),
            }
        }
        "read" => {
            let s = match get(args) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let (out, status, closed) = collect(&s, wait);
            let out = agent::truncate(crate::redact::redact(&out));
            match status {
                Some(st) => output(format!("finished, exit status: {st}\n{out}"), st != "0"),
                None if closed => output(format!("The shell ended.\n{out}"), true),
                None if s.buf.lock().map(|b| b.pending.is_some()).unwrap_or(false) => output(format!("Still running. New output:\n{out}"), false),
                None => output(format!("No command running.{}", if out.is_empty() { String::new() } else { format!("\n{out}") }), false),
            }
        }
        "close" => {
            let id = match arg(args, "session") {
                Ok(i) => i.to_string(),
                Err(e) => return output(e, true),
            };
            let s = sessions().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            match s {
                Some(s) => {
                    env.rt.block_on(s.conn.close());
                    log_action(env.via, &s.host, "shell session closed", &id);
                    output(format!("Session {id} closed."), false)
                }
                None => output(format!("No open session '{id}'."), false),
            }
        }
        other => output(format!("Unknown action '{other}' (open, run, read, close, list)."), true),
    }
}

// ----- the activity log ----------------------------------------------------------------------

fn read_audit_log(args: &Value) -> ToolOutput {
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 500) as usize;
    let host = args.get("host").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    let since = args.get("since_hours").and_then(|v| v.as_i64()).map(|h| now_ms() - h * 3_600_000);
    let entries: Vec<Value> = agent::read_agent_log(5000)
        .into_iter()
        .rev()
        .filter(|e| host.is_empty() || e.host.to_lowercase().contains(&host))
        .filter(|e| since.is_none_or(|s| e.at >= s))
        .take(limit)
        .map(|e| {
            let when = chrono::DateTime::from_timestamp_millis(e.at).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
            json!({"time": when, "host": e.host, "action": e.action, "result": e.outcome, "by": e.via})
        })
        .collect();
    output(if entries.is_empty() { "Nothing logged yet.".to_string() } else { serde_json::to_string_pretty(&entries).unwrap_or_default() }, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_come_from_the_host_or_its_groups() {
        let mut v = Vault::empty();
        let school = v.put(None, ItemData::Group(Group { label: "Schoul".into(), ..Default::default() }));
        let room = v.put(None, ItemData::Group(Group { label: "Raum 1".into(), parent_id: Some(school.clone()), ..Default::default() }));
        let a = v.put(None, ItemData::Host(Host { label: "a".into(), group_id: Some(room.clone()), ..Default::default() }));
        let b = v.put(None, ItemData::Host(Host { label: "b".into(), ..Default::default() }));
        let mut s = Settings::default();
        assert_eq!(level_for(&v, &s, &a), AgentLevel::Normal);
        s.agent_levels.insert(school.clone(), AgentLevel::ReadOnly);
        assert_eq!(level_for(&v, &s, &a), AgentLevel::ReadOnly, "from the parent group");
        assert_eq!(level_for(&v, &s, &b), AgentLevel::Normal);
        s.agent_levels.insert(a.clone(), AgentLevel::Full);
        assert_eq!(level_for(&v, &s, &a), AgentLevel::Full, "the host's own entry wins");
        s.agent_confirm = true;
        assert!(ask_needed(&s, AgentLevel::Normal) && ask_needed(&s, AgentLevel::ReadOnly) && !ask_needed(&s, AgentLevel::Full));
        // the setting is saved by name
        let json = serde_json::to_string(&s.agent_levels).unwrap();
        assert!(json.contains("\"read-only\"") && json.contains("\"full\""), "{json}");
    }

    #[test]
    fn job_and_compose_lines_are_quoted() {
        let l = job_launcher("j0123abcd", "echo 'hi'; sleep 5");
        assert!(l.starts_with("sh -c '"));
        assert!(l.contains("j0123abcd.rc") && l.contains("j0123abcd.log") && l.contains("echo $!"));
        // the command survives two levels of quoting
        let out = std::process::Command::new("sh").arg("-c").arg(format!("echo {}", q(&format!("sh -c {}", q("echo 'hi'; sleep 5"))))).output();
        if let Ok(o) = out {
            assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "sh -c 'echo '\\''hi'\\''; sleep 5'");
        }
        assert!(valid_job("j0123abcd") && !valid_job("j0123abc;") && !valid_job("x0123abcd"));
        let c = compose_script("up", "/opt/my app", &["web".into()], 100).unwrap();
        assert!(c.starts_with("cd '/opt/my app' || exit 1;") && c.ends_with("\"$@\" up -d 'web' 2>&1"), "{c}");
        assert!(compose_script("down", "/opt/x", &[], 1).unwrap().contains("\"$@\" down 2>&1"));
        let down = compose_script("down", "/opt/x", &[], 1).unwrap();
        assert!(!down.contains("down -v") && !down.contains("--volumes"), "volumes are never removed");
        assert!(compose_script("up", "/opt/x", &["a;b".into()], 1).is_none());
        assert!(compose_script("exec", "/opt/x", &[], 1).is_none());
        assert!(compose_script("ls", "", &[], 1).unwrap().contains("ls --all"));
    }

    /// The job runs on after its starter is gone, and leaves its output and
    /// exit status behind (HOME points to a folder of the test's own).
    #[cfg(unix)]
    #[test]
    fn a_background_job_runs_detached_and_leaves_its_exit_status() {
        let home = std::env::temp_dir().join(format!("shellport-job-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let out = std::process::Command::new("sh").arg("-c").arg(job_launcher("jabcdef01", "echo 'hello job'; exit 3")).env("HOME", &home).output().unwrap();
        let pid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("the job's process id");
        assert!(pid > 0);
        let rc = home.join(".shellport-jobs").join("jabcdef01.rc");
        for _ in 0..200 {
            if std::fs::read_to_string(&rc).is_ok_and(|t| !t.trim().is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(std::fs::read_to_string(&rc).unwrap().trim(), "3");
        assert_eq!(std::fs::read_to_string(home.join(".shellport-jobs").join("jabcdef01.log")).unwrap().trim(), "hello job");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn session_end_marks_are_found() {
        let data = b"hello\nworld\n__SP_DONE_abc_0__\nnext".to_vec();
        let (out, st, end) = find_mark(&data, 0, "abc").unwrap();
        assert_eq!((out.as_str(), st.as_str()), ("hello\nworld", "0"));
        assert_eq!(&data[end..], b"next");
        assert!(find_mark(&data, 0, "zzz").is_none());
        let data = "ä\n__SP_DONE_n_2__\n".as_bytes().to_vec();
        let (out, st, end) = find_mark(&data, 0, "n").unwrap();
        assert_eq!((out.as_str(), st.as_str(), end), ("ä", "2", data.len()));
    }

    /// A real shell session over the same protocol: state is kept between
    /// commands (here a local sh stands in for the host's).
    #[cfg(unix)]
    #[test]
    fn the_session_protocol_keeps_state_in_sh() {
        let script = format!(
            "{}{}",
            format_args!("eval {} </dev/null 2>&1; printf '\\n__SP_DONE_a_%s__\\n' \"$?\"\n", q("cd /tmp && X=42")),
            format_args!("eval {} </dev/null 2>&1; printf '\\n__SP_DONE_b_%s__\\n' \"$?\"\n", q("echo \"$PWD $X\"; false"))
        );
        let out = std::process::Command::new("sh").arg("-c").arg(script).output().unwrap();
        let data = out.stdout;
        let (o1, s1, e1) = find_mark(&data, 0, "a").unwrap();
        assert_eq!((o1.as_str(), s1.as_str()), ("", "0"));
        let (o2, s2, _) = find_mark(&data, e1, "b").unwrap();
        assert_eq!(o2, "/tmp 42");
        assert_eq!(s2, "1");
    }
}
