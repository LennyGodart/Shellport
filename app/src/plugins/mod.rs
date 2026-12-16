//! Plugins: a fixed script that Shellport runs on a host, and optionally a
//! program on this PC that reads the answer. Nothing is installed on the host.
//!
//! A plugin is a folder `plugins/<id>/` in Shellport's data folder with a
//! `plugin.json` and its scripts. It does nothing until the person has set it
//! up in Shellport's window, and even then it asks before every run unless the
//! person allowed it "always" for that host. What was allowed is bound to a
//! checksum over everything that decides what runs (see [`Plugin::hash`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::settings::AgentLevel;

pub mod cli;
pub mod run;
pub mod sync;
pub mod tool;

/// The most output a plugin may ask for.
pub const MAX_OUTPUT_MB: u64 = 64;
/// A script larger than this cannot go to a host in one command line.
const MAX_SCRIPT: u64 = 96 * 1024;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Action {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// The file in the plugin's folder that runs on the host.
    pub script: String,
    #[serde(default)]
    pub sudo: bool,
    /// What the plugin says about itself. It is shown, and passed on to AI
    /// clients as a hint; it protects nothing.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_max_mb")]
    pub max_output_mb: u64,
    #[serde(default)]
    pub params: Vec<Param>,
    /// The program on this PC that gets the host's output and writes the result.
    #[serde(default)]
    pub handler: Option<Vec<String>>,
    /// The program a right click on a host starts.
    #[serde(default)]
    pub open: Option<Vec<String>>,
}

fn default_timeout() -> u64 {
    120
}

fn default_max_mb() -> u64 {
    MAX_OUTPUT_MB
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    Path,
    Integer,
    Choice,
    Text,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Param {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ParamType,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub choices: Vec<String>,
    /// Only for the program on this PC, not for the script on the host.
    #[serde(default)]
    pub local: bool,
}

/// A plugin as it lies on disk right now.
#[derive(Clone, Debug)]
pub struct Plugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// The scripts, by file name.
    pub scripts: BTreeMap<String, String>,
    /// SHA-256 over `plugin.json`, every script, the programs on this PC and
    /// the files they are started with. A permission holds only as long as
    /// this stays the same.
    pub hash: String,
}

impl Plugin {
    pub fn action(&self, id: &str) -> Option<&Action> {
        self.manifest.actions.iter().find(|a| a.id == id)
    }
}

/// Where the plugins live.
pub fn dir() -> PathBuf {
    crate::paths::data_dir().join("plugins")
}

fn valid_id(id: &str, dash: bool) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || (dash && b == b'-'))
}

/// Reads and checks the plugin in `folder`. The error says what is wrong, for the person.
pub fn load(folder: &Path) -> Result<Plugin, String> {
    let json = std::fs::read(folder.join("plugin.json")).map_err(|e| format!("plugin.json cannot be read: {e}"))?;
    let text = String::from_utf8_lossy(&json);
    let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("plugin.json is not valid: {e}"))?;
    if !valid_id(&manifest.id, true) {
        return Err(format!("the id \"{}\" may only have a-z, 0-9, _ and -", manifest.id));
    }
    if manifest.name.trim().is_empty() {
        return Err("the plugin has no name".into());
    }
    if manifest.actions.is_empty() {
        return Err("the plugin has no actions".into());
    }
    let mut scripts = BTreeMap::new();
    for (i, a) in manifest.actions.iter().enumerate() {
        if !valid_id(&a.id, false) {
            return Err(format!("the action id \"{}\" may only have a-z, 0-9 and _", a.id));
        }
        if manifest.actions[..i].iter().any(|b| b.id == a.id) {
            return Err(format!("the action \"{}\" is there twice", a.id));
        }
        if format!("plugin_{}_{}", manifest.id, a.id).len() > 64 {
            return Err(format!("the id and the action id \"{}\" are too long together", a.id));
        }
        if a.script.is_empty() || a.script.contains(['/', '\\', ':']) || a.script.starts_with('.') {
            return Err(format!("\"{}\" must be the name of a file in the plugin's folder", a.script));
        }
        let path = folder.join(&a.script);
        let size = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", a.script))?.len();
        if size > MAX_SCRIPT {
            return Err(format!("{} is larger than {} KB", a.script, MAX_SCRIPT / 1024));
        }
        let script = String::from_utf8(std::fs::read(&path).map_err(|e| format!("{}: {e}", a.script))?).map_err(|_| format!("{} is not text (UTF-8)", a.script))?;
        if script.contains('\0') {
            return Err(format!("{} contains a null character", a.script));
        }
        scripts.insert(a.script.clone(), script);
        if !(1..=3600).contains(&a.timeout_seconds) {
            return Err(format!("{}: timeout_seconds must be between 1 and 3600", a.id));
        }
        if !(1..=MAX_OUTPUT_MB).contains(&a.max_output_mb) {
            return Err(format!("{}: max_output_mb must be between 1 and {MAX_OUTPUT_MB}", a.id));
        }
        for (argv, what) in [(&a.handler, "handler"), (&a.open, "open")] {
            if let Some(argv) = argv {
                if !argv.first().is_some_and(|p| Path::new(p).is_absolute()) {
                    return Err(format!("{}: {what} must start with the full path of a program", a.id));
                }
            }
        }
        for (j, p) in a.params.iter().enumerate() {
            let name_ok = valid_id(&p.name, false) && p.name.starts_with(|c: char| c.is_ascii_lowercase());
            if !name_ok || p.name == "host" {
                return Err(format!("{}: \"{}\" cannot be a parameter name", a.id, p.name));
            }
            if a.params[..j].iter().any(|b| b.name == p.name) {
                return Err(format!("{}: the parameter \"{}\" is there twice", a.id, p.name));
            }
            if p.kind == ParamType::Choice && p.choices.is_empty() {
                return Err(format!("{}: \"{}\" is a choice without choices", a.id, p.name));
            }
            if let (Some(min), Some(max)) = (p.min, p.max) {
                if min > max {
                    return Err(format!("{}: \"{}\" has a min above its max", a.id, p.name));
                }
            }
            if let Some(d) = &p.default {
                let value = value_text(d).ok_or_else(|| format!("{}: the default of \"{}\" is not a text or a number", a.id, p.name))?;
                check_value(p, &value).map_err(|e| format!("{}: the default of {e}", a.id))?;
            }
        }
    }
    let hash = checksum(folder, &json, &scripts, &manifest);
    Ok(Plugin { manifest, dir: folder.to_path_buf(), scripts, hash })
}

fn checksum(folder: &Path, json: &[u8], scripts: &BTreeMap<String, String>, manifest: &Manifest) -> String {
    let mut h = Sha256::new();
    let mut part = |label: &str, bytes: &[u8]| {
        h.update((label.len() as u64).to_le_bytes());
        h.update(label.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    part("shellport-plugin-v1", b"");
    part("plugin.json", json);
    for (name, text) in scripts {
        part(name, text.as_bytes());
    }
    // the programs, and every file they are started with (`python.exe handler.py`)
    for a in &manifest.actions {
        for argv in [&a.handler, &a.open].into_iter().flatten() {
            for (i, arg) in argv.iter().enumerate() {
                // relative to the plugin's folder, where the program is started
                let file = folder.join(arg);
                if i > 0 && !file.is_file() {
                    continue;
                }
                match std::fs::read(&file) {
                    Ok(bytes) => part(arg, &bytes),
                    // a program that is not there is a state of its own: once it appears, the person is asked
                    Err(_) => part(arg, b"\0missing"),
                }
            }
        }
    }
    hex(&h.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every folder in the plugins folder: the plugin, or what is wrong with it.
pub fn all() -> Vec<(String, Result<Plugin, String>)> {
    let Ok(entries) = std::fs::read_dir(dir()) else { return Vec::new() };
    let mut out: Vec<(String, Result<Plugin, String>)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let folder = e.file_name().to_string_lossy().to_string();
            let plugin = load(&e.path()).and_then(|p| if p.manifest.id == folder { Ok(p) } else { Err(format!("the folder is called \"{folder}\" but the id is \"{}\"", p.manifest.id)) });
            (folder, plugin)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The plugin with this id.
pub fn find(id: &str) -> Result<Plugin, String> {
    if !valid_id(id, true) {
        return Err(format!("there is no plugin \"{id}\""));
    }
    let folder = dir().join(id);
    if !folder.is_dir() {
        return Err(format!("there is no plugin \"{id}\""));
    }
    let p = load(&folder)?;
    if p.manifest.id != id {
        return Err(format!("the folder is called \"{id}\" but the id is \"{}\"", p.manifest.id));
    }
    Ok(p)
}

/// The most a plugin's folder may hold when it is added.
const MAX_FOLDER: u64 = 512 * 1024 * 1024;

/// Copies a plugin's folder into Shellport's plugins folder. It is checked first, and it is not
/// set up by this: the person still reads and allows it.
pub fn add_from(source: &Path) -> Result<Plugin, String> {
    add_into(source, &dir())
}

fn add_into(source: &Path, plugins: &Path) -> Result<Plugin, String> {
    let checked = load(source)?;
    let target = plugins.join(&checked.manifest.id);
    if target.exists() {
        return Err(format!("there is already a plugin \"{}\". Remove it first", checked.manifest.id));
    }
    fn copy(from: &Path, to: &Path, left: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            // links are left out: they could point anywhere
            if kind.is_dir() {
                copy(&entry.path(), &to.join(entry.file_name()), left)?;
            } else if kind.is_file() {
                let size = entry.metadata().map_err(|e| e.to_string())?.len();
                *left = left.checked_sub(size).ok_or("the folder is larger than 512 MB")?;
                std::fs::copy(entry.path(), to.join(entry.file_name())).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    let mut left = MAX_FOLDER;
    if let Err(e) = copy(source, &target, &mut left) {
        let _ = std::fs::remove_dir_all(&target);
        return Err(e);
    }
    load(&target)
}

/// Deletes a plugin's folder.
pub fn remove(id: &str) -> Result<(), String> {
    // only ever a folder directly inside the plugins folder
    if id.is_empty() || id.contains(['/', '\\', ':']) || id.starts_with('.') {
        return Err(format!("\"{id}\" is no plugin folder"));
    }
    let folder = dir().join(id);
    if !folder.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(folder).map_err(|e| e.to_string())
}

// ----- parameters ------------------------------------------------------------------------------

fn value_text(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn check_value(p: &Param, value: &str) -> Result<(), String> {
    let n = &p.name;
    if value.contains('\0') {
        return Err(format!("\"{n}\" contains a null character"));
    }
    match p.kind {
        ParamType::Path => {
            if !value.starts_with('/') || value.contains(['\n', '\r']) || value.len() > 4096 {
                return Err(format!("\"{n}\" must be a path on the host: it starts with / and is one line"));
            }
        }
        ParamType::Integer => {
            let v: i64 = value.parse().map_err(|_| format!("\"{n}\" must be a whole number"))?;
            if p.min.is_some_and(|min| v < min) || p.max.is_some_and(|max| v > max) {
                let range = match (p.min, p.max) {
                    (Some(a), Some(b)) => format!("between {a} and {b}"),
                    (Some(a), None) => format!("{a} or more"),
                    (None, Some(b)) => format!("{b} or less"),
                    (None, None) => String::new(),
                };
                return Err(format!("\"{n}\" must be {range}"));
            }
        }
        ParamType::Choice => {
            if !p.choices.iter().any(|c| c == value) {
                return Err(format!("\"{n}\" must be one of: {}", p.choices.join(", ")));
            }
        }
        ParamType::Text => {
            if value.chars().count() > 200 {
                return Err(format!("\"{n}\" may have 200 characters at most"));
            }
        }
    }
    Ok(())
}

/// The values of one run, in the order the action declares them: what was given,
/// checked, and the defaults for the rest. Unknown names and wrong values are refused.
pub fn resolve_params(action: &Action, given: &BTreeMap<String, serde_json::Value>) -> Result<Vec<(Param, String)>, String> {
    if let Some(unknown) = given.keys().find(|k| !action.params.iter().any(|p| p.name == **k)) {
        return Err(format!("there is no parameter \"{unknown}\""));
    }
    let mut out = Vec::new();
    for p in &action.params {
        let value = match given.get(&p.name).or(p.default.as_ref()) {
            Some(v) => value_text(v).ok_or_else(|| format!("\"{}\" must be a text or a number", p.name))?,
            None => return Err(format!("\"{}\" is missing", p.name)),
        };
        check_value(p, &value)?;
        out.push((p.clone(), value));
    }
    Ok(out)
}

// ----- permissions -----------------------------------------------------------------------------

/// What the person allowed, on this computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Grants {
    #[serde(default)]
    pub plugins: BTreeMap<String, Approval>,
}

/// A plugin the person set up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    /// The checksum of the plugin as the person saw it.
    pub hash: String,
    /// The scripts as the person saw them, to show what changed later.
    #[serde(default)]
    pub scripts: BTreeMap<String, String>,
    /// What holds for one host, by host id.
    #[serde(default)]
    pub hosts: BTreeMap<String, HostRule>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostRule {
    /// Runs without asking.
    #[serde(default)]
    pub always: bool,
    /// May run although the host is "read only" for agents.
    #[serde(default)]
    pub read_only_ok: bool,
}

impl Grants {
    /// The person saw this version of the plugin and allows it to be used. What was allowed
    /// for an older version ("always", the exception for a read-only host) does not carry over.
    pub fn set_up(&mut self, plugin: &Plugin) {
        let a = self.plugins.entry(plugin.manifest.id.clone()).or_default();
        if a.hash != plugin.hash {
            a.hosts.clear();
        }
        a.hash = plugin.hash.clone();
        a.scripts = plugin.scripts.clone();
    }

    /// Like [`Grants::set_up`], for a new version the person allows together with what they had
    /// allowed per host for the version before.
    pub fn set_up_keeping(&mut self, plugin: &Plugin) {
        let a = self.plugins.entry(plugin.manifest.id.clone()).or_default();
        a.hash = plugin.hash.clone();
        a.scripts = plugin.scripts.clone();
    }

    pub fn set_always(&mut self, plugin: &Plugin, host_id: &str, always: bool) {
        self.plugins.entry(plugin.manifest.id.clone()).or_default().hosts.entry(host_id.to_string()).or_default().always = always;
    }

    pub fn set_read_only_ok(&mut self, plugin: &Plugin, host_id: &str, ok: bool) {
        self.plugins.entry(plugin.manifest.id.clone()).or_default().hosts.entry(host_id.to_string()).or_default().read_only_ok = ok;
    }
}

const GRANTS_AAD: &[u8] = b"shellport-plugin-grants";

fn grants_file() -> PathBuf {
    crate::paths::data_dir().join("plugin-grants")
}

/// What the person allowed. The file is sealed with the vault's key, so a program that can write
/// files cannot give itself a permission; a file that does not open counts as "nothing allowed".
pub fn load_grants(key: Option<[u8; crate::crypto::KEY_LEN]>) -> Grants {
    load_grants_from(&grants_file(), key)
}

pub fn save_grants(key: Option<[u8; crate::crypto::KEY_LEN]>, grants: &Grants) -> Result<(), String> {
    save_grants_to(&grants_file(), key, grants)
}

fn load_grants_from(path: &Path, key: Option<[u8; crate::crypto::KEY_LEN]>) -> Grants {
    let Some(key) = key else { return Grants::default() };
    let Ok(text) = std::fs::read_to_string(path) else { return Grants::default() };
    let Ok(plain) = crate::crypto::open(&key, text.trim(), GRANTS_AAD) else { return Grants::default() };
    serde_json::from_slice(&plain).unwrap_or_default()
}

fn save_grants_to(path: &Path, key: Option<[u8; crate::crypto::KEY_LEN]>, grants: &Grants) -> Result<(), String> {
    let key = key.ok_or("the vault is not open")?;
    let plain = serde_json::to_vec(grants).map_err(|e| e.to_string())?;
    let sealed = crate::crypto::seal(&key, &plain, GRANTS_AAD).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// What happens to a request to run a plugin on a host.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Allowed always, and nothing changed since.
    Run,
    /// The person is asked. `changed`: the plugin is not the one they allowed.
    Ask { changed: bool },
    /// The person never set this plugin up.
    NotSetUp,
    /// The host is "read only" for agents and the person made no exception for this plugin.
    ReadOnlyHost,
}

pub fn verdict(grants: &Grants, plugin: &Plugin, host_id: &str, level: AgentLevel) -> Verdict {
    let Some(a) = grants.plugins.get(&plugin.manifest.id).filter(|a| !a.hash.is_empty()) else { return Verdict::NotSetUp };
    let rule = a.hosts.get(host_id).copied().unwrap_or_default();
    // whatever the plugin says about itself: on such a host only an explicit exception counts,
    // and only for the version it was made for
    if level == AgentLevel::ReadOnly && !(rule.read_only_ok && a.hash == plugin.hash) {
        return Verdict::ReadOnlyHost;
    }
    if a.hash != plugin.hash {
        return Verdict::Ask { changed: true };
    }
    if rule.always {
        Verdict::Run
    } else {
        Verdict::Ask { changed: false }
    }
}

/// What changed between two versions of a script, line by line: `- ` gone, `+ ` new, `  ` the same.
pub fn diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().take(2000).collect(), new.lines().take(2000).collect());
    let mut len = vec![vec![0u16; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i][j] = if a[i] == b[j] { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push_str("  ");
            out.push_str(a[i]);
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || len[i][j + 1] >= len[i + 1][j]) {
            out.push_str("+ ");
            out.push_str(b[j]);
            j += 1;
        } else {
            out.push_str("- ");
            out.push_str(a[i]);
            i += 1;
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn folder(name: &str, manifest: serde_json::Value, script: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shellport-plugin-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        std::fs::write(dir.join("scan.sh"), script).unwrap();
        dir
    }

    fn wiz() -> serde_json::Value {
        json!({
            "id": "wiz", "name": "Speicherplatz", "version": "1.0.0",
            "actions": [{
                "id": "scan", "title": "Speicherplatz anzeigen", "script": "scan.sh",
                "sudo": true, "read_only": true, "timeout_seconds": 900, "max_output_mb": 64,
                "params": [
                    {"name": "path", "type": "path", "default": "/"},
                    {"name": "depth", "type": "integer", "default": 2, "min": 1, "max": 6, "local": true}
                ]
            }]
        })
    }

    #[test]
    fn the_plugin_from_the_spec_loads() {
        let p = load(&folder("spec", wiz(), "find \"$1\"")).unwrap();
        let a = p.action("scan").unwrap();
        assert!(a.sudo && a.read_only && a.timeout_seconds == 900 && a.params.len() == 2);
        assert_eq!(p.hash.len(), 64);
    }

    #[test]
    fn a_broken_plugin_says_what_is_wrong() {
        let mut m = wiz();
        m["actions"][0]["script"] = json!("../../etc/passwd");
        assert!(load(&folder("escape", m, "x")).unwrap_err().contains("file in the plugin's folder"));
        let mut m = wiz();
        m["actions"][0]["handler"] = json!(["wiz.exe"]);
        assert!(load(&folder("relative", m, "x")).unwrap_err().contains("full path"));
        let mut m = wiz();
        m["actions"][0]["params"][1]["default"] = json!(99);
        assert!(load(&folder("default", m, "x")).unwrap_err().contains("between 1 and 6"));
        let mut m = wiz();
        m["id"] = json!("Wiz Tool");
        assert!(load(&folder("id", m, "x")).unwrap_err().contains("may only have"));
    }

    #[test]
    fn parameters_are_checked_before_anything_connects() {
        let p = load(&folder("params", wiz(), "x")).unwrap();
        let a = p.action("scan").unwrap();
        let given = |v: serde_json::Value| serde_json::from_value::<BTreeMap<String, serde_json::Value>>(v).unwrap();
        let ok = resolve_params(a, &given(json!({}))).unwrap();
        assert_eq!(ok.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["/", "2"]);
        let ok = resolve_params(a, &given(json!({"path": "/volume1", "depth": "4"}))).unwrap();
        assert_eq!(ok[0].1, "/volume1");
        for (args, why) in [
            (json!({"path": "relative"}), "starts with /"),
            (json!({"path": "/a\n/b"}), "one line"),
            (json!({"depth": 7}), "between 1 and 6"),
            (json!({"depth": "two"}), "whole number"),
            (json!({"rm": "-rf"}), "no parameter"),
            (json!({"path": true}), "a text or a number"),
        ] {
            let e = resolve_params(a, &given(args.clone())).unwrap_err();
            assert!(e.contains(why), "{args}: {e}");
        }
    }

    #[test]
    fn the_checksum_follows_the_manifest_the_script_and_the_program() {
        let program = std::env::temp_dir().join(format!("shellport-plugin-test-{}-handler.bin", std::process::id()));
        std::fs::write(&program, b"version 1").unwrap();
        let mut m = wiz();
        m["actions"][0]["handler"] = json!([program.to_string_lossy(), "--shellport"]);
        let dir = folder("hash", m.clone(), "find \"$1\"");
        let first = load(&dir).unwrap().hash;
        assert_eq!(load(&dir).unwrap().hash, first, "nothing changed");

        std::fs::write(dir.join("scan.sh"), "find \"$1\" -delete").unwrap();
        let script = load(&dir).unwrap().hash;
        assert_ne!(script, first, "the script");

        std::fs::write(&program, b"version 2").unwrap();
        let prog = load(&dir).unwrap().hash;
        assert_ne!(prog, script, "the program on the PC");

        // a file the program is started with counts like the program
        m["actions"][0]["handler"] = json!([program.to_string_lossy(), "read.py"]);
        std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
        std::fs::write(dir.join("read.py"), "print(1)").unwrap();
        let with_file = load(&dir).unwrap().hash;
        std::fs::write(dir.join("read.py"), "print(2)").unwrap();
        let prog = load(&dir).unwrap().hash;
        assert_ne!(prog, with_file, "the file it is started with");

        m["actions"][0]["sudo"] = json!(false);
        std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
        assert_ne!(load(&dir).unwrap().hash, prog, "the manifest");
        let _ = std::fs::remove_file(program);
    }

    #[test]
    fn who_may_run_what() {
        let dir = folder("verdict", wiz(), "find \"$1\"");
        let p = load(&dir).unwrap();
        let mut g = Grants::default();
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::Normal), Verdict::NotSetUp);
        g.set_up(&p);
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::Normal), Verdict::Ask { changed: false }, "asking is the default");
        g.set_always(&p, "nas", true);
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::Normal), Verdict::Run);
        assert_eq!(verdict(&g, &p, "frontend", AgentLevel::Normal), Verdict::Ask { changed: false }, "only for that host");
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::Full), Verdict::Run);
        assert_eq!(verdict(&g, &p, "frontend", AgentLevel::Full), Verdict::Ask { changed: false }, "a host where commands need no asking still asks for a plugin");

        // a read-only host refuses, "always" or not, until the exception is made
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::ReadOnly), Verdict::ReadOnlyHost);
        g.set_read_only_ok(&p, "nas", true);
        assert_eq!(verdict(&g, &p, "nas", AgentLevel::ReadOnly), Verdict::Run);

        // a changed script is asked about again
        std::fs::write(dir.join("scan.sh"), "find \"$1\" -ls").unwrap();
        let changed = load(&dir).unwrap();
        assert_eq!(verdict(&g, &changed, "nas", AgentLevel::Normal), Verdict::Ask { changed: true });
        assert_eq!(verdict(&g, &changed, "nas", AgentLevel::ReadOnly), Verdict::ReadOnlyHost, "the exception was for the old version");
        // setting the new version up does not bring the old "always" or the old exception back
        g.set_up(&changed);
        assert_eq!(verdict(&g, &changed, "nas", AgentLevel::Normal), Verdict::Ask { changed: false });
        assert_eq!(verdict(&g, &changed, "nas", AgentLevel::ReadOnly), Verdict::ReadOnlyHost);
        // unless the person keeps them while allowing the new version
        g.set_always(&changed, "nas", true);
        std::fs::write(dir.join("scan.sh"), "find \"$1\" -print").unwrap();
        let next = load(&dir).unwrap();
        g.set_up_keeping(&next);
        assert_eq!(verdict(&g, &next, "nas", AgentLevel::Normal), Verdict::Run);
        assert_eq!(verdict(&g, &next, "frontend", AgentLevel::Normal), Verdict::Ask { changed: false });
    }

    #[test]
    fn permissions_cannot_be_forged_in_the_file() {
        let path = std::env::temp_dir().join(format!("shellport-plugin-test-{}-grants", std::process::id()));
        let key = crate::crypto::random_key();
        let mut g = Grants::default();
        g.plugins.insert("wiz".into(), Approval { hash: "abc".into(), ..Default::default() });
        save_grants_to(&path, Some(key), &g).unwrap();
        assert_eq!(load_grants_from(&path, Some(key)), g);
        assert_eq!(load_grants_from(&path, Some(crate::crypto::random_key())), Grants::default(), "another key");
        assert_eq!(load_grants_from(&path, None), Grants::default(), "no open vault");
        std::fs::write(&path, serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(load_grants_from(&path, Some(key)), Grants::default(), "written by hand");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_diff_shows_what_changed() {
        let d = diff("a\nb\nc", "a\nB\nc\nd");
        assert_eq!(d, "  a\n+ B\n- b\n  c\n+ d\n");
    }
}
