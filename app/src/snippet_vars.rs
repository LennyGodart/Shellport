//! Placeholders in snippets: `{{name}}` (or `{{name:default}}`) in a snippet's script is
//! asked for before it runs, so one snippet serves many cases ("restart {{service:nginx}}").

use crate::app::{Dialog, ShellportApp};

/// A placeholder name: letters, digits, `_`, `-` and `.` only (so shell code with braces is left alone).
fn valid_name(name: &str) -> bool {
    // it starts with a letter or an underscore, so Docker's own "{{.Names}}" is not taken for one
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The placeholders of a script, in order of appearance, once each: (name, default).
pub fn placeholders(script: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = script;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let inner = &after[..end];
        // a placeholder is short and on one line; anything else is shell code that happens to hold "{{"
        if !inner.is_empty() && inner.len() <= 60 && !inner.contains('\n') && !inner.contains('{') {
            let (name, default) = match inner.split_once(':') {
                Some((n, d)) => (n.trim(), d.trim()),
                None => (inner.trim(), ""),
            };
            if valid_name(name) && !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_string(), default.to_string()));
            }
        }
        rest = &after[end + 2..];
    }
    out
}

/// The script with every placeholder replaced by its value (the default when the value is empty).
pub fn fill(script: &str, values: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut rest = script;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let (name, default) = match inner.split_once(':') {
            Some((n, d)) => (n.trim(), d.trim()),
            None => (inner.trim(), ""),
        };
        let known = valid_name(name) && inner.len() <= 60 && !inner.contains('\n') && !inner.contains('{') && values.iter().any(|(n, _)| n == name);
        if known {
            let v = values.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str()).unwrap_or("");
            // one line: a value can never start another command by itself
            let v = if v.trim().is_empty() { default } else { v };
            out.push_str(&v.replace(['\r', '\n'], " "));
        } else {
            out.push_str(&rest[start..start + 2 + end + 2]);
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// A few snippets worth having on every host: (name, script).
pub const STARTER_SNIPPETS: &[(&str, &str)] = &[
    ("System update (safe in tmux)", "tmux new-session -A -s update 'sudo apt update && sudo apt upgrade -y; echo; echo Done. Press Enter.; read'"),
    ("Disk space", "df -h -x tmpfs -x devtmpfs"),
    ("Biggest folders here", "du -h --max-depth=1 . 2>/dev/null | sort -h | tail -15"),
    ("Memory and load", "free -h && uptime"),
    ("Restart a service", "sudo systemctl restart {{service:nginx}} && systemctl status {{service:nginx}} --no-pager"),
    ("Follow a service log", "journalctl -u {{service:nginx}} -f -n 50"),
    ("Docker: running containers", "docker ps --format 'table {{.Names}}	{{.Image}}	{{.Status}}'"),
    ("Docker: restart a container", "docker restart {{container}}"),
    ("Who is logged in", "w"),
    ("Open ports", "sudo ss -tulpn"),
];

impl ShellportApp {
    /// Adds the starter snippets that are not there yet (by name).
    pub fn add_starter_snippets(&mut self) {
        let existing: Vec<String> = self.vault.snippets().into_iter().map(|(_, s)| s.label).collect();
        let mut added = 0;
        for (name, script) in STARTER_SNIPPETS {
            if existing.iter().any(|e| e == name) {
                continue;
            }
            self.vault.put(None, crate::model::ItemData::Snippet(crate::model::Snippet { label: name.to_string(), script: script.to_string(), ..Default::default() }));
            added += 1;
        }
        self.toast(&if added == 0 { "The starter snippets are all there already.".to_string() } else { format!("{added} snippets added.") });
    }

    /// Sends a snippet to a terminal; with `{{placeholders}}` they are asked for first.
    pub fn send_snippet(&mut self, tab: u64, script: String, run: bool) {
        let vars = placeholders(&script);
        if vars.is_empty() {
            self.send_snippet_text(tab, &script, run);
        } else {
            self.dialog = Some(Dialog::SnippetVars { tab: Some(tab), hosts: Vec::new(), script, run, values: vars });
        }
    }

    /// Types the text into the terminal; `run` presses Enter at the end.
    pub fn send_snippet_text(&mut self, tab: u64, text: &str, run: bool) {
        let mut text = text.replace("\r\n", "\n").replace('\n', "\r");
        if run && !text.ends_with('\r') {
            text.push('\r');
        }
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
            t.handle.send(text);
            t.view.want_focus = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_found_once_each_with_their_defaults() {
        let p = placeholders("systemctl restart {{service:nginx}} && journalctl -u {{service}} -n {{lines:50}}");
        assert_eq!(p, vec![("service".to_string(), "nginx".to_string()), ("lines".to_string(), "50".to_string())]);
        assert!(placeholders("echo hello").is_empty());
        // shell code that merely contains braces is not a placeholder
        assert!(placeholders("awk '{{print $1}}' file").is_empty());
        assert!(placeholders("echo {{a b}}").is_empty(), "names have no spaces");
        assert!(placeholders("echo {{ unterminated").is_empty());
    }

    #[test]
    fn the_starter_snippets_are_sound() {
        let mut names = std::collections::HashSet::new();
        for (name, script) in STARTER_SNIPPETS {
            assert!(names.insert(*name), "no name twice: {name}");
            assert!(!script.trim().is_empty());
            // every placeholder in them is a real one with a name the dialog can show
            for (n, _) in placeholders(script) {
                assert!(!n.is_empty(), "{name}");
            }
        }
        // the Docker table format is shell text with braces, not a placeholder
        let docker = STARTER_SNIPPETS.iter().find(|(n, _)| n.starts_with("Docker: running")).unwrap().1;
        assert!(placeholders(docker).is_empty(), "{:?}", placeholders(docker));
        assert!(placeholders("echo {{1}} {{-x}}").is_empty(), "a name starts with a letter");
    }

    #[test]
    fn filling_uses_the_value_or_the_default_and_stays_on_one_line() {
        let script = "docker restart {{name}} && sleep {{secs:5}}";
        let v = vec![("name".to_string(), "web".to_string()), ("secs".to_string(), "".to_string())];
        assert_eq!(fill(script, &v), "docker restart web && sleep 5");
        // a value with a line break cannot start a second command
        let v = vec![("name".to_string(), "web\nrm -rf x".to_string()), ("secs".to_string(), "1".to_string())];
        assert_eq!(fill(script, &v), "docker restart web rm -rf x && sleep 1");
        // unknown placeholders are left as they are
        assert_eq!(fill("echo {{other}}", &[]), "echo {{other}}");
        // text without placeholders is unchanged
        assert_eq!(fill("ls -la", &v), "ls -la");
    }
}
