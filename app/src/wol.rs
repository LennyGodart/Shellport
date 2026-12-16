//! Wake-on-LAN: a "magic packet" (six 0xFF bytes and the card's MAC address sixteen
//! times) sent as a UDP broadcast wakes a sleeping computer whose network card was told to listen.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// Reads a MAC address in the usual spellings: `aa:bb:cc:dd:ee:ff`, `aa-bb-cc-dd-ee-ff`,
/// `aabb.ccdd.eeff` or `aabbccddeeff`.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(|c| !(c.is_ascii_hexdigit() || matches!(c, ':' | '-' | '.' | ' '))) {
        return None;
    }
    let hex: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, b) in mac.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(mac)
}

/// The MAC address the way it is usually written.
pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// The 102 bytes that wake the computer.
pub fn magic_packet(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xFFu8; 6];
    for _ in 0..16 {
        p.extend_from_slice(&mac);
    }
    p
}

/// The broadcast address of the host's /24 network, when its address is a plain IPv4 address.
pub fn directed_broadcast(address: &str) -> Option<Ipv4Addr> {
    let ip: Ipv4Addr = address.trim().parse().ok()?;
    let o = ip.octets();
    Some(Ipv4Addr::new(o[0], o[1], o[2], 255))
}

/// Sends the magic packet to the whole local network (and to the host's own /24 when it is
/// known). Returns how many sends worked; an error only when none did.
pub fn send(mac: [u8; 6], host_address: &str) -> std::io::Result<usize> {
    let packet = magic_packet(mac);
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    let mut targets: Vec<SocketAddr> = vec![SocketAddr::from(([255, 255, 255, 255], 9)), SocketAddr::from(([255, 255, 255, 255], 7))];
    if let Some(b) = directed_broadcast(host_address) {
        targets.push(SocketAddr::from((b, 9)));
    }
    let mut sent = 0;
    let mut last_error = None;
    for t in targets {
        match socket.send_to(&packet, t) {
            Ok(_) => sent += 1,
            Err(e) => last_error = Some(e),
        }
    }
    match (sent, last_error) {
        (0, Some(e)) => Err(e),
        _ => Ok(sent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_addresses_are_read_in_every_usual_spelling() {
        let want = Some([0xaa, 0xbb, 0xcc, 0x01, 0x02, 0x03]);
        for s in ["aa:bb:cc:01:02:03", "AA-BB-CC-01-02-03", "aabb.cc01.0203", "aabbcc010203", "  aa:bb:cc:01:02:03 "] {
            assert_eq!(parse_mac(s), want, "{s}");
        }
        for s in ["", "aa:bb:cc:01:02", "aa:bb:cc:01:02:03:04", "gg:bb:cc:01:02:03", "aa:bb:cc:01:02:0z", "not a mac"] {
            assert_eq!(parse_mac(s), None, "{s}");
        }
        assert_eq!(format_mac([0xaa, 0xbb, 0xcc, 1, 2, 3]), "aa:bb:cc:01:02:03");
    }

    #[test]
    fn the_magic_packet_has_the_right_shape() {
        let mac = [1, 2, 3, 4, 5, 6];
        let p = magic_packet(mac);
        assert_eq!(p.len(), 102);
        assert!(p[..6].iter().all(|b| *b == 0xFF));
        for i in 0..16 {
            assert_eq!(&p[6 + i * 6..12 + i * 6], &mac);
        }
    }

    #[test]
    fn the_directed_broadcast_comes_from_the_hosts_address() {
        assert_eq!(directed_broadcast("192.168.1.11"), Some(Ipv4Addr::new(192, 168, 1, 255)));
        assert_eq!(directed_broadcast("server.example.com"), None);
    }

    /// The packet really goes out: a local socket receives what `send` broadcasts to the
    /// limited-broadcast address is not testable everywhere, so the packet goes to a local port here.
    #[test]
    fn a_packet_arrives_over_udp() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mac = [9, 8, 7, 6, 5, 4];
        tx.send_to(&magic_packet(mac), rx.local_addr().unwrap()).unwrap();
        let mut buf = [0u8; 200];
        let (n, _) = rx.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &magic_packet(mac)[..]);
    }
}
