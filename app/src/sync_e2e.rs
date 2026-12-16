//! Two devices syncing through a real sync server process.
//! Needs the server binary: `cargo build -p shellport-server` (skipped when missing).

use crate::lock::LockExt;
use std::time::Duration;

use crate::model::*;
use crate::store::Vault;
use crate::sync::Api;

pub(crate) struct ServerProcess {
    child: std::process::Child,
    pub(crate) url: String,
    /// The folder the server offers updates from.
    pub(crate) releases: std::path::PathBuf,
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn server_binary() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // target/debug/deps/<test>.exe -> target/debug/shellport-server.exe
    let dir = exe.parent()?.parent()?;
    let p = dir.join(if cfg!(windows) { "shellport-server.exe" } else { "shellport-server" });
    p.exists().then_some(p)
}

pub(crate) fn start_server() -> Option<ServerProcess> {
    let bin = server_binary()?;
    let port = std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
    let data = std::env::temp_dir().join(format!("shellport-sync-test-{}-{port}", std::process::id()));
    let child = std::process::Command::new(bin)
        .env("SHELLPORT_BIND", format!("127.0.0.1:{port}"))
        .env("SHELLPORT_DATA_DIR", &data)
        .env("SHELLPORT_RELEASES_DIR", data.join("releases"))
        .env("SHELLPORT_SIGNUP", "open")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let url = format!("http://127.0.0.1:{port}");
    let s = ServerProcess { child, url, releases: data.join("releases") };
    for _ in 0..100 {
        if ureq::get(&format!("{}/healthz", s.url)).call().is_ok() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

fn sync_once(api: &Api, acc: &crate::sync::Account, vault: &mut Vault) {
    let changes = vault.outgoing(true);
    let r = api.sync(acc, vault.sync_rev, &changes).expect("sync");
    assert_eq!(r.undecryptable, 0);
    vault.apply_sync(r.rev, r.items, &r.pushed, &r.conflicts, true);
}

#[test]
fn two_devices_sync_through_the_server() {
    let Some(server) = start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    let api = Api::new(&server.url, false).unwrap();
    let info = api.info().unwrap();
    assert_eq!(info.signup, shellport_proto::SignupMode::Open);

    // device A creates the account and some data
    let acc_a = api.register("me@example.org", "correct horse battery", None, "laptop").unwrap();
    let mut a = Vault::empty();
    let bastion = a.put(None, ItemData::Host(Host { label: "Bastion".into(), address: "203.0.113.5".into(), ..Default::default() }));
    let mut db = Host { label: "DB".into(), address: "10.0.0.5".into(), ..Default::default() };
    db.ssh.jump_hosts = vec![bastion.clone()];
    db.ssh.password = Some("s3cret".into());
    let db_id = a.put(None, ItemData::Host(db));
    let rule = a.put(
        None,
        ItemData::PortForward(PortForward { label: "pg".into(), host_id: Some(db_id.clone()), local_port: 5432, dest_host: "localhost".into(), dest_port: 5432, ..Default::default() }),
    );
    sync_once(&api, &acc_a, &mut a);
    assert_eq!(a.dirty_count(), 0);

    // device B signs in and receives everything, decrypted
    let acc_b = api.login("me@example.org", "correct horse battery", "desktop").unwrap();
    assert_eq!(acc_a.vault_key, acc_b.vault_key);
    let mut b = Vault::empty();
    sync_once(&api, &acc_b, &mut b);
    let db_b = b.host(&db_id).expect("host synced").clone();
    assert_eq!(db_b.ssh.jump_hosts, vec![bastion.clone()], "jump-host chain synced");
    assert_eq!(db_b.ssh.password.as_deref(), Some("s3cret"));
    assert!(matches!(b.get(&rule), Some(ItemData::PortForward(r)) if r.local_port == 5432), "tunnel synced");

    // live notification: B waits, A changes something
    let rev_b = b.sync_rev;
    let api_wait = api.clone();
    let acc_wait = acc_b.clone();
    let waiter = std::thread::spawn(move || api_wait.wait_for_change(&acc_wait, rev_b).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    let mut changed = a.host(&db_id).unwrap().clone();
    changed.label = "Database".into();
    a.put(Some(db_id.clone()), ItemData::Host(changed));
    sync_once(&api, &acc_a, &mut a);
    let woke = waiter.join().unwrap();
    assert!(woke.changed, "long-poll woke up");
    sync_once(&api, &acc_b, &mut b);
    assert_eq!(b.host(&db_id).unwrap().label, "Database");

    // deletion travels as a tombstone
    b.delete(&rule);
    sync_once(&api, &acc_b, &mut b);
    sync_once(&api, &acc_a, &mut a);
    assert!(a.get(&rule).is_none(), "deletion synced");

    // wrong password and password change
    assert!(api.login("me@example.org", "wrong password!", "x").is_err());
    let mut acc_a2 = acc_a.clone();
    api.change_password(&mut acc_a2, "correct horse battery", "new password 123", false).unwrap();
    assert!(api.login("me@example.org", "correct horse battery", "x").is_err());
    let acc_c = api.login("me@example.org", "new password 123", "tablet").unwrap();
    assert_eq!(acc_c.vault_key, acc_a.vault_key, "vault key unchanged by password change");
    let devices = api.account(&acc_c).unwrap().devices;
    assert!(devices.len() >= 3);
}

/// A plugin travels between two devices through the real server: it arrives, is updated from
/// both sides, is removed and comes back. The vault syncs beside it as always.
#[test]
fn plugins_travel_through_the_server() {
    use crate::plugins::sync::{self as psync, News, Places, State};
    let Some(server) = start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    let api = Api::new(&server.url, false).unwrap();

    struct Device {
        acc: crate::sync::Account,
        vault: Vault,
        places: Places,
        root: std::path::PathBuf,
    }
    impl Drop for Device {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    let device = |name: &str, acc: crate::sync::Account| {
        let root = std::env::temp_dir().join(format!("shellport-plugin-e2e-sync-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let places = Places { plugins: root.join("plugins"), backups: root.join("backups"), state: root.join("state.json") };
        std::fs::create_dir_all(&places.plugins).unwrap();
        Device { acc, vault: Vault::empty(), places, root }
    };
    // one sync round, the way the app does it
    let round = |d: &mut Device| -> Vec<News> {
        let mut state = State::load(&d.places, &d.acc.user_id);
        let full = !state.pulled;
        let (since, sent) = if full { (0, Vec::new()) } else { (d.vault.sync_rev, psync::outgoing(&d.places, &state, &d.acc.vault_key)) };
        let changes = d.vault.outgoing(true);
        let r = api.sync_with_plugins(&d.acc, since, &changes, &sent).expect("sync");
        assert_eq!(r.undecryptable, 0);
        let deleted: Vec<String> = r.items.iter().filter(|i| i.deleted).map(|i| i.id.clone()).collect();
        let news = psync::apply(&d.places, &mut state, &d.acc.vault_key, &psync::Answer { sent: &sent, conflicts: &r.conflicts, incoming: &r.plugins, deleted: &deleted, full });
        state.save(&d.places);
        d.vault.apply_sync(r.rev, r.items, &r.pushed, &r.conflicts, true);
        news
    };
    let write = |d: &Device, version: &str, script: &str| {
        let dir = d.places.plugins.join("wiz");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = serde_json::json!({"id": "wiz", "name": "wiz", "version": version, "actions": [{"id": "scan", "title": "Scan", "script": "scan.sh"}]});
        std::fs::write(dir.join("plugin.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        std::fs::write(dir.join("scan.sh"), script).unwrap();
    };
    let script = |d: &Device| std::fs::read_to_string(d.places.plugins.join("wiz").join("scan.sh")).unwrap_or_default();

    let mut a = device("a", api.register("plugins@example.org", "correct horse battery", None, "laptop").unwrap());
    let mut b = device("b", api.login("plugins@example.org", "correct horse battery", "desktop").unwrap());

    let nas = a.vault.put(None, ItemData::Host(Host { label: "NAS".into(), address: "10.0.0.2".into(), ..Default::default() }));
    write(&a, "1.0", "du");
    assert!(round(&mut a).is_empty(), "first the device looks at the server");
    assert!(round(&mut a).is_empty(), "then it uploads");

    assert_eq!(round(&mut b), [News::New("wiz".into())]);
    assert_eq!(script(&b), "du");
    assert!(b.vault.host(&nas).is_some(), "the vault came along as always");
    assert_eq!(b.vault.live().count(), 1, "and the plugin is not an item of the vault");

    write(&a, "1.1", "du -x");
    assert!(round(&mut a).is_empty());
    assert_eq!(round(&mut b), [News::Updated("wiz".into())]);
    assert_eq!(script(&b), "du -x");

    write(&b, "1.2", "du -x -k");
    assert!(round(&mut b).is_empty());
    assert_eq!(round(&mut a), [News::Updated("wiz".into())]);
    assert_eq!(script(&a), "du -x -k");

    // nothing changed: nothing moves
    assert!(round(&mut a).is_empty() && round(&mut b).is_empty());

    std::fs::remove_dir_all(a.places.plugins.join("wiz")).unwrap();
    assert!(round(&mut a).is_empty());
    assert_eq!(round(&mut b), [News::Removed("wiz".into())]);
    assert!(!b.places.plugins.join("wiz").exists());

    std::thread::sleep(Duration::from_millis(50));
    write(&b, "2.0", "du -h");
    assert!(round(&mut b).is_empty());
    assert_eq!(round(&mut a), [News::New("wiz".into())]);
    assert_eq!(script(&a), "du -h");

    // a device that signs in later gets it too
    let mut c = device("c", api.login("plugins@example.org", "correct horse battery", "tablet").unwrap());
    assert_eq!(round(&mut c), [News::New("wiz".into())]);
    assert_eq!(script(&c), "du -h");
}

/// The whole update path against the real server: a newer installer in the
/// releases folder is found, downloaded and checked, and swapped in for the
/// program file; installers for other systems and packages are not offered.
#[test]
fn updates_through_the_server() {
    let Some(server) = start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    let dir = server.releases.join(crate::update::platform());
    std::fs::create_dir_all(&dir).unwrap();
    // nothing published yet: up to date
    assert!(crate::update::check(&server.url, false, "stable").unwrap().is_none());

    let installer: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let name = if cfg!(windows) { "Shellport-Setup-99.1.0.exe" } else { "Shellport-linux-x86_64-99.1.0" };
    std::fs::write(dir.join(name), &installer).unwrap();
    // packages and half-written files next to it are not mistaken for it
    std::fs::write(dir.join("Shellport-99.9.0.msi"), b"x").unwrap();
    std::fs::write(dir.join("shellport_99.9.0_amd64.deb"), b"x").unwrap();
    std::fs::write(dir.join("Shellport-Setup-99.9.0.exe.part"), b"x").unwrap();

    let m = crate::update::check(&server.url, false, "stable").unwrap().expect("an update is offered");
    assert_eq!(m.version, "99.1.0");
    assert_eq!(m.size, installer.len() as u64);
    let seen = std::sync::atomic::AtomicU64::new(0);
    let file = crate::update::download(&server.url, false, &m, "", &|d, _| seen.store(d, std::sync::atomic::Ordering::SeqCst)).expect("download");
    assert_eq!(std::fs::read(&file).unwrap(), installer);
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), installer.len() as u64);

    // a signed update needs its signature, and a wrong one is refused
    let key = std::env::temp_dir().join(format!("shellport-update-key-{}", std::process::id()));
    let public = crate::update::generate_release_key(&key).unwrap();
    assert!(crate::update::download(&server.url, false, &m, &public, &|_, _| {}).is_err(), "unsigned update refused");
    crate::update::sign_release(&dir.join(name), &key).unwrap();
    let signed = crate::update::check(&server.url, false, "stable").unwrap().unwrap();
    crate::update::download(&server.url, false, &signed, &public, &|_, _| {}).expect("signed update accepted");

    // the program file is replaced even while it is in use
    let target = std::env::temp_dir().join(format!("shellport-replace-{}.exe", std::process::id()));
    std::fs::write(&target, b"old version").unwrap();
    crate::update::replace_file(&target, &file).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), installer);
    assert_eq!(std::fs::read(target.with_extension("old.exe")).unwrap(), b"old version", "the old one is kept aside");
}

/// What makes the server safe to put on a public domain.
#[test]
fn the_server_guards_itself() {
    let Some(server) = start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    // every answer carries the security headers and is not cached
    let r = ureq::get(&format!("{}/api/v1/info", server.url)).call().unwrap();
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("x-frame-options"), Some("DENY"));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert!(r.header("content-security-policy").unwrap().contains("default-src 'none'"));
    // an oversized request is refused before it is read
    let big = "x".repeat(200_000);
    match ureq::post(&format!("{}/api/v1/auth/login", server.url)).set("content-type", "application/json").send_string(&big) {
        // refused with 413, or the connection is closed on the sender at once
        Err(ureq::Error::Status(413, _)) | Err(ureq::Error::Transport(_)) => {}
        other => panic!("expected the request to be refused, got {:?}", other.map(|r| r.status())),
    }
    // guessing passwords for an account is stopped
    let mut stopped = false;
    for _ in 0..14 {
        let body = serde_json::json!({ "email": "victim@example.org", "auth_key": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "device_name": "x" });
        if let Err(ureq::Error::Status(429, _)) = ureq::post(&format!("{}/api/v1/auth/login", server.url)).send_json(body) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "repeated wrong passwords get 429");
    // the admin functions do not exist without a token
    match ureq::get(&format!("{}/api/v1/admin/users", server.url)).call() {
        Err(ureq::Error::Status(404, _)) => {}
        other => panic!("expected 404, got {:?}", other.map(|r| r.status())),
    }
    // an installer name cannot reach outside the releases folder
    match ureq::get(&format!("{}/releases/windows-x86_64/..%2F..%2Fserver.secret", server.url)).call() {
        Err(ureq::Error::Status(404, _)) => {}
        other => panic!("expected 404, got {:?}", other.map(|r| r.status())),
    }
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..150 {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting: {what}");
}

#[test]
fn console_sharing_through_the_server() {
    use crate::share::{TYPING_ALLOWED, TYPING_DENIED};
    use crate::ssh::terminal::{TermHandle, TermInput, TermState, TermStatus};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    let Some(server) = start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    let ctx = egui::Context::default();

    // the side that needs help: a terminal fed directly, its keys collected
    let state = Arc::new(Mutex::new(TermState::new(12, 50, 100, None)));
    let (tx, mut typed) = tokio::sync::mpsc::unbounded_channel::<TermInput>();
    let host = TermHandle { state: state.clone(), input: tx };
    state.locked().status = TermStatus::Connected;
    state.locked().feed(b"before sharing\r\n");
    // a stranger cannot start a shared session on the server; an account can
    assert!(crate::share::start_host(&server.url, false, "not-a-token", &host, ctx.clone()).is_err());
    let api = Api::new(&server.url, false).unwrap();
    let account = api.register("helper@example.org", "correct horse battery", None, "laptop").unwrap();
    let share = crate::share::start_host(&server.url, false, &account.token, &host, ctx.clone()).expect("start sharing");
    assert_eq!(share.code.len(), 29);
    // the server serves the page that shows a session in a browser, says so, and the link uses it
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
    let page = agent.get(&format!("{}/join", server.url)).call().expect("the browser page");
    assert!(page.header("content-security-policy").unwrap().contains("script-src 'self'"));
    let info = agent.get(&format!("{}/api/v1/info", server.url)).call().unwrap().into_string().unwrap();
    assert!(info.contains("share-web"), "{info}");
    assert!(share.web && share.link.contains("/join#"), "{}", share.link);
    state.locked().feed(b"$ ls\r\nfile-a  file-b\r\n$ ");

    // a browser (the page's own script, run in Node) joins through the server and sees the screen
    if std::process::Command::new("node").arg("--version").output().is_ok() {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/crates/proto/web/viewer-e2e.js");
        let out = std::process::Command::new("node").args([script, &server.url, &share.code, "", "3"]).output().expect("node ran");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the browser side reports");
        assert!(v["screen"].as_str().unwrap().contains("file-b"), "the browser saw the screen through the server: {v}");
        assert_eq!(v["state"], "live");
    }

    // the helper joins with the code and sees the same screen
    let (guest, info) = crate::share::join(&server.url, false, &share.code, 100, ctx.clone()).expect("join");
    let screen = |h: &TermHandle| h.state.locked().parser.screen().contents();
    wait_until("helper sees the screen", || screen(&guest) == screen(&host));
    assert!(screen(&guest).contains("before sharing"), "the screen from before sharing came along");
    assert_eq!(guest.status(), TermStatus::Connected);
    assert!(share.helper_joined.load(Ordering::SeqCst));
    assert_eq!(guest.state.locked().parser.screen().size(), (12, 50), "helper takes the shared size");

    // live output, including a full-screen program
    state.locked().feed(b"\x1b[?1049h\x1b[2J\x1b[Htop - 12:00 up 3 days\r\n\x1b[7m PID USER \x1b[0m");
    wait_until("live output", || screen(&guest) == screen(&host));
    assert!(guest.state.locked().parser.screen().alternate_screen());

    // typing is allowed: the helper's keys reach the shared terminal
    wait_until("helper told they may type", || info.typing.load(Ordering::SeqCst) == TYPING_ALLOWED);
    guest.send(b"whoami\r".to_vec());
    let got = Arc::new(Mutex::new(Vec::new()));
    let collect = |typed: &mut tokio::sync::mpsc::UnboundedReceiver<TermInput>| {
        while let Ok(TermInput::Data(d)) = typed.try_recv() {
            got.locked().extend(d);
        }
    };
    for _ in 0..100 {
        collect(&mut typed);
        if got.locked().as_slice() == b"whoami\r" {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(got.locked().as_slice(), b"whoami\r");

    // watching only: keys no longer arrive
    share.set_allow_typing(false);
    wait_until("helper told to watch only", || info.typing.load(Ordering::SeqCst) == TYPING_DENIED);
    guest.send(b"rm -rf /\r".to_vec());
    std::thread::sleep(Duration::from_millis(1500));
    got.locked().clear();
    collect(&mut typed);
    assert!(got.locked().is_empty(), "keys are ignored while typing is off");

    // a wrong code does not join, and does not reveal anything
    let mut wrong = share.code.clone();
    let last = if wrong.ends_with('A') { "B" } else { "A" };
    wrong.replace_range(wrong.len() - 1.., last);
    let (outsider, _) = crate::share::join(&server.url, false, &wrong, 100, ctx.clone()).expect("join call");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!screen(&outsider).contains("top"), "a wrong code cannot read the screen");
    outsider.close();
    let (nobody, _) = crate::share::join(&server.url, false, "0000-0000-AAAA-AAAA-AAAA-AAAA", 100, ctx.clone()).expect("join call");
    wait_until("unknown session fails", || matches!(nobody.status(), TermStatus::Failed(_)));

    // stopping ends it for the helper
    share.stop();
    drop(share);
    wait_until("helper sees the end", || matches!(guest.status(), TermStatus::Closed(_)));
    assert!(state.locked().tap.is_none(), "the terminal is no longer copied");
}
