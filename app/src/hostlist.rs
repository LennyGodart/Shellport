//! Moving host lists between Shellport and other programs.
//!
//! Import: PuTTY (a `.reg` export, or the registry of this PC), MobaXterm (`.mxtsessions`
//! or `MobaXterm.ini`) and a plain CSV list. Export: an OpenSSH config, a CSV list and a
//! PuTTY `.reg` file. Only names, addresses, ports, users, groups and jump hosts move:
//! passwords and keys stay where they are (neither PuTTY nor MobaXterm hand them over, and
//! an export file should never carry them).

use crate::app::{Dialog, ShellportApp};
use crate::model::*;

/// One host of such a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostRow {
    pub label: String,
    pub address: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub group: Option<String>,
    /// Labels of the jump hosts, first hop first (for the exports that know them).
    pub jumps: Vec<String>,
}

/// File text from bytes: UTF-16 (as Windows' own registry exports are) or UTF-8, BOMs removed.
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    let text = String::from_utf8_lossy(bytes).to_string();
    text.trim_start_matches('\u{feff}').to_string()
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---- PuTTY -----------------------------------------------------------------

/// Sessions from a PuTTY registry export (`.reg`). Only SSH sessions come along.
pub fn parse_putty_reg(text: &str) -> Vec<HostRow> {
    let mut out = Vec::new();
    let mut current: Option<(String, HostRow, bool)> = None;
    let finish = |cur: Option<(String, HostRow, bool)>, out: &mut Vec<HostRow>| {
        if let Some((name, mut row, ssh)) = cur {
            if ssh && !row.address.is_empty() {
                row.label = name;
                out.push(row);
            }
        }
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            finish(current.take(), &mut out);
            let key = &line[1..line.len() - 1];
            if let Some((_, name)) = key.rsplit_once("\\Sessions\\") {
                current = Some((url_decode(name), HostRow::default(), true));
            }
            continue;
        }
        let Some((_, row, ssh)) = current.as_mut() else { continue };
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim().trim_matches('"');
        let v = v.trim();
        let string_value = || v.trim_matches('"').replace("\\\\", "\\");
        match k {
            "HostName" => row.address = string_value(),
            "UserName" => {
                let u = string_value();
                if !u.is_empty() {
                    row.user = Some(u);
                }
            }
            "PortNumber" => row.port = v.strip_prefix("dword:").and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0),
            "Protocol" => *ssh = string_value().eq_ignore_ascii_case("ssh"),
            _ => {}
        }
    }
    finish(current.take(), &mut out);
    out
}

/// Sessions from PuTTY's files on Linux (`~/.putty/sessions/<name>`): (file name, content).
// PuTTY on Linux keeps its sessions as files; on Windows they are in the registry
#[cfg(not(windows))]
pub fn parse_putty_files(files: &[(String, String)]) -> Vec<HostRow> {
    let mut out = Vec::new();
    for (name, content) in files {
        let mut row = HostRow { label: url_decode(name), ..Default::default() };
        let mut ssh = true;
        for line in content.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "HostName" => row.address = v.trim().to_string(),
                "UserName" if !v.trim().is_empty() => row.user = Some(v.trim().to_string()),
                "PortNumber" => row.port = v.trim().parse().ok().filter(|p: &u16| *p != 0),
                "Protocol" => ssh = v.trim().eq_ignore_ascii_case("ssh"),
                _ => {}
            }
        }
        if ssh && !row.address.is_empty() {
            out.push(row);
        }
    }
    out
}

// ---- MobaXterm ---------------------------------------------------------------

/// SSH sessions from a MobaXterm session export: lines like
/// `Name=#109#0%host%22%user%%-1%-1%...` below `SubRep=Folder\\Sub` (109 = SSH).
pub fn parse_mobaxterm(text: &str) -> Vec<HostRow> {
    let mut out = Vec::new();
    let mut folder = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            folder.clear();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("SubRep") {
            folder = v.replace('\\', " / ");
            continue;
        }
        if k.eq_ignore_ascii_case("ImgNum") || !v.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = v.split('#').collect();
        if parts.len() < 3 || parts[1] != "109" {
            continue;
        }
        let f: Vec<&str> = parts[2].split('%').collect();
        let host = f.get(1).copied().unwrap_or("").trim();
        if host.is_empty() {
            continue;
        }
        out.push(HostRow {
            label: k.to_string(),
            address: host.to_string(),
            port: f.get(2).and_then(|p| p.trim().parse::<u16>().ok()).filter(|p| *p != 0),
            user: f.get(3).map(|u| u.trim().to_string()).filter(|u| !u.is_empty() && u != "<default>"),
            group: (!folder.is_empty()).then(|| folder.clone()),
            jumps: Vec::new(),
        });
    }
    out
}

// ---- CSV -----------------------------------------------------------------------

fn split_csv_line(line: &str, delim: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == delim && !quoted => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

/// A list with a header row: label (or name), address (or host), port, user, group.
pub fn parse_csv(text: &str) -> Result<Vec<HostRow>, String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header_line = lines.next().ok_or("The file is empty.")?;
    let delim = [',', ';', '\t'].into_iter().max_by_key(|d| header_line.matches(*d).count()).unwrap_or(',');
    let header: Vec<String> = split_csv_line(header_line, delim).into_iter().map(|h| h.to_lowercase()).collect();
    let find = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let address = find(&["address", "host", "hostname", "ip", "server", "host name"]).ok_or("There is no column for the address (called address, host, hostname or ip).")?;
    let label = find(&["label", "name", "alias", "title"]);
    let port = find(&["port"]);
    let user = find(&["user", "username", "login"]);
    let group = find(&["group", "folder"]);
    let mut out = Vec::new();
    for line in lines {
        let cells = split_csv_line(line, delim);
        let get = |i: Option<usize>| i.and_then(|i| cells.get(i)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let Some(addr) = get(Some(address)) else { continue };
        out.push(HostRow { label: get(label).unwrap_or_else(|| addr.clone()), address: addr, port: get(port).and_then(|p| p.parse().ok()), user: get(user), group: get(group), jumps: Vec::new() });
    }
    Ok(out)
}

/// Tells which program a file comes from and reads it: (the program's name, its hosts).
pub fn detect_and_parse(file_name: &str, bytes: &[u8]) -> Result<(&'static str, Vec<HostRow>), String> {
    let text = decode_text(bytes);
    let lower = file_name.to_lowercase();
    if lower.ends_with(".reg") || text.contains("Windows Registry Editor") {
        return Ok(("PuTTY", parse_putty_reg(&text)));
    }
    if lower.ends_with(".mxtsessions") || text.contains("[Bookmarks") {
        return Ok(("MobaXterm", parse_mobaxterm(&text)));
    }
    if lower.ends_with(".csv") || lower.ends_with(".txt") || text.lines().next().is_some_and(|l| l.contains(',') || l.contains(';') || l.contains('\t')) {
        return Ok(("a CSV list", parse_csv(&text)?));
    }
    Err("This file is not a PuTTY export (.reg), a MobaXterm session file (.mxtsessions) or a CSV list.".into())
}

// ---- exports -------------------------------------------------------------------

fn alias_of(label: &str) -> String {
    let a: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let a = a.trim_matches('-').to_string();
    if a.is_empty() {
        "host".to_string()
    } else {
        a
    }
}

/// The aliases of the rows, each unique (a second "web" becomes "web-2").
fn unique_aliases(rows: &[HostRow]) -> Vec<String> {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    rows.iter()
        .map(|r| {
            let base = alias_of(&r.label);
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            if *n == 1 {
                base
            } else {
                format!("{base}-{n}")
            }
        })
        .collect()
}

/// An OpenSSH config (`~/.ssh/config`), which OpenSSH, Termux, ConnectBot and most other
/// SSH programs read.
pub fn export_ssh_config(rows: &[HostRow]) -> String {
    let aliases = unique_aliases(rows);
    let alias_for_label = |label: &str| rows.iter().position(|r| r.label == label).map(|i| aliases[i].clone());
    let mut out = String::from("# Exported from Shellport. Passwords and keys are not part of it.\n");
    for (r, alias) in rows.iter().zip(&aliases) {
        out.push_str(&format!("\nHost {alias}\n    HostName {}\n", r.address));
        if let Some(u) = &r.user {
            out.push_str(&format!("    User {u}\n"));
        }
        if let Some(p) = r.port {
            out.push_str(&format!("    Port {p}\n"));
        }
        let jumps: Vec<String> = r.jumps.iter().filter_map(|j| alias_for_label(j)).collect();
        if !jumps.is_empty() {
            out.push_str(&format!("    ProxyJump {}\n", jumps.join(",")));
        }
    }
    out
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// A CSV list: label, address, port, user, group.
pub fn export_csv(rows: &[HostRow]) -> String {
    let mut out = String::from("label,address,port,user,group\n");
    for r in rows {
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            csv_cell(&r.label),
            csv_cell(&r.address),
            r.port.map(|p| p.to_string()).unwrap_or_default(),
            csv_cell(r.user.as_deref().unwrap_or("")),
            csv_cell(r.group.as_deref().unwrap_or(""))
        ));
    }
    out
}

/// A PuTTY registry file (`.reg`, UTF-16 with a byte-order mark as regedit writes it).
pub fn export_putty_reg(rows: &[HostRow]) -> Vec<u8> {
    let mut text = String::from("Windows Registry Editor Version 5.00\r\n");
    for r in rows {
        text.push_str(&format!("\r\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\{}]\r\n", url_encode(&r.label)));
        text.push_str(&format!("\"HostName\"=\"{}\"\r\n\"Protocol\"=\"ssh\"\r\n\"PortNumber\"=dword:{:08x}\r\n", r.address.replace('\\', "\\\\"), r.port.unwrap_or(22)));
        if let Some(u) = &r.user {
            text.push_str(&format!("\"UserName\"=\"{}\"\r\n", u.replace('\\', "\\\\")));
        }
    }
    let mut bytes = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes
}

// ---- in the app -----------------------------------------------------------------

impl ShellportApp {
    /// The hosts as rows for an export.
    fn host_rows(&self) -> Vec<HostRow> {
        let mut hosts = self.vault.hosts();
        hosts.sort_by(|a, b| a.1.display_label().to_lowercase().cmp(&b.1.display_label().to_lowercase()));
        hosts
            .into_iter()
            .map(|(_, h)| {
                let cfg = self.vault.effective_ssh(&h);
                let user = cfg.username.clone().or_else(|| cfg.identity_id.as_deref().and_then(|i| self.vault.identity(i)).map(|i| i.username.clone())).filter(|u| !u.is_empty());
                let group = self.vault.group_chain(h.group_id.as_deref()).into_iter().rev().map(|(_, g)| g.label).collect::<Vec<_>>().join(" / ");
                HostRow {
                    label: h.display_label().to_string(),
                    address: h.address.clone(),
                    port: cfg.port.filter(|p| *p != DEFAULT_SSH_PORT),
                    user,
                    group: (!group.is_empty()).then_some(group),
                    jumps: cfg.jump_hosts.iter().filter_map(|j| self.vault.host(j)).map(|j| j.display_label().to_string()).collect(),
                }
            })
            .collect()
    }

    /// Asks where to save, then writes the hosts in the chosen format: "ssh", "csv" or "putty".
    pub fn export_hosts(&mut self, kind: &str) {
        let rows = self.host_rows();
        if rows.is_empty() {
            self.dialog = Some(Dialog::Message { title: "Nothing to export".into(), text: "There are no hosts yet.".into() });
            return;
        }
        let (name, ext, bytes): (&str, &str, Vec<u8>) = match kind {
            "csv" => ("shellport-hosts.csv", "csv", export_csv(&rows).into_bytes()),
            "putty" => ("shellport-hosts.reg", "reg", export_putty_reg(&rows)),
            _ => ("shellport-ssh-config", "", export_ssh_config(&rows).into_bytes()),
        };
        let mut dlg = rfd::FileDialog::new().set_title("Export hosts").set_file_name(name);
        if !ext.is_empty() {
            dlg = dlg.add_filter(ext, &[ext]);
        }
        let Some(path) = dlg.save_file() else { return };
        match crate::paths::write_atomic(&path, &bytes) {
            Ok(()) => self.dialog = Some(Dialog::Message { title: "Hosts exported".into(), text: format!("{} host(s) were written to {}.\n\nPasswords and keys are not part of the file.", rows.len(), path.display()) }),
            Err(e) => self.toast_err(&format!("The file could not be written: {e}")),
        }
    }

    /// Asks for a file from another program and imports its hosts.
    pub fn import_hostlist_file(&mut self) {
        let Some(path) = rfd::FileDialog::new().set_title("Import hosts").add_filter("PuTTY, MobaXterm or CSV", &["reg", "mxtsessions", "ini", "csv", "txt"]).pick_file() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| detect_and_parse(&name, &b)) {
            Ok((source, rows)) => self.apply_import(rows, source),
            Err(e) => self.dialog = Some(Dialog::Message { title: "Nothing imported".into(), text: e }),
        }
    }

    /// PuTTY's sessions of this PC (the registry on Windows, `~/.putty/sessions` elsewhere).
    pub fn import_putty_here(&mut self) {
        #[cfg(windows)]
        let rows: Result<Vec<HostRow>, String> = {
            use std::os::windows::process::CommandExt;
            let tmp = std::env::temp_dir().join(format!("shellport-putty-{}.reg", std::process::id()));
            let status = std::process::Command::new("reg")
                .args(["export", "HKCU\\Software\\SimonTatham\\PuTTY\\Sessions"])
                .arg(&tmp)
                .arg("/y")
                .creation_flags(0x0800_0000)
                .output();
            match status {
                Ok(o) if o.status.success() => {
                    let rows = std::fs::read(&tmp).map(|b| parse_putty_reg(&decode_text(&b))).map_err(|e| e.to_string());
                    let _ = std::fs::remove_file(&tmp);
                    rows
                }
                _ => Err("PuTTY has no saved sessions on this PC.".to_string()),
            }
        };
        #[cfg(not(windows))]
        let rows: Result<Vec<HostRow>, String> = {
            let dir = dirs::home_dir().map(|h| h.join(".putty").join("sessions"));
            match dir.and_then(|d| std::fs::read_dir(d).ok()) {
                Some(rd) => {
                    let files: Vec<(String, String)> = rd.flatten().filter_map(|e| Some((e.file_name().to_string_lossy().to_string(), std::fs::read_to_string(e.path()).ok()?))).collect();
                    Ok(parse_putty_files(&files))
                }
                None => Err("PuTTY has no saved sessions on this PC.".to_string()),
            }
        };
        match rows {
            Ok(rows) => self.apply_import(rows, "PuTTY"),
            Err(e) => self.dialog = Some(Dialog::Message { title: "Nothing imported".into(), text: e }),
        }
    }

    /// Adds the hosts that are not there yet (same name, or same address, port and user).
    pub fn apply_import(&mut self, rows: Vec<HostRow>, source: &str) {
        let existing = self.vault.hosts();
        let mut added = 0;
        let mut skipped = 0;
        for r in rows {
            let port = r.port.filter(|p| *p != DEFAULT_SSH_PORT);
            let duplicate = existing.iter().any(|(_, h)| h.label == r.label || (h.address == r.address && h.ssh.port == port && h.ssh.username == r.user));
            if duplicate || self.vault.hosts().iter().any(|(_, h)| h.label == r.label) {
                skipped += 1;
                continue;
            }
            // a group of the same name is reused, otherwise made
            let group_id = r.group.as_ref().map(|g| {
                match self.vault.groups().into_iter().find(|(_, x)| x.parent_id.is_none() && x.label == *g) {
                    Some((id, _)) => id,
                    None => self.vault.put(None, ItemData::Group(Group { label: g.clone(), ..Default::default() })),
                }
            });
            let mut h = Host { label: r.label.clone(), address: r.address.clone(), group_id, ..Default::default() };
            h.ssh.username = r.user.clone();
            h.ssh.port = port;
            self.vault.put(None, ItemData::Host(h));
            added += 1;
        }
        let text = format!("{added} host(s) came in from {source}{}.\n\nPasswords and keys are not part of such files: add them to the hosts or the keychain.", if skipped > 0 { format!(", {skipped} were already there") } else { String::new() });
        self.dialog = Some(Dialog::Message { title: "Hosts imported".into(), text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUTTY: &str = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions]\r\n\r\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Web%20server]\r\n\"HostName\"=\"web.example.net\"\r\n\"Protocol\"=\"ssh\"\r\n\"PortNumber\"=dword:000008ae\r\n\"UserName\"=\"deploy\"\r\n\r\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Old%20telnet]\r\n\"HostName\"=\"10.0.0.9\"\r\n\"Protocol\"=\"telnet\"\r\n\"PortNumber\"=dword:00000017\r\n\r\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Default%20Settings]\r\n\"HostName\"=\"\"\r\n";

    #[test]
    fn putty_sessions_are_read_ssh_only() {
        let rows = parse_putty_reg(PUTTY);
        assert_eq!(rows.len(), 1, "the telnet session and the empty default are left out: {rows:?}");
        assert_eq!(rows[0], HostRow { label: "Web server".into(), address: "web.example.net".into(), port: Some(2222), user: Some("deploy".into()), group: None, jumps: vec![] });
    }

    #[test]
    fn mobaxterm_sessions_are_read_with_their_folders() {
        let text = "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n\r\n[Bookmarks_1]\r\nSubRep=Home\\Lab\r\nImgNum=41\r\nNAS=#109#0%192.0.2.10%22%admin%%-1%-1%%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaXterm\r\nRDP box=#91#4%10.0.0.3%3389%%\r\nPlain=#109#0%10.0.0.7%0%%%-1\r\n";
        let rows = parse_mobaxterm(text);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].label, "NAS");
        assert_eq!(rows[0].address, "192.0.2.10");
        assert_eq!(rows[0].port, Some(22));
        assert_eq!(rows[0].user.as_deref(), Some("admin"));
        assert_eq!(rows[0].group.as_deref(), Some("Home / Lab"));
        assert_eq!(rows[1].label, "Plain");
        assert_eq!(rows[1].port, None, "port 0 means the default");
    }

    #[test]
    fn csv_lists_are_read_whatever_the_separator() {
        let rows = parse_csv("Name;Host;Port;User;Group\nWeb;10.0.0.1;2222;deploy;Production\n\"Mail, relay\";mail.example.net;;;\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].port, Some(2222));
        assert_eq!(rows[0].group.as_deref(), Some("Production"));
        assert_eq!(rows[1].label, "Mail, relay");
        assert_eq!(rows[1].user, None);
        assert!(parse_csv("a,b\n1,2\n").is_err(), "no address column");
    }

    fn sample() -> Vec<HostRow> {
        vec![
            HostRow { label: "Bastion".into(), address: "203.0.113.10".into(), port: None, user: Some("ops".into()), group: Some("Production".into()), jumps: vec![] },
            HostRow { label: "App node 1".into(), address: "10.0.0.5".into(), port: Some(2222), user: Some("deploy".into()), group: Some("Production".into()), jumps: vec!["Bastion".into()] },
            HostRow { label: "App node 1".into(), address: "10.0.0.6".into(), port: None, user: None, group: None, jumps: vec![] },
        ]
    }

    #[test]
    fn the_ssh_config_export_reads_back_with_openssh_rules() {
        let text = export_ssh_config(&sample());
        let entries = crate::import::parse_ssh_config(&text);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].alias, "Bastion");
        assert_eq!(entries[1].alias, "App-node-1");
        assert_eq!(entries[2].alias, "App-node-1-2", "a second name gets a number");
        assert_eq!(entries[1].hostname.as_deref(), Some("10.0.0.5"));
        assert_eq!(entries[1].port, Some(2222));
        assert_eq!(entries[1].proxy_jump, Some(vec!["Bastion".to_string()]));
        assert!(!text.lines().skip(1).any(|l| l.to_lowercase().contains("pass") || l.contains("IdentityFile")), "no secrets in the body");
    }

    #[test]
    fn the_csv_export_reads_back_the_same() {
        let rows = sample();
        let back = parse_csv(&export_csv(&rows)).unwrap();
        assert_eq!(back.len(), 3);
        for (a, b) in rows.iter().zip(&back) {
            assert_eq!((&a.label, &a.address, a.port, &a.user, &a.group), (&b.label, &b.address, b.port, &b.user, &b.group));
        }
    }

    #[test]
    fn the_putty_export_reads_back_the_same() {
        let rows = vec![sample()[0].clone(), sample()[1].clone()];
        let bytes = export_putty_reg(&rows);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE], "UTF-16 with a byte-order mark, as regedit writes");
        let back = parse_putty_reg(&decode_text(&bytes));
        assert_eq!(back.len(), 2);
        assert_eq!(back[1].label, "App node 1");
        assert_eq!(back[1].port, Some(2222));
        assert_eq!(back[0].port, Some(22), "PuTTY always has a port");
        assert_eq!(back[0].user.as_deref(), Some("ops"));
    }

    #[test]
    fn the_program_is_recognised_from_the_file() {
        assert_eq!(detect_and_parse("x.reg", PUTTY.as_bytes()).unwrap().0, "PuTTY");
        assert_eq!(detect_and_parse("Sessions.mxtsessions", b"[Bookmarks]\nSubRep=\n").unwrap().0, "MobaXterm");
        assert_eq!(detect_and_parse("hosts.csv", b"name,host\na,b\n").unwrap().0, "a CSV list");
        assert!(detect_and_parse("notes.docx", b"hello world").is_err());
        // UTF-16 text as regedit writes it
        let utf16 = export_putty_reg(&sample()[..1]);
        assert_eq!(detect_and_parse("any", &utf16).unwrap().1.len(), 1);
    }
}
