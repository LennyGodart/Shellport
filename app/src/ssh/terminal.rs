//! Terminal sessions: SSH shells, the local shell (ConPTY), Telnet and
//! serial ports. Each session feeds a shared vt100 screen the UI draws.

use crate::lock::LockExt;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelMsg;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::{connect, ConnectPlan, Event, UiBridge};
use crate::model::EnvVar;

#[derive(Clone, Debug, PartialEq)]
pub enum TermStatus {
    Connecting(String),
    Connected,
    Closed(String),
    Failed(String),
}

pub struct TermState {
    pub parser: vt100::Parser,
    pub status: TermStatus,
    /// Raw output transcript (plain text, escape sequences removed).
    transcript: Option<std::fs::File>,
    strip: AnsiStripper,
    pub last_output: std::time::Instant,
    /// While the terminal is shared, everything it shows is copied here.
    pub tap: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    /// The screen size comes from elsewhere (a joined shared session), so
    /// the window does not resize it.
    pub fixed_size: bool,
    /// The session ended because the connection broke, not because the
    /// shell exited or the tab was closed (it may be reconnected).
    pub connection_lost: bool,
    /// Where the terminal's answers to the program's questions go (cursor
    /// position, terminal kind): the session's input. None for a joined
    /// session, where the sharing side answers.
    pub reply_to: Option<mpsc::WeakUnboundedSender<TermInput>>,
}

impl TermState {
    pub fn new(rows: u16, cols: u16, scrollback: usize, transcript: Option<std::fs::File>) -> Self {
        TermState {
            parser: vt100::Parser::new(rows.max(2), cols.max(10), scrollback),
            status: TermStatus::Connecting("Starting…".into()),
            transcript,
            strip: AnsiStripper::default(),
            last_output: std::time::Instant::now(),
            tap: None,
            fixed_size: false,
            connection_lost: false,
            reply_to: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        let replies = self.parser.take_replies();
        if !replies.is_empty() {
            if let Some(tx) = self.reply_to.as_ref().and_then(|w| w.upgrade()) {
                let _ = tx.send(TermInput::Data(replies));
            }
        }
        self.last_output = std::time::Instant::now();
        if let Some(f) = self.transcript.as_mut() {
            let plain = self.strip.strip(bytes);
            let _ = f.write_all(&plain);
        }
        if let Some(tap) = &self.tap {
            if tap.send(bytes.to_vec()).is_err() {
                self.tap = None;
            }
        }
    }

    /// Shows a message inside the terminal (dimmed, on its own line).
    /// Goes on with the screen of an earlier session to the same place (a
    /// reconnect): its history stays, the modes a program left behind are
    /// switched off, and a line says what happened.
    pub fn take_screen(&mut self, mut old: vt100::Parser, msg: &str) {
        old.process(RESET_FOR_NEW_SESSION);
        self.parser = old;
        self.notice(msg);
    }

    pub fn notice(&mut self, msg: &str) {
        let text = format!("\r\n\x1b[2m{msg}\x1b[0m\r\n");
        self.parser.process(text.as_bytes());
    }
}

/// What a new shell expects of a terminal that ran something else before:
/// the normal screen, no mouse reports, a visible cursor, normal cursor keys,
/// no bracketed paste, the whole screen scrolling and plain colours.
const RESET_FOR_NEW_SESSION: &[u8] =
    b"\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?25h\x1b[?1l\x1b[?2004l\x1b[r\x1b[0m";

pub enum TermInput {
    Data(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Close,
}

#[derive(Clone)]
pub struct TermHandle {
    pub state: Arc<Mutex<TermState>>,
    pub input: mpsc::UnboundedSender<TermInput>,
}

impl TermHandle {
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(TermInput::Data(bytes.into()));
    }
    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.input.send(TermInput::Resize { cols, rows });
    }
    pub fn close(&self) {
        let _ = self.input.send(TermInput::Close);
    }
    pub fn status(&self) -> TermStatus {
        self.state.locked().status.clone()
    }
}

fn set_status(state: &Arc<Mutex<TermState>>, s: TermStatus, bridge: &UiBridge) {
    state.locked().status = s;
    bridge.repaint();
}

pub struct ShellOptions {
    pub term_type: String,
    pub env: Vec<EnvVar>,
    pub agent_forwarding: bool,
    pub startup_script: Option<String>,
    /// Detect the OS after login and report it for this host id.
    pub detect_os_for: Option<String>,
}

/// Opens an SSH shell session.
pub fn spawn_ssh(rt: &tokio::runtime::Handle, state: Arc<Mutex<TermState>>, plan: ConnectPlan, opts: ShellOptions, bridge: UiBridge) -> TermHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<TermInput>();
    let handle = TermHandle { state: state.clone(), input: tx };
    state.locked().reply_to = Some(handle.input.downgrade());
    rt.spawn(async move {
        let st = state.clone();
        let b = bridge.clone();
        let progress: super::Progress = Arc::new(move |m: String| set_status(&st, TermStatus::Connecting(m), &b));
        let conn = tokio::select! {
            c = connect(&plan, &bridge, progress) => c,
            _ = wait_for_close(&mut rx) => {
                set_status(&state, TermStatus::Closed("Cancelled".into()), &bridge);
                return;
            }
        };
        let conn = match conn {
            Ok(c) => Arc::new(c),
            Err(e) => {
                state.locked().notice(&format!("Connection failed: {}", e.0));
                set_status(&state, TermStatus::Failed(e.0), &bridge);
                return;
            }
        };
        // signed in: the last step is the shell itself
        set_status(&state, TermStatus::Connecting("Opening the shell…".into()), &bridge);
        let setup = async {
            let ch = conn.handle.channel_open_session().await?;
            if opts.agent_forwarding {
                let _ = ch.agent_forward(false).await;
            }
            for e in &opts.env {
                let _ = ch.set_env(false, e.name.clone(), e.value.clone()).await;
            }
            let (rows, cols) = state.locked().parser.screen().size();
            ch.request_pty(false, &opts.term_type, cols as u32, rows as u32, 0, 0, &[]).await?;
            ch.request_shell(false).await?;
            Ok::<_, russh::Error>(ch)
        }
        .await;
        let ch = match setup {
            Ok(ch) => ch,
            Err(e) => {
                let msg = format!("The server refused a shell: {e}");
                state.locked().notice(&msg);
                set_status(&state, TermStatus::Failed(msg), &bridge);
                conn.close().await;
                return;
            }
        };
        set_status(&state, TermStatus::Connected, &bridge);

        if let Some(host_id) = opts.detect_os_for.clone() {
            let c = conn.clone();
            let b = bridge.clone();
            tokio::spawn(async move {
                if let Some(out) = c.exec_capture("cat /etc/os-release 2>/dev/null || uname -s", 16 * 1024).await {
                    if let Some(os) = super::parse_os(&out) {
                        b.send(Event::OsDetected { host_id, os });
                    }
                }
            });
        }

        let (mut read, write) = ch.split();
        if let Some(script) = opts.startup_script.clone().filter(|s| !s.trim().is_empty()) {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let mut s = script.replace("\r\n", "\n").replace('\n', "\r");
            if !s.ends_with('\r') {
                s.push('\r');
            }
            let _ = write.data(s.as_bytes()).await;
        }
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        // how it ends tells a broken connection (worth reconnecting) from a
        // shell that ended: an exit status means the shell finished; a
        // signal (TERM or HUP while the server shuts down) does not
        let mut got_exit = false;
        let mut got_signal = false;
        let (reason, lost) = loop {
            tokio::select! {
                msg = read.wait() => match msg {
                    Some(ChannelMsg::Data { data }) => {
                        state.locked().feed(&data);
                        bridge.repaint();
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        state.locked().feed(&data);
                        bridge.repaint();
                    }
                    Some(ChannelMsg::ExitSignal { .. }) => got_signal = true,
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        got_exit = true;
                        if exit_status != 0 {
                            state.locked().notice(&format!("Process exited with status {exit_status}"));
                        }
                    }
                    // the server closed the channel: the shell ended (some
                    // devices send no exit status), unless it was killed
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => {
                        let lost = got_signal && !got_exit;
                        break (if lost { "Connection lost" } else { "Connection closed" }.to_string(), lost);
                    }
                    // the connection went away under the channel
                    None => break (if got_exit { "Connection closed" } else { "Connection lost" }.to_string(), !got_exit),
                    _ => {}
                },
                input = rx.recv() => match input {
                    Some(TermInput::Data(bytes)) => {
                        if write.data(&bytes[..]).await.is_err() {
                            break ("Connection lost".to_string(), true);
                        }
                    }
                    Some(TermInput::Resize { cols, rows }) => {
                        let _ = write.window_change(cols as u32, rows as u32, 0, 0).await;
                    }
                    Some(TermInput::Close) | None => break ("Closed".to_string(), false),
                },
                _ = tick.tick() => {
                    if conn.handle.is_closed() {
                        break ("Connection lost".to_string(), !got_exit);
                    }
                }
            }
        };
        let _ = write.eof().await;
        conn.close().await;
        {
            let mut st = state.locked();
            st.notice(&reason);
            st.connection_lost = lost;
        }
        set_status(&state, TermStatus::Closed(reason), &bridge);
    });
    handle
}

async fn wait_for_close(rx: &mut mpsc::UnboundedReceiver<TermInput>) {
    loop {
        match rx.recv().await {
            Some(TermInput::Close) | None => return,
            _ => {}
        }
    }
}

/// Starts the local shell (PowerShell or cmd on Windows) in a pseudo console.
pub fn spawn_local(state: Arc<Mutex<TermState>>, shell: Option<String>, bridge: UiBridge) -> TermHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<TermInput>();
    let handle = TermHandle { state: state.clone(), input: tx };
    state.locked().reply_to = Some(handle.input.downgrade());
    // tells the loop below that the shell has exited
    let exited = handle.input.clone();
    std::thread::spawn(move || {
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        let (rows, cols) = state.locked().parser.screen().size();
        let pty = native_pty_system();
        let pair = match pty.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }) {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("Cannot open a local terminal: {e}");
                state.locked().notice(&msg);
                set_status(&state, TermStatus::Failed(msg), &bridge);
                return;
            }
        };
        let program = shell.filter(|s| !s.trim().is_empty()).unwrap_or_else(default_shell);
        let mut cmd = CommandBuilder::new(&program);
        if let Some(home) = dirs::home_dir() {
            cmd.cwd(home);
        }
        cmd.env("TERM", "xterm-256color");
        let child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Cannot start {program}: {e}");
                state.locked().notice(&msg);
                set_status(&state, TermStatus::Failed(msg), &bridge);
                return;
            }
        };
        drop(pair.slave);
        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                set_status(&state, TermStatus::Failed(e.to_string()), &bridge);
                return;
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                set_status(&state, TermStatus::Failed(e.to_string()), &bridge);
                return;
            }
        };
        set_status(&state, TermStatus::Connected, &bridge);
        // the shell may exit while nothing is typed: a thread waits for it
        // (the pseudo console keeps its output open until it is closed)
        let mut killer = child.clone_killer();
        let mut child = child;
        std::thread::spawn(move || {
            let _ = child.wait();
            let _ = exited.send(TermInput::Close);
        });
        let st = state.clone();
        let b = bridge.clone();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        st.locked().feed(&buf[..n]);
                        b.repaint();
                    }
                }
            }
        });
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                TermInput::Data(d) => {
                    if writer.write_all(&d).is_err() {
                        break;
                    }
                    let _ = writer.flush();
                }
                TermInput::Resize { cols, rows } => {
                    let _ = pair.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
                }
                TermInput::Close => break,
            }
        }
        let _ = killer.kill();
        drop(writer);
        drop(pair.master);
        let _ = reader_thread.join();
        state.locked().notice("Shell ended");
        set_status(&state, TermStatus::Closed("Shell ended".into()), &bridge);
    });
    handle
}

pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let ps = format!("{sys}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        if std::path::Path::new(&ps).exists() {
            return ps;
        }
        std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}

// ----- Telnet -----------------------------------------------------------------

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

/// Splits Telnet commands from data and produces the replies.
#[derive(Default)]
pub struct TelnetCodec {
    state: u8,
    sb: Vec<u8>,
    verb: u8,
    pub naws_on: bool,
}

impl TelnetCodec {
    /// Returns (data for the screen, bytes to send back).
    pub fn decode(&mut self, input: &[u8], term: &str, size: (u16, u16)) -> (Vec<u8>, Vec<u8>) {
        let mut data = Vec::new();
        let mut reply = Vec::new();
        for &b in input {
            match self.state {
                0 => {
                    if b == IAC {
                        self.state = 1;
                    } else {
                        data.push(b);
                    }
                }
                1 => match b {
                    IAC => {
                        data.push(IAC);
                        self.state = 0;
                    }
                    DO | DONT | WILL | WONT => {
                        self.verb = b;
                        self.state = 2;
                    }
                    SB => {
                        self.sb.clear();
                        self.state = 3;
                    }
                    _ => self.state = 0,
                },
                2 => {
                    let opt = b;
                    match (self.verb, opt) {
                        (DO, OPT_TTYPE) => reply.extend_from_slice(&[IAC, WILL, OPT_TTYPE]),
                        (DO, OPT_NAWS) => {
                            reply.extend_from_slice(&[IAC, WILL, OPT_NAWS]);
                            self.naws_on = true;
                            reply.extend_from_slice(&naws(size.0, size.1));
                        }
                        (DO, _) => reply.extend_from_slice(&[IAC, WONT, opt]),
                        (WILL, OPT_ECHO) | (WILL, OPT_SGA) => reply.extend_from_slice(&[IAC, DO, opt]),
                        (WILL, _) => reply.extend_from_slice(&[IAC, DONT, opt]),
                        _ => {}
                    }
                    self.state = 0;
                }
                3 => {
                    if b == IAC {
                        self.state = 4;
                    } else if self.sb.len() < 512 {
                        self.sb.push(b);
                    }
                }
                4 => {
                    if b == SE {
                        // TTYPE SEND -> TTYPE IS <term>
                        if self.sb.first() == Some(&OPT_TTYPE) && self.sb.get(1) == Some(&1) {
                            reply.extend_from_slice(&[IAC, SB, OPT_TTYPE, 0]);
                            reply.extend_from_slice(term.as_bytes());
                            reply.extend_from_slice(&[IAC, SE]);
                        }
                        self.state = 0;
                    } else {
                        self.sb.push(b);
                        self.state = 3;
                    }
                }
                _ => self.state = 0,
            }
        }
        (data, reply)
    }

    /// Escapes outgoing data (IAC doubled).
    pub fn encode(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len());
        for &b in input {
            out.push(b);
            if b == IAC {
                out.push(IAC);
            }
        }
        out
    }
}

pub fn naws(cols: u16, rows: u16) -> Vec<u8> {
    let mut v = vec![IAC, SB, OPT_NAWS];
    for b in cols.to_be_bytes().into_iter().chain(rows.to_be_bytes()) {
        v.push(b);
        if b == IAC {
            v.push(IAC);
        }
    }
    v.extend_from_slice(&[IAC, SE]);
    v
}

pub fn spawn_telnet(rt: &tokio::runtime::Handle, state: Arc<Mutex<TermState>>, address: String, port: u16, term: String, bridge: UiBridge) -> TermHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<TermInput>();
    let handle = TermHandle { state: state.clone(), input: tx };
    state.locked().reply_to = Some(handle.input.downgrade());
    rt.spawn(async move {
        set_status(&state, TermStatus::Connecting(format!("Connecting to {address}:{port}…")), &bridge);
        let sock = tokio::time::timeout(Duration::from_secs(20), tokio::net::TcpStream::connect((address.as_str(), port))).await;
        let sock = match sock {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let msg = format!("Cannot reach {address}:{port} ({e})");
                state.locked().notice(&msg);
                set_status(&state, TermStatus::Failed(msg), &bridge);
                return;
            }
            Err(_) => {
                set_status(&state, TermStatus::Failed("Timed out".into()), &bridge);
                return;
            }
        };
        set_status(&state, TermStatus::Connected, &bridge);
        let (mut r, mut w) = sock.into_split();
        let mut codec = TelnetCodec::default();
        let mut buf = vec![0u8; 16 * 1024];
        let reason = loop {
            tokio::select! {
                n = r.read(&mut buf) => match n {
                    Ok(0) | Err(_) => break "Connection closed".to_string(),
                    Ok(n) => {
                        let size = {
                            let s = state.locked();
                            let (rows, cols) = s.parser.screen().size();
                            (cols, rows)
                        };
                        let (data, reply) = codec.decode(&buf[..n], &term, size);
                        if !reply.is_empty() {
                            let _ = w.write_all(&reply).await;
                        }
                        if !data.is_empty() {
                            state.locked().feed(&data);
                            bridge.repaint();
                        }
                    }
                },
                input = rx.recv() => match input {
                    Some(TermInput::Data(d)) => {
                        if w.write_all(&TelnetCodec::encode(&d)).await.is_err() {
                            break "Connection closed".to_string();
                        }
                    }
                    Some(TermInput::Resize { cols, rows }) => {
                        if codec.naws_on {
                            let _ = w.write_all(&naws(cols, rows)).await;
                        }
                    }
                    Some(TermInput::Close) | None => break "Closed".to_string(),
                }
            }
        };
        state.locked().notice(&reason);
        set_status(&state, TermStatus::Closed(reason), &bridge);
    });
    handle
}

// ----- Serial -------------------------------------------------------------------

pub fn serial_ports() -> Vec<String> {
    serial2::SerialPort::available_ports()
        .map(|v| v.into_iter().map(|p| p.to_string_lossy().to_string()).collect())
        .unwrap_or_default()
}

pub fn spawn_serial(state: Arc<Mutex<TermState>>, port: String, baud: u32, bridge: UiBridge) -> TermHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<TermInput>();
    let handle = TermHandle { state: state.clone(), input: tx };
    state.locked().reply_to = Some(handle.input.downgrade());
    std::thread::spawn(move || {
        set_status(&state, TermStatus::Connecting(format!("Opening {port} at {baud} baud…")), &bridge);
        let opened = serial2::SerialPort::open(&port, |mut s: serial2::Settings| {
            s.set_raw();
            s.set_baud_rate(baud)?;
            s.set_char_size(serial2::CharSize::Bits8);
            s.set_stop_bits(serial2::StopBits::One);
            s.set_parity(serial2::Parity::None);
            s.set_flow_control(serial2::FlowControl::None);
            Ok(s)
        });
        let mut sp = match opened {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("Cannot open {port}: {e}");
                state.locked().notice(&msg);
                set_status(&state, TermStatus::Failed(msg), &bridge);
                return;
            }
        };
        let _ = sp.set_read_timeout(Duration::from_millis(200));
        let reader = match sp.try_clone() {
            Ok(r) => r,
            Err(e) => {
                set_status(&state, TermStatus::Failed(e.to_string()), &bridge);
                return;
            }
        };
        set_status(&state, TermStatus::Connected, &bridge);
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let alive2 = alive.clone();
        let st = state.clone();
        let b = bridge.clone();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while alive2.load(std::sync::atomic::Ordering::SeqCst) {
                match reader.read(&mut buf) {
                    Ok(0) => {}
                    Ok(n) => {
                        st.locked().feed(&buf[..n]);
                        b.repaint();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
            }
        });
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                TermInput::Data(d) => {
                    if sp.write_all(&d).is_err() {
                        break;
                    }
                }
                TermInput::Resize { .. } => {}
                TermInput::Close => break,
            }
        }
        alive.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = reader_thread.join();
        state.locked().notice("Port closed");
        set_status(&state, TermStatus::Closed("Port closed".into()), &bridge);
    });
    handle
}

// ----- transcript helper ----------------------------------------------------------

/// Removes escape sequences so transcripts are readable text.
#[derive(Default)]
pub struct AnsiStripper {
    state: u8,
}

impl AnsiStripper {
    pub fn strip(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len());
        for &b in input {
            match self.state {
                0 => match b {
                    0x1b => self.state = 1,
                    b'\r' => {}
                    0x07 | 0x08 => {}
                    _ => out.push(b),
                },
                1 => {
                    self.state = match b {
                        b'[' => 2,
                        b']' => 3,
                        b'(' | b')' | b'*' | b'+' => 5,
                        _ => 0,
                    }
                }
                2 => {
                    if (0x40..=0x7e).contains(&b) {
                        self.state = 0;
                    }
                }
                3 => {
                    if b == 0x07 {
                        self.state = 0;
                    } else if b == 0x1b {
                        self.state = 4;
                    }
                }
                4 => self.state = 0,
                5 => self.state = 0,
                _ => self.state = 0,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_negotiation() {
        let mut c = TelnetCodec::default();
        let input = [IAC, DO, OPT_TTYPE, b'h', b'i', IAC, WILL, OPT_ECHO, IAC, IAC, IAC, DO, 99];
        let (data, reply) = c.decode(&input, "xterm-256color", (80, 24));
        assert_eq!(data, vec![b'h', b'i', IAC]);
        assert_eq!(reply, vec![IAC, WILL, OPT_TTYPE, IAC, DO, OPT_ECHO, IAC, WONT, 99]);
        let (_, reply) = c.decode(&[IAC, SB, OPT_TTYPE, 1, IAC, SE], "vt100", (80, 24));
        assert_eq!(reply, [&[IAC, SB, OPT_TTYPE, 0][..], b"vt100", &[IAC, SE]].concat());
        assert_eq!(TelnetCodec::encode(&[1, IAC, 2]), vec![1, IAC, IAC, 2]);
    }

    /// The cursor moves and character sets full-screen programs (btop,
    /// htop, ncurses) use, which the parser was extended with.
    #[test]
    fn full_screen_sequences() {
        let mut p = vt100::Parser::new(6, 20, 0);
        // HVP: row 2, column 5
        p.process(b"\x1b[2;5fX");
        // REP: "a", "b" and the "b" repeated three more times
        p.process(b"\x1b[3;1Hab\x1b[3b");
        // DEC line drawing, then back to ASCII
        p.process(b"\x1b(0\x1b[4;1Hlqk\x1b(Bq");
        // CNL: start of the next line; HPA: column 3
        p.process(b"\x1b[1E\x1b[3`Z");
        let s = p.screen();
        assert_eq!(s.cell(1, 4).unwrap().contents(), "X");
        assert_eq!(s.contents_between(2, 0, 2, 5), "abbbb");
        assert_eq!(s.contents_between(3, 0, 3, 4), "┌─┐q");
        assert_eq!(s.cell(4, 2).unwrap().contents(), "Z");
    }

    /// Programs ask the terminal where the cursor is and what it is (the
    /// Windows pseudo console waits for the answer before it shows
    /// anything): the answers go back into the session's input.
    #[test]
    fn answers_go_back_to_the_program() {
        let mut st = TermState::new(24, 80, 100, None);
        let (tx, mut rx) = mpsc::unbounded_channel();
        st.reply_to = Some(tx.downgrade());
        st.feed(b"ab\r\ncd\x1b[6n\x1b[5n\x1b[c\x1b[>c\x1b[?6n");
        let Ok(TermInput::Data(answer)) = rx.try_recv() else { panic!("no answer") };
        assert_eq!(answer, b"\x1b[2;3R\x1b[0n\x1b[?62;22c\x1b[>1;10;0c");
        // a joined session (nowhere to answer) keeps nothing back
        st.reply_to = None;
        st.feed(b"\x1b[6n");
        assert!(st.parser.take_replies().is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn strip_ansi() {
        let mut s = AnsiStripper::default();
        assert_eq!(s.strip(b"\x1b[1;32mok\x1b[0m\r\n"), b"ok\n");
        assert_eq!(s.strip(b"\x1b]0;title\x07x"), b"x");
    }

    /// The local shell in a pseudo console (ConPTY on Windows): it starts,
    /// runs what is typed, and the tab ends when the shell exits.
    #[test]
    fn local_shell_runs_and_ends() {
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let state = Arc::new(Mutex::new(TermState::new(24, 80, 100, None)));
        let (tx, _rx) = std::sync::mpsc::channel();
        let handle = spawn_local(state.clone(), Some(shell.into()), UiBridge::new(tx, egui::Context::default()));
        let wait_for = |what: &dyn Fn(&TermState) -> bool| {
            for _ in 0..200 {
                if what(&state.locked()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(wait_for(&|s| s.status == TermStatus::Connected), "the shell did not start");
        handle.send(b"echo pty-$((6*7))-%PROMPT:~0,0%works\r".to_vec());
        // cmd prints "pty-$((6*7))-works", sh "pty-42-%PROMPT:~0,0%works":
        // either way the echo came back through the pseudo console
        assert!(
            wait_for(&|s| {
                let text = s.parser.screen().contents();
                text.contains("pty-$((6*7))-works") || text.contains("pty-42-")
            }),
            "no echo: {}",
            state.locked().parser.screen().contents()
        );
        handle.send(b"exit\r".to_vec());
        assert!(wait_for(&|s| matches!(s.status, TermStatus::Closed(_))), "the tab did not end with the shell");
    }
}
