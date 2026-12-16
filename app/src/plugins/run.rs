//! One run of a plugin's action: check, ask, the script on the host over SSH,
//! then the program on this PC.
//!
//! The values of the parameters never become part of the script's text. They
//! are handed to `sh` as arguments, so the script sees them as "$1", "$2", …
//! and a value like `/a'; rm -rf ~ #` is only ever a (strange) folder name.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::ChannelMsg;

use super::{Action, Param, Plugin, Verdict};
use crate::agent::{log_action, Answer, Ask, PluginAsk, ToolEnv};
use crate::ssh::{self, ConnectPlan, Connection, UiBridge};

/// Why a plugin did not run, or did not finish. The text is for the person or the AI.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Wrong plugin, action or parameters.
    BadArgs(String),
    /// Not set up, not allowed for this host, or agents may not work at all.
    NotAllowed(String),
    /// The person said no.
    Declined(String),
    /// Nobody answered the question in time.
    NoAnswer(String),
    /// The host does not answer.
    Offline(String),
    /// The run took longer than the plugin allows.
    Timeout(String),
    /// Anything else.
    Other(String),
}

impl Failure {
    pub fn text(&self) -> &str {
        match self {
            Failure::BadArgs(t) | Failure::NotAllowed(t) | Failure::Declined(t) | Failure::NoAnswer(t) | Failure::Offline(t) | Failure::Timeout(t) | Failure::Other(t) => t,
        }
    }

    /// The exit code of `Shellport --plugin-run`.
    pub fn exit_code(&self) -> i32 {
        match self {
            Failure::BadArgs(_) => 2,
            Failure::NotAllowed(_) | Failure::Declined(_) => 3,
            Failure::Offline(_) => 4,
            Failure::NoAnswer(_) | Failure::Timeout(_) => 5,
            Failure::Other(_) => 1,
        }
    }
}

/// A run that reached its end (whatever the script's exit code was).
#[derive(Debug)]
pub struct Done {
    /// The script's exit code on the host; none when it was killed by a signal.
    pub exit: Option<u32>,
    /// What the script wrote, unchanged.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// What the program on this PC made of it, when one ran.
    pub handled: Option<Vec<u8>>,
    /// The host's saved password, to keep it out of text for an AI.
    pub password: Option<String>,
}

/// Runs `action_id` of `plugin_id` on `host`, under the same rules for an AI and for another program.
/// `with_handler`: whether the program on this PC runs too (`--raw` leaves it out).
pub fn run(env: &ToolEnv, plugin_id: &str, action_id: &str, host: &str, given: &BTreeMap<String, serde_json::Value>, with_handler: bool, cancel: &Arc<AtomicBool>) -> Result<Done, Failure> {
    let mut what = format!("plugin {plugin_id}/{action_id}");
    let mut label = host.to_string();
    let result = attempt(env, plugin_id, action_id, host, given, with_handler, cancel, &mut what, &mut label);
    let outcome = match &result {
        Ok(d) => format!("exit {}", d.exit.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into())),
        Err(Failure::Declined(_)) => "declined by the person".to_string(),
        Err(Failure::NoAnswer(_)) => "no answer from the person in time".to_string(),
        Err(Failure::Offline(_)) => "the host does not answer".to_string(),
        Err(Failure::Timeout(_)) => "timed out".to_string(),
        Err(Failure::NotAllowed(t)) => format!("refused: {t}"),
        Err(Failure::BadArgs(t)) | Err(Failure::Other(t)) => format!("failed: {t}"),
    };
    log_action(env.via, &label, &crate::redact::redact(&what), &crate::redact::redact(&outcome));
    result
}

#[allow(clippy::too_many_arguments)]
fn attempt(env: &ToolEnv, plugin_id: &str, action_id: &str, host: &str, given: &BTreeMap<String, serde_json::Value>, with_handler: bool, cancel: &Arc<AtomicBool>, what: &mut String, label: &mut String) -> Result<Done, Failure> {
    let settings = env.settings;
    let vault = env.vault;
    if !settings.feature_plugins {
        return Err(Failure::NotAllowed("Plugins are switched off in Shellport (Settings → Features).".into()));
    }
    if !settings.agent_access {
        return Err(Failure::NotAllowed("AI agent access is turned off. The person can enable it in Shellport → Settings → AI agents.".into()));
    }
    // 1. everything about the request is checked before anything connects
    let plugin = super::find(plugin_id).map_err(Failure::BadArgs)?;
    let action = plugin.action(action_id).cloned().ok_or_else(|| Failure::BadArgs(format!("the plugin \"{plugin_id}\" has no action \"{action_id}\"")))?;
    let values = super::resolve_params(&action, given).map_err(Failure::BadArgs)?;
    for (p, v) in &values {
        what.push_str(&format!(" {}={v}", p.name));
    }
    let script = plugin.scripts.get(&action.script).cloned().unwrap_or_default();

    let (id, found) = match crate::agent::find_host(vault, settings, host) {
        Ok(x) => x,
        Err(e) => {
            let n = host.trim().to_lowercase();
            let exists = vault.hosts().into_iter().any(|(id, h)| id.to_lowercase() == n || h.display_label().to_lowercase() == n);
            return Err(if exists { Failure::NotAllowed(e) } else { Failure::BadArgs(e) });
        }
    };
    *label = found.display_label().to_string();
    let plan = crate::agent::plan(vault, settings, &id).ok_or_else(|| Failure::BadArgs("Host not found.".into()))?;

    // 2. what the person allowed
    let level = crate::agent_more::level_for(vault, settings, &id);
    let key = vault.local_key();
    let grants = super::load_grants(key);
    let verdict = super::verdict(&grants, &plugin, &id, level);
    match verdict {
        Verdict::NotSetUp => return Err(Failure::NotAllowed(format!("The plugin \"{}\" is not set up. Only the person can do that, in Shellport → Settings → Plugins.", plugin.manifest.name))),
        Verdict::ReadOnlyHost => return Err(Failure::NotAllowed(format!("{label} is read only for agents, and the plugin \"{}\" is not allowed there. Only the person can allow it, in Shellport → Settings → Plugins.", plugin.manifest.name))),
        Verdict::Run | Verdict::Ask { .. } => {}
    }
    // no point in asking the person, or waiting, when the host is off
    if let Some(msg) = crate::agent::offline(vault, settings, &id, &found) {
        return Err(Failure::Offline(msg));
    }
    if let Verdict::Ask { changed } = verdict {
        let ask = question(env, &plugin, &action, &values, &script, label, &found.address, changed, grants.plugins.get(plugin_id));
        match (env.confirm)(&ask) {
            Answer::Allow => {}
            // a changed plugin may have changed in actions this question does not show:
            // it is allowed for good only in the settings, where all of it is shown
            Answer::Always if changed => {}
            Answer::Always => {
                // read again: the question may have been open for a while
                let mut now = super::load_grants(key);
                if now.plugins.get(plugin_id).is_some_and(|a| a.hash == plugin.hash) {
                    now.set_always(&plugin, &id, true);
                    if let Err(e) = super::save_grants(key, &now) {
                        crate::paths::log(&format!("plugins: the permission could not be saved: {e}"));
                    }
                }
            }
            Answer::Deny => return Err(Failure::Declined("The person declined to run this plugin. Do not retry it; ask what they would like instead.".into())),
            Answer::NoAnswer => return Err(Failure::NoAnswer("Time ran out: nobody answered Shellport's question within 2 minutes, so the plugin did not run. The person may be away.".into())),
        }
    }

    // 3. the script, on the host
    let password = plan.target.password.clone().filter(|p| !p.is_empty());
    let args: Vec<&str> = values.iter().filter(|(p, _)| !p.local).map(|(_, v)| v.as_str()).collect();
    let timeout = Duration::from_secs(action.timeout_seconds);
    let max = action.max_output_mb as usize * 1024 * 1024;
    let remote = env.rt.block_on(on_host(&plan, env.bridge, &script, &args, action.sudo, password.as_deref(), timeout, max, cancel))?;

    // 4. the program on this PC
    let handled = match action.handler.as_ref().filter(|_| with_handler) {
        None => None,
        Some(argv) => {
            // the program may have been exchanged while the script ran
            if super::find(plugin_id).map(|p| p.hash).ok().as_deref() != Some(plugin.hash.as_str()) {
                return Err(Failure::NotAllowed("The plugin was changed while it ran, so its program on this PC was not started.".into()));
            }
            let vars = handler_env(&plugin, &action, &values, label, remote.exit);
            Some(run_handler(argv, &plugin.dir, &vars, &remote.stdout, &remote.stderr, timeout, max, cancel)?)
        }
    };
    Ok(Done { exit: remote.exit, stdout: remote.stdout, stderr: remote.stderr, handled, password })
}

#[allow(clippy::too_many_arguments)]
fn question(env: &ToolEnv, plugin: &Plugin, action: &Action, values: &[(Param, String)], script: &str, label: &str, address: &str, changed: bool, approved: Option<&super::Approval>) -> Ask {
    let before = approved.and_then(|a| a.scripts.get(&action.script)).filter(|_| changed);
    let shown = match before {
        Some(old) if old != script => super::diff(old, script),
        _ => script.to_string(),
    };
    Ask {
        host: label.to_string(),
        address: address.to_string(),
        what: shown,
        sudo: action.sudo,
        plugin: Some(PluginAsk {
            name: plugin.manifest.name.clone(),
            title: action.title.clone(),
            params: values.iter().map(|(p, v)| format!("{}: {v}", p.name)).collect(),
            program: action.handler.as_ref().map(|argv| argv.join(" ")).unwrap_or_default(),
            changed,
            script_changed: before.is_some_and(|old| old != script),
            from_program: env.via != "agent" && env.via != "assistant",
        }),
        ..Default::default()
    }
}

fn handler_env(plugin: &Plugin, action: &Action, values: &[(Param, String)], host: &str, exit: Option<u32>) -> Vec<(String, String)> {
    let mut vars = vec![
        ("SHELLPORT_HOST".to_string(), host.to_string()),
        ("SHELLPORT_EXIT".to_string(), exit.map(|c| c.to_string()).unwrap_or_default()),
        ("SHELLPORT_PLUGIN".to_string(), plugin.manifest.id.clone()),
        ("SHELLPORT_ACTION".to_string(), action.id.clone()),
    ];
    for (p, v) in values {
        vars.push((format!("SHELLPORT_PARAM_{}", p.name.to_uppercase()), v.clone()));
    }
    vars
}

// ----- on the host -----------------------------------------------------------------------------

/// What came back from the host.
struct Remote {
    exit: Option<u32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// How the script gets its rights.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rights {
    /// As the person who signs in (or the plugin needs no sudo, or that person is root).
    AsIs,
    /// Sudo that asks for nothing.
    Sudo,
    /// Sudo with the host's saved password, handed over on the standard input.
    SudoWithPassword,
}

/// The command line for the host. `script` and every value in `args` are arguments of `sh`,
/// each in quotes of its own. `marker` goes into the environment, so the run and everything
/// it starts can be found again to stop it. The script's standard input is empty: a password
/// that sudo did not take must not reach it.
fn command_line(script: &str, args: &[&str], marker: &str, rights: Rights) -> String {
    let start = format!("export SHELLPORT_RUN={marker}; exec sh -c \"$0\" shellport \"$@\" </dev/null");
    let mut inner = format!("sh -c {} {}", q(&start), q(script));
    for a in args {
        inner.push(' ');
        inner.push_str(&q(a));
    }
    match rights {
        Rights::AsIs => inner,
        Rights::Sudo => crate::agent::sudo_command(&inner, false),
        Rights::SudoWithPassword => crate::agent::sudo_command(&inner, true),
    }
}

/// The command that stops a run: every process with the run's marker in its environment.
fn stop_line(marker: &str, rights: Rights) -> String {
    let find = format!("for e in /proc/[0-9]*/environ; do grep -qa 'SHELLPORT_RUN={marker}' \"$e\" 2>/dev/null || continue; p=${{e#/proc/}}; kill \"${{p%/environ}}\" 2>/dev/null; done; true");
    match rights {
        Rights::AsIs => format!("sh -c {}", q(&find)),
        Rights::Sudo => crate::agent::sudo_command(&find, false),
        Rights::SudoWithPassword => crate::agent::sudo_command(&find, true),
    }
}

#[allow(clippy::too_many_arguments)]
async fn on_host(plan: &ConnectPlan, bridge: &UiBridge, script: &str, args: &[&str], sudo: bool, password: Option<&str>, timeout: Duration, max: usize, cancel: &Arc<AtomicBool>) -> Result<Remote, Failure> {
    let label = plan.target.label.clone();
    let conn = ssh::connect(plan, bridge, Arc::new(|_| {})).await.map_err(|e| Failure::Offline(format!("Could not connect to {label}: {}", e.0)))?;
    let result = async {
        let rights = if sudo { rights_on(&conn, &label, password).await? } else { Rights::AsIs };
        let marker: String = (0..24).map(|_| format!("{:x}", rand::random::<u8>() % 16)).collect();
        let command = command_line(script, args, &marker, rights);
        // Linux takes no single argument over 128 KB, and the login shell gets the whole line as one
        if command.len() > 120_000 {
            return Err(Failure::Other("The script and its parameters are too long to run over SSH.".into()));
        }
        let stdin = password_line(rights, password);
        match exec(&conn, &command, stdin.as_deref(), timeout, max, cancel).await {
            Ok(r) => Ok(r),
            Err(stopped) => {
                let kill = stop_line(&marker, rights);
                let stdin = password_line(rights, password);
                let never = Arc::new(AtomicBool::new(false));
                let _ = exec(&conn, &kill, stdin.as_deref(), Duration::from_secs(10), 64 * 1024, &never).await;
                Err(match stopped {
                    Stopped::Timeout => Failure::Timeout(format!("Time ran out: the plugin did not finish on {label} within {} seconds and was stopped.", timeout.as_secs())),
                    Stopped::TooMuch => Failure::Other(format!("The plugin wrote more than {} MB on {label} and was stopped.", max / 1024 / 1024)),
                    Stopped::Cancelled => Failure::Other("The run was cancelled, and the plugin was stopped.".into()),
                    Stopped::Broken(e) => Failure::Other(format!("The plugin could not run on {label}: {e}")),
                })
            }
        }
    }
    .await;
    conn.close().await;
    result
}

fn password_line(rights: Rights, password: Option<&str>) -> Option<Vec<u8>> {
    match (rights, password) {
        (Rights::SudoWithPassword, Some(p)) => Some(format!("{p}\n").into_bytes()),
        _ => None,
    }
}

/// How a script that needs administrator rights gets them on this host. Root needs no sudo
/// (some systems have none), and the password is only handed over when sudo asks for one.
async fn rights_on(conn: &Connection, label: &str, password: Option<&str>) -> Result<Rights, Failure> {
    let never = Arc::new(AtomicBool::new(false));
    let probe = "sh -c 'id -u; if sudo -n true 2>/dev/null; then echo free; fi'";
    let r = match exec(conn, probe, None, Duration::from_secs(20), 64 * 1024, &never).await {
        Ok(r) => r,
        Err(Stopped::Timeout) => return Err(Failure::Timeout(format!("Time ran out: {label} did not answer."))),
        Err(_) => return Err(Failure::Other(format!("Could not find out how to get administrator rights on {label}."))),
    };
    rights_from(&String::from_utf8_lossy(&r.stdout), password.is_some()).ok_or_else(|| Failure::Other(format!("This plugin needs administrator rights. sudo on {label} asks for a password, and none is saved for this host in Shellport.")))
}

fn rights_from(probe: &str, has_password: bool) -> Option<Rights> {
    let mut words = probe.split_whitespace();
    if words.next() == Some("0") {
        return Some(Rights::AsIs);
    }
    if words.any(|w| w == "free") {
        return Some(Rights::Sudo);
    }
    has_password.then_some(Rights::SudoWithPassword)
}

enum Stopped {
    Timeout,
    TooMuch,
    Cancelled,
    Broken(String),
}

/// Runs one command on the connection and collects its output as it is, byte for byte.
async fn exec(conn: &Connection, command: &str, stdin: Option<&[u8]>, timeout: Duration, max: usize, cancel: &Arc<AtomicBool>) -> Result<Remote, Stopped> {
    let broken = |e: russh::Error| Stopped::Broken(e.to_string());
    let mut ch = conn.handle.channel_open_session().await.map_err(broken)?;
    ch.exec(true, command).await.map_err(broken)?;
    if let Some(data) = stdin {
        // one password line: safe to send before reading
        ch.data(data).await.map_err(broken)?;
    }
    let _ = ch.eof().await;
    let mut r = Remote { exit: None, stdout: Vec::new(), stderr: Vec::new() };
    let deadline = tokio::time::Instant::now() + timeout;
    let mut look = tokio::time::interval(Duration::from_millis(200));
    loop {
        let msg = tokio::select! {
            m = ch.wait() => m,
            _ = tokio::time::sleep_until(deadline) => return Err(Stopped::Timeout),
            _ = look.tick() => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Stopped::Cancelled);
                }
                continue;
            }
        };
        match msg {
            None | Some(ChannelMsg::Close) => break,
            Some(ChannelMsg::Data { data }) => {
                if r.stdout.len() + data.len() > max {
                    return Err(Stopped::TooMuch);
                }
                r.stdout.extend_from_slice(&data);
            }
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                // messages only: the first megabyte is kept
                let room = (1024 * 1024usize).saturating_sub(r.stderr.len());
                r.stderr.extend_from_slice(&data[..data.len().min(room)]);
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => r.exit = Some(exit_status),
            Some(ChannelMsg::Failure) => return Err(Stopped::Broken("the server refused to run the command".into())),
            Some(_) => {}
        }
    }
    Ok(r)
}

// ----- on this PC ------------------------------------------------------------------------------

/// Starts the plugin's program, gives it the host's output on its standard input and returns
/// what it writes. It gets the variables in `vars` and the path of a file with the script's
/// error output in SHELLPORT_STDERR.
#[allow(clippy::too_many_arguments)]
fn run_handler(argv: &[String], dir: &std::path::Path, vars: &[(String, String)], stdout: &[u8], stderr: &[u8], timeout: Duration, max: usize, cancel: &Arc<AtomicBool>) -> Result<Vec<u8>, Failure> {
    let program = argv.first().cloned().unwrap_or_default();
    let errors = std::env::temp_dir().join(format!("shellport-plugin-{}-{:x}.stderr", std::process::id(), rand::random::<u64>()));
    std::fs::write(&errors, stderr).map_err(|e| Failure::Other(format!("A temporary file could not be written: {e}")))?;
    let mut cmd = Command::new(&program);
    cmd.args(handler_args(argv, dir)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // started in its own folder, not the plugin's: a library dropped beside the script
    // is not picked up by the program
    if let Some(home) = std::path::Path::new(&program).parent() {
        cmd.current_dir(home);
    }
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_uppercase().starts_with("SHELLPORT_") {
            cmd.env_remove(&name);
        }
    }
    cmd.envs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))).env("SHELLPORT_STDERR", &errors);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let result = (|| {
        let mut child = cmd.spawn().map_err(|e| Failure::Other(format!("The plugin's program {program} could not be started: {e}")))?;
        let input = child.stdin.take();
        let data = stdout.to_vec();
        let feeder = std::thread::spawn(move || {
            if let Some(mut input) = input {
                // a program that does not read everything is fine
                let _ = input.write_all(&data);
            }
        });
        let read = |pipe: Option<Box<dyn Read + Send>>, cap: usize| {
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                let mut over = false;
                if let Some(mut pipe) = pipe {
                    let mut buf = [0u8; 64 * 1024];
                    while let Ok(n) = pipe.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let room = cap.saturating_sub(kept.len());
                        over |= n > room;
                        kept.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
                (kept, over)
            })
        };
        let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), max);
        let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), 16 * 1024);
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => return Err(Failure::Other(format!("The plugin's program {program}: {e}"))),
            }
            let timed_out = Instant::now() >= deadline;
            if timed_out || cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if timed_out {
                    Failure::Timeout(format!("Time ran out: the plugin's program {program} did not finish within {} seconds and was stopped.", timeout.as_secs()))
                } else {
                    Failure::Other("The run was cancelled, and the plugin's program was stopped.".into())
                });
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        let _ = feeder.join();
        let (output, over) = out.join().unwrap_or_default();
        let (messages, _) = err.join().unwrap_or_default();
        if over {
            return Err(Failure::Other(format!("The plugin's program wrote more than {} MB.", max / 1024 / 1024)));
        }
        if !status.success() {
            let messages = String::from_utf8_lossy(&messages);
            return Err(Failure::Other(format!("The plugin's program {program} failed ({status}). {}", messages.trim())));
        }
        Ok(output)
    })();
    let _ = std::fs::remove_file(&errors);
    result
}

/// The program's arguments. One that names a file in the plugin's folder (`handler.py`)
/// becomes that file's full path: those are the files the checksum covers.
fn handler_args(argv: &[String], dir: &std::path::Path) -> Vec<std::ffi::OsString> {
    argv.iter()
        .skip(1)
        .map(|arg| {
            let file = dir.join(arg);
            if file.is_file() {
                file.into_os_string()
            } else {
                arg.into()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_the_plugin_is_handed_to_its_program_with_its_full_path() {
        let dir = std::env::temp_dir().join(format!("shellport-plugin-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("read.py"), "print(1)").unwrap();
        let argv: Vec<String> = ["/usr/bin/python3", "read.py", "--shellport", "missing.py"].iter().map(|s| s.to_string()).collect();
        let args = handler_args(&argv, &dir);
        assert_eq!(args, [dir.join("read.py").into_os_string(), "--shellport".into(), "missing.py".into()]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn values_are_arguments_and_never_script_text() {
        let line = command_line("find \"$1\"", &["/a'; touch /tmp/kaputt #"], "m1", Rights::AsIs);
        assert_eq!(line, "sh -c 'export SHELLPORT_RUN=m1; exec sh -c \"$0\" shellport \"$@\" </dev/null' 'find \"$1\"' '/a'\\''; touch /tmp/kaputt #'");
    }

    #[test]
    fn root_needs_no_sudo_and_the_password_goes_only_where_sudo_asks() {
        assert_eq!(rights_from("0\nfree\n", true), Some(Rights::AsIs));
        assert_eq!(rights_from("0\n", false), Some(Rights::AsIs));
        assert_eq!(rights_from("1000\nfree\n", true), Some(Rights::Sudo));
        assert_eq!(rights_from("1000\n", true), Some(Rights::SudoWithPassword));
        assert_eq!(rights_from("1000\n", false), None);
        assert_eq!(password_line(Rights::Sudo, Some("secret")), None);
        assert_eq!(password_line(Rights::AsIs, Some("secret")), None);
        assert_eq!(password_line(Rights::SudoWithPassword, Some("secret")).unwrap(), b"secret\n");
        let line = command_line("id", &[], "m1", Rights::SudoWithPassword);
        assert!(line.starts_with("sudo -S -p '' -- sh -c "), "{line}");
        assert!(!line.contains("secret"));
    }

    #[test]
    fn the_exit_codes_for_other_programs() {
        let t = String::new;
        assert_eq!(Failure::BadArgs(t()).exit_code(), 2);
        assert_eq!(Failure::NotAllowed(t()).exit_code(), 3);
        assert_eq!(Failure::Declined(t()).exit_code(), 3);
        assert_eq!(Failure::Offline(t()).exit_code(), 4);
        assert_eq!(Failure::Timeout(t()).exit_code(), 5);
        assert_eq!(Failure::NoAnswer(t()).exit_code(), 5);
    }
}
