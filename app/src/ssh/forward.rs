//! Port-forwarding rules at run time: local (-L), remote (-R) and dynamic
//! SOCKS (-D) tunnels, each over its own SSH connection (with jump hosts and
//! proxies like any other connection) and reconnecting when it drops.

use crate::lock::LockExt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_util::sync::CancellationToken;

use super::{connect, ConnectPlan, Connection, Event, UiBridge};
use crate::model::{PfKind, PortForward};

/// Pending connections each listening socket queues.
const LISTEN_BACKLOG: u32 = 128;

/// Listens on every address the bind name resolves to ("localhost" gives
/// both 127.0.0.1 and ::1). If one of them cannot be opened the whole rule
/// fails.
async fn listen_all(bind: &str, port: u16) -> Result<Vec<TcpListener>, String> {
    let cannot = |what: &str, e: &dyn std::fmt::Display| format!("Port {what}:{port} cannot be opened ({e}).");
    let mut addrs: Vec<SocketAddr> = tokio::net::lookup_host((bind, port))
        .await
        .map_err(|e| cannot(bind, &e))?
        .collect();
    addrs.dedup();
    if addrs.is_empty() {
        return Err(cannot(bind, &"the name has no address"));
    }
    let mut out = Vec::new();
    for a in addrs {
        let socket = if a.is_ipv4() { TcpSocket::new_v4() } else { TcpSocket::new_v6() }
            .map_err(|e| cannot(&a.ip().to_string(), &e))?;
        socket.bind(a).map_err(|e| cannot(&a.ip().to_string(), &e))?;
        out.push(socket.listen(LISTEN_BACKLOG).map_err(|e| cannot(&a.ip().to_string(), &e))?);
    }
    Ok(out)
}

/// Accepts on all listeners until `stop` is cancelled; connections arrive
/// on the returned channel.
fn accept_all(
    listeners: Vec<TcpListener>,
    stop: CancellationToken,
) -> tokio::sync::mpsc::Receiver<(TcpStream, SocketAddr)> {
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    for listener in listeners {
        let tx = tx.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    acc = listener.accept() => match acc {
                        Ok(pair) => {
                            if tx.send(pair).await.is_err() {
                                break;
                            }
                        }
                        // e.g. too many open files: wait a moment, keep listening
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    },
                }
            }
        });
    }
    rx
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuleStatus {
    Stopped,
    Connecting(String),
    Running { connections: usize, detail: String },
    Failed(String),
}

impl RuleStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, RuleStatus::Connecting(_) | RuleStatus::Running { .. })
    }
}

pub struct RunningRule {
    pub cancel: CancellationToken,
}

fn report(bridge: &UiBridge, rule_id: &str, status: RuleStatus) {
    bridge.send(Event::ForwardStatus {
        rule_id: rule_id.to_string(),
        status,
    });
}

/// Starts a rule; it runs until the token is cancelled.
pub fn start(
    rt: &tokio::runtime::Handle,
    rule_id: String,
    rule: PortForward,
    plan: ConnectPlan,
    bridge: UiBridge,
) -> RunningRule {
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    rt.spawn(async move {
        let mut backoff = 5u64;
        loop {
            if token.is_cancelled() {
                break;
            }
            let id = rule_id.clone();
            let b = bridge.clone();
            let progress: super::Progress = Arc::new(move |m: String| report(&b, &id, RuleStatus::Connecting(m)));
            let conn = tokio::select! {
                _ = token.cancelled() => break,
                c = connect(&plan, &bridge, progress) => c,
            };
            let outcome = match conn {
                Ok(mut conn) => {
                    backoff = 5;
                    // Remote rules ask the server to listen before the
                    // connection is shared between tasks.
                    let remote = if rule.kind == PfKind::Remote {
                        Some(setup_remote(&mut conn, &rule).await)
                    } else {
                        None
                    };
                    let conn = Arc::new(conn);
                    let r = match remote {
                        Some(Err(e)) => Err(e),
                        Some(Ok(bound)) => run_remote(&rule_id, &rule, bound, conn.clone(), &bridge, &token).await,
                        None => run_rule(&rule_id, &rule, conn.clone(), &bridge, &token).await,
                    };
                    conn.close().await;
                    r
                }
                Err(e) => Err(e.0),
            };
            if token.is_cancelled() {
                break;
            }
            match outcome {
                Ok(()) => report(&bridge, &rule_id, RuleStatus::Connecting("Connection lost, reconnecting…".into())),
                Err(msg) => {
                    // listening problems will not fix themselves
                    if msg.starts_with("Port ") {
                        report(&bridge, &rule_id, RuleStatus::Failed(msg));
                        return;
                    }
                    report(
                        &bridge,
                        &rule_id,
                        RuleStatus::Connecting(format!("{msg} Retrying in {backoff} s…")),
                    );
                }
            }
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
            }
            backoff = (backoff * 2).min(60);
        }
        report(&bridge, &rule_id, RuleStatus::Stopped);
    });
    RunningRule { cancel }
}

/// Runs one connected session of a rule; Ok when the connection ended.
async fn run_rule(
    rule_id: &str,
    rule: &PortForward,
    conn: Arc<Connection>,
    bridge: &UiBridge,
    token: &CancellationToken,
) -> Result<(), String> {
    let counter = Arc::new(AtomicUsize::new(0));
    let bind = if rule.bind_address.trim().is_empty() {
        crate::model::DEFAULT_BIND_ADDRESS.to_string()
    } else {
        rule.bind_address.trim().to_string()
    };
    match rule.kind {
        PfKind::Local | PfKind::Dynamic => {
            let listeners = listen_all(&bind, rule.local_port).await?;
            // stops the accepting tasks (and frees the port) when this
            // connection ends, so a reconnect can listen again
            let stop = token.child_token();
            let _stop_on_return = stop.clone().drop_guard();
            let mut incoming = accept_all(listeners, stop);
            let detail = match rule.kind {
                PfKind::Local => format!("{}:{} → {}:{}", bind, rule.local_port, rule.dest_host, rule.dest_port),
                _ => format!("SOCKS on {}:{}", bind, rule.local_port),
            };
            report(bridge, rule_id, RuleStatus::Running { connections: 0, detail: detail.clone() });
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = token.cancelled() => return Ok(()),
                    _ = tick.tick() => {
                        if conn.handle.is_closed() {
                            return Ok(());
                        }
                    }
                    acc = incoming.recv() => {
                        let Some((sock, peer)) = acc else { return Ok(()) };
                        let _ = sock.set_nodelay(true);
                        let conn = conn.clone();
                        let counter = counter.clone();
                        let bridge = bridge.clone();
                        let rule_id = rule_id.to_string();
                        let detail = detail.clone();
                        let rule = rule.clone();
                        tokio::spawn(async move {
                            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                            report(&bridge, &rule_id, RuleStatus::Running { connections: n, detail: detail.clone() });
                            let _ = match rule.kind {
                                PfKind::Dynamic => socks_session(sock, peer, &conn).await,
                                _ => local_session(sock, peer, &rule, &conn).await,
                            };
                            let n = counter.fetch_sub(1, Ordering::SeqCst) - 1;
                            if !conn.handle.is_closed() {
                                report(&bridge, &rule_id, RuleStatus::Running { connections: n, detail });
                            }
                        });
                    }
                }
            }
        }
        PfKind::Remote => unreachable!("remote rules run through run_remote"),
    }
}

/// Asks the SSH server to listen for a remote rule; returns (bind, port).
async fn setup_remote(conn: &mut Connection, rule: &PortForward) -> Result<(String, u32), String> {
    let bind = if rule.bind_address.trim().is_empty() {
        "localhost".to_string()
    } else {
        rule.bind_address.trim().to_string()
    };
    let allocated = conn
        .handle
        .tcpip_forward(bind.clone(), rule.local_port as u32)
        .await
        .map_err(|e| format!("Port {} on the host cannot be opened ({e}).", rule.local_port))?;
    let port = if allocated == 0 { rule.local_port as u32 } else { allocated };
    conn.remote_forwards
        .locked()
        .insert(port, (rule.dest_host.clone(), rule.dest_port));
    Ok((bind, port))
}

async fn run_remote(
    rule_id: &str,
    rule: &PortForward,
    (bind, port): (String, u32),
    conn: Arc<Connection>,
    bridge: &UiBridge,
    token: &CancellationToken,
) -> Result<(), String> {
    report(
        bridge,
        rule_id,
        RuleStatus::Running {
            connections: 0,
            detail: format!("{}:{} on host → {}:{}", bind, port, rule.dest_host, rule.dest_port),
        },
    );
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = token.cancelled() => {
                let _ = conn.handle.cancel_tcpip_forward(bind.clone(), port).await;
                return Ok(());
            }
            _ = tick.tick() => {
                if conn.handle.is_closed() {
                    return Ok(());
                }
            }
        }
    }
}

async fn local_session(
    mut sock: TcpStream,
    peer: std::net::SocketAddr,
    rule: &PortForward,
    conn: &Connection,
) -> std::io::Result<()> {
    let ch = conn
        .handle
        .channel_open_direct_tcpip(
            rule.dest_host.clone(),
            rule.dest_port as u32,
            peer.ip().to_string(),
            peer.port() as u32,
        )
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let mut stream = ch.into_stream();
    tokio::io::copy_bidirectional(&mut sock, &mut stream).await?;
    Ok(())
}

/// Parses a SOCKS4/4a/5 CONNECT request; returns the target.
async fn socks_handshake(sock: &mut TcpStream) -> std::io::Result<(String, u16, u8)> {
    let mut ver = [0u8; 1];
    sock.read_exact(&mut ver).await?;
    match ver[0] {
        5 => {
            let mut n = [0u8; 1];
            sock.read_exact(&mut n).await?;
            let mut methods = vec![0u8; n[0] as usize];
            sock.read_exact(&mut methods).await?;
            if !methods.contains(&0) {
                sock.write_all(&[5, 0xff]).await?;
                return Err(std::io::Error::other("no supported auth method"));
            }
            sock.write_all(&[5, 0]).await?;
            let mut head = [0u8; 4];
            sock.read_exact(&mut head).await?;
            if head[1] != 1 {
                sock.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                return Err(std::io::Error::other("only CONNECT is supported"));
            }
            let host = match head[3] {
                1 => {
                    let mut a = [0u8; 4];
                    sock.read_exact(&mut a).await?;
                    std::net::Ipv4Addr::from(a).to_string()
                }
                3 => {
                    let mut l = [0u8; 1];
                    sock.read_exact(&mut l).await?;
                    let mut d = vec![0u8; l[0] as usize];
                    sock.read_exact(&mut d).await?;
                    String::from_utf8_lossy(&d).to_string()
                }
                4 => {
                    let mut a = [0u8; 16];
                    sock.read_exact(&mut a).await?;
                    std::net::Ipv6Addr::from(a).to_string()
                }
                _ => return Err(std::io::Error::other("bad address type")),
            };
            let mut p = [0u8; 2];
            sock.read_exact(&mut p).await?;
            Ok((host, u16::from_be_bytes(p), 5))
        }
        4 => {
            let mut head = [0u8; 7];
            sock.read_exact(&mut head).await?;
            let port = u16::from_be_bytes([head[1], head[2]]);
            let ip = [head[3], head[4], head[5], head[6]];
            // user id
            read_cstring(sock).await?;
            let host = if ip[0] == 0 && ip[1] == 0 && ip[2] == 0 && ip[3] != 0 {
                read_cstring(sock).await?
            } else {
                std::net::Ipv4Addr::from(ip).to_string()
            };
            Ok((host, port, 4))
        }
        _ => Err(std::io::Error::other("not a SOCKS request")),
    }
}

async fn read_cstring(sock: &mut TcpStream) -> std::io::Result<String> {
    let mut out = Vec::new();
    let mut b = [0u8; 1];
    loop {
        sock.read_exact(&mut b).await?;
        if b[0] == 0 {
            break;
        }
        if out.len() > 255 {
            return Err(std::io::Error::other("string too long"));
        }
        out.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&out).to_string())
}

async fn socks_session(mut sock: TcpStream, peer: SocketAddr, conn: &Connection) -> std::io::Result<()> {
    let (host, port, version) = socks_handshake(&mut sock).await?;
    // the server is told who really asked: the SOCKS client's address and port
    let ch = conn
        .handle
        .channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32)
        .await;
    match ch {
        Ok(ch) => {
            if version == 5 {
                sock.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            } else {
                sock.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0]).await?;
            }
            let mut stream = ch.into_stream();
            tokio::io::copy_bidirectional(&mut sock, &mut stream).await?;
            Ok(())
        }
        Err(e) => {
            if version == 5 {
                let _ = sock.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            } else {
                let _ = sock.write_all(&[0, 0x5b, 0, 0, 0, 0, 0, 0]).await;
            }
            Err(std::io::Error::other(e.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn socks5_parsing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            c.write_all(&[5, 1, 0]).await.unwrap();
            let mut r = [0u8; 2];
            c.read_exact(&mut r).await.unwrap();
            assert_eq!(r, [5, 0]);
            let mut req = vec![5, 1, 0, 3, 11];
            req.extend_from_slice(b"example.org");
            req.extend_from_slice(&443u16.to_be_bytes());
            c.write_all(&req).await.unwrap();
        });
        let (mut s, _) = listener.accept().await.unwrap();
        let (host, port, v) = socks_handshake(&mut s).await.unwrap();
        client.await.unwrap();
        assert_eq!((host.as_str(), port, v), ("example.org", 443, 5));
    }

    #[tokio::test]
    async fn socks4a_parsing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            let mut req = vec![4, 1];
            req.extend_from_slice(&22u16.to_be_bytes());
            req.extend_from_slice(&[0, 0, 0, 1]);
            req.extend_from_slice(b"me\0db.internal\0");
            c.write_all(&req).await.unwrap();
        });
        let (mut s, _) = listener.accept().await.unwrap();
        let (host, port, v) = socks_handshake(&mut s).await.unwrap();
        client.await.unwrap();
        assert_eq!((host.as_str(), port, v), ("db.internal", 22, 4));
    }
}
