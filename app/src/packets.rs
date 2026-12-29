//! The packets inside the tunnel: reading and writing them, and which ones a relay should get.
use std::net::{Ipv4Addr, SocketAddrV4};

/// (from, to, content) of a whole IPv4 UDP packet.
pub fn read_udp(p: &[u8]) -> Option<(SocketAddrV4, SocketAddrV4, &[u8])> {
    if p.len() < 28 || p[0] >> 4 != 4 || p[9] != 17 || u16::from_be_bytes([p[6], p[7]]) & 0x3fff != 0 {
        return None;
    }
    let head = (p[0] & 15) as usize * 4;
    let u = p.get(head..)?;
    let len = u16::from_be_bytes([*u.get(4)?, *u.get(5)?]) as usize;
    let ip = |i: usize| Ipv4Addr::new(p[i], p[i + 1], p[i + 2], p[i + 3]);
    let port = |i: usize| u16::from_be_bytes([u[i], u[i + 1]]);
    Some((SocketAddrV4::new(ip(12), port(0)), SocketAddrV4::new(ip(16), port(2)), u.get(8..len)?))
}

pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u32;
    for part in parts {
        for w in part.chunks(2) {
            sum += u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)]) as u32;
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

pub fn write_udp(from: SocketAddrV4, to: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    let udp_len = (8 + data.len()) as u16;
    let mut p = vec![0x45, 0];
    p.extend((20 + udp_len).to_be_bytes());
    p.extend([0, 0, 0x40, 0, 64, 17, 0, 0]); // may not be split; 64 hops; UDP
    p.extend(from.ip().octets());
    p.extend(to.ip().octets());
    let sum = checksum(&[&p]);
    p[10..12].copy_from_slice(&sum.to_be_bytes());
    p.extend(from.port().to_be_bytes());
    p.extend(to.port().to_be_bytes());
    p.extend(udp_len.to_be_bytes());
    p.extend([0, 0]);
    p.extend(data);
    let sum = match checksum(&[&p[12..20], &[0, 17], &udp_len.to_be_bytes(), &p[20..]]) {
        0 => 0xffff,
        s => s,
    };
    p[26..28].copy_from_slice(&sum.to_be_bytes());
    p
}

/// Games and voice go to the server. DNS, clocks and QUIC (web pages over UDP) gain nothing
/// there; private addresses it cannot reach.
pub fn for_relay(to: &SocketAddrV4) -> bool {
    let (ip, port) = (to.ip(), to.port());
    let shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64; // a provider's own network
    !matches!(port, 53 | 123 | 443 | 853)
        && !(ip.is_private() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() || ip.is_unspecified() || shared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_relay_takes() {
        let to = |s: &str| for_relay(&s.parse().unwrap());
        assert!(to("3.120.0.9:9000") && to("8.8.8.8:3074") && to("162.249.72.5:5100"));
        assert!(!to("8.8.8.8:53") && !to("8.8.8.8:443") && !to("192.168.1.1:9000") && !to("100.64.0.1:9000") && !to("169.254.169.254:8000"));
    }
}
