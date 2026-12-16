//! The plugins for other programs on this PC, under the same rules as for an AI:
//!
//! ```text
//! Shellport --plugin-run wiz scan --host NAS --param path=/volume1 --raw
//! Shellport --hosts-json
//! ```

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::agent::{self, Answer, Ask, ToolEnv};
use crate::settings::Settings;
use crate::store::Vault;

const USAGE: &str = "usage: Shellport --plugin-run <plugin> <action> --host <name> [--param name=value]... [--raw]";

#[derive(Debug, Default, PartialEq)]
struct Request {
    plugin: String,
    action: String,
    host: String,
    params: BTreeMap<String, Value>,
    /// The script's output as it is, without the plugin's program on this PC.
    raw: bool,
}

fn parse(args: &[String]) -> Result<Request, String> {
    let start = args.iter().position(|a| a == "--plugin-run").ok_or(USAGE)? + 1;
    let mut r = Request::default();
    let mut rest = args[start..].iter();
    let mut words = Vec::new();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--host" => r.host = rest.next().ok_or("--host needs the name of a host")?.clone(),
            "--param" => {
                let pair = rest.next().ok_or("--param needs name=value")?;
                let (name, value) = pair.split_once('=').ok_or_else(|| format!("--param needs name=value, got \"{pair}\""))?;
                if r.params.insert(name.to_string(), Value::String(value.to_string())).is_some() {
                    return Err(format!("the parameter \"{name}\" is given twice"));
                }
            }
            "--raw" => r.raw = true,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}\n{USAGE}")),
            _ => words.push(a.clone()),
        }
    }
    let [plugin, action] = words.as_slice() else { return Err(USAGE.to_string()) };
    if r.host.trim().is_empty() {
        return Err(format!("--host is missing\n{USAGE}"));
    }
    (r.plugin, r.action) = (plugin.clone(), action.clone());
    Ok(r)
}

fn runtime() -> Option<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().ok()
}

/// `Shellport --plugin-run …`; returns the exit code.
pub fn plugin_run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let request = match parse(&args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let settings = Settings::load();
    let vault = match Vault::open_for_agent() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("The Shellport vault cannot be opened: {e}");
            return 3;
        }
    };
    let Some(rt) = runtime() else {
        eprintln!("cannot start");
        return 1;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    // Ctrl+C stops the script on the host too
    let stop = cancel.clone();
    rt.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop.store(true, Ordering::Relaxed);
        }
    });
    let bridge = agent::refusing_bridge(egui::Context::default());
    let env = ToolEnv { settings: &settings, vault: &vault, rt: rt.handle(), bridge: &bridge, confirm: &agent::confirm_window, via: "program", cancel: &cancel };
    match super::run::run(&env, &request.plugin, &request.action, &request.host, &request.params, !request.raw, &cancel) {
        Ok(done) => {
            let out = done.handled.as_deref().unwrap_or(&done.stdout);
            let mut stdout = std::io::stdout();
            if stdout.write_all(out).and_then(|_| stdout.flush()).is_err() {
                return 1;
            }
            let _ = std::io::stderr().write_all(&done.stderr);
            match done.exit {
                Some(code) => code.min(255) as i32,
                None => 1,
            }
        }
        Err(failure) => {
            eprintln!("{}", failure.text());
            failure.exit_code()
        }
    }
}

/// `Shellport --hosts-json`: the hosts that are shared with agents, as name, user and whether they answer.
pub fn hosts_json() -> i32 {
    let settings = Settings::load();
    if !settings.agent_access {
        eprintln!("AI agent access is turned off. It can be enabled in Shellport, Settings, AI agents.");
        return 3;
    }
    let vault = match Vault::open_for_agent() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("The Shellport vault cannot be opened: {e}");
            return 3;
        }
    };
    let Some(rt) = runtime() else {
        eprintln!("cannot start");
        return 1;
    };
    let bridge = agent::refusing_bridge(egui::Context::default());
    let cancel = Arc::new(AtomicBool::new(false));
    let nobody = |_: &Ask| Answer::Deny;
    let env = ToolEnv { settings: &settings, vault: &vault, rt: rt.handle(), bridge: &bridge, confirm: &nobody, via: "program", cancel: &cancel };
    let out = agent::run_tool(&env, "list_hosts", &json!({}));
    if out.is_error {
        eprintln!("{}", out.text);
        return 1;
    }
    println!("{}", serde_json::to_string_pretty(&slim(&out.text)).unwrap_or_else(|_| "[]".into()));
    0
}

/// Only what another program needs to offer the hosts: no addresses, no ids, nothing secret.
fn slim(list_hosts: &str) -> Vec<Value> {
    let list: Vec<Value> = serde_json::from_str(list_hosts).unwrap_or_default();
    list.iter().map(|h| json!({"name": h["name"], "user": h["user"], "reachable": h["reachable"]})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &[&str]) -> Vec<String> {
        line.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_command_line_from_the_spec() {
        let r = parse(&args(&["shellport", "--plugin-run", "wiz", "scan", "--host", "NAS", "--param", "path=/volume1", "--raw"])).unwrap();
        assert_eq!(r, Request { plugin: "wiz".into(), action: "scan".into(), host: "NAS".into(), params: [("path".to_string(), json!("/volume1"))].into(), raw: true });
        let r = parse(&args(&["shellport", "--plugin-run", "wiz", "scan", "--param", "path=/a=b c", "--host", "My NAS"])).unwrap();
        assert_eq!((r.host.as_str(), &r.params["path"], r.raw), ("My NAS", &json!("/a=b c"), false));
    }

    #[test]
    fn wrong_command_lines_are_refused() {
        for line in [
            &["shellport", "--plugin-run"][..],
            &["shellport", "--plugin-run", "wiz", "--host", "NAS"],
            &["shellport", "--plugin-run", "wiz", "scan"],
            &["shellport", "--plugin-run", "wiz", "scan", "--host"],
            &["shellport", "--plugin-run", "wiz", "scan", "--host", "NAS", "--param", "path"],
            &["shellport", "--plugin-run", "wiz", "scan", "--host", "NAS", "--sudo"],
        ] {
            assert!(parse(&args(line)).is_err(), "{line:?}");
        }
    }

    #[test]
    fn the_host_list_has_no_addresses() {
        let out = slim(r#"[{"id":"a1","name":"NAS","address":"10.0.0.2","user":"admin","reachable":true,"tags":[]}]"#);
        assert_eq!(out, vec![json!({"name": "NAS", "user": "admin", "reachable": true})]);
        assert!(slim("No hosts are shared with AI yet.").is_empty());
    }
}
