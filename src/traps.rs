//! Trap Receiver: listens for the SNMP traps a BMC sends when an alert
//! policy fires, and decodes IPMI Platform Event Traps (PET) into the same
//! plain-language text as the event log.
//!
//! PET layout: IPMI Platform Event Trap Format specification v1.0 — SNMPv1
//! trap, enterprise 1.3.6.1.4.1.3183.1.1, generic trap 6, specific trap =
//! sensor type << 16 | event type << 8 | event offset (bit 7 of the offset
//! byte = deassertion; e.g. chassis intrusion is 356096 = 0x05_6F_00), and
//! one varbind
//! (1.3.6.1.4.1.3183.1.1.1) whose octet string holds GUID, sequence, time,
//! source, severity, sensor and event data.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 162;
const PET_ENTERPRISE: &[u32] = &[1, 3, 6, 1, 4, 1, 3183, 1, 1];

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    Oid(Vec<u32>),
    Null,
    Other(u8, Vec<u8>),
}

impl Value {
    pub fn text(&self) -> String {
        match self {
            Value::Int(i) => i.to_string(),
            Value::Bytes(b) if b.iter().all(|c| c.is_ascii_graphic() || *c == b' ') && !b.is_empty() => {
                String::from_utf8_lossy(b).to_string()
            }
            Value::Bytes(b) => b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "),
            Value::Oid(o) => oid_text(o),
            Value::Null => "null".into(),
            Value::Other(t, b) => format!("[tag {t:02X}] {} bytes", b.len()),
        }
    }
}

pub fn oid_text(o: &[u32]) -> String {
    o.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".")
}

/// One decoded trap.
#[derive(Clone, Debug, PartialEq)]
pub struct Trap {
    pub version: i64,
    pub community: String,
    pub enterprise: Vec<u32>,
    pub agent: String,
    pub generic: i64,
    pub specific: i64,
    pub varbinds: Vec<(Vec<u32>, Value)>,
}

/// A trap as the receiver window lists it.
#[derive(Clone, Debug)]
pub struct Received {
    pub time: String,
    pub from: String,
    pub severity: String,
    pub text: String,
}

// --- BER --------------------------------------------------------------------

struct Ber<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Ber<'a> {
    fn new(d: &'a [u8]) -> Self {
        Ber { d, p: 0 }
    }

    fn done(&self) -> bool {
        self.p >= self.d.len()
    }

    /// Tag and contents of the next element.
    fn next(&mut self) -> Option<(u8, &'a [u8])> {
        let tag = *self.d.get(self.p)?;
        let mut p = self.p + 1;
        let first = *self.d.get(p)?;
        p += 1;
        let len = if first & 0x80 == 0 {
            first as usize
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 4 {
                return None;
            }
            let mut l = 0usize;
            for _ in 0..n {
                l = (l << 8) | *self.d.get(p)? as usize;
                p += 1;
            }
            l
        };
        let body = self.d.get(p..p + len)?;
        self.p = p + len;
        Some((tag, body))
    }

    fn expect(&mut self, want: u8) -> Option<&'a [u8]> {
        match self.next()? {
            (t, b) if t == want => Some(b),
            _ => None,
        }
    }
}

fn int(b: &[u8]) -> i64 {
    if b.is_empty() || b.len() > 8 {
        return 0;
    }
    let mut v: i64 = if b[0] & 0x80 != 0 { -1 } else { 0 };
    for x in b {
        v = (v << 8) | *x as i64;
    }
    v
}

fn oid(b: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    if let Some(first) = b.first() {
        out.push((*first / 40) as u32);
        out.push((*first % 40) as u32);
    }
    let mut acc: u32 = 0;
    for x in b.iter().skip(1) {
        acc = (acc << 7) | (*x & 0x7f) as u32;
        if x & 0x80 == 0 {
            out.push(acc);
            acc = 0;
        }
    }
    out
}

fn value(tag: u8, b: &[u8]) -> Value {
    match tag {
        0x02 | 0x41 | 0x42 | 0x43 => Value::Int(int(b)),
        0x04 | 0x40 => Value::Bytes(b.to_vec()),
        0x06 => Value::Oid(oid(b)),
        0x05 => Value::Null,
        t => Value::Other(t, b.to_vec()),
    }
}

fn varbinds(b: &[u8]) -> Vec<(Vec<u32>, Value)> {
    let mut out = Vec::new();
    let mut list = Ber::new(b);
    while !list.done() {
        let Some(vb) = list.expect(0x30) else { break };
        let mut vb = Ber::new(vb);
        let Some(name) = vb.expect(0x06) else { break };
        let Some((t, v)) = vb.next() else { break };
        out.push((oid(name), value(t, v)));
    }
    out
}

/// Decodes an SNMPv1 Trap-PDU or an SNMPv2c Trap.
pub fn parse(packet: &[u8]) -> Option<Trap> {
    let mut top = Ber::new(packet);
    let msg = top.expect(0x30)?;
    let mut m = Ber::new(msg);
    let version = int(m.expect(0x02)?);
    let community = String::from_utf8_lossy(m.expect(0x04)?).to_string();
    let (tag, pdu) = m.next()?;
    let mut p = Ber::new(pdu);
    match tag {
        0xA4 => {
            let enterprise = oid(p.expect(0x06)?);
            let agent = p.expect(0x40).map(|a| a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".")).unwrap_or_default();
            let generic = int(p.expect(0x02)?);
            let specific = int(p.expect(0x02)?);
            let _time = p.next()?;
            let vbs = p.expect(0x30).map(varbinds).unwrap_or_default();
            Some(Trap { version, community, enterprise, agent, generic, specific, varbinds: vbs })
        }
        0xA7 => {
            let _req = p.next()?;
            let _err = p.next()?;
            let _idx = p.next()?;
            let vbs = p.expect(0x30).map(varbinds).unwrap_or_default();
            // snmpTrapOID.0 names the trap in v2c.
            let enterprise = vbs
                .iter()
                .find(|(n, _)| *n == [1, 3, 6, 1, 6, 3, 1, 1, 4, 1, 0])
                .and_then(|(_, v)| if let Value::Oid(o) = v { Some(o.clone()) } else { None })
                .unwrap_or_default();
            Some(Trap { version, community, enterprise, agent: String::new(), generic: 6, specific: 0, varbinds: vbs })
        }
        _ => None,
    }
}

/// The PET severity byte (IPMI PET spec table 3-3, bit flags).
fn pet_severity(b: u8) -> &'static str {
    match b {
        0x00 => "Unspecified",
        0x01 => "Monitor",
        0x02 => "Information",
        0x04 => "OK",
        0x08 => "Non-critical",
        0x10 => "Critical",
        0x20 => "Non-recoverable",
        _ => "Unknown",
    }
}

/// Plain text and severity for one trap.
pub fn describe(t: &Trap) -> (String, String) {
    let is_pet = t.enterprise.starts_with(PET_ENTERPRISE);
    if is_pet && t.generic == 6 {
        let spec = t.specific as u32;
        let sensor_type = ((spec >> 16) & 0xff) as u8;
        let event_type = ((spec >> 8) & 0xff) as u8;
        let offset = (spec & 0x0f) as u8;
        let deasserted = spec & 0x80 != 0;
        let data = t.varbinds.iter().find_map(|(_, v)| if let Value::Bytes(b) = v { Some(b.clone()) } else { None });
        // Varbind octets: GUID 0..16, sequence 16..18, time 18..22, UTC
        // offset 22..24, trap source 24, event source 25, severity 26,
        // sensor device 27, sensor number 28, entity 29, instance 30,
        // event data 31..39.
        let (severity, sensor, d2, d3) = match &data {
            Some(b) if b.len() >= 34 => (pet_severity(b[26]).to_string(), Some(b[28]), b[32], b[33]),
            _ => ("Unknown".into(), None, 0xff, 0xff),
        };
        let what = crate::event_text::describe(sensor_type, event_type, offset, d2, d3, deasserted);
        let sensor_text = sensor.map(|n| format!(" sensor #{n}")).unwrap_or_default();
        return (
            format!(
                "{}{}: {} - {}",
                crate::event_text::sensor_type_name(sensor_type),
                sensor_text,
                what,
                if deasserted { "Deassert" } else { "Assert" }
            ),
            severity,
        );
    }
    let generic = match t.generic {
        0 => "coldStart",
        1 => "warmStart",
        2 => "linkDown",
        3 => "linkUp",
        4 => "authenticationFailure",
        5 => "egpNeighborLoss",
        _ => "enterprise-specific",
    };
    let mut text = format!("{generic} {} (specific {})", oid_text(&t.enterprise), t.specific);
    for (n, v) in t.varbinds.iter().take(4) {
        text.push_str(&format!("; {} = {}", oid_text(n), v.text()));
    }
    (text, "Information".into())
}

/// A running receiver: a socket thread feeding a shared list.
pub struct Receiver {
    pub port: u16,
    pub list: Arc<Mutex<Vec<Received>>>,
    stop: Arc<AtomicBool>,
}

impl Receiver {
    pub fn start(port: u16) -> Result<Receiver, String> {
        let socket = UdpSocket::bind(("0.0.0.0", port)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!("port {port} needs administrator rights on this computer; try a port above 1024 and point the BMC's alert at it")
            } else {
                format!("cannot listen on UDP port {port}: {e}")
            }
        })?;
        socket.set_read_timeout(Some(Duration::from_millis(300))).map_err(|e| e.to_string())?;
        let list = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (l, s) = (list.clone(), stop.clone());
        std::thread::Builder::new()
            .name("trap-receiver".into())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                while !s.load(Ordering::SeqCst) {
                    let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
                    let (text, severity) = match parse(&buf[..n]) {
                        Some(t) => describe(&t),
                        None => (format!("{n} bytes that are not an SNMP trap"), "Unknown".into()),
                    };
                    if let Ok(mut v) = l.lock() {
                        v.insert(
                            0,
                            Received {
                                time: chrono::Local::now().format("%Y/%m/%d %H:%M:%S").to_string(),
                                from: from.ip().to_string(),
                                severity,
                                text,
                            },
                        );
                        v.truncate(1000);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Receiver { port, list, stop })
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        if body.len() < 128 {
            v.push(body.len() as u8);
        } else {
            v.push(0x81);
            v.push(body.len() as u8);
        }
        v.extend_from_slice(body);
        v
    }

    fn oid_bytes(o: &[u32]) -> Vec<u8> {
        let mut v = vec![(o[0] * 40 + o[1]) as u8];
        for n in &o[2..] {
            let mut stack = vec![(n & 0x7f) as u8];
            let mut x = n >> 7;
            while x > 0 {
                stack.push(0x80 | (x & 0x7f) as u8);
                x >>= 7;
            }
            stack.reverse();
            v.extend(stack);
        }
        v
    }

    /// A PET as a BMC sends it: power supply (0x08) sensor-specific (0x6F)
    /// offset 1 "failure detected", critical, sensor 0x52.
    fn pet() -> Vec<u8> {
        let specific: u32 = (0x08 << 16) | (0x6f << 8) | 0x01;
        let mut octets = vec![0u8; 39];
        octets[26] = 0x10; // critical
        octets[28] = 0x52;
        octets[31] = 0x01;
        octets[32] = 0xff;
        octets[33] = 0xff;
        let vb = tlv(0x30, &[tlv(0x06, &oid_bytes(&[1, 3, 6, 1, 4, 1, 3183, 1, 1, 1])), tlv(0x04, &octets)].concat());
        let mut spec = specific.to_be_bytes().to_vec();
        while spec.len() > 1 && spec[0] == 0 && spec[1] & 0x80 == 0 {
            spec.remove(0);
        }
        let pdu = [
            tlv(0x06, &oid_bytes(PET_ENTERPRISE)),
            tlv(0x40, &[192, 168, 20, 197]),
            tlv(0x02, &[6]),
            tlv(0x02, &spec),
            tlv(0x43, &[0]),
            tlv(0x30, &vb),
        ]
        .concat();
        tlv(0x30, &[tlv(0x02, &[0]), tlv(0x04, b"public"), tlv(0xA4, &pdu)].concat())
    }

    #[test]
    fn a_platform_event_trap_is_decoded_into_plain_text() {
        let t = parse(&pet()).expect("a trap");
        assert_eq!(t.community, "public");
        assert_eq!(t.agent, "192.168.20.197");
        assert_eq!(t.generic, 6);
        let (text, severity) = describe(&t);
        assert_eq!(severity, "Critical");
        assert!(text.starts_with("Power Supply sensor #82"), "{text}");
        assert!(text.to_lowercase().contains("fail"), "{text}");
        assert!(text.ends_with("Assert"));
    }

    #[test]
    fn a_generic_trap_names_its_kind() {
        let pdu = [
            tlv(0x06, &oid_bytes(&[1, 3, 6, 1, 4, 1, 99])),
            tlv(0x40, &[10, 0, 0, 1]),
            tlv(0x02, &[3]),
            tlv(0x02, &[0]),
            tlv(0x43, &[1]),
            tlv(0x30, &[]),
        ]
        .concat();
        let pkt = tlv(0x30, &[tlv(0x02, &[0]), tlv(0x04, b"x"), tlv(0xA4, &pdu)].concat());
        let (text, _) = describe(&parse(&pkt).unwrap());
        assert!(text.starts_with("linkUp"), "{text}");
    }

    #[test]
    fn the_well_known_chassis_intrusion_number_decodes() {
        let t = Trap {
            version: 0,
            community: "public".into(),
            enterprise: PET_ENTERPRISE.to_vec(),
            agent: String::new(),
            generic: 6,
            specific: 356096,
            varbinds: Vec::new(),
        };
        let (text, _) = describe(&t);
        assert!(text.starts_with("Physical Security"), "{text}");
    }

    #[test]
    fn garbage_is_not_a_trap() {
        assert!(parse(&[1, 2, 3]).is_none());
        assert!(parse(&[0x30, 0x05, 0x02, 0x01]).is_none());
    }

    #[test]
    fn negative_and_long_integers_decode() {
        assert_eq!(int(&[0xff]), -1);
        assert_eq!(int(&[0x00, 0x80]), 128);
        assert_eq!(oid(&oid_bytes(&[1, 3, 6, 1, 4, 1, 3183])), vec![1, 3, 6, 1, 4, 1, 3183]);
    }
}
