//! Real IPMI-over-LAN probing, used by "Discover IPMI Devices".
//! Sends the RMCP/ASF presence ping (class 0x06) and the session-less
//! IPMI "Get Channel Authentication Capabilities" request (class 0x07)
//! to UDP port 623 of every address in the range at once, and collects
//! the answers as they come. The MAC address is read from this computer's
//! ARP table afterwards (the ping answer does not carry it).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Found {
    pub ip: String,
    /// "IPMI 2.0", or "IPMI" when only the presence ping was answered.
    pub version: String,
    /// From the ARP table; empty when the board is behind a router.
    pub mac: String,
    /// Maker guessed from the MAC address ("Supermicro"), or empty.
    pub vendor: String,
}

pub enum Msg {
    /// A board answered (sent again with more detail as it arrives).
    Hit(Found),
    /// Addresses asked so far, out of the total, and the last one asked.
    Progress(usize, usize, String),
    /// Finished (or stopped); how long it took, and why nothing could be
    /// sent, if that was the case.
    Done(Duration, Option<String>),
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
    ipmi.push(0x8Eu8); // channel 14 = this channel; bit 7 asks for the IPMI 2.0 data
    ipmi.push(0x04u8); // requested privilege level
    let s2: u32 = ipmi[3..].iter().map(|b| *b as u32).sum();
    ipmi.push(twos(s2));

    // IPMI 1.5 session header (what session-less requests use): auth type,
    // sequence, session id, then a one-byte length.
    let mut pkt = vec![0x06, 0x00, 0xFF, 0x07]; // class 7 = IPMI
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00]); // auth type none, session seq
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // session id 0
    pkt.push(ipmi.len() as u8);
    pkt.extend_from_slice(&ipmi);
    pkt
}

fn is_pong(buf: &[u8]) -> bool {
    buf.len() >= 12 && buf[3] == 0x06 && buf[8] == 0x40
}

/// "2.0" or "1.5" from a Get Channel Authentication Capabilities answer.
fn parse_version(buf: &[u8]) -> Option<String> {
    // RMCP 4 + auth type 1 + sequence 4 + session id 4 + length 1 = 14,
    // then rsAddr, netFn, checksum, rqAddr, rqSeq, cmd, completion code (20).
    if buf.len() < 25 || buf[3] != 0x07 || buf[19] != 0x38 || buf[20] != 0 {
        return None;
    }
    // Byte 22 bit 7: IPMI 2.0 data present; byte 24 bit 1: 2.0 sessions work.
    let v2 = buf[22] & 0x80 != 0 && buf[24] & 0x02 != 0;
    Some(if v2 { "2.0" } else { "1.5" }.into())
}

/// Scans `from..=to` in the background. Set `stop` to end it early.
pub fn start(from: [u8; 4], to: [u8; 4], tx: Sender<Msg>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let began = Instant::now();
        let a = u32::from_be_bytes(from);
        let b = u32::from_be_bytes(to);
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let total = (hi - lo + 1) as usize;
        let fail = |why: String| {
            let _ = tx.send(Msg::Done(began.elapsed(), Some(why)));
        };
        let sock = match UdpSocket::bind("0.0.0.0:0") {
            Ok(s) => s,
            Err(e) => return fail(format!("Could not open a network socket: {e}")),
        };
        let rx_sock = match sock.try_clone() {
            Ok(s) => s,
            Err(e) => return fail(format!("Could not open a network socket: {e}")),
        };
        // Never block: a send macOS holds back (while it asks for Local
        // Network permission, for one) must not freeze the scan or Stop.
        // The clone shares this setting, so the listener polls.
        if let Err(e) = sock.set_nonblocking(true) {
            return fail(format!("Could not set up the network socket: {e}"));
        }

        // Answers are read on their own thread while the requests go out.
        let sending = Arc::new(AtomicBool::new(true));
        let listener = {
            let tx = tx.clone();
            let sending = sending.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut seen: HashMap<Ipv4Addr, Found> = HashMap::new();
                let mut buf = [0u8; 512];
                let mut quiet_since: Option<Instant> = None;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if sending.load(Ordering::Relaxed) {
                        quiet_since = None;
                    } else if quiet_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(1500) {
                        break; // the last answers have had time to come back
                    }
                    let (n, peer) = match rx_sock.recv_from(&mut buf) {
                        Ok(r) => r,
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                    };
                    let IpAddr::V4(ip) = peer.ip() else { continue };
                    let raw = u32::from_be_bytes(ip.octets());
                    if raw < lo || raw > hi {
                        continue;
                    }
                    let version = parse_version(&buf[..n]);
                    if version.is_none() && !is_pong(&buf[..n]) {
                        continue;
                    }
                    let new = !seen.contains_key(&ip);
                    let f = seen.entry(ip).or_insert_with(|| Found {
                        ip: ip.to_string(),
                        version: "IPMI".into(),
                        mac: String::new(),
                        vendor: String::new(),
                    });
                    let mut changed = new;
                    if let Some(v) = version {
                        let v = format!("IPMI {v}");
                        if f.version != v {
                            f.version = v;
                            changed = true;
                        }
                    }
                    if f.mac.is_empty() {
                        if let Some(mac) = arp_mac(&ip) {
                            f.vendor = vendor_of(&mac).to_string();
                            f.mac = mac;
                            changed = true;
                        }
                    }
                    if changed {
                        let _ = tx.send(Msg::Hit(f.clone()));
                    }
                }
            })
        };

        // Two rounds, so a board that missed the first request still answers.
        let ping = asf_ping();
        let caps = auth_caps();
        let port = crate::mechanics::DEFAULT_RMCP_PORT;
        let (mut sent, mut refused) = (0usize, None::<std::io::Error>);
        let mut send = |pkt: &[u8], addr: SocketAddr| {
            for _ in 0..20 {
                match sock.send_to(pkt, addr) {
                    Ok(_) => {
                        sent += 1;
                        return;
                    }
                    // The send queue is full: give it a moment, then skip.
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    Err(e) => {
                        refused.get_or_insert(e);
                        return;
                    }
                }
            }
        };
        'rounds: for round in 0..2 {
            for (i, raw) in (lo..=hi).enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break 'rounds;
                }
                let ip = Ipv4Addr::from(raw.to_be_bytes());
                let addr = SocketAddr::from((ip, port));
                send(&ping, addr);
                send(&caps, addr);
                if i % 8 == 7 {
                    std::thread::sleep(Duration::from_millis(4)); // don't flood the network
                }
                if round == 0 && (i % 4 == 0 || i + 1 == total) {
                    let _ = tx.send(Msg::Progress(i + 1, total, ip.to_string()));
                }
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        sending.store(false, Ordering::Relaxed);
        let _ = listener.join();
        // Nothing went out at all: say why (macOS Local Network privacy, a
        // firewall, no network).
        let why = (sent == 0 && !stop.load(Ordering::Relaxed)).then(|| {
            let e = refused.map(|e| e.to_string()).unwrap_or_else(|| "the network did not accept the requests".into());
            if cfg!(target_os = "macos") {
                format!(
                    "Could not send to the network ({e}). Allow BMC Studio in System Settings → \
                     Privacy & Security → Local Network, then scan again."
                )
            } else {
                format!("Could not send to the network ({e}). Check the firewall and the network connection.")
            }
        });
        let _ = tx.send(Msg::Done(began.elapsed(), why));
    });
}

/// The range of this computer's own network (x.y.z.1 – x.y.z.254), from the
/// address it would use to reach the internet. Nothing is sent.
pub fn local_range() -> Option<(String, String)> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:53").ok()?;
    let IpAddr::V4(ip) = s.local_addr().ok()?.ip() else { return None };
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    let [a, b, c, _] = ip.octets();
    Some((format!("{a}.{b}.{c}.1"), format!("{a}.{b}.{c}.254")))
}

/// The MAC address the ARP table holds for `ip` (it is there once the board
/// has answered, if it is on the same network).
fn arp_mac(ip: &Ipv4Addr) -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Ok(t) = std::fs::read_to_string("/proc/net/arp") {
        let want = ip.to_string();
        for line in t.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.first() == Some(&want.as_str()) {
                return f.get(3).and_then(|m| normalise_mac(m));
            }
        }
    }
    let mut cmd = std::process::Command::new("arp");
    if cfg!(windows) {
        cmd.args(["-a", &ip.to_string()]);
    } else {
        cmd.args(["-n", &ip.to_string()]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().ok()?;
    mac_in_arp_output(&String::from_utf8_lossy(&out.stdout), &ip.to_string())
}

/// Finds the MAC on the line that names `ip` in `arp` output (macOS, Linux
/// and Windows spell it differently).
fn mac_in_arp_output(text: &str, ip: &str) -> Option<String> {
    let line = text.lines().find(|l| {
        l.split(|c: char| c.is_whitespace() || c == '(' || c == ')').any(|w| w == ip)
    })?;
    line.split_whitespace().find_map(normalise_mac)
}

/// "0:c:29:a:b:c", "00-0C-29-0A-0B-0C" or "00:0c:29:0a:0b:0c" → "00:0C:29:0A:0B:0C".
fn normalise_mac(word: &str) -> Option<String> {
    let parts: Vec<&str> = word.split(|c| c == ':' || c == '-').collect();
    if parts.len() != 6 || parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.chars().all(|c| c.is_ascii_hexdigit())) {
        return None;
    }
    let mac = parts.iter().map(|p| format!("{:0>2}", p.to_ascii_uppercase())).collect::<Vec<_>>().join(":");
    (mac != "00:00:00:00:00:00" && mac != "FF:FF:FF:FF:FF:FF").then_some(mac)
}

/// The maker, from the first half of the MAC address.
fn vendor_of(mac: &str) -> &'static str {
    const SUPERMICRO: &[&str] = &["00:25:90", "00:30:48", "0C:C4:7A", "AC:1F:6B", "3C:EC:EF", "7C:C2:55"];
    if SUPERMICRO.iter().any(|p| mac.starts_with(p)) {
        "Supermicro"
    } else {
        ""
    }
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
        assert_eq!(pkt[4], 0x00); // no authentication
        let len = pkt[13] as usize; // one-byte length in an IPMI 1.5 header
        assert_eq!(len, 9);
        assert_eq!(pkt.len(), 14 + len);
        let ipmi = &pkt[14..];
        assert_eq!(ipmi[1], 0x18); // netfn App
        assert_eq!(ipmi[5], 0x38); // Get Channel Auth Capabilities
        assert!(checksum_ok(&ipmi[0..3]), "first checksum must complete to zero");
        assert!(checksum_ok(&ipmi[3..9]), "second checksum must complete to zero");
        assert_eq!(ipmi[6], 0x8E); // this channel, asking for the IPMI 2.0 data
    }

    #[test]
    fn recognises_a_presence_pong() {
        let mut buf = vec![0x06, 0x00, 0xFF, 0x06, 0x00, 0x00, 0x11, 0xBE, 0x40, 0x00, 0x00, 0x10];
        buf.extend_from_slice(&[0, 0, 0x11, 0xBE, 0, 0, 0, 0, 0x81, 0, 0, 0, 0, 0, 0, 0]);
        assert!(is_pong(&buf));
        buf[8] = 0x80; // a ping, not an answer
        assert!(!is_pong(&buf));
    }

    #[test]
    fn reads_macs_from_arp_output() {
        let mac = "? (192.0.2.10) at c:c4:7a:00:00:01 on en0 ifscope [ethernet]";
        assert_eq!(mac_in_arp_output(mac, "192.0.2.10").unwrap(), "0C:C4:7A:00:00:01");
        let win = "\r\nInterface: 192.0.2.5 --- 0x7\r\n  Internet Address      Physical Address      Type\r\n  192.0.2.10        0c-c4-7a-00-00-01     dynamic\r\n";
        assert_eq!(mac_in_arp_output(win, "192.0.2.10").unwrap(), "0C:C4:7A:00:00:01");
        let linux = "192.0.2.10 ether 0c:c4:7a:00:00:01 C eth0";
        assert_eq!(mac_in_arp_output(linux, "192.0.2.10").unwrap(), "0C:C4:7A:00:00:01");
        assert_eq!(mac_in_arp_output("? (192.0.2.19) at (incomplete) on en0", "192.0.2.19"), None);
        assert_eq!(mac_in_arp_output(mac, "192.0.2.19"), None);
        assert_eq!(vendor_of("0C:C4:7A:00:00:01"), "Supermicro");
        assert_eq!(vendor_of("00:11:22:33:44:55"), "");
    }

    #[test]
    fn parses_an_auth_caps_reply() {
        // A Supermicro X10 board's real answer.
        let hex = "0600ff0700000000000000000010811c6320003800019604034553000072";
        let buf: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        assert_eq!(parse_version(&buf).unwrap(), "2.0");
        let mut old = buf.clone();
        old[22] = 0x16; // no IPMI 2.0 data: a 1.5 board
        assert_eq!(parse_version(&old).unwrap(), "1.5");
        let mut refused = buf.clone();
        refused[20] = 0xC1;
        assert_eq!(parse_version(&refused), None);
    }
}

/// `cargo test scan_real_range -- --ignored --nocapture` with
/// `SCAN_FROM` and `SCAN_TO` set: scans a real network and prints what answered.
#[cfg(test)]
mod real {
    #[test]
    #[ignore]
    fn scan_real_range() {
        let from = super::parse_ip(&std::env::var("SCAN_FROM").unwrap()).unwrap();
        let to = super::parse_ip(&std::env::var("SCAN_TO").unwrap()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::time::Instant::now();
        super::start(from, to, tx, Default::default());
        for msg in rx {
            match msg {
                super::Msg::Hit(f) => println!("{:.2}s hit {} {} mac={:?} {}", t.elapsed().as_secs_f32(), f.ip, f.version, f.mac, f.vendor),
                super::Msg::Progress(..) => {}
                super::Msg::Done(d, why) => {
                    println!("done in {:.2}s {why:?}", d.as_secs_f32());
                    break;
                }
            }
        }
    }
}
