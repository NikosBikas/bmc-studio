//! Real IPMI-over-LAN probing, used by "Discover IPMI Device".
//! Sends the RMCP/ASF presence ping (class 0x06) and the session-less
//! IPMI "Get Channel Authentication Capabilities" request (class 0x07)
//! to UDP port 623, exactly the port the original uses.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::Sender;
use std::time::Duration;

pub struct Found {
    pub ip: String,
    pub version: String,
    pub mac: String,
}

pub enum Msg {
    Hit(Found),
    Progress(usize, usize),
    Done,
}

fn twos(sum: u32) -> u8 {
    (0u32.wrapping_sub(sum) & 0xFF) as u8
}

fn asf_ping() -> Vec<u8> {
    vec![
        0x06, 0x00, 0xFF, 0x06, // RMCP header, class 6 = ASF
        0x00, 0x00, 0x11, 0xBE, // IANA
        0x80, // presence ping
        0x00, // message tag
        0x00, // reserved
        0x00, // data length
    ]
}

/// Session-less IPMI request: Get Channel Authentication Capabilities.
fn auth_caps() -> Vec<u8> {
    let mut ipmi = Vec::new();
    ipmi.push(0x20u8); // rsAddr, remote console
    ipmi.push(0x18u8); // netfn App (0x06 << 2)
    let s1: u32 = ipmi.iter().map(|b| *b as u32).sum();
    ipmi.push(twos(s1));
    ipmi.push(0x81u8); // rqAddr, BMC
    ipmi.push(0x04u8); // rqSeq 1, LUN 0
    ipmi.push(0x38u8); // cmd: Get Channel Auth Capabilities
    ipmi.push(0x0Eu8); // channel 14 = this channel
    ipmi.push(0x04u8); // requested privilege level
    let s2: u32 = ipmi[3..].iter().map(|b| *b as u32).sum();
    ipmi.push(twos(s2));

    let mut pkt = vec![0x06, 0x00, 0xFF, 0x07]; // class 7 = IPMI
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00]); // auth type, session seq
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // session id 0
    pkt.push((ipmi.len() & 0xFF) as u8);
    pkt.push((ipmi.len() >> 8) as u8);
    pkt.push(0x00); // pad
    pkt.extend_from_slice(&ipmi);
    pkt
}

fn parse_pong(buf: &[u8]) -> Option<String> {
    if buf.len() < 12 || buf[3] != 0x06 {
        return None;
    }
    let mac = if buf.len() >= 20 {
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            buf[14], buf[15], buf[16], buf[17], buf[18], buf[19]
        )
    } else {
        String::new()
    };
    Some(mac)
}

fn parse_version(buf: &[u8]) -> Option<String> {
    if buf.len() < 24 || buf[3] != 0x07 {
        return None;
    }
    // RMCP 4 + auth 1 + seq 4 + session 4 + len 2 + pad 1 = 16, then IPMI message
    let cc = buf.get(22)?;
    if *cc != 0 {
        return None;
    }
    let v = buf.get(23)?;
    Some(format!("{}.{}", v & 0x0F, (v >> 4) & 0x0F))
}

pub fn start(from: [u8; 4], to: [u8; 4], tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let a = u32::from_be_bytes(from);
        let b = u32::from_be_bytes(to);
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let count = (hi - lo + 1) as usize;
        let sock = match UdpSocket::bind("0.0.0.0:0") {
            Ok(s) => s,
            Err(_) => {
                let _ = tx.send(Msg::Done);
                return;
            }
        };
        let _ = sock.set_read_timeout(Some(Duration::from_millis(350)));
        let ping = asf_ping();
        let caps = auth_caps();
        let mut buf = [0u8; 512];
        for (i, raw) in (lo..=hi).enumerate() {
            let ip = Ipv4Addr::from(raw.to_be_bytes());
            let addr = SocketAddr::from((ip, crate::mechanics::DEFAULT_RMCP_PORT));
            let mut found = false;
            let mut mac = String::new();
            if sock.send_to(&ping, addr).is_ok() {
                if let Ok((n, _peer)) = sock.recv_from(&mut buf) {
                    if let Some(m) = parse_pong(&buf[..n]) {
                        found = true;
                        mac = m;
                    }
                }
            }
            let mut version = "IPMI 2.0".to_string();
            if sock.send_to(&caps, addr).is_ok() {
                if let Ok((n, _peer)) = sock.recv_from(&mut buf) {
                    if let Some(v) = parse_version(&buf[..n]) {
                        found = true;
                        version = format!("IPMI {}", v);
                    }
                }
            }
            if found {
                let _ = tx.send(Msg::Hit(Found {
                    ip: ip.to_string(),
                    version,
                    mac,
                }));
            }
            if i % 16 == 0 {
                let _ = tx.send(Msg::Progress(i, count));
            }
        }
        let _ = tx.send(Msg::Done);
    });
}

pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = s.trim().split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p.parse::<u8>().ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checksum_ok(msg: &[u8]) -> bool {
        msg.iter().map(|b| *b as u32).sum::<u32>() & 0xFF == 0
    }

    #[test]
    fn asf_ping_is_a_valid_rmcp_presence_ping() {
        let p = asf_ping();
        assert_eq!(p.len(), 12);
        assert_eq!(&p[0..4], &[0x06, 0x00, 0xFF, 0x06]);
        assert_eq!(&p[4..8], &[0x00, 0x00, 0x11, 0xBE]); // IANA
        assert_eq!(p[8], 0x80); // presence ping
    }

    #[test]
    fn auth_caps_request_has_correct_ipmi_checksums() {
        let pkt = auth_caps();
        assert_eq!(&pkt[0..4], &[0x06, 0x00, 0xFF, 0x07]);
        // session header: auth type, session seq, session id, length, pad
        assert_eq!(pkt[4], 0x00);
        let len = pkt[13] as usize | ((pkt[14] as usize) << 8);
        assert_eq!(len, 9);
        assert_eq!(pkt[15], 0x00);
        let ipmi = &pkt[16..16 + len];
        assert_eq!(ipmi[1], 0x18); // netfn App
        assert_eq!(ipmi[5], 0x38); // Get Channel Auth Capabilities
        assert!(checksum_ok(&ipmi[0..3]), "first checksum must complete to zero");
        assert!(checksum_ok(&ipmi[3..9]), "second checksum must complete to zero");
        assert_eq!(ipmi[6], 0x0E); // channel 14 = this channel
    }

    #[test]
    fn parses_a_presence_pong() {
        let mut buf = vec![0x06, 0x00, 0xFF, 0x06, 0x00, 0x00, 0x11, 0xBE, 0x40, 0x00, 0x00, 0x06];
        buf.extend_from_slice(&[0x81, 0x00, 0xAC, 0x1F, 0x6B, 0x3D, 0xEA, 0xCC]);
        buf.extend_from_slice(&[10, 147, 160, 7]);
        assert_eq!(parse_pong(&buf).unwrap(), "AC:1F:6B:3D:EA:CC");
    }

    #[test]
    fn parses_an_auth_caps_reply() {
        let mut buf = vec![0x06, 0x00, 0xFF, 0x07];
        buf.extend_from_slice(&[0x00, 0, 0, 0, 0]);
        buf.extend_from_slice(&[0, 0, 0, 0]); // session id
        buf.extend_from_slice(&[0x0A, 0x00, 0x00]);
        // IPMI response: rsAddr netfn csum rqAddr rqSeq cmd completion data...
        buf.extend_from_slice(&[0x81, 0x1C, 0x00, 0x20, 0x04, 0x38, 0x00, 0x02]);
        assert_eq!(parse_version(&buf).unwrap(), "2.0");
    }
}
