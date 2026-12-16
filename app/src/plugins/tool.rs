//! The plugins as tools for AI clients and the assistant: `plugin_<id>_<action>`.
//!
//! Only plugins the person set up are offered. An AI can use them, it cannot
//! set them up, change them or allow them.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use super::{Action, Grants, ParamType, Plugin};
use crate::agent::{output, truncate, ToolEnv, ToolOutput, ToolSpec, MAX_OUTPUT};
use crate::settings::Settings;

pub struct PluginTool {
    pub spec: ToolSpec,
    /// What the plugin says about itself; passed on as `readOnlyHint`.
    pub read_only: bool,
}

impl PluginTool {
    /// The tool in the shape of an MCP `tools/list` answer.
    pub fn to_mcp(&self) -> Value {
        let mut t = json!({"name": self.spec.name, "description": self.spec.description, "inputSchema": self.spec.schema});
        if self.read_only {
            t["annotations"] = json!({"readOnlyHint": true});
        }
        t
    }
}

fn tool_name(plugin: &Plugin, action: &Action) -> String {
    format!("plugin_{}_{}", plugin.manifest.id, action.id)
}

/// The arguments as a JSON schema. `own_words`: with the descriptions, choices and defaults
/// from `plugin.json`; a plugin that changed since the person read it gets none of them.
fn schema(action: &Action, own_words: bool) -> Value {
    let mut properties = Map::new();
    properties.insert("host".into(), json!({"type": "string", "description": "The host to run it on: a name or id from list_hosts."}));
    let mut required = vec![json!("host")];
    for p in &action.params {
        let mut s = match p.kind {
            ParamType::Path => json!({"type": "string", "description": "An absolute path on the host."}),
            ParamType::Integer => json!({"type": "integer"}),
            ParamType::Choice if own_words => json!({"type": "string", "enum": p.choices}),
            ParamType::Choice => json!({"type": "string"}),
            ParamType::Text => json!({"type": "string", "maxLength": 200}),
        };
        if own_words && !p.description.is_empty() {
            s["description"] = json!(p.description);
        }
        if let Some(min) = p.min.filter(|_| p.kind == ParamType::Integer) {
            s["minimum"] = json!(min);
        }
        if let Some(max) = p.max.filter(|_| p.kind == ParamType::Integer) {
            s["maximum"] = json!(max);
        }
        match &p.default {
            Some(d) if own_words => s["default"] = d.clone(),
            Some(_) => {}
            None => required.push(json!(p.name)),
        }
        properties.insert(p.name.clone(), s);
    }
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

/// The tools of the plugins that are set up.
pub fn tools(settings: &Settings, grants: &Grants) -> Vec<PluginTool> {
    if !settings.feature_plugins {
        return Vec::new();
    }
    tools_of(super::all().into_iter().filter_map(|(_, p)| p.ok()).collect(), grants)
}

/// Which plugin and action a tool name means. `a_b` + `c` and `a` + `b_c` share a name:
/// such a name means neither, so a call never reaches the other plugin.
fn meant(plugins: &[Plugin], name: &str) -> Result<Option<(String, String)>, String> {
    let found: Vec<(String, String)> = plugins.iter().flat_map(|p| p.manifest.actions.iter().filter(|a| tool_name(p, a) == name).map(|a| (p.manifest.id.clone(), a.id.clone()))).collect();
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        many => Err(format!("The tool name '{name}' fits several plugins ({}), so none of them runs. The person can rename one.", many.iter().map(|(p, a)| format!("{p}/{a}")).collect::<Vec<_>>().join(", "))),
    }
}

fn tools_of(plugins: Vec<Plugin>, grants: &Grants) -> Vec<PluginTool> {
    let mut out = Vec::new();
    for plugin in &plugins {
        let Some(approval) = grants.plugins.get(&plugin.manifest.id).filter(|a| !a.hash.is_empty()) else { continue };
        let unchanged = approval.hash == plugin.hash;
        for action in &plugin.manifest.actions {
            if meant(&plugins, &tool_name(plugin, action)).is_err() {
                continue;
            }
            let description = if unchanged {
                let mut d = format!("{} ({}). ", action.title, plugin.manifest.name);
                for part in [&plugin.manifest.description, &action.description] {
                    if !part.trim().is_empty() {
                        d.push_str(part.trim());
                        d.push(' ');
                    }
                }
                d.push_str("A plugin the person set up in Shellport: it runs a fixed script on the host.");
                if action.sudo {
                    d.push_str(" The script runs with administrator rights.");
                }
                d.push_str(" The person may be asked first.");
                d
            } else {
                // its own words are not the ones the person read
                "A plugin that was changed since the person set it up in Shellport. Calling it asks the person to look at the change first.".to_string()
            };
            out.push(PluginTool { spec: ToolSpec { name: tool_name(plugin, action), description, schema: schema(action, unchanged) }, read_only: unchanged && action.read_only });
        }
    }
    out
}

/// Runs a call of a plugin tool. `None` when `name` is no plugin tool.
pub fn run(env: &ToolEnv, name: &str, args: &Value) -> Option<ToolOutput> {
    if !name.starts_with("plugin_") {
        return None;
    }
    let plugins: Vec<Plugin> = super::all().into_iter().filter_map(|(_, p)| p.ok()).collect();
    let (plugin, action) = match meant(&plugins, name) {
        Ok(Some(found)) => found,
        Ok(None) => return Some(output(format!("There is no plugin tool '{name}'. The person sets plugins up in Shellport → Settings → Plugins."), true)),
        Err(why) => return Some(output(why, true)),
    };
    let host = match crate::agent::arg(args, "host") {
        Ok(h) => h,
        Err(e) => return Some(output(e, true)),
    };
    let given: BTreeMap<String, Value> = args.as_object().map(|o| o.iter().filter(|(k, _)| k.as_str() != "host").map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    Some(match super::run::run(env, &plugin, &action, host, &given, true, env.cancel) {
        Ok(done) => answer(&done),
        Err(failure) => output(failure.text(), true),
    })
}

/// A finished run as text for a model: without secrets, and not longer than it can take.
fn answer(done: &super::run::Done) -> ToolOutput {
    let text = |bytes: &[u8]| String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_OUTPUT * 2)]).into_owned();
    let (mut out, is_error) = match &done.handled {
        Some(result) => (text(result), false),
        None => {
            let st = done.exit.map(|s| s.to_string()).unwrap_or_else(|| "unknown".into());
            (format!("exit status: {st}\n--- stdout ---\n{}\n--- stderr ---\n{}", text(&done.stdout), text(&done.stderr)), done.exit != Some(0))
        }
    };
    if let Some(p) = done.password.as_ref().filter(|p| p.len() >= 4) {
        out = out.replace(p.as_str(), "[password]");
    }
    output(truncate(crate::redact::redact(&out)), is_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::run::Done;

    fn done(stdout: &[u8], handled: Option<&[u8]>, exit: u32) -> Done {
        Done { exit: Some(exit), stdout: stdout.to_vec(), stderr: Vec::new(), handled: handled.map(<[u8]>::to_vec), password: Some("hunter22".into()) }
    }

    #[test]
    fn the_answer_has_no_password_and_no_secrets_and_is_cut() {
        let out = answer(&done(b"login hunter22 ok\nAWS_SECRET_ACCESS_KEY=wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY\n", None, 0));
        assert!(!out.is_error);
        assert!(out.text.contains("[password]") && !out.text.contains("hunter22"), "{}", out.text);
        assert!(!out.text.contains("wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY"), "{}", out.text);
        let long = vec![b'x'; MAX_OUTPUT * 3];
        let out = answer(&done(&long, None, 0));
        assert!(out.text.len() < MAX_OUTPUT + 100 && out.text.contains("truncated"));
        assert!(answer(&done(b"", None, 2)).is_error);
        assert_eq!(answer(&done(b"raw", Some(b"42 GB in /volume1"), 1)).text, "42 GB in /volume1");
    }

    #[test]
    fn the_schema_comes_from_the_parameters() {
        let action: Action = serde_json::from_value(json!({
            "id": "scan", "title": "Scan", "script": "scan.sh",
            "params": [
                {"name": "path", "type": "path", "default": "/"},
                {"name": "depth", "type": "integer", "min": 1, "max": 6},
                {"name": "sort", "type": "choice", "choices": ["size", "name"], "default": "size"}
            ]
        }))
        .unwrap();
        let s = schema(&action, true);
        assert_eq!(s["required"], json!(["host", "depth"]));
        assert_eq!(s["properties"]["depth"]["maximum"], 6);
        assert_eq!(s["properties"]["sort"]["enum"], json!(["size", "name"]));
        assert_eq!(s["additionalProperties"], false);
        // a plugin that changed since the person read it passes none of its words on
        let s = schema(&action, false);
        assert_eq!(s["required"], json!(["host", "depth"]));
        assert!(!s.to_string().contains("size") && !s.to_string().contains("\"default\""), "{s}");
    }

    fn plugin(id: &str, action: &str) -> Plugin {
        let manifest = serde_json::from_value(json!({"id": id, "name": id, "actions": [{"id": action, "title": "T", "script": "s.sh"}]})).unwrap();
        Plugin { manifest, dir: Default::default(), scripts: Default::default(), hash: "h".into() }
    }

    #[test]
    fn a_name_that_fits_two_plugins_reaches_neither() {
        let both = vec![plugin("a", "b_c"), plugin("a_b", "c"), plugin("wiz", "scan")];
        assert!(meant(&both, "plugin_a_b_c").unwrap_err().contains("fits several plugins"));
        assert_eq!(meant(&both, "plugin_wiz_scan"), Ok(Some(("wiz".into(), "scan".into()))));
        assert_eq!(meant(&both, "plugin_nope"), Ok(None));
        let mut grants = Grants::default();
        for p in &both {
            grants.set_up(p);
        }
        let names: Vec<String> = tools_of(both, &grants).into_iter().map(|t| t.spec.name).collect();
        assert_eq!(names, ["plugin_wiz_scan"]);
    }
}
