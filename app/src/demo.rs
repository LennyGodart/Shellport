//! Sample vault for the `--screenshot` check (never saved to disk).

use crate::history::{History, HistoryEntry};
use crate::model::*;
use crate::store::Vault;

/// Sample terminal output for screenshot checks: a prompt, coloured log
/// lines, a framed panel with bars and a braille graph (made-up content).
pub const TERMINAL_SAMPLE: &str = concat!(
    "\x1b[1;32mops@storage-01\x1b[0m:\x1b[1;34m~\x1b[0m$ journalctl -u backup --since today\r\n",
    "2026-11-12 10:30:49 \x1b[33mWARN\x1b[0m  [backup/1549] disk usage above 80 %, pruning old snapshots\r\n",
    "2026-11-12 10:30:50 \x1b[34mINFO\x1b[0m  [backup/1549] snapshot \x1b[35m2026-11-12T10:30\x1b[0m written (4.2 GiB)\r\n",
    "2026-11-12 10:30:51 \x1b[31mERROR\x1b[0m [backup/1549] mirror 10.0.0.7 unreachable, retrying in 60 s\r\n",
    "\x1b[1;32mops@storage-01\x1b[0m:\x1b[1;34m~\x1b[0m$ status\r\n",
    "\x1b[36m╭─ cpu ───────────────────────────────────╮╭─ mem ────────────────╮\x1b[0m\r\n",
    "\x1b[36m│\x1b[0m \x1b[32m⣀⣀⣠⣤⣴⣶⣾⣿⣷⣶⣦⣤⣀⣀⣀⣠⣤⣶⣿⣿⣿⣶⣤⣀⣀⣀⣀⣠⣴⣶⣦⣤⣀⣀⣀⣀⣀⣤⣶⣿\x1b[0m \x1b[36m││\x1b[0m used  \x1b[33m█████▌    \x1b[0m 55 % \x1b[36m│\x1b[0m\r\n",
    "\x1b[36m│\x1b[0m load 0.42 0.38 0.31        12 tasks    \x1b[36m││\x1b[0m swap  \x1b[32m▏         \x1b[0m  1 % \x1b[36m│\x1b[0m\r\n",
    "\x1b[36m╰─────────────────────────────────────────╯╰──────────────────────╯\x1b[0m\r\n",
    "\x1b[1;32mops@storage-01\x1b[0m:\x1b[1;34m~\x1b[0m$ ",
);

pub fn vault() -> Vault {
    let mut v = Vault::empty();
    let prod = v.put(None, ItemData::Group(Group { label: "Production".into(), ..Default::default() }));
    let staging = v.put(None, ItemData::Group(Group { label: "Staging".into(), ..Default::default() }));
    let key = v.put(
        None,
        ItemData::Key(SshKey {
            label: "Deploy key".into(),
            key_type: "ED25519".into(),
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleKeyOnlyForTheScreenshot shellport".into(),
            ..Default::default()
        }),
    );
    let host = |label: &str, addr: &str, user: &str, os: &str, group: Option<&Id>| Host {
        label: label.into(),
        address: addr.into(),
        group_id: group.cloned(),
        os: os.into(),
        ssh: SshConfig { username: Some(user.into()), ..Default::default() },
        ..Default::default()
    };
    // inside groups
    v.put(None, ItemData::Host(host("App node 1", "10.20.0.11", "deploy", "ubuntu", Some(&prod))));
    v.put(None, ItemData::Host(host("App node 2", "10.20.0.12", "deploy", "ubuntu", Some(&prod))));
    v.put(None, ItemData::Host(host("Primary DB", "10.20.0.30", "admin", "debian", Some(&prod))));
    v.put(None, ItemData::Host(host("Staging web", "10.30.0.5", "deploy", "ubuntu", Some(&staging))));
    // top level
    let bastion = v.put(None, ItemData::Host(host("Bastion", "203.0.113.10", "ops", "debian", None)));
    let mut web = host("Web server", "web.example.net", "deploy", "ubuntu", None);
    web.ssh.key_id = Some(key.clone());
    let web_id = v.put(None, ItemData::Host(web));
    let mut db = host("Database", "10.0.0.20", "admin", "ubuntu", None);
    db.ssh.jump_hosts = vec![bastion.clone()];
    v.put(None, ItemData::Host(db));
    v.put(None, ItemData::Host(host("Build box", "10.0.0.40", "ci", "ubuntu", None)));
    let mut router = host("Home router", "192.168.1.1", "root", "", None);
    router.telnet = Some(TelnetConfig::default());
    v.put(None, ItemData::Host(router));
    v.put(None, ItemData::Host(host("Mail relay", "mx.example.net", "admin", "ubuntu", None)));
    v.put(None, ItemData::Host(host("Monitoring", "10.0.0.50", "grafana", "ubuntu", None)));
    v.put(
        None,
        ItemData::PortForward(PortForward {
            label: "Grafana".into(),
            kind: PfKind::Local,
            host_id: Some(web_id),
            local_port: 3000,
            dest_host: "localhost".into(),
            dest_port: 3000,
            ..Default::default()
        }),
    );
    v.put(None, ItemData::Snippet(Snippet { label: "System update".into(), script: "sudo apt update && sudo apt upgrade -y".into(), ..Default::default() }));
    v
}

pub fn history(v: &Vault) -> History {
    let mut h = History::default();
    let now = now_ms();
    // a few connections to saved hosts (the hosts page lists them first)
    for (n, (label, mins_ago)) in [("Bastion", 300), ("App node 1", 120), ("Web server", 45), ("Primary DB", 20)].into_iter().enumerate() {
        if let Some((id, host)) = v.hosts().into_iter().find(|(_, x)| x.label == label) {
            h.entries.push(HistoryEntry {
                id: 100 + n as u64,
                host_id: Some(id),
                label: label.into(),
                address: host.address.clone(),
                username: String::new(),
                protocol: "ssh".into(),
                started_at: now - mins_ago * 60_000,
                ended_at: Some(now - mins_ago * 60_000 + 600_000),
                error: Some(String::new()),
                transcript: None,
            });
        }
    }
    h.entries.push(HistoryEntry {
        id: 1,
        host_id: None,
        label: "Web server".into(),
        address: "web.example.net".into(),
        username: "deploy".into(),
        protocol: "ssh".into(),
        started_at: now - 3_600_000,
        ended_at: Some(now - 3_000_000),
        error: Some(String::new()),
        transcript: None,
    });
    h
}
