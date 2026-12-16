//! One-click sync server: installs Shellport's server on one of the
//! person's own hosts over SSH (a NAS or Linux machine with Docker): checks
//! Docker, uploads the server's sources (carried inside this program),
//! writes its settings with a fresh invite code, builds and starts it with
//! Docker Compose and waits until it answers. The address and invite code
//! come back for signing up.
//!
//! The same way brings a server Shellport set up before up to date: new
//! sources, rebuilt and restarted, with its settings, accounts and data kept.

use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use russh::ChannelMsg;

use crate::ssh::{self, ConnectPlan, UiBridge};

pub enum SetupMsg {
    Step(String),
    Log(String),
    Done { address: String, invite: String },
    /// The access key the server now asks for (sent before Done).
    AccessKey(String),
    Failed(String),
}

/// What a run does.
#[derive(Clone, Debug)]
pub enum Mode {
    /// Put a new server on the host, answering on this port.
    Install { port: u16 },
    /// Bring the server Shellport put there before up to date; it keeps its
    /// settings, accounts and data and is checked at its address afterwards.
    /// With `domain`, also puts the server behind HTTPS on that domain
    /// (Caddy fetches the certificate itself) and closes the plain port to
    /// the outside, so it is safe on a public address.
    Update { url: String, allow_invalid_certs: bool, domain: Option<String> },
    /// Put the server behind the host's own web server (which already serves
    /// websites on ports 80/443): it listens only on this host, on a high port,
    /// and only requests that carry the access key are answered. The web server
    /// is set up by hand with the snippets shown afterwards.
    Proxy { port: u16 },
    /// Back from "behind a web server" to the plain way: the server listens
    /// on all of the host's addresses on this port (for the home network), the
    /// access key is no longer asked for. Accounts and data stay.
    Local { port: u16 },
    /// Take the server off the host completely: container, image, volumes (all
    /// accounts and synced data) and the folder with its settings.
    Remove,
}

/// A new secret for the access key (32 hex characters).
pub fn new_access_key() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

/// The value of a setting in a settings file.
pub fn env_value(env: &str, key: &str) -> Option<String> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix(&format!("{key}=")).map(str::to_string))
        .map(|v| v.trim().trim_matches('"').to_string())
        .find(|v| !v.is_empty())
}

/// A free-looking high port for the server behind a web server.
pub fn random_port() -> u16 {
    use rand::Rng;
    rand::rngs::OsRng.gen_range(20000..=59999)
}

/// Settings for the web server in front of Shellport, for the common ones.
/// Each only lets requests through that carry the access key header and only
/// the paths the app uses; everything else gets nothing.
pub fn proxy_snippets(domain: &str, port: u16) -> Vec<(&'static str, String)> {
    const NGINX: &str = r#"# inside the server { } block of @DOMAIN@ (HTTPS is yours already)
location /api/v1/ {
    if ($http_x_shellport_key = "") { return 444; }
    proxy_pass http://127.0.0.1:@PORT@;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 90s;
    proxy_buffering off;
    client_max_body_size 40m;
}
location /releases/ {
    if ($http_x_shellport_key = "") { return 444; }
    proxy_pass http://127.0.0.1:@PORT@;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_read_timeout 600s;
}
"#;
    const APACHE: &str = r#"# inside the <VirtualHost *:443> of @DOMAIN@
# (needs mod_proxy, mod_proxy_http, mod_rewrite and mod_headers)
ProxyPreserveHost On
ProxyTimeout 90
RequestHeader set X-Forwarded-Proto "https"
<Location "/api/v1/">
    RewriteEngine On
    RewriteCond %{HTTP:X-Shellport-Key} ^$
    RewriteRule .* - [F]
    ProxyPass "http://127.0.0.1:@PORT@/api/v1/"
    ProxyPassReverse "http://127.0.0.1:@PORT@/api/v1/"
</Location>
<Location "/releases/">
    RewriteEngine On
    RewriteCond %{HTTP:X-Shellport-Key} ^$
    RewriteRule .* - [F]
    ProxyPass "http://127.0.0.1:@PORT@/releases/"
</Location>
"#;
    const CADDY: &str = r#"@DOMAIN@ {
    @app {
        path /api/v1/* /releases/*
        header X-Shellport-Key *
    }
    handle @app {
        reverse_proxy 127.0.0.1:@PORT@ {
            transport http {
                read_timeout 90s
            }
        }
    }
    respond 404
}
"#;
    let fill = |s: &str| s.replace("@DOMAIN@", domain).replace("@PORT@", &port.to_string());
    vec![("nginx", fill(NGINX)), ("Apache", fill(APACHE)), ("Caddy", fill(CADDY))]
}
/// A host name like "sync.example.org": letters, digits, dashes and dots,
/// at least two parts, not an IP address.
pub fn valid_domain(d: &str) -> Option<String> {
    let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
    let d = d.strip_prefix("https://").unwrap_or(&d).trim_end_matches('/').to_string();
    let labels: Vec<&str> = d.split('.').collect();
    let ok = d.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        && !labels.last().is_some_and(|t| t.chars().all(|c| c.is_ascii_digit()));
    ok.then_some(d)
}

/// The port in a settings file's published address, plain (`18080`) or
/// local only (`127.0.0.1:18080`).
pub fn published_port_in(env: &str) -> Option<u16> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix("SHELLPORT_PUBLISH="))
        .find_map(|v| v.trim().trim_matches('"').rsplit(':').next().and_then(|p| p.parse().ok()))
}

/// Whether the settings file has the server behind HTTPS (published to this
/// computer only, for Caddy).
pub fn https_in(env: &str) -> bool {
    env.lines().any(|l| l.trim().trim_matches('"').starts_with("SHELLPORT_PUBLISH=127.0.0.1"))
}

/// What the settings page shows about a running or finished setup.
#[derive(Default)]
pub struct SetupUi {
    pub host: Option<String>,
    /// Port on the host the server answers on (0 = not chosen yet).
    pub port: u16,
    pub running: bool,
    /// The run is an update of the signed-in account's server.
    pub updating: bool,
    /// The run puts this version of the program on the server for updates.
    pub publishing: bool,
    /// The domain typed for "make it public with HTTPS".
    pub domain: String,
    /// The run puts the server behind the host's own web server.
    pub proxying: bool,
    /// The run brings the server back from behind a web server to the plain port.
    pub localing: bool,
    /// The run takes the server off the host.
    pub removing: bool,
    /// The high port chosen for the server behind a web server (0 = not chosen yet).
    pub proxy_port: u16,
    /// The port the server now listens on behind the web server, after a switch.
    pub proxy_done_port: Option<u16>,
    /// The explanation before the switch is open, waiting for "Yes, do it".
    pub proxy_confirming: bool,
    /// The access key the server asks for (shown so other devices can be given it).
    pub access_key: Option<String>,
    /// The public address typed once the web server passes requests on.
    pub public_url: String,
    /// What was typed to confirm deleting the server.
    pub remove_confirm: String,
    /// The public address being tested before the account moves to it.
    pub switch_rx: Option<Receiver<Result<shellport_proto::ServerInfo, String>>>,
    pub switch_to: String,
    pub switch_msg: Option<Result<String, String>>,
    pub step: String,
    pub log: Vec<String>,
    /// Ok(address) or Err(message) once finished.
    pub result: Option<Result<String, String>>,
    pub rx: Option<Receiver<SetupMsg>>,
    /// What the signed-in account's server says about itself, and for which
    /// address that was asked.
    pub info: Option<Result<shellport_proto::ServerInfo, String>>,
    pub info_for: String,
    pub info_rx: Option<Receiver<Result<shellport_proto::ServerInfo, String>>>,
}

/// Whether a server can relay console sharing.
pub fn can_share(info: &shellport_proto::ServerInfo) -> bool {
    info.features.iter().any(|f| f == shellport_proto::FEATURE_SHARE)
}

/// Whether a server is at least as new as the one this app ships (the newest
/// security and features); otherwise "Update server" is offered.
pub fn is_current(info: &shellport_proto::ServerInfo) -> bool {
    match (semver::Version::parse(&info.version), semver::Version::parse(shellport_proto::CURRENT_SERVER_VERSION)) {
        (Ok(have), Ok(ship)) => have >= ship,
        _ => can_share(info),
    }
}

/// Folder below the login's home where the server is put.
pub const DIR: &str = "shellport-server";
/// Suggested port: 8080 is often taken on a NAS already.
pub const DEFAULT_PORT: u16 = 18080;

/// The server and its protocol crate as a small workspace of their own.
const FILES: &[(&str, &str)] = &[
    ("Cargo.lock", include_str!("../Cargo.lock")),
    ("crates/proto/Cargo.toml", include_str!("../crates/proto/Cargo.toml")),
    ("crates/proto/src/lib.rs", include_str!("../crates/proto/src/lib.rs")),
    // the page that shows a shared session in a browser: the proto crate builds these into the server
    ("crates/proto/web/join.html", include_str!("../crates/proto/web/join.html")),
    ("crates/proto/web/viewer.js", include_str!("../crates/proto/web/viewer.js")),
    ("crates/proto/web/viewer.css", include_str!("../crates/proto/web/viewer.css")),
    ("crates/proto/web/share-core.js", include_str!("../crates/proto/web/share-core.js")),
    ("crates/proto/web/xterm.js", include_str!("../crates/proto/web/xterm.js")),
    ("crates/proto/web/xterm.css", include_str!("../crates/proto/web/xterm.css")),
    ("crates/proto/web/XTERM-LICENSE.txt", include_str!("../crates/proto/web/XTERM-LICENSE.txt")),
    ("server/Cargo.toml", include_str!("../server/Cargo.toml")),
    ("server/Dockerfile", include_str!("../server/Dockerfile")),
    ("server/docker-compose.yml", include_str!("../server/docker-compose.yml")),
    ("server/Caddyfile", include_str!("../server/Caddyfile")),
    ("server/.env.example", include_str!("../server/.env.example")),
    ("server/ANLEITUNG.md", include_str!("../server/ANLEITUNG.md")),
    ("server/src/main.rs", include_str!("../server/src/main.rs")),
    ("server/src/api.rs", include_str!("../server/src/api.rs")),
    ("server/src/auth.rs", include_str!("../server/src/auth.rs")),
    ("server/src/config.rs", include_str!("../server/src/config.rs")),
    ("server/src/db.rs", include_str!("../server/src/db.rs")),
    ("server/src/guard.rs", include_str!("../server/src/guard.rs")),
    ("server/src/share.rs", include_str!("../server/src/share.rs")),
    ("server/src/updates.rs", include_str!("../server/src/updates.rs")),
];

const WORKSPACE: &str = "[workspace]\nmembers = [\"server\", \"crates/proto\"]\nresolver = \"2\"\n\n[profile.release]\nopt-level = 3\nstrip = true\n";

/// The settings file for a new server: invite-only sign-up on `port`.
pub fn env_file(invite: &str, port: u16) -> String {
    format!(
        "# Written by Shellport's server setup. See ANLEITUNG.md.\n\
         SHELLPORT_SERVER_NAME=Shellport Sync\n\
         SHELLPORT_SIGNUP=invite\n\
         SHELLPORT_INVITE_CODE={invite}\n\
         SHELLPORT_ADMIN_TOKEN=\n\
         SHELLPORT_PUBLISH={port}\n\
         SHELLPORT_DOMAIN=sync.example.com\n\
         SHELLPORT_TRUST_PROXY=false\n"
    )
}

/// The published port in a settings file, when it is a plain port number
/// (an address like 127.0.0.1:8080 means HTTPS through Caddy is set up).
pub fn plain_port_in(env: &str) -> Option<u16> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix("SHELLPORT_PUBLISH="))
        .find_map(|v| v.trim().trim_matches('"').parse().ok())
}

/// The invite code in an existing settings file, unless it is the example's.
pub fn invite_in(env: &str) -> Option<String> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix("SHELLPORT_INVITE_CODE="))
        .map(|v| v.trim().trim_matches('"').to_string())
        .find(|v| !v.is_empty() && !v.starts_with("bitte-"))
}

fn new_invite() -> String {
    use rand::RngCore;
    let mut b = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

/// Runs one command on the host; `input` is written to its standard input
/// (then closed). Returns the exit code and everything it printed.
pub(crate) async fn run(
    conn: &ssh::Connection,
    cmd: &str,
    input: Option<&[u8]>,
    timeout: Duration,
    mut on_line: impl FnMut(&str),
) -> Result<(u32, String), String> {
    let ch = conn.handle.channel_open_session().await.map_err(|e| e.to_string())?;
    ch.exec(true, cmd).await.map_err(|e| e.to_string())?;
    // The input is sent while the host's answers are read. A channel nobody reads from stops the
    // whole connection once its messages pile up (a host sends a window adjustment for every
    // 100 KB or so), and an upload used to stall after about 12 MB that way.
    let (mut rx, tx) = ch.split();
    let sending = async {
        if let Some(data) = input {
            tx.data(data).await.map_err(|e| e.to_string())?;
        }
        tx.eof().await.map_err(|e| e.to_string())
    };
    tokio::pin!(sending);
    let mut sent = false;
    let deadline = tokio::time::Instant::now() + timeout;
    let (mut out, mut pending) = (String::new(), String::new());
    let mut code = None;
    loop {
        let msg = tokio::select! {
            r = &mut sending, if !sent => {
                r?;
                sent = true;
                continue;
            }
            msg = tokio::time::timeout_at(deadline, rx.wait()) => {
                msg.map_err(|_| format!("no answer within {} minutes", timeout.as_secs() / 60))?
            }
        };
        match msg {
            Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                let text = String::from_utf8_lossy(&data).to_string();
                out.push_str(&text);
                pending.push_str(&text);
                while let Some(i) = pending.find('\n') {
                    let line: String = pending.drain(..=i).collect();
                    let line = line.trim_end_matches(['\r', '\n']);
                    if !line.trim().is_empty() {
                        on_line(line);
                    }
                }
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
            Some(ChannelMsg::Close) | None => break,
            _ => {}
        }
    }
    Ok((code.unwrap_or(255), out))
}

fn last_line(s: &str) -> String {
    s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
}

/// Starts the setup in the background; messages arrive on the receiver.
pub fn start(rt: &tokio::runtime::Handle, plan: ConnectPlan, mode: Mode, bridge: UiBridge, ctx: egui::Context) -> Receiver<SetupMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let send = {
            let tx = tx.clone();
            let ctx = ctx.clone();
            move |m: SetupMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            }
        };
        let result = setup(&plan, &mode, &bridge, &send).await;
        send(match result {
            Ok((address, invite)) => SetupMsg::Done { address, invite },
            Err(e) => SetupMsg::Failed(e),
        });
    });
    rx
}

/// The name the server's releases folder gets this program under.
pub fn release_file_name(platform: &str, version: &str) -> String {
    if platform.starts_with("windows") {
        format!("Shellport-Setup-{version}.exe")
    } else {
        format!("Shellport-{platform}-{version}")
    }
}

/// Puts this program on the host the server runs on, in the folder it offers
/// updates from, so every Shellport signed in to that server finds it. The
/// file is written under a temporary name and renamed when complete.
pub fn publish(
    rt: &tokio::runtime::Handle,
    plan: ConnectPlan,
    program: std::path::PathBuf,
    platform: String,
    version: String,
    bridge: UiBridge,
    ctx: egui::Context,
) -> Receiver<SetupMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let send = move |m: SetupMsg| {
            let _ = tx.send(m);
            ctx.request_repaint();
        };
        let r = publish_task(&plan, &program, &platform, &version, &bridge, &send).await;
        send(match r {
            Ok(name) => SetupMsg::Done { address: name, invite: String::new() },
            Err(e) => SetupMsg::Failed(e),
        });
    });
    rx
}

/// The command that stores the input as a release file. It is written under a temporary
/// name and put in place only when it has exactly the expected size: if the connection breaks
/// off halfway, `cat` still ends cleanly, and without this check the unfinished file would be
/// offered to every Shellport as an update.
pub(crate) fn upload_command(dir: &str, name: &str, size: usize) -> String {
    format!(
        "mkdir -p \"{dir}\" && cat > \"{dir}/{name}.part\" && [ \"$(wc -c < \"{dir}/{name}.part\")\" -eq {size} ] && mv -f \"{dir}/{name}.part\" \"{dir}/{name}\" || {{ rm -f \"{dir}/{name}.part\"; false; }}"
    )
}

async fn publish_task(
    plan: &ConnectPlan,
    program: &std::path::Path,
    platform: &str,
    version: &str,
    bridge: &UiBridge,
    send: &(impl Fn(SetupMsg) + Send + Sync + Clone + 'static),
) -> Result<String, String> {
    let bytes = std::fs::read(program).map_err(|e| format!("Could not read this program ({e})."))?;
    send(SetupMsg::Step(format!("Connecting to {}…", plan.target.label)));
    let s2 = send.clone();
    let progress: ssh::Progress = Arc::new(move |m: String| s2(SetupMsg::Step(m)));
    let conn = ssh::connect(plan, bridge, progress).await.map_err(|e| e.0)?;
    let r = async {
        let minute = Duration::from_secs(60);
        let dir = format!("$HOME/{DIR}/server/releases/{platform}");
        let (code, _) = run(&conn, &format!("test -d \"$HOME/{DIR}/server\""), None, minute, |_| {}).await?;
        if code != 0 {
            return Err(format!(
                "Shellport's server was not found on {} (it looks for the folder {DIR} in the home folder). Choose the host the server runs on.",
                plan.target.label
            ));
        }
        let name = release_file_name(platform, version);
        send(SetupMsg::Step(format!("Uploading {} ({:.1} MB)…", name, bytes.len() as f64 / 1_048_576.0)));
        let cmd = upload_command(&dir, &name, bytes.len());
        let (code, out) = run(&conn, &cmd, Some(&bytes), Duration::from_secs(30 * 60), |_| {}).await?;
        if code != 0 {
            return Err(format!("Could not write the file on the host: {}", last_line(&out)));
        }
        let (code, out) = run(&conn, &format!("wc -c < \"{dir}/{name}\""), None, minute, |_| {}).await?;
        if code != 0 || out.trim().parse::<usize>().ok() != Some(bytes.len()) {
            return Err("The file on the host is not complete; try again.".into());
        }
        Ok(name)
    }
    .await;
    conn.close().await;
    r
}

/// Asks a server about itself in the background.
pub fn ask_info(server: &str, allow_invalid_certs: bool, ctx: egui::Context) -> Receiver<Result<shellport_proto::ServerInfo, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let server = server.to_string();
    std::thread::spawn(move || {
        let r = crate::sync::Api::new(&server, allow_invalid_certs).and_then(|api| api.info()).map_err(|e| e.to_string());
        let _ = tx.send(r);
        ctx.request_repaint();
    });
    rx
}

async fn setup(plan: &ConnectPlan, mode: &Mode, bridge: &UiBridge, send: &(impl Fn(SetupMsg) + Send + Sync + Clone + 'static)) -> Result<(String, String), String> {
    let host = plan.target.address.clone();
    send(SetupMsg::Step(format!("Connecting to {}…", plan.target.label)));
    let s2 = send.clone();
    let progress: ssh::Progress = Arc::new(move |m: String| s2(SetupMsg::Step(m)));
    let conn = ssh::connect(plan, bridge, progress).await.map_err(|e| e.0)?;
    if matches!(mode, Mode::Remove) {
        let r = remove(&conn, plan, send).await;
        conn.close().await;
        return r.map(|_| ("removed".to_string(), String::new()));
    }
    let result = install(&conn, plan, mode, send).await;
    // behind the host's own web server the server listens on this host only,
    // so it is checked from the host itself (and that it answers nothing without the key)
    let checked = match (&result, mode) {
        (Ok(inst), Mode::Proxy { port }) => check_on_host(&conn, *port, inst.access_key.as_deref().unwrap_or(""), send).await,
        _ => Ok(()),
    };
    conn.close().await;
    let installed = result?;
    checked?;
    let invite = installed.invite;
    if matches!(mode, Mode::Proxy { .. }) {
        if let Some(k) = installed.access_key {
            send(SetupMsg::AccessKey(k));
        }
    }

    let port = match mode {
        Mode::Remove => return Ok(("removed".to_string(), invite)),
        Mode::Proxy { port } => return Ok((format!("127.0.0.1:{port}"), invite)),
        Mode::Install { port } | Mode::Local { port } => *port,
        Mode::Update { url, allow_invalid_certs, domain } => {
            // the old server answers until the new one has replaced it; behind
            // HTTPS the new address is the domain (its certificate takes a moment)
            send(SetupMsg::Step("Waiting for the updated server to answer…".into()));
            let url = &domain.as_ref().map(|d| format!("https://{d}")).unwrap_or_else(|| url.clone());
            for _ in 0..90 {
                let (u, invalid) = (url.clone(), *allow_invalid_certs);
                let updated = tokio::task::spawn_blocking(move || {
                    crate::sync::Api::new(&u, invalid).and_then(|api| api.info()).map(|i| is_current(&i)).unwrap_or(false)
                })
                .await
                .unwrap_or(false);
                if updated {
                    return Ok((url.clone(), invite));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            return Err(if domain.is_some() {
                format!(
                    "The server was rebuilt, but {url} does not answer yet. Check that the domain points to this host and that ports 80 and 443 are open to the internet; the certificate is fetched as soon as they are (look at the progress with: docker compose logs caddy). The server now answers only through the domain."
                )
            } else {
                format!("The server was rebuilt, but {url} does not answer as the new version yet. Wait a minute and open Settings again; if it stays like this, the guide's troubleshooting section helps.")
            });
        }
    };

    // the server answers once its container is up
    send(SetupMsg::Step("Waiting for the server to answer…".into()));
    let address = format!("http://{host}:{port}");
    let addr = address.clone();
    let mut answered = false;
    for _ in 0..60 {
        let a = addr.clone();
        let ok = tokio::task::spawn_blocking(move || crate::sync::Api::new(&a, false).and_then(|api| api.info()).is_ok())
            .await
            .unwrap_or(false);
        if ok {
            answered = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if !answered {
        return Err(format!(
            "The server was started but does not answer at {address}. If the host has a firewall, open port {port} there and press Test connection."
        ));
    }
    Ok((address, invite))
}

/// What Docker needs on the host: sudo or not, and which compose.
struct DockerEnv {
    sudo: &'static str,
    compose: &'static str,
    pw_line: Option<String>,
}

impl DockerEnv {
    /// What a command that may use sudo reads on its standard input.
    fn feed(&self) -> Option<&[u8]> {
        if self.sudo.is_empty() {
            None
        } else {
            self.pw_line.as_deref().map(str::as_bytes)
        }
    }
}

/// Finds out how to run Docker on the host (as the login, or through sudo
/// with the saved password) and which Compose there is.
async fn docker_env(conn: &ssh::Connection, plan: &ConnectPlan, send: &impl Fn(SetupMsg)) -> Result<DockerEnv, String> {
    let minute = Duration::from_secs(60);
    send(SetupMsg::Step("Checking Docker…".into()));
    let password = plan.target.password.clone().filter(|p| !p.is_empty());
    let pw_line = password.as_ref().map(|p| format!("{p}\n"));
    let (code, out) = run(conn, "docker info --format '{{.ServerVersion}}' 2>&1", None, minute, |_| {}).await?;
    let mut sudo = "";
    if code != 0 {
        let (c2, out2) = run(
            conn,
            "sudo -S -p '' docker info --format '{{.ServerVersion}}' 2>&1",
            pw_line.as_deref().map(str::as_bytes),
            minute,
            |_| {},
        )
        .await?;
        if c2 == 0 {
            sudo = "sudo -S -p '' ";
        } else if out.contains("not found") && out2.contains("not found") {
            return Err("Docker is not installed on this host. Install Docker there (on a NAS: the Docker app from its app centre) and try again.".into());
        } else {
            let why = last_line(&out2);
            return Err(format!(
                "Docker needs administrator rights here and sudo refused ({why}). Save this host's password in Shellport, or add the user to the docker group, then try again."
            ));
        }
    }
    let feed = |use_sudo: bool| if use_sudo { pw_line.as_deref().map(str::as_bytes) } else { None };
    let mut compose = "docker compose";
    let (c, _) = run(conn, &format!("{sudo}docker compose version 2>&1"), feed(!sudo.is_empty()), minute, |_| {}).await?;
    if c != 0 {
        let (c2, _) = run(conn, &format!("{sudo}docker-compose version 2>&1"), feed(!sudo.is_empty()), minute, |_| {}).await?;
        if c2 != 0 {
            return Err("Docker Compose is missing on this host. Install it (it comes with current Docker versions) and try again.".into());
        }
        compose = "docker-compose";
    }
    Ok(DockerEnv { sudo, compose, pw_line })
}

/// The server and what belongs to it, taken off the host completely.
async fn remove(conn: &ssh::Connection, plan: &ConnectPlan, send: &impl Fn(SetupMsg)) -> Result<(), String> {
    let d = docker_env(conn, plan, send).await?;
    let (sudo, compose) = (d.sudo, d.compose);
    let minute = Duration::from_secs(60);
    let (c, _) = run(conn, &format!("test -d \"$HOME/{DIR}\""), None, minute, |_| {}).await?;
    if c != 0 {
        return Err(format!("Shellport's server was not found on {} (the folder {DIR} in the home folder is missing). Choose the host the server runs on.", plan.target.label));
    }
    send(SetupMsg::Step("Stopping the server and deleting its data…".into()));
    // the containers, their volumes (accounts and synced data) and the image
    let cmd = format!("cd \"$HOME/{DIR}/server\" 2>/dev/null && {sudo}{compose} --profile https down -v --rmi local --remove-orphans 2>&1");
    run(conn, &cmd, d.feed(), Duration::from_secs(10 * 60), |l| send(SetupMsg::Log(l.to_string()))).await?;
    // by name too, in case Compose did not know them any more
    let cmd = format!("{sudo}docker volume rm -f server_shellport_data server_caddy_data server_caddy_config 2>&1; {sudo}docker rmi -f shellport-server:latest 2>&1");
    run(conn, &cmd, d.feed(), minute, |l| send(SetupMsg::Log(l.to_string()))).await?;
    send(SetupMsg::Step("Deleting the server's files…".into()));
    let (c, out) = run(conn, &format!("[ -n \"$HOME\" ] && rm -rf \"$HOME/{DIR}\" && ! test -e \"$HOME/{DIR}\""), None, minute, |_| {}).await?;
    if c != 0 {
        return Err(format!("The server's files could not be deleted: {}", last_line(&out)));
    }
    Ok(())
}

/// Asks the server from the host itself (it listens only there): it must
/// answer with the access key and must answer nothing without it.
async fn check_on_host(conn: &ssh::Connection, port: u16, key: &str, send: &impl Fn(SetupMsg)) -> Result<(), String> {
    let minute = Duration::from_secs(60);
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("The access key is not usable.".into());
    }
    send(SetupMsg::Step("Checking the server on the host…".into()));
    let url = format!("http://127.0.0.1:{port}/api/v1/info");
    let cmd = format!("curl -fsS -H 'x-shellport-key: {key}' {url} 2>/dev/null || wget -qO- --header='x-shellport-key: {key}' {url} 2>/dev/null");
    let mut answered = false;
    for _ in 0..45 {
        let (c, out) = run(conn, &cmd, None, minute, |_| {}).await?;
        if c == 0 && out.contains("\"version\"") {
            answered = true;
            break;
        }
        // neither tool there: it cannot be checked from here
        if c == 127 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if !answered {
        return Err(format!("The server was started but does not answer on the host at {url}. Look at its messages with: docker compose logs shellport"));
    }
    send(SetupMsg::Step("Checking that requests without the key get nothing…".into()));
    let (_, code) = run(conn, &format!("curl -s -o /dev/null -w '%{{http_code}}' {url} 2>/dev/null"), None, minute, |_| {}).await?;
    if !code.trim().is_empty() && code.trim() != "404" {
        return Err(format!("The server answered ({}) to a request without the access key. It should not: check SHELLPORT_ACCESS_KEY in its settings.", code.trim()));
    }
    Ok(())
}

/// What an install, update or proxy switch leaves: the invite code, and the
/// access key when one is in use.
struct Installed {
    invite: String,
    access_key: Option<String>,
}

/// The shell command that sets lines in the server's settings file (and keeps
/// the file private); only plain characters are allowed in the values.
fn set_env_command(sets: &[(&str, String)]) -> Result<String, String> {
    let mut cmd = format!(
        "cd \"$HOME/{DIR}/server\" && touch .env && chmod 600 .env && set_env() {{ {{ grep -v \"^$1=\" .env || true; }} > .env.new && echo \"$1=$2\" >> .env.new && mv .env.new .env; }}"
    );
    for (key, value) in sets {
        // only characters that cannot end a quote or start a command
        if !value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_')) {
            return Err("A setting contains characters that are not allowed.".into());
        }
        cmd.push_str(&format!(" && set_env {key} '{value}'"));
    }
    // the file was replaced by a new one: only the owner may read it
    cmd.push_str(" && chmod 600 .env");
    Ok(cmd)
}

/// Everything done over the SSH connection (install, update, proxy switch).
async fn install(conn: &ssh::Connection, plan: &ConnectPlan, mode: &Mode, send: &impl Fn(SetupMsg)) -> Result<Installed, String> {
    let minute = Duration::from_secs(60);
    let d = docker_env(conn, plan, send).await?;
    let (sudo, compose) = (d.sudo, d.compose);
    let feed = |_use_sudo: bool| d.feed();
    let mut access_key: Option<String> = None;

    // an update needs the server Shellport put here before
    let (_, existing) = run(conn, &format!("cat \"$HOME/{DIR}/server/.env\" 2>/dev/null"), None, minute, |_| {}).await?;
    let keeps_data = matches!(mode, Mode::Update { .. } | Mode::Proxy { .. } | Mode::Local { .. });
    if keeps_data && existing.trim().is_empty() {
        return Err(format!(
            "Shellport's server was not found on {} (it looks for the folder {DIR} in the home folder of {}). Choose the host the server runs on, signed in as the same user as when it was set up.",
            plan.target.label,
            if plan.target.username.is_empty() { "this login" } else { plan.target.username.as_str() }
        ));
    }

    // the server's files, below the home folder
    send(SetupMsg::Step(if keeps_data { "Copying the new server version to the host…" } else { "Copying the server to the host…" }.into()));
    let mut files: Vec<(String, &[u8])> = vec![("Cargo.toml".into(), WORKSPACE.as_bytes())];
    files.extend(FILES.iter().map(|(p, c)| (p.to_string(), c.as_bytes())));
    for (rel, content) in &files {
        let target = format!("$HOME/{DIR}/{rel}");
        let cmd = format!("mkdir -p \"$(dirname \"{target}\")\" && cat > \"{target}\"");
        let (c, out) = run(conn, &cmd, Some(content), minute, |_| {}).await?;
        if c != 0 {
            return Err(format!("Could not write {rel} on the host: {}", last_line(&out)));
        }
    }
    let _ = run(conn, &format!("mkdir -p \"$HOME/{DIR}/server/releases/windows-x86_64\""), None, minute, |_| {}).await?;

    // settings: an update keeps them as they are; a setup keeps an existing
    // invite code, otherwise makes one, and uses the port chosen now (unless
    // HTTPS through Caddy was set up by hand)
    let mut https = https_in(&existing);
    let invite = match (mode, invite_in(&existing)) {
        (Mode::Update { domain: Some(domain), .. }, code) => {
            // public: HTTPS on the domain, the plain port only for this host,
            // sign-up only with an invite code (never open)
            https = true;
            let code = code.unwrap_or_else(new_invite);
            let port = published_port_in(&existing).unwrap_or(DEFAULT_PORT);
            let sets = [
                ("SHELLPORT_DOMAIN", domain.clone()),
                ("SHELLPORT_TRUST_PROXY", "true".to_string()),
                ("SHELLPORT_PUBLISH", format!("127.0.0.1:{port}")),
                ("SHELLPORT_SIGNUP", "invite".to_string()),
                ("SHELLPORT_INVITE_CODE", code.clone()),
            ];
            let cmd = set_env_command(&sets)?;
            let (c, out) = run(conn, &cmd, None, minute, |_| {}).await?;
            if c != 0 {
                return Err(format!("Could not change the server settings: {}", last_line(&out)));
            }
            code
        }
        (Mode::Proxy { port }, code) => {
            // behind the host's own web server: this host only, a high port, the
            // access key required, sign-up with an invite code, no Caddy
            https = false;
            let code = code.unwrap_or_else(new_invite);
            let key = env_value(&existing, "SHELLPORT_ACCESS_KEY").filter(|k| k.len() >= 24).unwrap_or_else(new_access_key);
            access_key = Some(key.clone());
            let sets = [
                ("SHELLPORT_PUBLISH", format!("127.0.0.1:{port}")),
                ("SHELLPORT_TRUST_PROXY", "true".to_string()),
                ("SHELLPORT_SIGNUP", "invite".to_string()),
                ("SHELLPORT_INVITE_CODE", code.clone()),
                ("SHELLPORT_ACCESS_KEY", key),
            ];
            let cmd = set_env_command(&sets)?;
            let (c, out) = run(conn, &cmd, None, minute, |_| {}).await?;
            if c != 0 {
                return Err(format!("Could not change the server settings: {}", last_line(&out)));
            }
            if https_in(&existing) {
                // Caddy (from an earlier HTTPS switch) is no longer wanted
                let cmd = format!("cd \"$HOME/{DIR}/server\" && {sudo}{compose} --profile https rm -sf caddy 2>&1");
                let _ = run(conn, &cmd, feed(!sudo.is_empty()), Duration::from_secs(120), |_| {}).await?;
            }
            code
        }
        (Mode::Local { port }, code) => {
            // plain again: reachable on this port, no key, no web server in front
            https = false;
            let code = code.unwrap_or_else(new_invite);
            let sets = [
                ("SHELLPORT_PUBLISH", port.to_string()),
                ("SHELLPORT_TRUST_PROXY", "false".to_string()),
                ("SHELLPORT_SIGNUP", "invite".to_string()),
                ("SHELLPORT_INVITE_CODE", code.clone()),
                ("SHELLPORT_ACCESS_KEY", String::new()),
            ];
            let cmd = set_env_command(&sets)?;
            let (c, out) = run(conn, &cmd, None, minute, |_| {}).await?;
            if c != 0 {
                return Err(format!("Could not change the server settings: {}", last_line(&out)));
            }
            if https_in(&existing) {
                let cmd = format!("cd \"$HOME/{DIR}/server\" && {sudo}{compose} --profile https rm -sf caddy 2>&1");
                let _ = run(conn, &cmd, feed(!sudo.is_empty()), Duration::from_secs(120), |_| {}).await?;
            }
            code
        }
        (Mode::Remove, _) => return Err("Nothing to install.".into()),
        (Mode::Update { .. }, code) => code.unwrap_or_default(),
        (Mode::Install { port }, Some(code)) => {
            if plain_port_in(&existing).is_some_and(|p| p != *port) {
                let cmd = format!("sed -i 's/^SHELLPORT_PUBLISH=.*/SHELLPORT_PUBLISH={port}/' \"$HOME/{DIR}/server/.env\"");
                let _ = run(conn, &cmd, None, minute, |_| {}).await?;
            }
            code
        }
        (Mode::Install { port }, None) => {
            let code = new_invite();
            let cmd = format!("umask 077; cat > \"$HOME/{DIR}/server/.env\"");
            let (c, out) = run(conn, &cmd, Some(env_file(&code, *port).as_bytes()), minute, |_| {}).await?;
            if c != 0 {
                return Err(format!("Could not write the server settings: {}", last_line(&out)));
            }
            code
        }
    };

    // build and start (the first build downloads and compiles for a while);
    // an update replaces the running container and keeps the data volume
    send(SetupMsg::Step(
        if keeps_data {
            "Rebuilding and restarting the server – this takes a few minutes; your data stays…"
        } else {
            "Building and starting the server – the first time takes a few minutes…"
        }
        .into(),
    ));
    let profile = if https { "--profile https " } else { "" };
    let cmd = format!("cd \"$HOME/{DIR}/server\" && {sudo}{compose} {profile}up -d --build 2>&1");
    let (c, out) = run(conn, &cmd, feed(!sudo.is_empty()), Duration::from_secs(45 * 60), |l| send(SetupMsg::Log(l.to_string()))).await?;
    if c != 0 {
        return Err(format!("Docker could not start the server: {}", last_line(&out)));
    }
    Ok(Installed { invite, access_key })
}

#[cfg(test)]
mod tests {
    #[test]
    fn proxy_snippets_ask_for_the_key() {
        let s = super::proxy_snippets("sync.example.org", 23456);
        assert_eq!(s.len(), 3);
        for (name, text) in &s {
            assert!(text.contains("23456"), "{name} has the port");
            assert!(text.contains("sync.example.org"), "{name} has the domain");
            assert!(text.to_lowercase().replace('_', "-").contains("shellport-key"),"{name} asks for the key");
            assert!(!text.contains("@PORT@") && !text.contains("@DOMAIN@"));
        }
        assert!(super::new_access_key().len() >= 24);
        assert_eq!(super::env_value("A=1\nSHELLPORT_ACCESS_KEY=\"abc\"\n", "SHELLPORT_ACCESS_KEY").as_deref(), Some("abc"));
        assert!(super::random_port() >= 20000);
    }

    /// Every source file of the server is carried along: a missing one makes
    /// the build on the host fail ("file not found for module").
    /// A release file is put in place only when its size is right; otherwise the temporary file goes.
    #[test]
    fn an_unfinished_release_never_gets_its_real_name() {
        let cmd = super::upload_command("$HOME/shellport-server/server/releases/windows-x86_64", "Shellport-Setup-1.5.3.exe", 18_262_016);
        let check = cmd.find("-eq 18262016").expect("the size is checked");
        let mv = cmd.find("mv -f").expect("it is moved");
        assert!(check < mv, "the check comes before the move");
        assert!(cmd.contains("|| { rm -f"), "a wrong size removes the temporary file");
        assert!(cmd.ends_with("false; }"), "and the command fails");
        // the file is first written under another name
        assert!(cmd.contains("cat > \"$HOME/shellport-server/server/releases/windows-x86_64/Shellport-Setup-1.5.3.exe.part\""));
    }

    #[test]
    fn all_server_sources_are_uploaded() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("server/src");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".rs") {
                seen += 1;
                let path = format!("server/src/{name}");
                let sent = super::FILES.iter().find(|(p, _)| *p == path).unwrap_or_else(|| panic!("{path} is not in FILES"));
                assert_eq!(sent.1, std::fs::read_to_string(entry.path()).unwrap().as_str());
            }
        }
        assert!(seen >= 8);
        // and every module main.rs declares is one of them
        let main = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("server/src/main.rs")).unwrap();
        for line in main.lines().filter(|l| l.starts_with("mod ")) {
            let m = line.trim_start_matches("mod ").trim_end_matches(';');
            assert!(super::FILES.iter().any(|(p, _)| *p == format!("server/src/{m}.rs")), "module {m} missing");
        }
    }

    /// The proto crate builds the browser page into the server (`include_bytes!`), so every file it
    /// names must reach the host with the rest of the sources, or Docker cannot build the server.
    #[test]
    fn the_browser_page_files_are_uploaded() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/proto");
        let lib = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
        let mut named = 0;
        for part in lib.split("include_bytes!(\"../").skip(1) {
            let file = part.split('"').next().unwrap();
            named += 1;
            let path = format!("crates/proto/{file}");
            let sent = super::FILES.iter().find(|(p, _)| *p == path).unwrap_or_else(|| panic!("{path} is not in FILES"));
            assert_eq!(sent.1.as_bytes(), std::fs::read(root.join(file)).unwrap().as_slice(), "{path} differs");
        }
        assert!(named >= 6, "the proto crate names the files of the page");
        // and nothing in the folder is left behind
        for entry in std::fs::read_dir(root.join("web")).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".js") && (name == "selftest.js" || name == "viewer-e2e.js") {
                continue;
            }
            let path = format!("crates/proto/web/{name}");
            assert!(super::FILES.iter().any(|(p, _)| *p == path), "{path} is not in FILES");
        }
    }

    /// Writes exactly what "Set up / Update server" puts on the host into the folder named by
    /// `SHELLPORT_BUNDLE_DIR`, so a build there shows whether the server compiles from it:
    /// `cargo test write_the_server_bundle -- --ignored`, then `cargo build -p shellport-server` in that folder.
    #[test]
    #[ignore]
    fn write_the_server_bundle() {
        let dir = std::path::PathBuf::from(std::env::var("SHELLPORT_BUNDLE_DIR").expect("SHELLPORT_BUNDLE_DIR"));
        std::fs::write(dir.join("Cargo.toml"), super::WORKSPACE).unwrap();
        for (path, content) in super::FILES {
            let target = dir.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, content).unwrap();
        }
    }

    #[test]
    fn domains_and_ports() {
        assert_eq!(super::valid_domain("  Sync.Example.ORG "), Some("sync.example.org".into()));
        assert_eq!(super::valid_domain("https://sync.example.org/"), Some("sync.example.org".into()));
        for bad in ["localhost", "192.168.1.20", "a b.example.org", "-x.example.org", "x.example.org;ls", "example..org", "", "sync.example.org:8443", "$(id).example.org"] {
            assert_eq!(super::valid_domain(bad), None, "{bad}");
        }
        assert_eq!(super::published_port_in("SHELLPORT_PUBLISH=127.0.0.1:18443\n"), Some(18443));
        assert_eq!(super::published_port_in("SHELLPORT_PUBLISH=18080\n"), Some(18080));
        assert!(super::https_in("A=1\nSHELLPORT_PUBLISH=127.0.0.1:18080\n"));
        assert!(!super::https_in("SHELLPORT_PUBLISH=18080\n"));
    }

    #[test]
    fn invite_codes() {
        let env = super::env_file("abc123", 18443);
        assert_eq!(super::invite_in(&env).as_deref(), Some("abc123"));
        assert_eq!(super::plain_port_in(&env), Some(18443));
        assert_eq!(super::plain_port_in("SHELLPORT_PUBLISH=127.0.0.1:8080"), None);
        // the example file's placeholder is not a real code
        assert_eq!(super::invite_in(include_str!("../server/.env.example")), None);
        assert_eq!(super::new_invite().len(), 24);
    }
}
