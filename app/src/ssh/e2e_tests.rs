//! End-to-end tests against real SSH servers running in-process, and an
//! interoperability test against the OpenSSH client (it checks our cipher
//! choices against an independent implementation).

use crate::lock::LockExt;
use std::sync::Arc;
use std::time::Duration;

use russh::server::{Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::forward::RuleStatus;
use super::*;
use crate::model::{PfKind, PortForward};

/// The command the OpenSSH interop test runs, and the exit status the
/// test server answers it with.
const INTEROP_COMMAND: &str = "hello-from-openssh";
const INTEROP_STATUS: u32 = 42;

#[derive(Clone)]
struct TestServer {
    /// Empty = accept the "none" method (used for the OpenSSH client test).
    password: String,
    /// Session channels kept until a subsystem asks for them.
    channels: Arc<std::sync::Mutex<std::collections::HashMap<ChannelId, Channel<Msg>>>>,
    /// Folder an "sftp" subsystem serves (with OpenSSH's own sftp-server).
    sftp_root: Option<std::path::PathBuf>,
    /// Commands really run (with sh, in `sftp_root`) instead of answered
    /// with "ran:…": copying on the host goes through them.
    run_commands: bool,
    /// Pretend to be a host with Docker for the server setup.
    fake_host: Option<Arc<std::sync::Mutex<FakeHost>>>,
    /// A small receive window, like OpenSSH's habit of many small window adjustments.
    window_size: Option<u32>,
    /// How many keys the client's forwarded agent listed, once asked.
    agent_identities: Arc<std::sync::Mutex<Option<u32>>>,
    /// How a shell ends (none: shells are refused).
    shell_end: Option<ShellEnd>,
    /// A host certificate for the server's key.
    host_cert: Option<HostCert>,
}

/// The host certificate a test server shows: who signs it, for which
/// names, and from when to when (Unix seconds).
#[derive(Clone)]
struct HostCert {
    ca: russh::keys::PrivateKey,
    principals: Vec<String>,
    valid_after: u64,
    valid_before: u64,
}

/// How the test server ends a shell.
#[derive(Clone, Copy, Debug)]
enum ShellEnd {
    /// The shell exits (exit status, end of data, close).
    Exit,
    /// The shell is killed as the server shuts down (signal, then close).
    Killed,
    /// The connection breaks without a word.
    Drop,
}

impl TestServer {
    fn new(password: &str) -> Self {
        TestServer {
            password: password.into(),
            channels: Default::default(),
            sftp_root: None,
            run_commands: false,
            fake_host: None,
            window_size: None,
            agent_identities: Default::default(),
            shell_end: None,
            host_cert: None,
        }
    }
}

/// A pretend host with Docker: commands get their whole input, files written
/// with `cat >` below the server folder are kept, and every command is noted.
#[derive(Default)]
struct FakeHost {
    /// Files by path below `$HOME/shellport-server/`.
    files: std::collections::HashMap<String, Vec<u8>>,
    commands: Vec<String>,
    /// What each command was given on its standard input.
    inputs: Vec<Vec<u8>>,
    /// Commands waiting for the end of their input.
    pending: std::collections::HashMap<ChannelId, (String, Vec<u8>)>,
}

impl FakeHost {
    fn run(&mut self, cmd: &str, input: Vec<u8>) -> (String, u32) {
        self.commands.push(cmd.to_string());
        self.inputs.push(input.clone());
        let below_folder = |c: &str| -> Option<String> {
            let target = c.rsplit_once("cat > \"")?.1.split('"').next()?;
            Some(target.strip_prefix("$HOME/shellport-server/")?.to_string())
        };
        // the server asked from the host itself (behind a web server)
        if cmd.starts_with("curl -fsS -H 'x-shellport-key: ") {
            return ("{\"name\":\"x\",\"version\":\"1.2.0\"}".into(), 0);
        }
        if cmd.starts_with("curl -s -o /dev/null -w") {
            return ("404".into(), 0);
        }
        // the folder with the server is deleted
        if cmd.contains("rm -rf \"$HOME/shellport-server\"") {
            self.files.clear();
            return (String::new(), 0);
        }
        // settings lines written with set_env KEY 'VALUE'
        if cmd.contains(" set_env ") {
            let mut env = self.files.get("server/.env").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            for part in cmd.split(" && ").filter(|p| p.starts_with("set_env ")) {
                let mut it = part.trim_start_matches("set_env ").splitn(2, ' ');
                let (key, value) = (it.next().unwrap_or(""), it.next().unwrap_or("").trim_matches('\''));
                env = env.lines().filter(|l| !l.starts_with(&format!("{key}="))).map(|l| format!("{l}\n")).collect();
                env.push_str(&format!("{key}={value}\n"));
            }
            self.files.insert("server/.env".into(), env.into_bytes());
            return (String::new(), 0);
        }
        if cmd.starts_with("docker info") {
            return ("24.0.7\n".into(), 0);
        }
        if cmd.starts_with("docker compose version") {
            return ("Docker Compose version v2.24.0\n".into(), 0);
        }
        if cmd.starts_with("cat \"$HOME/shellport-server/server/.env\"") {
            return match self.files.get("server/.env") {
                Some(b) => (String::from_utf8_lossy(b).into_owned(), 0),
                None => (String::new(), 1),
            };
        }
        if cmd.starts_with("wc -c < \"") {
            let path = cmd.trim_start_matches("wc -c < \"").trim_end_matches('"');
            let key = path.strip_prefix("$HOME/shellport-server/").unwrap_or(path);
            return match self.files.get(key) {
                Some(b) => (format!("{}\n", b.len()), 0),
                None => (String::new(), 1),
            };
        }
        if cmd.starts_with("test -d ") {
            // the server folder exists when its settings were written
            let found = self.files.keys().any(|k| k.starts_with("server/"));
            return (String::new(), if found { 0 } else { 1 });
        }
        if cmd.contains("cat > \"") {
            return match below_folder(cmd) {
                Some(path) => {
                    // "cat > x.part && mv -f x.part x": the finished file
                    if cmd.contains("mv -f") {
                        if let Some(done) = path.strip_suffix(".part") {
                            self.files.insert(done.to_string(), input.clone());
                        }
                    }
                    self.files.insert(path, input);
                    (String::new(), 0)
                }
                None => ("cannot write there\n".into(), 1),
            };
        }
        if cmd.contains("up -d --build") {
            return (" Container server-shellport-1  Started\n".into(), 0);
        }
        (String::new(), 0)
    }
}

impl russh::server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(if self.password.is_empty() { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if password == self.password { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        // the pretend host reads input through `data` instead (a kept channel
        // nobody reads would stop the session once its buffer is full)
        if self.fake_host.is_none() {
            self.channels.locked().insert(channel.id(), channel);
        }
        reply.accept().await;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], _session: &mut Session) -> Result<(), Self::Error> {
        if let Some(host) = &self.fake_host {
            if let Some(p) = host.locked().pending.get_mut(&channel) {
                p.1.extend_from_slice(data);
            }
        }
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        let Some(host) = self.fake_host.clone() else { return Ok(()) };
        let job = host.locked().pending.remove(&channel);
        if let Some((cmd, input)) = job {
            let (out, code) = host.locked().run(&cmd, input);
            if !out.is_empty() {
                session.data(channel, out.into_bytes())?;
            }
            session.exit_status_request(channel, code)?;
            session.eof(channel)?;
            session.close(channel)?;
        }
        Ok(())
    }

    async fn subsystem_request(&mut self, channel: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        let (Some(root), "sftp") = (self.sftp_root.clone(), name) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        let Some(ch) = self.channels.locked().remove(&channel) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        let child = sftp_server_program().and_then(|exe| {
            tokio::process::Command::new(exe)
                .current_dir(&root)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .ok()
        });
        let Some(mut child) = child else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        session.channel_success(channel)?;
        tokio::spawn(async move {
            let stdin = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();
            let mut pipe = tokio::io::join(stdout, stdin);
            let mut stream = ch.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut pipe, &mut stream).await;
            let _ = child.kill().await;
        });
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        let Some(end) = self.shell_end else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        session.channel_success(channel)?;
        session.data(channel, b"$ ".to_vec())?;
        match end {
            ShellEnd::Exit => session.exit_status_request(channel, 0)?,
            ShellEnd::Killed => session.exit_signal_request(channel, russh::Sig::HUP, false, "", "")?,
            ShellEnd::Drop => return Err(russh::Error::Disconnect),
        }
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        if let Some(host) = &self.fake_host {
            // answered once the command's input has ended
            host.locked().pending.insert(channel, (String::from_utf8_lossy(data).into_owned(), Vec::new()));
            return Ok(());
        }
        if self.run_commands {
            session.channel_success(channel)?;
            let command = String::from_utf8_lossy(data).into_owned();
            let dir = self.sftp_root.clone().unwrap_or_else(std::env::temp_dir);
            let handle = session.handle();
            tokio::spawn(async move {
                let out = tokio::process::Command::new("sh").arg("-c").arg(&command).current_dir(dir).output().await;
                let (status, stdout, stderr) = match out {
                    Ok(o) => (o.status.code().unwrap_or(1) as u32, o.stdout, o.stderr),
                    Err(e) => (127, Vec::new(), e.to_string().into_bytes()),
                };
                let _ = handle.data(channel, stdout).await;
                if !stderr.is_empty() {
                    let _ = handle.extended_data(channel, 1, stderr).await;
                }
                let _ = handle.exit_status_request(channel, status).await;
                let _ = handle.eof(channel).await;
                let _ = handle.close(channel).await;
            });
            return Ok(());
        }
        // like sshd: confirm the request first, then the output, the exit
        // status and the end
        session.channel_success(channel)?;
        let reply = format!("ran:{}\n", String::from_utf8_lossy(data));
        // the OpenSSH test checks this exit status (see openssh_client_interop)
        let status = if data == INTEROP_COMMAND.as_bytes() { INTEROP_STATUS } else { 0 };
        let handle = session.handle();
        tokio::spawn(async move {
            let _ = handle.data(channel, reply.into_bytes()).await;
            let _ = handle.exit_status_request(channel, status).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    /// Remote forwarding: listen on the port the client asked for and hand
    /// every connection to the client as a forwarded-tcpip channel.
    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, session: &mut Session) -> Result<bool, Self::Error> {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", *port as u16)).await else { return Ok(false) };
        if *port == 0 {
            *port = listener.local_addr().map(|a| a.port() as u32).unwrap_or(0);
        }
        let (handle, address, bound) = (session.handle(), address.to_string(), *port);
        tokio::spawn(async move {
            while let Ok((mut sock, peer)) = listener.accept().await {
                let (handle, address) = (handle.clone(), address.clone());
                tokio::spawn(async move {
                    // a client that refuses the channel leaves the socket to close
                    if let Ok(ch) = handle.channel_open_forwarded_tcpip(address, bound, peer.ip().to_string(), peer.port() as u32).await {
                        let mut stream = ch.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                    }
                });
            }
        });
        Ok(true)
    }

    /// Agent forwarding: ask the client's agent which keys it has.
    async fn agent_request(&mut self, _channel: ChannelId, session: &mut Session) -> Result<bool, Self::Error> {
        let (handle, seen) = (session.handle(), self.agent_identities.clone());
        tokio::spawn(async move {
            let Ok(ch) = handle.channel_open_agent().await else { return };
            let mut s = ch.into_stream();
            // SSH_AGENTC_REQUEST_IDENTITIES, framed by its length
            if s.write_all(&[0, 0, 0, 1, 11]).await.is_err() {
                return;
            }
            let mut len = [0u8; 4];
            if s.read_exact(&mut len).await.is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            if s.read_exact(&mut body).await.is_ok() && body.first() == Some(&12) && body.len() >= 5 {
                *seen.locked() = Some(u32::from_be_bytes([body[1], body[2], body[3], body[4]]));
            }
        });
        Ok(true)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let addr = format!("{host_to_connect}:{port_to_connect}");
        tokio::spawn(async move {
            match TcpStream::connect(addr).await {
                Ok(mut sock) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }
}

/// Starts an SSH server on a free local port; returns the port.
async fn start_server(password: &str) -> u16 {
    start_server_with(TestServer::new(password)).await
}

async fn start_server_with(handler: TestServer) -> u16 {
    let mut rng = russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let key = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    // offer every AEAD cipher so each one can be negotiated in the tests
    let preferred = russh::Preferred {
        cipher: std::borrow::Cow::Owned(vec![
            russh::cipher::CHACHA20_POLY1305,
            russh::cipher::AES_256_GCM,
            russh::cipher::AES_128_GCM,
            russh::cipher::AES_256_CTR,
            russh::cipher::AES_128_CTR,
        ]),
        ..Default::default()
    };
    let certificates = match &handler.host_cert {
        Some(c) => {
            use russh::keys::ssh_key::certificate::{Builder, CertType};
            let mut b = Builder::new_with_random_nonce(&mut rng, key.public_key(), c.valid_after, c.valid_before).unwrap();
            b.cert_type(CertType::Host).unwrap();
            b.key_id("test host").unwrap();
            for p in &c.principals {
                b.valid_principal(p.clone()).unwrap();
            }
            if c.principals.is_empty() {
                b.all_principals_valid().unwrap();
            }
            vec![b.sign(&c.ca).unwrap()]
        }
        None => Vec::new(),
    };
    let mut config = russh::server::Config {
        certificates,
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(5),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        preferred,
        ..Default::default()
    };
    if let Some(w) = handler.window_size {
        config.window_size = w;
        config.maximum_packet_size = 16 * 1024;
    }
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { break };
            let cfg = config.clone();
            let h = handler.clone();
            tokio::spawn(async move {
                if let Ok(running) = russh::server::run_stream(cfg, sock, h).await {
                    let _ = running.await;
                }
            });
        }
    });
    port
}

async fn start_echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sock.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn hop(port: u16, password: &str) -> HopTarget {
    HopTarget {
        host_id: Some(format!("host-{port}")),
        label: format!("test-{port}"),
        address: "127.0.0.1".into(),
        port,
        username: "tester".into(),
        password: Some(password.into()),
        keys: Vec::new(),
        proxy: None,
        strict_host_key: false,
    }
}

/// A bridge whose prompts are answered automatically (trust host keys once);
/// port-forward status changes are passed on.
fn test_bridge() -> (UiBridge, std::sync::mpsc::Receiver<(String, RuleStatus)>) {
    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let (stx, srx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(ev) = rx.recv() {
            match ev {
                Event::Prompt(Prompt::HostKey { reply, .. }) => {
                    let _ = reply.send(HostKeyDecision::AcceptOnce);
                }
                Event::Prompt(Prompt::Secret { reply, .. }) => {
                    let _ = reply.send(None);
                }
                Event::Prompt(Prompt::KeyboardInteractive { reply, .. }) => {
                    let _ = reply.send(None);
                }
                Event::ForwardStatus { rule_id, status } => {
                    let _ = stx.send((rule_id, status));
                }
                _ => {}
            }
        }
    });
    (UiBridge::new(tx, egui::Context::default()), srx)
}

fn plan(jumps: Vec<HopTarget>, target: HopTarget) -> ConnectPlan {
    ConnectPlan { jumps, target, keepalive_secs: 0, timeout_secs: 10, known_hosts: Vec::new(), agent_keys: Vec::new() }
}

/// A bridge that turns every host-key question down and notes, for each,
/// what it said about the host's certificate.
fn rejecting_bridge() -> (UiBridge, Arc<std::sync::Mutex<Vec<Option<String>>>>) {
    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let asked: Arc<std::sync::Mutex<Vec<Option<String>>>> = Default::default();
    let noted = asked.clone();
    std::thread::spawn(move || {
        while let Ok(ev) = rx.recv() {
            if let Event::Prompt(Prompt::HostKey { reply, certificate_problem, .. }) = ev {
                noted.locked().push(certificate_problem);
                let _ = reply.send(HostKeyDecision::Reject);
            }
        }
    });
    (UiBridge::new(tx, egui::Context::default()), asked)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Connects with these known hosts (questions turned down); returns whether
/// it worked and what each question said about the certificate.
async fn connect_knowing(port: u16, known: Vec<crate::model::KnownHost>) -> (bool, Vec<Option<String>>) {
    let (bridge, asked) = rejecting_bridge();
    let mut p = plan(Vec::new(), hop(port, "pw-cert"));
    p.known_hosts = known;
    let ok = match connect(&p, &bridge, Arc::new(|_| {})).await {
        Ok(c) => {
            c.close().await;
            true
        }
        Err(_) => false,
    };
    let asked = asked.locked().clone();
    (ok, asked)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_certificates_from_a_trusted_authority() {
    let mut rng = russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    let other_ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    let authority = |key: &russh::keys::PrivateKey, hosts: &str| crate::model::KnownHost {
        hostnames: hosts.into(),
        key: crate::keys::public_key_line(key.public_key()),
        cert_authority: true,
        ..Default::default()
    };
    let server = |principals: &[&str], valid_after: u64, valid_before: u64| {
        let mut s = TestServer::new("pw-cert");
        s.host_cert = Some(HostCert { ca: ca.clone(), principals: principals.iter().map(|p| p.to_string()).collect(), valid_after, valid_before });
        start_server_with(s)
    };
    let now = unix_now();
    let good = server(&["127.0.0.1"], now - 60, now + 3600).await;

    // signed by an authority trusted for this host: no question
    assert_eq!(connect_knowing(good, vec![authority(&ca, "[127.0.0.1]:*")]).await, (true, vec![]));
    // another authority: the bare key is unknown, so it asks, and says why
    // the certificate was not enough
    let (ok, asked) = connect_knowing(good, vec![authority(&other_ca, "[127.0.0.1]:*")]).await;
    assert!(!ok);
    assert_eq!(asked, vec![Some("no authority you trust for this host signed it".to_string())]);
    // an authority for other hosts: no certificate asked for, a plain question
    assert_eq!(connect_knowing(good, vec![authority(&ca, "*.example.org")]).await, (false, vec![None]));
    // ruled out with !
    let (ok, _) = connect_knowing(good, vec![authority(&ca, "[127.0.0.*]:*,![127.0.0.1]:*")]).await;
    assert!(!ok);

    // made out for another name, or expired: asks, and says so
    let other_name = server(&["db.example.org"], now - 60, now + 3600).await;
    let (ok, asked) = connect_knowing(other_name, vec![authority(&ca, "[127.0.0.1]:*")]).await;
    assert!(!ok);
    assert_eq!(asked, vec![Some("it is made out for db.example.org, not for 127.0.0.1".to_string())]);
    let expired = server(&["127.0.0.1"], now - 7200, now - 3600).await;
    let (_, asked) = connect_knowing(expired, vec![authority(&ca, "[127.0.0.1]:*")]).await;
    assert_eq!(asked, vec![Some("it has expired".to_string())]);
    // no names at all: valid for any host (as in OpenSSH)
    let any = server(&[], now - 60, now + 3600).await;
    assert_eq!(connect_knowing(any, vec![authority(&ca, "[127.0.0.1]:*")]).await, (true, vec![]));
}

/// Opens a terminal session on a server that ends its shell the given way;
/// returns how the session ended and whether it counts as a lost connection.
async fn terminal_end(end: ShellEnd) -> (terminal::TermStatus, bool) {
    let mut server = TestServer::new("pw-shell");
    server.shell_end = Some(end);
    let port = start_server_with(server).await;
    let (bridge, _status) = test_bridge();
    let state = Arc::new(std::sync::Mutex::new(terminal::TermState::new(24, 80, 100, None)));
    let opts = terminal::ShellOptions { term_type: "xterm-256color".into(), env: Vec::new(), agent_forwarding: false, startup_script: None, detect_os_for: None };
    let _handle = terminal::spawn_ssh(&tokio::runtime::Handle::current(), state.clone(), plan(Vec::new(), hop(port, "pw-shell")), opts, bridge);
    for _ in 0..400 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let st = state.locked();
        if matches!(st.status, terminal::TermStatus::Closed(_) | terminal::TermStatus::Failed(_)) {
            return (st.status.clone(), st.connection_lost);
        }
    }
    panic!("the session did not end ({end:?})");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_connection_is_told_from_an_ended_shell() {
    // the shell exited: nothing to reconnect
    let (status, lost) = terminal_end(ShellEnd::Exit).await;
    assert!(matches!(status, terminal::TermStatus::Closed(_)), "{status:?}");
    assert!(!lost, "an exited shell is no lost connection");
    // killed while the server shuts down: worth reconnecting
    let (status, lost) = terminal_end(ShellEnd::Killed).await;
    assert!(matches!(status, terminal::TermStatus::Closed(_)), "{status:?}");
    assert!(lost, "a killed shell counts as a lost connection");
    // the connection broke
    let (status, lost) = terminal_end(ShellEnd::Drop).await;
    assert_eq!(status, terminal::TermStatus::Closed("Connection lost".into()));
    assert!(lost);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connects_through_a_jump_host() {
    let target = start_server("pw-target").await;
    let jump = start_server("pw-jump").await;
    let (bridge, _status) = test_bridge();
    let p = plan(vec![hop(jump, "pw-jump")], hop(target, "pw-target"));
    let conn = connect(&p, &bridge, Arc::new(|_| {})).await.expect("connect via jump host");
    assert_eq!(conn.hops.len(), 1);
    let out = conn.exec_capture("whoami", 1024).await.expect("exec");
    assert_eq!(out.trim(), "ran:whoami");
    conn.close().await;

    // wrong password: fails cleanly (no prompt answer -> cancelled)
    let bad = plan(Vec::new(), hop(target, "wrong"));
    assert!(connect(&bad, &bridge, Arc::new(|_| {})).await.is_err());
}

/// The server setup's command runner: output lines, exit code, and input
/// sent to the command (as with sudo's password).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_setup_runs_commands() {
    let port = start_server("pw").await;
    let (bridge, _status) = test_bridge();
    let conn = connect(&plan(Vec::new(), hop(port, "pw")), &bridge, Arc::new(|_| {})).await.expect("connect");
    let mut lines = Vec::new();
    let (code, out) = crate::server_setup::run(&conn, "docker info", Some(b"secret\n"), Duration::from_secs(20), |l| lines.push(l.to_string()))
        .await
        .expect("run");
    assert_eq!(code, 0);
    assert_eq!(out, "ran:docker info\n");
    assert_eq!(lines, vec!["ran:docker info".to_string()]);
    conn.close().await;
}

/// Waits for a server setup or update to finish.
async fn setup_result(rx: &std::sync::mpsc::Receiver<crate::server_setup::SetupMsg>) -> Result<(String, String), String> {
    use crate::server_setup::SetupMsg;
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    while std::time::Instant::now() < deadline {
        while let Ok(m) = rx.try_recv() {
            match m {
                SetupMsg::Done { address, invite } => return Ok((address, invite)),
                SetupMsg::Failed(e) => return Err(e),
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the setup did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_update_keeps_its_settings() {
    // the address answers like an updated server would
    let Some(server) = crate::sync_e2e::start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    // a host where Shellport set up the server before
    let env = "SHELLPORT_INVITE_CODE=keepme\nSHELLPORT_PUBLISH=18080\n";
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.locked().files.insert("server/.env".into(), env.as_bytes().to_vec());
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host.clone());
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let mode = crate::server_setup::Mode::Update { url: server.url.clone(), allow_invalid_certs: false, domain: None };
    let rx = crate::server_setup::start(&tokio::runtime::Handle::current(), plan(Vec::new(), hop(port, "pw")), mode, bridge, egui::Context::default());
    let (address, invite) = setup_result(&rx).await.expect("update");
    assert_eq!(address, server.url);
    assert_eq!(invite, "keepme");

    let h = host.locked();
    assert_eq!(h.files["server/.env"], env.as_bytes(), "settings stay as they were");
    assert!(h.files.contains_key("server/src/share.rs"), "the new server version was copied");
    assert_eq!(h.files["server/Cargo.toml"], include_bytes!("../../server/Cargo.toml"), "files arrive whole");
    assert!(h.commands.iter().any(|c| c.contains("docker compose up -d --build")), "rebuilt and restarted");
    assert!(!h.commands.iter().any(|c| c.starts_with("sed ") || c.contains("umask 077")), "settings not rewritten");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_puts_the_program_in_the_releases_folder() {
    let program = std::env::temp_dir().join(format!("shellport-publish-{}.bin", std::process::id()));
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(&program, &content).unwrap();
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.lock().unwrap().files.insert("server/.env".into(), b"SHELLPORT_INVITE_CODE=x\n".to_vec());
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host.clone());
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let rx = crate::server_setup::publish(
        &tokio::runtime::Handle::current(),
        plan(Vec::new(), hop(port, "pw")),
        program.clone(),
        "windows-x86_64".into(),
        "9.8.7".into(),
        bridge,
        egui::Context::default(),
    );
    let (name, _) = setup_result(&rx).await.expect("publish");
    assert_eq!(name, "Shellport-Setup-9.8.7.exe");
    let h = host.lock().unwrap();
    assert_eq!(h.files["server/releases/windows-x86_64/Shellport-Setup-9.8.7.exe"], content, "the whole file arrives");
    assert_eq!(crate::server_setup::release_file_name("linux-x86_64", "1.2.3"), "Shellport-linux-x86_64-1.2.3");

    // without Shellport's server on the host nothing is written
    let host2 = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host2.clone());
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let rx = crate::server_setup::publish(&tokio::runtime::Handle::current(), plan(Vec::new(), hop(port, "pw")), program, "windows-x86_64".into(), "9.8.7".into(), bridge, egui::Context::default());
    let err = setup_result(&rx).await.expect_err("no server there");
    assert!(err.contains("was not found"), "{err}");
    assert!(host2.lock().unwrap().files.is_empty());
}

/// An agent's sudo command: the password goes in through the standard input, never into the
/// command line, and the command is run through `sh -c` with its quotes safe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sudo_command_gets_its_password_on_the_standard_input_only() {
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host.clone());
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let cmd = crate::agent::sudo_command("apt update && echo 'done'", true);
    let r = crate::agent::run_remote(&plan(Vec::new(), hop(port, "pw")), &bridge, &cmd, Duration::from_secs(20), Some(b"s3cret-pass
")).await;
    assert!(r.is_ok(), "{r:?}");
    let h = host.lock().unwrap();
    assert_eq!(h.commands.last().unwrap(), &cmd);
    assert!(!h.commands.last().unwrap().contains("s3cret-pass"), "the password is not in the command");
    assert_eq!(h.inputs.last().unwrap(), b"s3cret-pass
", "it arrives on the standard input");
}

/// A program of a normal size must get through: while it is sent, the host's answers (window
/// adjustments, one for every few KB) must be read too, or the connection stops after about 100 of
/// them (about 12 MB with OpenSSH, about 2.5 MB with the small window used here).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_a_big_program_does_not_stall() {
    let program = std::env::temp_dir().join(format!("shellport-publish-big-{}.bin", std::process::id()));
    let content: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&program, &content).unwrap();
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.lock().unwrap().files.insert("server/.env".into(), b"SHELLPORT_INVITE_CODE=x\n".to_vec());
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host.clone());
    // a small window makes the host send many small adjustments, as OpenSSH does
    handler.window_size = Some(48 * 1024);
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let rx = crate::server_setup::publish(&tokio::runtime::Handle::current(), plan(Vec::new(), hop(port, "pw")), program, "windows-x86_64".into(), "9.8.7".into(), bridge, egui::Context::default());
    let (name, _) = setup_result(&rx).await.expect("publish");
    assert_eq!(name, "Shellport-Setup-9.8.7.exe");
    let h = host.lock().unwrap();
    let got = &h.files["server/releases/windows-x86_64/Shellport-Setup-9.8.7.exe"];
    assert_eq!(got.len(), content.len(), "the whole file arrives");
    assert!(*got == content, "and unchanged");
}

/// Runs a setup mode to its end; returns the access key it announced (if
/// any) and the result.
async fn run_mode(host: Arc<std::sync::Mutex<FakeHost>>, mode: crate::server_setup::Mode) -> (Option<String>, Result<(String, String), String>) {
    use crate::server_setup::SetupMsg;
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host);
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let rx = crate::server_setup::start(&tokio::runtime::Handle::current(), plan(Vec::new(), hop(port, "pw")), mode, bridge, egui::Context::default());
    let (mut key, deadline) = (None, std::time::Instant::now() + Duration::from_secs(90));
    while std::time::Instant::now() < deadline {
        while let Ok(m) = rx.try_recv() {
            match m {
                SetupMsg::AccessKey(k) => key = Some(k),
                SetupMsg::Done { address, invite } => return (key, Ok((address, invite))),
                SetupMsg::Failed(e) => return (key, Err(e)),
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the setup did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_mode_makes_the_server_private() {
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.lock().unwrap().files.insert(
        "server/.env".into(),
        b"SHELLPORT_SIGNUP=open\nSHELLPORT_PUBLISH=18080\nSHELLPORT_INVITE_CODE=keepme\n".to_vec(),
    );
    let (key, result) = run_mode(host.clone(), crate::server_setup::Mode::Proxy { port: 23456 }).await;
    let (address, invite) = result.expect("proxy switch");
    assert_eq!(address, "127.0.0.1:23456");
    assert_eq!(invite, "keepme");
    let key = key.expect("the access key is announced");
    assert!(key.len() >= 24);
    let h = host.lock().unwrap();
    let env = String::from_utf8_lossy(&h.files["server/.env"]).to_string();
    assert!(env.contains("SHELLPORT_PUBLISH=127.0.0.1:23456"), "{env}");
    assert!(env.contains("SHELLPORT_TRUST_PROXY=true"));
    assert!(env.contains("SHELLPORT_SIGNUP=invite"));
    assert!(env.contains(&format!("SHELLPORT_ACCESS_KEY={key}")));
    assert!(!env.contains("SHELLPORT_SIGNUP=open") && !env.contains("PUBLISH=18080"));
    assert!(h.commands.iter().any(|c| c.contains("up -d --build") && !c.contains("--profile https")), "started without Caddy");
}

/// "Back to my own network" after "behind my web server": plain port, no key,
/// everything else kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_back_to_the_own_network() {
    let Some(server) = crate::sync_e2e::start_server() else {
        eprintln!("shellport-server binary not built, skipping");
        return;
    };
    let port: u16 = server.url.rsplit(':').next().and_then(|p| p.parse().ok()).expect("port");
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.lock().unwrap().files.insert(
        "server/.env".into(),
        b"SHELLPORT_PUBLISH=127.0.0.1:23456\nSHELLPORT_TRUST_PROXY=true\nSHELLPORT_SIGNUP=invite\nSHELLPORT_INVITE_CODE=keepme\nSHELLPORT_ACCESS_KEY=0123456789abcdef0123456789abcdef\n".to_vec(), // gitleaks:allow (made-up value for a test)
    );
    let (key, result) = run_mode(host.clone(), crate::server_setup::Mode::Local { port }).await;
    let (address, invite) = result.expect("back to the plain port");
    assert_eq!(address, format!("http://127.0.0.1:{port}"));
    assert_eq!(invite, "keepme");
    assert!(key.is_none(), "no access key any more");
    let h = host.lock().unwrap();
    let env = String::from_utf8_lossy(&h.files["server/.env"]).to_string();
    assert!(env.contains(&format!("SHELLPORT_PUBLISH={port}\n")), "{env}");
    assert!(!env.contains("127.0.0.1:23456"), "{env}");
    assert!(env.contains("SHELLPORT_TRUST_PROXY=false"));
    assert!(env.contains("SHELLPORT_ACCESS_KEY=\n"), "the key is emptied: {env}");
    assert!(env.contains("SHELLPORT_INVITE_CODE=keepme"));
    assert!(h.commands.iter().any(|c| c.contains("up -d --build")), "restarted");
    drop(h);
    // nothing there: nothing is changed
    let empty = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    let (_, result) = run_mode(empty.clone(), crate::server_setup::Mode::Local { port }).await;
    assert!(result.expect_err("not found").contains("was not found"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_takes_the_server_off_the_host() {
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    host.lock().unwrap().files.insert("server/.env".into(), b"SHELLPORT_INVITE_CODE=x\n".to_vec());
    host.lock().unwrap().files.insert("server/releases/windows-x86_64/Shellport-Setup-1.0.0.exe".into(), vec![1, 2, 3]);
    let (_, result) = run_mode(host.clone(), crate::server_setup::Mode::Remove).await;
    result.expect("removed");
    let h = host.lock().unwrap();
    assert!(h.files.is_empty(), "the folder is gone");
    assert!(h.commands.iter().any(|c| c.contains("down -v")), "containers and volumes removed");
    assert!(h.commands.iter().any(|c| c.contains("docker volume rm")), "volumes removed by name");
    drop(h);
    // nothing there: nothing is deleted, and it says so
    let empty = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    let (_, result) = run_mode(empty.clone(), crate::server_setup::Mode::Remove).await;
    assert!(result.expect_err("not found").contains("was not found"));
    assert!(!empty.lock().unwrap().commands.iter().any(|c| c.contains("down -v")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_update_needs_the_server_there() {
    let host = Arc::new(std::sync::Mutex::new(FakeHost::default()));
    let mut handler = TestServer::new("pw");
    handler.fake_host = Some(host.clone());
    let port = start_server_with(handler).await;
    let (bridge, _status) = test_bridge();
    let mode = crate::server_setup::Mode::Update { url: "http://127.0.0.1:9".into(), allow_invalid_certs: false, domain: None };
    let rx = crate::server_setup::start(&tokio::runtime::Handle::current(), plan(Vec::new(), hop(port, "pw")), mode, bridge, egui::Context::default());
    let err = setup_result(&rx).await.expect_err("nothing to update");
    assert!(err.contains("was not found"), "{err}");
    let h = host.locked();
    assert!(h.files.is_empty(), "nothing was copied");
    assert!(!h.commands.iter().any(|c| c.contains("up -d")), "nothing was started");
}

/// Waits until the rule `rule_id` listens. Other rules' reports are
/// skipped: a rule also reports Running whenever its connection count
/// changes, so an earlier rule's report must not count for this one.
async fn wait_running(status: &std::sync::mpsc::Receiver<(String, RuleStatus)>, rule_id: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        while let Ok((id, s)) = status.try_recv() {
            if id != rule_id {
                continue;
            }
            match s {
                RuleStatus::Running { .. } => return,
                RuleStatus::Failed(e) => panic!("rule {rule_id} failed: {e}"),
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("rule did not start");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_tunnel() {
    let server = start_server("pw").await;
    let echo = start_echo().await;
    let (bridge, status) = test_bridge();
    let rt = tokio::runtime::Handle::current();

    // remote rule: the host listens on <rp>, connections come back to the echo server
    let rp = free_port();
    let rule = PortForward {
        kind: PfKind::Remote,
        host_id: Some("h".into()),
        local_port: rp,
        dest_host: "127.0.0.1".into(),
        dest_port: echo,
        ..Default::default()
    };
    let running = forward::start(&rt, "remote".into(), rule, plan(Vec::new(), hop(server, "pw")), bridge.clone());
    wait_running(&status, "remote").await;
    let mut s = TcpStream::connect(("127.0.0.1", rp)).await.unwrap();
    s.write_all(b"back home").await.unwrap();
    let mut buf = [0u8; 9];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut buf)).await.unwrap().unwrap();
    assert_eq!(&buf, b"back home");
    running.cancel.cancel();

    // a destination nobody listens on: Shellport turns the channel down, so
    // the connection on the host's side ends instead of hanging
    let rp = free_port();
    let closed = free_port();
    let rule = PortForward {
        kind: PfKind::Remote,
        host_id: Some("h".into()),
        local_port: rp,
        dest_host: "127.0.0.1".into(),
        dest_port: closed,
        ..Default::default()
    };
    let running = forward::start(&rt, "unreachable".into(), rule, plan(Vec::new(), hop(server, "pw")), bridge.clone());
    wait_running(&status, "unreachable").await;
    let mut s = TcpStream::connect(("127.0.0.1", rp)).await.unwrap();
    let mut one = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), s.read(&mut one)).await.expect("the connection is ended, not left hanging");
    assert!(matches!(read, Ok(0) | Err(_)), "no data comes from an unreachable destination");
    running.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_forwarding_answers_the_host() {
    let server = TestServer::new("pw");
    let seen = server.agent_identities.clone();
    let port = start_server_with(server).await;
    let key = crate::keys::generate(crate::keys::KeyKind::Ed25519, "agent", None).unwrap();
    let mut p = plan(Vec::new(), hop(port, "pw"));
    p.agent_keys = vec![KeyMaterial { label: "agent".into(), private_key: key.private_key.clone(), passphrase: None, certificate: None }];
    let (bridge, _status) = test_bridge();
    let conn = connect(&p, &bridge, Arc::new(|_| {})).await.map_err(|e| e.0).unwrap();
    let ch = conn.handle.channel_open_session().await.unwrap();
    ch.agent_forward(true).await.unwrap();
    for _ in 0..100 {
        if seen.locked().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(*seen.locked(), Some(1), "the host saw the one key of the forwarded agent");
    conn.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_and_dynamic_tunnels() {
    let server = start_server("pw").await;
    let echo = start_echo().await;
    let (bridge, status) = test_bridge();
    let rt = tokio::runtime::Handle::current();

    // local rule: 127.0.0.1:<lp> -> host -> 127.0.0.1:<echo>
    let lp = free_port();
    let rule = PortForward {
        kind: PfKind::Local,
        host_id: Some("h".into()),
        local_port: lp,
        dest_host: "127.0.0.1".into(),
        dest_port: echo,
        ..Default::default()
    };
    let running = forward::start(&rt, "local".into(), rule, plan(Vec::new(), hop(server, "pw")), bridge.clone());
    wait_running(&status, "local").await;
    let mut s = TcpStream::connect(("127.0.0.1", lp)).await.unwrap();
    s.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut buf)).await.unwrap().unwrap();
    assert_eq!(&buf, b"ping");
    running.cancel.cancel();

    // dynamic rule: SOCKS5 on <dp>, CONNECT to the echo server
    let dp = free_port();
    let rule = PortForward { kind: PfKind::Dynamic, host_id: Some("h".into()), local_port: dp, ..Default::default() };
    let running = forward::start(&rt, "socks".into(), rule, plan(Vec::new(), hop(server, "pw")), bridge.clone());
    wait_running(&status, "socks").await;
    let mut s = TcpStream::connect(("127.0.0.1", dp)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    assert_eq!(r, [5, 0]);
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend_from_slice(&echo.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut head = [0u8; 10];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut head)).await.unwrap().unwrap();
    assert_eq!(head[1], 0, "SOCKS reply should be success");
    s.write_all(b"via socks").await.unwrap();
    let mut buf = [0u8; 9];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut buf)).await.unwrap().unwrap();
    assert_eq!(&buf, b"via socks");
    running.cancel.cancel();
}

fn openssh_dir() -> Option<std::path::PathBuf> {
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let p = std::path::PathBuf::from(sys).join("System32").join("OpenSSH");
    p.exists().then_some(p)
}

/// OpenSSH's sftp-server: Windows' own, or the one Linux distributions
/// ship with their OpenSSH server.
fn sftp_server_program() -> Option<std::path::PathBuf> {
    let windows = openssh_dir().map(|d| d.join("sftp-server.exe"));
    let linux = ["/usr/libexec/openssh/sftp-server", "/usr/lib/openssh/sftp-server", "/usr/lib/ssh/sftp-server", "/usr/libexec/sftp-server"].map(std::path::PathBuf::from);
    windows.into_iter().chain(linux).find(|p| p.exists())
}

fn openssh_client() -> Option<std::path::PathBuf> {
    openssh_dir().map(|d| d.join("ssh.exe")).filter(|p| p.exists())
}

/// Our SFTP client against OpenSSH's own sftp-server (the program Linux
/// servers and NAS systems run): connect, list the start folder, upload,
/// list again, download.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_against_openssh_sftp_server() {
    if sftp_server_program().is_none() {
        eprintln!("OpenSSH sftp-server not found, skipping");
        return;
    }
    let root = std::env::temp_dir().join(format!("shellport-sftp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("docs").join("sub")).unwrap();
    std::fs::write(root.join("hello.txt"), b"hello from the server").unwrap();
    // a modification time from the past, which the download keeps
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::OpenOptions::new().write(true).open(root.join("hello.txt")).unwrap().set_modified(old).unwrap();
    std::fs::write(root.join("docs").join("a.txt"), b"file a").unwrap();
    std::fs::write(root.join("docs").join("sub").join("b.txt"), b"file b").unwrap();
    let mut server = TestServer::new("pw");
    server.sftp_root = Some(root.clone());
    server.run_commands = cfg!(unix);
    let port = start_server_with(server).await;

    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let (stx, srx) = std::sync::mpsc::channel::<sftp::SftpEvent>();
    std::thread::spawn(move || {
        while let Ok(ev) = rx.recv() {
            match ev {
                Event::Prompt(Prompt::HostKey { reply, .. }) => {
                    let _ = reply.send(HostKeyDecision::AcceptOnce);
                }
                Event::Prompt(Prompt::Secret { reply, .. }) => {
                    let _ = reply.send(None);
                }
                Event::Sftp(e) => {
                    let _ = stx.send(e);
                }
                _ => {}
            }
        }
    });
    let bridge = UiBridge::new(tx, egui::Context::default());
    let rt = tokio::runtime::Handle::current();
    let cmds = sftp::start(&rt, 7, plan(Vec::new(), hop(port, "pw")), bridge);

    let wait = |what: &'static str, pred: &dyn Fn(&sftp::SftpEvent) -> bool| -> sftp::SftpEvent {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match srx.recv_timeout(left) {
                Ok(e) => {
                    if let sftp::SftpEvent::Closed { reason, .. } = &e {
                        panic!("SFTP closed while waiting for {what}: {reason}");
                    }
                    if let sftp::SftpEvent::Error { message, .. } = &e {
                        panic!("SFTP error while waiting for {what}: {message}");
                    }
                    if pred(&e) {
                        return e;
                    }
                }
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    };
    let home = match tokio::task::block_in_place(|| wait("connected", &|e| matches!(e, sftp::SftpEvent::Connected { .. }))) {
        sftp::SftpEvent::Connected { home, .. } => home,
        _ => unreachable!(),
    };
    let names = |e: &sftp::SftpEvent| match e {
        sftp::SftpEvent::Listing { entries, .. } => entries.iter().map(|x| x.name.clone()).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let first = tokio::task::block_in_place(|| wait("first listing", &|e| matches!(e, sftp::SftpEvent::Listing { .. })));
    let listed = names(&first);
    assert!(listed.contains(&"hello.txt".to_string()) && listed.contains(&"docs".to_string()), "home {home}: {listed:?}");

    // upload a file into the start folder, then download it again
    let local_dir = std::env::temp_dir().join(format!("shellport-sftp-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local_dir);
    std::fs::create_dir_all(&local_dir).unwrap();
    let up = local_dir.join("upload.bin");
    // large enough for the parallel download, with an uneven last part
    let payload: Vec<u8> = (0..3 * 1024 * 1024 + 12_345u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&up, &payload).unwrap();
    cmds.send(sftp::SftpCmd::Upload { id: 1, local: up.clone(), remote_dir: home.clone(), cancel: Default::default() }).unwrap();
    let done = tokio::task::block_in_place(|| wait("upload", &|e| matches!(e, sftp::SftpEvent::TransferDone { .. })));
    if let sftp::SftpEvent::TransferDone { error: Some(e), .. } = done {
        panic!("upload failed: {e}");
    }
    assert_eq!(std::fs::read(root.join("upload.bin")).unwrap(), payload);
    let down_dir = local_dir.join("down");
    std::fs::create_dir_all(&down_dir).unwrap();
    cmds.send(sftp::SftpCmd::Download {
        id: 2,
        remote: sftp::join_remote(&home, "hello.txt"),
        is_dir: false,
        local_dir: down_dir.clone(),
        cancel: Default::default(),
    })
    .unwrap();
    let done = tokio::task::block_in_place(|| wait("download", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 2, .. })));
    if let sftp::SftpEvent::TransferDone { error: Some(e), .. } = done {
        panic!("download failed: {e}");
    }
    assert_eq!(std::fs::read(down_dir.join("hello.txt")).unwrap(), b"hello from the server");
    // the large file back again, in parts at the same time
    cmds.send(sftp::SftpCmd::Download {
        id: 3,
        remote: sftp::join_remote(&home, "upload.bin"),
        is_dir: false,
        local_dir: down_dir.clone(),
        cancel: Default::default(),
    })
    .unwrap();
    let done = tokio::task::block_in_place(|| wait("large download", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 3, .. })));
    if let sftp::SftpEvent::TransferDone { error: Some(e), .. } = done {
        panic!("large download failed: {e}");
    }
    assert!(std::fs::read(down_dir.join("upload.bin")).unwrap() == payload, "the downloaded file matches");
    let modified = std::fs::metadata(down_dir.join("hello.txt")).unwrap().modified().unwrap();
    assert_eq!(modified, old, "the server's modification time is kept");

    // a file that is not there: an error, and nothing left behind
    cmds.send(sftp::SftpCmd::Download { id: 4, remote: sftp::join_remote(&home, "missing.txt"), is_dir: false, local_dir: down_dir.clone(), cancel: Default::default() }).unwrap();
    let done = tokio::task::block_in_place(|| wait("failed download", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 4, .. })));
    assert!(matches!(done, sftp::SftpEvent::TransferDone { error: Some(_), .. }), "a missing file is reported");

    // a folder with a subfolder, links and a file nobody may read
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let docs = root.join("docs");
        symlink("a.txt", docs.join("link-to-a")).unwrap();
        symlink("sub", docs.join("link-to-sub")).unwrap();
        symlink("nowhere", docs.join("broken")).unwrap();
        std::fs::write(docs.join("secret.txt"), b"no").unwrap();
        std::fs::set_permissions(docs.join("secret.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(docs.join("secret.txt")).is_ok(); // root reads anything
        cmds.send(sftp::SftpCmd::Download { id: 5, remote: sftp::join_remote(&home, "docs"), is_dir: true, local_dir: down_dir.clone(), cancel: Default::default() }).unwrap();
        let done = tokio::task::block_in_place(|| wait("folder download", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 5, .. })));
        let got = down_dir.join("docs");
        assert_eq!(std::fs::read(got.join("a.txt")).unwrap(), b"file a");
        assert_eq!(std::fs::read(got.join("sub").join("b.txt")).unwrap(), b"file b");
        assert_eq!(std::fs::read(got.join("link-to-a")).unwrap(), b"file a", "a link to a file brings the file");
        assert!(!got.join("link-to-sub").exists(), "a link to a folder is left out");
        assert!(!got.join("broken").exists());
        if !readable {
            match done {
                sftp::SftpEvent::TransferDone { error: Some(e), .. } => assert!(e.contains("secret.txt"), "{e}"),
                _ => panic!("the unreadable file is reported"),
            }
            assert!(!got.join("secret.txt").exists());
        }
        let parts: Vec<_> = std::fs::read_dir(&got).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("shellport-part")).collect();
        assert!(parts.is_empty(), "no part files are left: {parts:?}");
        let _ = std::fs::set_permissions(docs.join("secret.txt"), std::fs::Permissions::from_mode(0o644));
    }
    // copies on the host (cp over the SSH connection), under a free name
    #[cfg(unix)]
    {
        for _ in 0..2 {
            cmds.send(sftp::SftpCmd::Copy { from: sftp::join_remote(&home, "hello.txt"), to_dir: home.clone(), copy_word: "copy".into(), refresh: home.clone() }).unwrap();
            tokio::task::block_in_place(|| wait("copy", &|e| matches!(e, sftp::SftpEvent::Listing { .. })));
        }
        assert_eq!(std::fs::read(root.join("hello (copy).txt")).unwrap(), b"hello from the server");
        assert_eq!(std::fs::read(root.join("hello (copy 2).txt")).unwrap(), b"hello from the server", "a second copy takes the next free name");
        // a folder with what is in it
        let _ = std::fs::set_permissions(root.join("docs").join("secret.txt"), std::os::unix::fs::PermissionsExt::from_mode(0o644));
        cmds.send(sftp::SftpCmd::Copy { from: sftp::join_remote(&home, "docs"), to_dir: home.clone(), copy_word: "copy".into(), refresh: home.clone() }).unwrap();
        tokio::task::block_in_place(|| wait("folder copy", &|e| matches!(e, sftp::SftpEvent::Listing { .. })));
        assert_eq!(std::fs::read(root.join("docs (copy)").join("sub").join("b.txt")).unwrap(), b"file b");
    }
    // stopped transfers leave nothing half done behind
    let stop_dir = local_dir.join("stopped");
    std::fs::create_dir_all(&stop_dir).unwrap();
    let stopped = tokio_util::sync::CancellationToken::new();
    stopped.cancel();
    cmds.send(sftp::SftpCmd::Download { id: 8, remote: sftp::join_remote(&home, "upload.bin"), is_dir: false, local_dir: stop_dir.clone(), cancel: stopped.clone() }).unwrap();
    match tokio::task::block_in_place(|| wait("stopped download", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 8, .. }))) {
        sftp::SftpEvent::TransferDone { error, .. } => assert_eq!(error.as_deref(), Some(sftp::CANCELLED)),
        _ => unreachable!(),
    }
    assert_eq!(std::fs::read_dir(&stop_dir).unwrap().count(), 0, "a stopped download leaves nothing");
    // stopped while it runs (or done before the stop came): never half a file
    let racing = tokio_util::sync::CancellationToken::new();
    cmds.send(sftp::SftpCmd::Download { id: 9, remote: sftp::join_remote(&home, "upload.bin"), is_dir: false, local_dir: stop_dir.clone(), cancel: racing.clone() }).unwrap();
    racing.cancel();
    match tokio::task::block_in_place(|| wait("download stopped while running", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 9, .. }))) {
        sftp::SftpEvent::TransferDone { error: Some(e), .. } => {
            assert_eq!(e, sftp::CANCELLED);
            assert_eq!(std::fs::read_dir(&stop_dir).unwrap().count(), 0, "nothing left of the stopped download");
        }
        _ => assert!(std::fs::read(stop_dir.join("upload.bin")).unwrap() == payload, "finished before the stop: the whole file"),
    }
    cmds.send(sftp::SftpCmd::Upload { id: 10, local: up.clone(), remote_dir: sftp::join_remote(&home, "docs"), cancel: stopped }).unwrap();
    match tokio::task::block_in_place(|| wait("stopped upload", &|e| matches!(e, sftp::SftpEvent::TransferDone { id: 10, .. }))) {
        sftp::SftpEvent::TransferDone { error, .. } => assert_eq!(error.as_deref(), Some(sftp::CANCELLED)),
        _ => unreachable!(),
    }
    assert!(!root.join("docs").join("upload.bin").exists(), "a stopped upload leaves nothing on the host");
    let leftovers: Vec<_> = std::fs::read_dir(&down_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("shellport-part")).collect();
    assert!(leftovers.is_empty(), "no part files are left: {leftovers:?}");
    let _ = cmds.send(sftp::SftpCmd::Close);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&local_dir);
}

/// The OpenSSH client negotiates each cipher with our server: proves the
/// replacement ChaCha20-Poly1305 and AES-GCM code interoperates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openssh_client_interop() {
    let Some(ssh) = openssh_client() else {
        eprintln!("OpenSSH client not found, skipping");
        return;
    };
    let port = start_server("").await;
    let known = std::env::temp_dir().join(format!("shellport-test-known-{}", std::process::id()));
    for cipher in ["chacha20-poly1305@openssh.com", "aes256-gcm@openssh.com", "aes128-gcm@openssh.com", "aes256-ctr"] {
        // Windows' ssh.exe (9.5) now and then ends with status 0 and without
        // the output it was sent, or hangs after the channel closed: a race
        // of its own (it never happens with its debug log on, and the server
        // sends both every time). A cipher that does not work fails every
        // run, so one right answer out of a few proves it.
        let mut runs = Vec::new();
        for _ in 0..4 {
            let out = tokio::process::Command::new(&ssh)
                .args([
                    "-n",
                    "-p",
                    &port.to_string(),
                    "-c",
                    cipher,
                    "-o",
                    "StrictHostKeyChecking=no",
                    "-o",
                    &format!("UserKnownHostsFile={}", known.display()),
                    "-o",
                    "BatchMode=yes",
                    "-o",
                    "LogLevel=ERROR",
                    "-o",
                    "ConnectTimeout=10",
                    "tester@127.0.0.1",
                    INTEROP_COMMAND,
                ])
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let Ok(out) = tokio::time::timeout(Duration::from_secs(20), out).await else {
                runs.push("hung".to_string());
                continue;
            };
            let out = out.expect("ssh ran");
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            // the exit status comes through the encrypted channel like the
            // output; output that is there has to be right
            assert!(stdout.is_empty() || stdout.contains(&format!("ran:{INTEROP_COMMAND}")), "cipher {cipher}: stdout={stdout:?}");
            if out.status.code() == Some(INTEROP_STATUS as i32) {
                runs.clear();
                break;
            }
            runs.push(format!("status {:?} stdout={stdout:?} stderr={stderr:?}", out.status.code()));
        }
        assert!(runs.is_empty(), "cipher {cipher}: {runs:?}");
    }
    let _ = std::fs::remove_file(known);
}

/// An agent's status overview over a real SSH connection: the host is
/// trusted through a host certificate, the script runs in sh on "the host"
/// (here this machine), and the answer is read, judged, saved and compared.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_status_overview_over_ssh() {
    use crate::model::{Host, ItemData, KnownHost, SshConfig};
    let mut rng = russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    let now = unix_now();
    let mut server = TestServer::new("pw-status");
    server.run_commands = true;
    server.host_cert = Some(HostCert { ca: ca.clone(), principals: vec!["127.0.0.1".into()], valid_after: now - 60, valid_before: now + 3600 });
    let port = start_server_with(server).await;
    // a closed port stands for a switched-off machine
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    let mut vault = crate::store::Vault::empty();
    vault.put(None, ItemData::KnownHost(KnownHost { hostnames: "[127.0.0.1]:*".into(), key: crate::keys::public_key_line(ca.public_key()), cert_authority: true, ..Default::default() }));
    let ssh = |p: u16| SshConfig { port: Some(p), username: Some("tester".into()), password: Some("pw-status".into()), ..Default::default() };
    vault.put(None, ItemData::Host(Host { label: "box".into(), address: "127.0.0.1".into(), ssh: ssh(port), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "pi".into(), address: "127.0.0.1".into(), tags: vec!["may-be-off".into()], ssh: ssh(closed), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "nas".into(), address: "127.0.0.1".into(), ssh: ssh(closed), ..Default::default() }));
    let settings = crate::settings::Settings { agent_access: true, agent_all_hosts: true, agent_confirm: true, agent_sudo: false, ..Default::default() };
    let rt = tokio::runtime::Handle::current();
    let (bridge, _) = rejecting_bridge();
    let vault = Arc::new(vault);

    let run = move |args: serde_json::Value| {
        let (vault, settings, rt, bridge) = (vault.clone(), settings.clone(), rt.clone(), bridge.clone());
        std::thread::spawn(move || {
            let asked = std::sync::atomic::AtomicBool::new(false);
            let confirm = |_: &crate::agent::Ask| {
                asked.store(true, std::sync::atomic::Ordering::Relaxed);
                crate::agent::Answer::Allow
            };
            let cancel = Default::default();
            let env = crate::agent::ToolEnv { settings: &settings, vault: &vault, rt: &rt, bridge: &bridge, confirm: &confirm, via: "agent", cancel: &cancel };
            let out = crate::agent::run_tool(&env, "status_overview", &args);
            (out, asked.load(std::sync::atomic::Ordering::Relaxed))
        })
        .join()
        .unwrap()
    };
    let r2 = run.clone();
    let (out, asked) = tokio::task::spawn_blocking(move || r2(serde_json::json!({"checks": ["system", "storage", "services", "temperature"], "websites": false}))).await.unwrap();
    assert!(!asked, "a read-only overview asks nobody");
    assert!(!out.is_error, "{}", out.text);
    let v: serde_json::Value = serde_json::from_str(&out.text).unwrap();
    let hosts = v["hosts"].as_array().unwrap();
    let get = |name: &str| hosts.iter().find(|h| h["name"] == name).unwrap_or_else(|| panic!("{name} missing: {}", out.text)).clone();
    let b = get("box");
    assert!(["ok", "warning", "error"].contains(&b["status"].as_str().unwrap()), "{b}");
    assert!(b["metrics"]["uptime_s"].as_u64().is_some() && !b["metrics"]["kernel"].as_str().unwrap_or("").is_empty(), "{b}");
    assert_eq!(get("pi")["status"], "off", "may be off: ⚪");
    assert_eq!(get("nas")["status"], "offline");
    assert_eq!(v["totals"]["off"], 1);
    assert!(v["summary"].as_str().unwrap().starts_with("3 hosts:"), "{}", v["summary"]);

    // the second run is compared with the first, here as a table
    let (out, _) = tokio::task::spawn_blocking(move || run(serde_json::json!({"hosts": ["box", "nas"], "checks": ["system"], "format": "markdown"}))).await.unwrap();
    assert!(out.text.contains("| Host | Status | Uptime |"), "{}", out.text);
    assert!(out.text.contains("| nas | ❌ offline |"), "{}", out.text);
    assert!(!out.text.contains("| pi |"), "only the hosts asked for");
}

/// Hosts behind a jump host: the jump host answering is not enough. list_hosts
/// and status_overview ask the jump host to reach the host behind it, so a
/// switched-off machine there shows as offline (or off, when it may be off).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosts_behind_a_jump_host_are_checked_through_it() {
    use crate::model::{Host, ItemData, KnownHost, SshConfig};
    let mut rng = russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    let now = unix_now();
    let mut server = TestServer::new("pw-jump");
    server.run_commands = true;
    server.host_cert = Some(HostCert { ca: ca.clone(), principals: vec!["127.0.0.1".into()], valid_after: now - 60, valid_before: now + 3600 });
    let port = start_server_with(server).await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    let mut vault = crate::store::Vault::empty();
    vault.put(None, ItemData::KnownHost(KnownHost { hostnames: "[127.0.0.1]:*".into(), key: crate::keys::public_key_line(ca.public_key()), cert_authority: true, ..Default::default() }));
    let ssh = |p: u16, jumps: Vec<String>| SshConfig { port: Some(p), username: Some("tester".into()), password: Some("pw-jump".into()), jump_hosts: jumps, ..Default::default() };
    let nas = vault.put(None, ItemData::Host(Host { label: "nas".into(), address: "127.0.0.1".into(), ssh: ssh(port, vec![]), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "school-on".into(), address: "127.0.0.1".into(), ssh: ssh(port, vec![nas.clone()]), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "school-off".into(), address: "127.0.0.1".into(), tags: vec!["may-be-off".into()], ssh: ssh(closed, vec![nas.clone()]), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "school-down".into(), address: "127.0.0.1".into(), ssh: ssh(closed, vec![nas.clone()]), ..Default::default() }));
    let settings = crate::settings::Settings { agent_access: true, agent_all_hosts: true, ..Default::default() };
    let rt = tokio::runtime::Handle::current();
    let (bridge, _) = rejecting_bridge();
    let vault = Arc::new(vault);
    let run = move |tool: &'static str, args: serde_json::Value| {
        let (vault, settings, rt, bridge) = (vault.clone(), settings.clone(), rt.clone(), bridge.clone());
        std::thread::spawn(move || {
            let confirm = |_: &crate::agent::Ask| crate::agent::Answer::Allow;
            let cancel = Default::default();
            let env = crate::agent::ToolEnv { settings: &settings, vault: &vault, rt: &rt, bridge: &bridge, confirm: &confirm, via: "agent", cancel: &cancel };
            crate::agent::run_tool(&env, tool, &args)
        })
        .join()
        .unwrap()
    };
    let r2 = run.clone();
    let out = tokio::task::spawn_blocking(move || r2("list_hosts", serde_json::json!({}))).await.unwrap();
    let list: Vec<serde_json::Value> = serde_json::from_str(&out.text).unwrap_or_else(|_| panic!("{}", out.text));
    let host = |name: &str| list.iter().find(|h| h["name"] == name).unwrap().clone();
    assert_eq!(host("school-on")["reachable"], true, "{}", out.text);
    assert_eq!(host("school-down")["reachable"], false, "the jump host answers, the host behind it does not: {}", out.text);
    assert!(host("school-down")["reach_detail"].as_str().unwrap().contains("the jump host nas cannot reach"), "{}", out.text);

    let out = tokio::task::spawn_blocking(move || run("status_overview", serde_json::json!({"checks": ["system"], "websites": false}))).await.unwrap();
    let v: serde_json::Value = serde_json::from_str(&out.text).unwrap_or_else(|_| panic!("{}", out.text));
    let status = |name: &str| v["hosts"].as_array().unwrap().iter().find(|h| h["name"] == name).unwrap()["status"].as_str().unwrap().to_string();
    assert_ne!(status("school-on"), "offline");
    assert_eq!(status("school-off"), "off", "may be off: ⚪, not ❌");
    assert_eq!(status("school-down"), "offline");
}

/// The plugins against a real `sh` over a real SSH connection, in the order of
/// their specification: allowed once and then without asking, a hostile path,
/// a changed script or program, a read-only host, 20 MB unchanged, decline /
/// no answer / host off told apart, a run that is stopped, and the log.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plugins_do_what_was_allowed_and_nothing_else() {
    use crate::agent::{run_tool, Answer, Ask, ToolEnv};
    use crate::model::{Host, ItemData, KnownHost, SshConfig};
    use crate::plugins::{self, Grants};
    use crate::settings::{AgentLevel, Settings};
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    const PASSWORD: &str = "pw-plugins-secret";
    let mut rng = russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng);
    let ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
    let now = unix_now();
    let mut server = TestServer::new(PASSWORD);
    server.run_commands = true;
    server.host_cert = Some(HostCert { ca: ca.clone(), principals: vec!["127.0.0.1".into()], valid_after: now - 60, valid_before: now + 3600 });
    let port = start_server_with(server).await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    let work = std::env::temp_dir().join(format!("shellport-plugin-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let program = work.join("handler.sh");
    let handler_text = "#!/bin/sh\ncat\necho \"host=$SHELLPORT_HOST exit=$SHELLPORT_EXIT depth=$SHELLPORT_PARAM_DEPTH errors=$(cat \"$SHELLPORT_STDERR\")\"\n";
    std::fs::write(&program, handler_text).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

    let id = "e2ewiz";
    let dir = plugins::dir().join(id);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let slow_params = json!([{"name": "path", "type": "path"}]);
    let manifest = json!({
        "id": id, "name": "Speicherplatz",
        "actions": [
            {"id": "scan", "title": "Scan", "script": "scan.sh", "read_only": true,
             "params": [{"name": "path", "type": "path", "default": "/"}, {"name": "depth", "type": "integer", "default": 2, "min": 1, "max": 6, "local": true}],
             "handler": [program.to_str().unwrap()]},
            {"id": "dump", "title": "Dump", "script": "dump.sh", "params": slow_params},
            {"id": "slow", "title": "Slow", "script": "slow.sh", "timeout_seconds": 2, "params": slow_params},
            {"id": "wait", "title": "Wait", "script": "slow.sh", "timeout_seconds": 60, "params": slow_params}
        ]
    });
    std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    std::fs::write(dir.join("scan.sh"), "printf 'args=%s folder=%s\\n' \"$#\" \"$1\"\necho 'a message' >&2\n").unwrap();
    std::fs::write(dir.join("dump.sh"), "cat \"$1\"\n").unwrap();
    std::fs::write(dir.join("slow.sh"), "echo $$ > \"$1\"\nsleep 45\n").unwrap();

    let key = crate::crypto::random_key();
    let mut vault = crate::store::Vault::empty().with_local_key(key);
    vault.put(None, ItemData::KnownHost(KnownHost { hostnames: "[127.0.0.1]:*".into(), key: crate::keys::public_key_line(ca.public_key()), cert_authority: true, ..Default::default() }));
    let ssh = |p: u16| SshConfig { port: Some(p), username: Some("tester".into()), password: Some(PASSWORD.into()), ..Default::default() };
    let nas = vault.put(None, ItemData::Host(Host { label: "NAS".into(), address: "127.0.0.1".into(), ssh: ssh(port), ..Default::default() }));
    vault.put(None, ItemData::Host(Host { label: "Offline".into(), address: "127.0.0.1".into(), ssh: ssh(closed), ..Default::default() }));
    let settings = Settings { agent_access: true, agent_all_hosts: true, ..Default::default() };
    let rt = tokio::runtime::Handle::current();
    let (bridge, _) = rejecting_bridge();

    tokio::task::spawn_blocking(move || {
        let answer = Mutex::new(Answer::Deny);
        let asked: Mutex<Vec<Ask>> = Mutex::new(Vec::new());
        let confirm = |ask: &Ask| {
            asked.lock().unwrap().push(ask.clone());
            *answer.lock().unwrap()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let call_with = |settings: &Settings, action: &str, args: serde_json::Value| {
            let env = ToolEnv { settings, vault: &vault, rt: &rt, bridge: &bridge, confirm: &confirm, via: "agent", cancel: &cancel };
            run_tool(&env, &format!("plugin_{id}_{action}"), &args)
        };
        let call = |action: &str, args: serde_json::Value| call_with(&settings, action, args);
        let asks = || asked.lock().unwrap().len();
        let allow_always = |always: bool| {
            let p = plugins::find(id).unwrap();
            let mut g = plugins::load_grants(Some(key));
            g.set_up(&p);
            g.set_always(&p, &nas, always);
            plugins::save_grants(Some(key), &g).unwrap();
        };

        // nothing runs, and nobody is bothered, before the person set the plugin up
        let out = call("scan", json!({"host": "NAS"}));
        assert!(out.is_error && out.text.contains("is not set up"), "{}", out.text);
        assert_eq!(asks(), 0);
        assert!(plugins::tool::tools(&settings, &Grants::default()).iter().all(|t| !t.spec.name.contains(id)), "and it is not offered");

        let p = plugins::find(id).unwrap();
        let mut g = Grants::default();
        g.set_up(&p);
        plugins::save_grants(Some(key), &g).unwrap();
        let offered = plugins::tool::tools(&settings, &g);
        let scan = offered.iter().find(|t| t.spec.name == "plugin_e2ewiz_scan").expect("offered once set up");
        assert_eq!(scan.to_mcp()["annotations"]["readOnlyHint"], true);

        // 1. asked once, allowed always, then it answers without asking
        *answer.lock().unwrap() = Answer::Always;
        let out = call("scan", json!({"host": "NAS", "path": "/volume1"}));
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("args=1 folder=/volume1"), "a local parameter stays on this PC: {}", out.text);
        assert!(out.text.contains("host=NAS exit=0 depth=2 errors=a message"), "what the program on the PC gets: {}", out.text);
        assert_eq!(asks(), 1);
        let q = asked.lock().unwrap()[0].clone();
        let about = q.plugin.expect("the question is about a plugin");
        assert!(!about.changed && q.what.contains("printf") && about.program.ends_with("handler.sh"));
        *answer.lock().unwrap() = Answer::Deny;
        let out = call("scan", json!({"host": "NAS", "path": "/volume1"}));
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(asks(), 1, "no second question");

        // 2. a path that tries to be a command is only a path
        let broken = work.join("kaputt");
        let evil = format!("/a'; touch {} #", broken.display());
        let out = call("scan", json!({"host": "NAS", "path": evil}));
        assert!(out.text.contains(&format!("args=1 folder={evil}")), "{}", out.text);
        assert!(!broken.exists(), "the value was run as a command");
        let out = call("scan", json!({"host": "NAS", "path": "$(touch /tmp/no)", "depth": 2}));
        assert!(out.is_error && out.text.contains("starts with /"), "refused before connecting: {}", out.text);
        let out = call("scan", json!({"host": "NAS", "command": "id"}));
        assert!(out.is_error && out.text.contains("no parameter \"command\""), "{}", out.text);

        // 4. a read-only host refuses, until the person makes an exception for this plugin
        let mut read_only = settings.clone();
        read_only.agent_levels.insert(nas.clone(), AgentLevel::ReadOnly);
        let out = call_with(&read_only, "scan", json!({"host": "NAS"}));
        assert!(out.is_error && out.text.contains("is read only for agents"), "{}", out.text);
        let mut g = plugins::load_grants(Some(key));
        g.set_read_only_ok(&plugins::find(id).unwrap(), &nas, true);
        plugins::save_grants(Some(key), &g).unwrap();
        let out = call_with(&read_only, "scan", json!({"host": "NAS"}));
        assert!(!out.is_error, "{}", out.text);

        // 3. a changed script is asked about again, with the change
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(dir.join("scan.sh")).unwrap().write_all(b"echo 'one more line'\n").unwrap();
        let before = asks();
        let out = call("scan", json!({"host": "NAS"}));
        assert!(out.is_error && out.text.contains("declined"), "{}", out.text);
        assert_eq!(asks(), before + 1);
        let q = asked.lock().unwrap().last().unwrap().clone();
        let about = q.plugin.clone().unwrap();
        assert!(about.changed && about.script_changed && q.what.contains("+ echo 'one more line'"), "{}", q.what);
        // even an "always" allows a changed plugin for this one run only
        let approved = plugins::load_grants(Some(key));
        *answer.lock().unwrap() = Answer::Always;
        let out = call("scan", json!({"host": "NAS"}));
        assert!(!out.is_error && out.text.contains("one more line"), "{}", out.text);
        assert_eq!(plugins::load_grants(Some(key)), approved, "nothing was allowed for good");
        *answer.lock().unwrap() = Answer::Deny;
        let out = call("scan", json!({"host": "NAS"}));
        assert!(out.is_error && out.text.contains("declined"), "the next run asks again: {}", out.text);
        let before = asks() - 1;
        // and so is a changed program on this PC
        allow_always(true);
        let out = call("scan", json!({"host": "NAS"}));
        assert!(!out.is_error && asks() == before + 1, "{}", out.text);
        std::fs::write(&program, format!("{handler_text}# another program now\n")).unwrap();
        let out = call("scan", json!({"host": "NAS"}));
        assert!(out.is_error, "{}", out.text);
        assert_eq!(asks(), before + 2);
        let about = asked.lock().unwrap().last().unwrap().plugin.clone().unwrap();
        assert!(about.changed && !about.script_changed);
        allow_always(true);

        // 5. 20 MB arrive unchanged
        let big: Vec<u8> = (0..20 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let file = work.join("big.bin");
        std::fs::write(&file, &big).unwrap();
        let env = ToolEnv { settings: &settings, vault: &vault, rt: &rt, bridge: &bridge, confirm: &confirm, via: "program", cancel: &cancel };
        let given = [("path".to_string(), json!(file.to_str().unwrap()))].into();
        let done = plugins::run::run(&env, id, "dump", "NAS", &given, false, &cancel).expect("the big run");
        assert_eq!(done.exit, Some(0));
        assert!(done.stdout == big, "{} bytes came, {} were sent", done.stdout.len(), big.len());

        // 6. a no, no answer and a host that is off are three different messages
        allow_always(false);
        *answer.lock().unwrap() = Answer::Deny;
        let declined = call("scan", json!({"host": "NAS"}));
        *answer.lock().unwrap() = Answer::NoAnswer;
        let silent = call("scan", json!({"host": "NAS"}));
        let before = asks();
        let off = call("scan", json!({"host": "Offline"}));
        assert_eq!(asks(), before, "nobody is asked about a host that is off");
        assert!(declined.is_error && declined.text.contains("The person declined"), "{}", declined.text);
        assert!(silent.is_error && silent.text.contains("Time ran out: nobody answered"), "{}", silent.text);
        assert!(off.is_error && off.text.contains("Offline does not answer right now"), "{}", off.text);

        // a script that takes too long is stopped on the host, and so is a cancelled one
        allow_always(true);
        let gone = |pid_file: &std::path::Path| {
            let pid = std::fs::read_to_string(pid_file).expect("the script started");
            let stat = format!("/proc/{}/stat", pid.trim());
            for _ in 0..50 {
                match std::fs::read_to_string(&stat) {
                    Err(_) => return true,
                    Ok(s) if s.contains(") Z ") => return true,
                    Ok(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
            false
        };
        let pid_file = work.join("slow.pid");
        let t0 = Instant::now();
        let out = call("slow", json!({"host": "NAS", "path": pid_file.to_str().unwrap()}));
        assert!(out.is_error && out.text.contains("did not finish on NAS within 2 seconds"), "{}", out.text);
        assert!(t0.elapsed() < Duration::from_secs(30));
        assert!(gone(&pid_file), "the script still runs on the host");
        let pid_file = work.join("wait.pid");
        let stopper = {
            let (cancel, pid_file) = (cancel.clone(), pid_file.clone());
            std::thread::spawn(move || {
                for _ in 0..200 {
                    if std::fs::read_to_string(&pid_file).is_ok_and(|t| t.ends_with('\n')) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                cancel.store(true, Ordering::Relaxed);
            })
        };
        let out = call("wait", json!({"host": "NAS", "path": pid_file.to_str().unwrap()}));
        stopper.join().unwrap();
        assert!(out.is_error && out.text.contains("cancelled"), "{}", out.text);
        assert!(gone(&pid_file), "the cancelled script still runs on the host");
        cancel.store(false, Ordering::Relaxed);

        // 7. every run is in the log, the password is not
        let log = std::fs::read_to_string(crate::paths::data_dir().join("agent-log.jsonl")).unwrap();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains("plugin e2ewiz/")).collect();
        assert!(mine.len() >= 14, "{} lines:\n{}", mine.len(), mine.join("\n"));
        for part in ["path=/volume1", "exit 0", "declined by the person", "no answer from the person in time", "the host does not answer", "timed out", "refused:"] {
            assert!(mine.iter().any(|l| l.contains(part)), "{part} is not in the log:\n{}", mine.join("\n"));
        }
        assert!(!log.contains(PASSWORD));
        let _ = std::fs::remove_dir_all(work);
    })
    .await
    .unwrap();
}
