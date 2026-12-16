//! Reaching a host through an HTTP (CONNECT), SOCKS5 or SOCKS4a proxy.

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::model::{ProxyConfig, ProxyKind};

pub async fn connect_via(p: &ProxyConfig, host: &str, port: u16) -> std::io::Result<TcpStream> {
    let proxy_port = if p.port == 0 { p.kind.default_port() } else { p.port };
    let mut s = TcpStream::connect((p.host.trim(), proxy_port)).await?;
    let _ = s.set_nodelay(true);
    match p.kind {
        ProxyKind::Http => http_connect(&mut s, p, host, port).await?,
        ProxyKind::Socks5 => socks5_connect(&mut s, p, host, port).await?,
        ProxyKind::Socks4 => socks4a_connect(&mut s, p, host, port).await?,
    }
    Ok(s)
}

fn err(msg: impl Into<String>) -> std::io::Error {
    std::io::Error::other(msg.into())
}

async fn http_connect(s: &mut TcpStream, p: &ProxyConfig, host: &str, port: u16) -> std::io::Result<()> {
    let target = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Connection: Keep-Alive\r\n");
    if let Some(user) = p.username.as_deref().filter(|u| !u.is_empty()) {
        let cred = format!("{user}:{}", p.password.as_deref().unwrap_or(""));
        let enc = base64::engine::general_purpose::STANDARD.encode(cred);
        req.push_str(&format!("Proxy-Authorization: Basic {enc}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    // read the response head byte by byte so no tunnel data is consumed
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err(err("proxy response too long"));
        }
        let n = s.read(&mut b).await?;
        if n == 0 {
            return Err(err("proxy closed the connection"));
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status) {
        let first = text.lines().next().unwrap_or("").to_string();
        return Err(err(format!("proxy refused: {first}")));
    }
    Ok(())
}

async fn socks5_connect(s: &mut TcpStream, p: &ProxyConfig, host: &str, port: u16) -> std::io::Result<()> {
    let with_auth = p.username.as_deref().map(|u| !u.is_empty()).unwrap_or(false);
    if with_auth {
        s.write_all(&[5, 2, 0, 2]).await?;
    } else {
        s.write_all(&[5, 1, 0]).await?;
    }
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await?;
    if r[0] != 5 {
        return Err(err("not a SOCKS5 proxy"));
    }
    match r[1] {
        0 => {}
        2 => {
            let user = p.username.clone().unwrap_or_default();
            let pass = p.password.clone().unwrap_or_default();
            if user.len() > 255 || pass.len() > 255 {
                return Err(err("proxy credentials too long"));
            }
            let mut m = vec![1u8, user.len() as u8];
            m.extend_from_slice(user.as_bytes());
            m.push(pass.len() as u8);
            m.extend_from_slice(pass.as_bytes());
            s.write_all(&m).await?;
            let mut a = [0u8; 2];
            s.read_exact(&mut a).await?;
            if a[1] != 0 {
                return Err(err("proxy rejected the username or password"));
            }
        }
        _ => return Err(err("proxy needs an unsupported sign-in method")),
    }
    let mut req = vec![5u8, 1, 0];
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                req.push(1);
                req.extend_from_slice(&v4.octets());
            }
            std::net::IpAddr::V6(v6) => {
                req.push(4);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        if host.len() > 255 {
            return Err(err("host name too long"));
        }
        req.push(3);
        req.push(host.len() as u8);
        req.extend_from_slice(host.as_bytes());
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[1] != 0 {
        let reason = match head[1] {
            1 => "general failure",
            2 => "not allowed by rules",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "unknown error",
        };
        return Err(err(format!("proxy: {reason}")));
    }
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            l[0] as usize
        }
        _ => return Err(err("proxy sent a bad reply")),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest).await?;
    Ok(())
}

async fn socks4a_connect(s: &mut TcpStream, p: &ProxyConfig, host: &str, port: u16) -> std::io::Result<()> {
    let mut req = vec![4u8, 1];
    req.extend_from_slice(&port.to_be_bytes());
    let ip4 = host.parse::<std::net::Ipv4Addr>().ok();
    match ip4 {
        Some(ip) => req.extend_from_slice(&ip.octets()),
        None => req.extend_from_slice(&[0, 0, 0, 1]),
    }
    req.extend_from_slice(p.username.as_deref().unwrap_or("").as_bytes());
    req.push(0);
    if ip4.is_none() {
        req.extend_from_slice(host.as_bytes());
        req.push(0);
    }
    s.write_all(&req).await?;
    let mut r = [0u8; 8];
    s.read_exact(&mut r).await?;
    if r[1] != 0x5a {
        return Err(err("SOCKS4 proxy refused the connection"));
    }
    Ok(())
}
