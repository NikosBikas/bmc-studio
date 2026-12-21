//! IPMI 2.0 over LAN: the RMCP+ session layer.
//!
//! Everything here is written from the original's own packet code:
//!
//! * `IPMIView20.RAKPTalker` — the four RAKP messages, the key derivation and
//!   the three integrity-check values.
//! * `IPMIView20.RMCPPlus` — the session header, the payload type flags, the
//!   AES-CBC payload padding, the integrity trailer and the receive path.
//! * `IPMIView20.CSession` — the session sequence counters.
//! * `IPMIView20.CipherSuite` — the algorithm numbers and the 15 suite rows.
//!
//! It talks to a real BMC on UDP 623. The packet builders are covered by tests
//! that run a small BMC on a loopback socket (see `tests`).

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use md5::Md5;
use sha1::Sha1;

use crate::mechanics;

// RMCP header, `RMCP.RMCPHeader`
pub const RMCP_VERSION: u8 = 0x06;
pub const RMCP_RESERVED: u8 = 0x00;
pub const RMCP_SEQ: u8 = 0xff;
pub const RMCP_CLASS_IPMI: u8 = 0x07;

/// `RMCPPlus.SessionHeader.AuthType` once the session is up (0x06 = RMCP+).
pub const AUTH_TYPE_RMCP_PLUS: u8 = 0x06;

// Payload types, `RMCPPlus.PAYLOAD_*`
pub const PAYLOAD_IPMI: u8 = 0x00;
pub const PAYLOAD_SOL: u8 = 0x01;
pub const PAYLOAD_OPEN_REQUEST: u8 = 0x10;
pub const PAYLOAD_OPEN_RESPONSE: u8 = 0x11;
pub const PAYLOAD_RAKP_1: u8 = 0x12;
pub const PAYLOAD_RAKP_2: u8 = 0x13;
pub const PAYLOAD_RAKP_3: u8 = 0x14;
pub const PAYLOAD_RAKP_4: u8 = 0x15;

/// `RMCPPlus.sessionHeader.payLoadType` flags.
pub const PAYLOAD_ENCRYPTED: u8 = mechanics::PAYLOAD_ENCRYPTED;
pub const PAYLOAD_AUTHENTICATED: u8 = mechanics::PAYLOAD_AUTHENTICATED;

/// The BMC address the IPMI message is addressed to.
pub const BMC_ADDRESS: u8 = 0x20;
/// The console's own address (software id 0x81, as the LAN interface assigns).
pub const CONSOLE_ADDRESS: u8 = 0x81;

/// A session that has completed RAKP, ready for commands.
pub struct Client {
    socket: UdpSocket,
    pub addr: SocketAddr,
    pub host: String,
    timeout: Duration,
    retry: u32,
    pub suite: u8,
    auth: u8,
    integ: u8,
    conf: u8,
    session_id: u32,
    console_id: u32,
    seq: u32,
    rq_seq: u8,
    k1: Vec<u8>,
    k2: [u8; 16],
    password: Vec<u8>,
    /// The user name typed on the Login page: the RAKP messages carry it and
    /// the HMACs are computed over it.
    name: Vec<u8>,
    pub privilege: u8,
    pub rtt_ms: u128,
    /// When the board last answered a command (for the keep-alive).
    pub last_answer: Instant,
    /// Set while the session is being opened again after the board stopped
    /// answering, so the new login's own commands don't loop.
    relogging: bool,
    /// The LUN the next request goes to (see `command_lun`).
    lun: u8,
    /// SOL payloads that arrived while a command was waiting for its answer;
    /// [`Client::recv_sol`] hands them out before reading the socket again.
    sol_inbox: std::collections::VecDeque<Vec<u8>>,
    /// True when the SOL payload was activated with encryption, so the
    /// console's SOL packets must be encrypted too (IPMI 2.0 §24.1).
    sol_encrypted: bool,
    /// A second socket for SOL when the board asks for its payload on a port
    /// other than the session's (Activate Payload response, bytes 8..10).
    sol_socket: Option<UdpSocket>,
}

/// One SOL packet (IPMI 2.0 §15.9, table 15-2): packet sequence number
/// (1..15, 0 = an ACK-only packet), the sequence number being acknowledged,
/// the number of characters accepted from it, the operation/status byte and
/// the character data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SolPacket {
    pub seq: u8,
    pub ack_seq: u8,
    pub accepted: u8,
    /// Console → BMC: operation (0x40 NACK, 0x20 ring/WOR, 0x10 break,
    /// 0x08 CTS pause, 0x04 DCD/DSR deassert, 0x02/0x01 flush).
    /// BMC → console: status (0x40 NACK, 0x20 character transfer
    /// unavailable, 0x10 SOL deactivated, 0x08 transmit overrun, 0x04 break).
    pub op: u8,
    pub data: Vec<u8>,
}

/// SOL status bits the board sets in [`SolPacket::op`].
pub const SOL_NACK: u8 = 0x40;
pub const SOL_UNAVAILABLE: u8 = 0x20;
pub const SOL_DEACTIVATED: u8 = 0x10;

impl SolPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(4 + self.data.len());
        v.push(self.seq & 0x0f);
        v.push(self.ack_seq & 0x0f);
        v.push(self.accepted);
        v.push(self.op);
        v.extend_from_slice(&self.data);
        v
    }

    pub fn decode(b: &[u8]) -> Option<SolPacket> {
        if b.len() < 4 {
            return None;
        }
        Some(SolPacket {
            seq: b[0] & 0x0f,
            ack_seq: b[1] & 0x0f,
            accepted: b[2],
            op: b[3],
            data: b[4..].to_vec(),
        })
    }
}

/// What Activate Payload (NetFn App, cmd 0x48) answers for SOL.
#[derive(Clone, Debug)]
pub struct SolActivation {
    /// Largest SOL payload the board accepts from the console.
    pub inbound_max: u16,
    /// Largest SOL payload the board sends.
    pub outbound_max: u16,
    /// The UDP port the board wants SOL traffic on.
    pub port: u16,
    /// Whether the payload runs encrypted.
    pub encrypted: bool,
    /// True when another session's SOL had to be deactivated first.
    pub took_over: bool,
}

pub const CMD_ACTIVATE_PAYLOAD: u8 = 0x48;
pub const CMD_DEACTIVATE_PAYLOAD: u8 = 0x49;

/// The Activate Payload completion codes the original names
/// (`SOL20.activatePayLoad`; IPMI 2.0 table 24-2).
pub fn activate_payload_text(cc: u8) -> String {
    match cc {
        0x80 => "SOL is already active on another session (completion code 80h)".into(),
        0x81 => "SOL is disabled on this board (completion code 81h)".into(),
        0x82 => "the payload activation limit has been reached (completion code 82h)".into(),
        0x83 => "the board cannot activate SOL with encryption (completion code 83h)".into(),
        0x84 => "the board cannot activate SOL without encryption (completion code 84h)".into(),
        _ => completion_text(cc),
    }
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut mac = <Hmac<Md5> as Mac>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<sha2::Sha256> as Mac>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// The RAKP keyed hash for authentication algorithm `auth`
/// (1 HMAC-SHA1, 2 HMAC-MD5, 3 HMAC-SHA256; IPMI 2.0 table 13-17).
pub(crate) fn rakp_hmac(auth: u8, key: &[u8], data: &[u8]) -> Vec<u8> {
    match auth {
        1 => hmac_sha1(key, data).to_vec(),
        2 => hmac_md5(key, data).to_vec(),
        3 => hmac_sha256(key, data).to_vec(),
        _ => Vec::new(),
    }
}

/// Cipher suite 17 (RAKP-HMAC-SHA256, HMAC-SHA256-128, AES-CBC-128). The
/// original's table stops at 14, but X12/X13 boards offer 17 and some
/// firmware turns the SHA1 suites off; the algorithm numbers are IPMI 2.0
/// errata 4 / DCMI values, the same ipmitool uses.
pub const SUITE_SHA256: u8 = 17;

fn suite_row(suite: u8) -> Option<[u8; 3]> {
    if suite == SUITE_SHA256 {
        return Some([3, 4, 1]);
    }
    mechanics::CIPHER_SUITES.get(suite as usize).copied()
}

/// RMCP+ open-session status codes that mean "not this cipher suite".
fn suite_refused(err: &str) -> bool {
    ["04h", "05h", "10h", "11h"]
        .iter()
        .any(|c| err.contains(&format!("status code {c}")))
}

fn md5_of(data: &[u8]) -> [u8; 16] {
    use md5::Digest;
    let mut h = Md5::new();
    h.update(data);
    h.finalize().into()
}

/// The password buffer `RMCPPlus.finalSignAuthCode_MD5_128` uses: 20 bytes,
/// the first `min(len, 16)` of them the password (its `UserPassword` is 16
/// bytes wide, `PasswordLength` the number of characters typed).
fn padded_password(password: &[u8]) -> [u8; 20] {
    let mut p = [0u8; 20];
    let n = password.len().min(16);
    p[..n].copy_from_slice(&password[..n]);
    p
}

/// AES-CBC-128 of an IPMI payload: random IV, then the payload, then the
/// original's padding — bytes 1, 2, 3… and a final byte holding the pad size
/// (`RMCPPlus.encryptPayLoad_AES_CBC_128`).
pub fn aes_encrypt_payload(key: &[u8; 16], payload: &[u8]) -> Vec<u8> {
    let pad = if (payload.len() + 1) % 16 == 0 {
        0
    } else {
        16 - (payload.len() + 1) % 16
    };
    let mut plain = Vec::with_capacity(payload.len() + pad + 1);
    plain.extend_from_slice(payload);
    for i in 0..pad {
        plain.push((i + 1) as u8);
    }
    plain.push(pad as u8);

    let mut iv = [0u8; 16];
    for (i, b) in iv.iter_mut().enumerate() {
        *b = iv_byte(i);
    }
    let mut buf = plain.clone();
    let ct = cbc::Encryptor::<aes::Aes128>::new(key.into(), (&iv).into())
        .encrypt_padded_mut::<NoPadding>(&mut buf, plain.len())
        .expect("padded to a block boundary");
    let mut out = Vec::with_capacity(16 + ct.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(ct);
    out
}

fn iv_byte(i: usize) -> u8 {
    // A random IV per packet; the caller cannot use a fixed one because two
    // identical commands must not produce identical packets.
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};
    thread_local! {
        static STATE: Cell<u64> = Cell::new(0);
    }
    STATE.with(|s| {
        let mut v = s.get();
        if v == 0 {
            v = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
                | 1;
        }
        let mut sum = 0u64;
        for _ in 0..=(i / 8) {
            v ^= v << 13;
            v ^= v >> 7;
            v ^= v << 17;
            sum = v.wrapping_add(sum);
        }
        s.set(v);
        (v >> ((i % 8) * 8)) as u8
    })
}

/// Inverse of [`aes_encrypt_payload`]: IV first, pad size as the last byte.
pub fn aes_decrypt_payload(key: &[u8; 16], body: &[u8]) -> Option<Vec<u8>> {
    if body.len() < 32 || (body.len() - 16) % 16 != 0 {
        return None;
    }
    let (iv, ct) = body.split_at(16);
    let mut buf = ct.to_vec();
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into())
        .decrypt_padded_mut::<NoPadding>(&mut buf)
        .ok()?;
    let last = *plain.last()?;
    let pad = if last <= 15 { last as usize } else { 0 };
    if pad + 1 > plain.len() {
        return Some(plain.to_vec());
    }
    Some(plain[..plain.len() - pad - 1].to_vec())
}

/// `RMCPPlus.SessionHeader` — 10 bytes after the four-byte RMCP header.
pub(crate) fn session_header(payload_type: u8, session_id: u32, seq: u32) -> [u8; 10] {
    let mut h = [0u8; 10];
    h[0] = AUTH_TYPE_RMCP_PLUS;
    h[1] = payload_type;
    h[2..6].copy_from_slice(&session_id.to_le_bytes());
    h[6..10].copy_from_slice(&seq.to_le_bytes());
    h
}

fn assemble(payload_type: u8, session_id: u32, seq: u32, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(16 + body.len());
    p.extend_from_slice(&[RMCP_VERSION, RMCP_RESERVED, RMCP_SEQ, RMCP_CLASS_IPMI]);
    p.extend_from_slice(&session_header(payload_type, session_id, seq));
    p.extend_from_slice(&(body.len() as u16).to_le_bytes());
    p.extend_from_slice(body);
    p
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

impl Client {
    /// Opens the session: Open Session Request, RAKP Message 1, check Message
    /// 2, answer with Message 3, check Message 4 (`RAKPTalker.openSession`).
    ///
    /// If the board refuses the chosen suite (status 04h/05h/10h/11h), the
    /// other common Supermicro suite is tried once: 17 after a SHA1/MD5 suite,
    /// 3 after 17.
    pub fn open(
        host: &str,
        user: &str,
        password: &str,
        suite: u8,
        timeout: Duration,
        retry: u32,
    ) -> Result<Client, String> {
        let mut c = match Self::open_suite(host, user, password, suite, timeout, retry) {
            Err(e) if suite_refused(&e) => {
                let other = if suite == SUITE_SHA256 { 3 } else { SUITE_SHA256 };
                Self::open_suite(host, user, password, other, timeout, retry)
                    .map_err(|e2| format!("{e} (cipher suite {suite}); suite {other}: {e2}"))?
            }
            r => r?,
        };
        // A new session runs at User level until it asks for more (IPMI 2.0
        // §22.18, Set Session Privilege Level; ipmitool does the same after
        // every lanplus login). Power and user changes need Operator/Admin.
        // Best effort: a user without that right keeps the session as is.
        let want = if (1..=5).contains(&c.privilege) { c.privilege } else { 4 };
        if c.command(0x06, 0x3b, &[want]).is_ok() {
            c.privilege = want;
        }
        c.learn_service_ports(host);
        Ok(c)
    }

    /// A board reached on its own IPMI port (a lab or virtual board, several
    /// on one computer) keeps its web and console on their own ports too:
    /// ask it once with the Supermicro port command (service 1 web, 2
    /// console) and remember the answer. Boards on the usual port 623 are
    /// never asked.
    fn learn_service_ports(&mut self, host: &str) {
        let Some((_, port)) = explicit_port(host) else { return };
        if port == mechanics::DEFAULT_RMCP_PORT || SERVICE_PORTS.lock().unwrap().contains_key(host.trim()) {
            return;
        }
        let mut ask = |service: u8| {
            self.command(0x30, 0x70, &[0x67, 0x00, service])
                .ok()
                .filter(|d| d.len() >= 2)
                .map(|d| u16::from_le_bytes([d[0], d[1]]))
                .filter(|p| *p != 0)
        };
        let ports = ServicePorts { web: ask(1), console: ask(2) };
        SERVICE_PORTS.lock().unwrap().insert(host.trim().to_string(), ports);
    }

    fn open_suite(
        host: &str,
        user: &str,
        password: &str,
        suite: u8,
        timeout: Duration,
        retry: u32,
    ) -> Result<Client, String> {
        let addr = resolve(host)?;
        let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let socket = UdpSocket::bind(bind).map_err(|e| format!("cannot open a UDP socket: {e}"))?;
        socket
            .set_read_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        socket.connect(addr).map_err(|e| e.to_string())?;

        let row = suite_row(suite).ok_or_else(|| format!("there is no cipher suite {suite}"))?;
        let (auth, integ, conf) = (row[0], row[1], row[2]);
        if conf == 2 || conf == 3 {
            return Err(format!(
                "cipher suite {suite} uses {}, which this build does not carry (suites 3, 8 and 12 with AES-CBC-128 work)",
                mechanics::CONFIDENTIALITY_NAMES[conf as usize]
            ));
        }

        let mut c = Client {
            socket,
            addr,
            host: host.to_string(),
            timeout,
            retry,
            suite,
            auth,
            integ,
            conf,
            session_id: 0,
            console_id: (now_ms() as u32) & 0x00ff_ffff | 1,
            seq: 0,
            rq_seq: 0,
            k1: Vec::new(),
            k2: [0u8; 16],
            password: password.as_bytes().to_vec(),
            name: user.as_bytes().to_vec(),
            privilege: mechanics::DEFAULT_PRIVILEGE,
            rtt_ms: 0,
            last_answer: Instant::now(),
            relogging: false,
            lun: 0,
            sol_inbox: std::collections::VecDeque::new(),
            sol_encrypted: false,
            sol_socket: None,
        };

        // --- Open Session Request ------------------------------------------
        let mut body = Vec::with_capacity(32);
        body.push(1); // message tag
        body.push(c.privilege);
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&c.console_id.to_le_bytes());
        body.extend_from_slice(&[0, 0, 0, 8, auth, 0, 0, 0]);
        body.extend_from_slice(&[1, 0, 0, 8, integ, 0, 0, 0]);
        body.extend_from_slice(&[2, 0, 0, 8, conf, 0, 0, 0]);
        let pkt = assemble(PAYLOAD_OPEN_REQUEST, 0, 0, &body);
        let resp = c.exchange(&pkt, PAYLOAD_OPEN_RESPONSE)?;
        // Payload body only: tag 0, status 1, max privilege 2, one reserved
        // byte, remote console session id 4…8, managed session id 8…12.
        // A refusal is only 8 bytes (no algorithm records), so the status is
        // read before the length check.
        if resp.len() >= 2 && resp[1] != 0 {
            return Err(format!("RMCP+ status: {}", status_text(resp[1])));
        }
        if resp.len() < 12 {
            return Err("the open-session answer was too short".into());
        }
        let max_priv = resp[2];
        c.session_id = u32::from_le_bytes([resp[8], resp[9], resp[10], resp[11]]);
        if c.session_id == 0 {
            return Err("the BMC answered with session id 0".into());
        }

        // --- RAKP Message 1 --------------------------------------------------
        let rand_c: [u8; 16] = random_bytes();
        let mut m1 = Vec::new();
        m1.push(1); // message tag
        m1.extend_from_slice(&[0, 0, 0]);
        m1.extend_from_slice(&c.session_id.to_le_bytes());
        m1.extend_from_slice(&rand_c);
        m1.push(c.privilege);
        m1.extend_from_slice(&[0, 0]);
        m1.push(c.name.len() as u8);
        m1.extend_from_slice(&c.name);
        let pkt = assemble(PAYLOAD_RAKP_1, 0, 0, &m1);
        let resp = c.exchange(&pkt, PAYLOAD_RAKP_2)?;
        // tag 0, status 1, max privilege 2, reserved 3, remote console session
        // id 4…8, managed system random number 8…24, GUID 24…40, key exchange
        // authentication code 40….
        if resp.len() >= 2 && resp[1] != 0 {
            return Err(format!("RAKP Message 2 refused: {}", status_text(resp[1])));
        }
        if resp.len() < 40 {
            return Err("RAKP Message 2 was too short".into());
        }
        let mut rand_m = [0u8; 16];
        rand_m.copy_from_slice(&resp[8..24]);
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&resp[24..40]);
        let code_len = match auth {
            1 => 20,
            2 => 16,
            3 => 32,
            _ => 0,
        };
        let key_exchange = resp.get(40..40 + code_len).unwrap_or(&[]).to_vec();

        // The key exchange authentication code: password HMAC over
        // console id, managed session id, both random numbers, the GUID,
        // the privilege and the user name (`checkRAKPMessage2HMAC`).
        let mut plain = Vec::new();
        plain.extend_from_slice(&c.console_id.to_le_bytes());
        plain.extend_from_slice(&c.session_id.to_le_bytes());
        plain.extend_from_slice(&rand_c);
        plain.extend_from_slice(&rand_m);
        plain.extend_from_slice(&guid);
        plain.push(c.privilege);
        plain.push(c.name.len() as u8);
        plain.extend_from_slice(&c.name);
        if auth != 0 {
            let expect = rakp_hmac(auth, &c.password, &plain);
            if expect != key_exchange {
                return Err(
                    "the BMC's key exchange value did not match: the password is probably wrong"
                        .into(),
                );
            }
        }

        // --- Session integrity key and the two derived keys -----------------
        let mut sik_plain = Vec::new();
        sik_plain.extend_from_slice(&rand_c);
        sik_plain.extend_from_slice(&rand_m);
        sik_plain.push(c.privilege);
        sik_plain.push(c.name.len() as u8);
        sik_plain.extend_from_slice(&c.name);
        let sik = rakp_hmac(auth, &c.password, &sik_plain);

        // --- RAKP Message 3 --------------------------------------------------
        let mut m3_plain = Vec::new();
        m3_plain.extend_from_slice(&rand_m);
        m3_plain.extend_from_slice(&c.console_id.to_le_bytes());
        m3_plain.push(c.privilege);
        m3_plain.push(c.name.len() as u8);
        m3_plain.extend_from_slice(&c.name);
        let m3_code = rakp_hmac(auth, &c.password, &m3_plain);
        let mut m3 = Vec::new();
        m3.push(1);
        m3.push(0);
        m3.extend_from_slice(&[0, 0]);
        m3.extend_from_slice(&c.session_id.to_le_bytes());
        m3.extend_from_slice(&m3_code);
        let pkt = assemble(PAYLOAD_RAKP_3, 0, 0, &m3);
        let resp = c.exchange(&pkt, PAYLOAD_RAKP_4)?;
        // tag 0, status 1, two reserved bytes, console session id 4…8, then
        // the integrity check value.
        if resp.len() < 8 {
            return Err("RAKP Message 4 was too short".into());
        }
        if resp[1] != 0 {
            return Err(format!("RAKP Message 4 refused: {}", status_text(resp[1])));
        }

        // Message 4's integrity check value (`checkRAKPMessage4HMAC`).
        if auth != 0 {
            let mut v = Vec::new();
            v.extend_from_slice(&rand_c);
            v.extend_from_slice(&c.session_id.to_le_bytes());
            v.extend_from_slice(&guid);
            let expect = rakp_hmac(auth, &sik, &v);
            let got = resp[8..].to_vec();
            let n = if auth == 1 { 12 } else { 16 };
            if got.len() < n || expect[..n] != got[..n] {
                return Err("RAKP Message 4 failed its integrity check".into());
            }
        }

        // K1 (integrity) and K2 (confidentiality), `calculateK1`/`calculateK2`.
        let ones = [1u8; 20];
        let twos = [2u8; 20];
        let (k1, k2) = match auth {
            1 => {
                let k1 = hmac_sha1(&sik, &ones);
                let k2 = hmac_sha1(&sik, &twos);
                let k1v = if integ == 1 {
                    k1.to_vec()
                } else {
                    k1[..16].to_vec()
                };
                (k1v, k2[..16].to_vec())
            }
            2 => {
                let k1 = hmac_md5(&sik, &ones);
                let k2 = hmac_md5(&sik, &twos);
                let k1v = if integ == 2 { k1.to_vec() } else { k1.to_vec() };
                (k1v, k2.to_vec())
            }
            3 => {
                // Same 20-byte constants as SHA1 (ipmitool lanplus_crypt.c).
                let k1 = hmac_sha256(&sik, &ones);
                let k2 = hmac_sha256(&sik, &twos);
                (k1.to_vec(), k2[..16].to_vec())
            }
            _ => (Vec::new(), Vec::new()),
        };
        c.k1 = k1;
        if k2.len() >= 16 {
            c.k2.copy_from_slice(&k2[..16]);
        }
        c.privilege = max_priv.max(1);
        // The first session packet carries sequence number 1; 0 is never
        // used once the session is active (IPMI 2.0 §6.12.13, ipmitool).
        c.seq = 0;
        Ok(c)
    }

    /// The next outbound session sequence number, skipping 0.
    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.seq = 1;
        }
        self.seq
    }

    /// Wraps one IPMI message for the active session: encryption, the
    /// managed system's session id, the next sequence number and the
    /// integrity trailer.
    fn seal(&mut self, msg: &[u8]) -> Vec<u8> {
        let encrypted = self.conf == 1;
        self.seal_payload(PAYLOAD_IPMI, msg, encrypted)
    }

    /// [`Client::seal`] for any payload type: `encrypt` asks for AES-CBC-128
    /// (only honoured when the session negotiated it).
    fn seal_payload(&mut self, payload_type: u8, msg: &[u8], encrypt: bool) -> Vec<u8> {
        let encrypted = encrypt && self.conf == 1;
        let body = if encrypted {
            aes_encrypt_payload(&self.k2, msg)
        } else {
            msg.to_vec()
        };
        let mut flags = payload_type & 0x3f;
        if encrypted {
            flags |= PAYLOAD_ENCRYPTED;
        }
        if self.integ != 0 {
            flags |= PAYLOAD_AUTHENTICATED;
        }
        let seq = self.next_seq();
        let mut pkt = assemble(flags, self.session_id, seq, &body);
        if self.integ != 0 {
            // Pad so that everything from the auth type up to and including
            // the pad length and next header bytes is a multiple of 4;
            // no pad when it already is.
            let pad = (4 - (pkt.len() - 4 + 2) % 4) % 4;
            pkt.extend(std::iter::repeat(0xff).take(pad));
            pkt.push(pad as u8);
            pkt.push(0x07);
            let code = self.integrity_code(&pkt[4..]);
            pkt.extend_from_slice(&code);
        }
        pkt
    }

    fn exchange(&mut self, pkt: &[u8], want_type: u8) -> Result<Vec<u8>, String> {
        let mut last = String::from("the BMC did not answer");
        for _ in 0..=self.retry {
            let started = Instant::now();
            self.socket
                .send(pkt)
                .map_err(|e| format!("cannot send to {}: {e}", self.addr))?;
            let mut buf = [0u8; 2048];
            loop {
                match self.socket.recv(&mut buf) {
                    Ok(n) => {
                        let got = &buf[..n];
                        if got.len() < 16 {
                            continue;
                        }
                        if got[5] != want_type {
                            continue;
                        }
                        self.rtt_ms = started.elapsed().as_millis();
                        // Reply payload starts after the 16-byte header.
                        return Ok(got[16..n].to_vec());
                    }
                    Err(e) => {
                        last = match e.kind() {
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                                let step = match want_type {
                                    PAYLOAD_OPEN_RESPONSE => "the Open Session Request",
                                    PAYLOAD_RAKP_2 => "RAKP Message 1",
                                    _ => "RAKP Message 3",
                                };
                                format!("no answer from {} to {step} within {:?}", self.addr, self.timeout)
                            }
                            _ => e.to_string(),
                        };
                        break;
                    }
                }
            }
        }
        Err(last)
    }

    /// Sends one IPMI command and returns its data bytes (the completion code
    /// already checked). Retries like `IPMIInterfaceConfig.retry`.
    pub fn command(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<Vec<u8>, String> {
        let body = self.request(netfn, cmd, data)?;
        parse_ipmi_message(&body).map_err(|e| {
            crate::store::log(&format!("{} netfn {netfn:#04x} cmd {cmd:#04x} data {}: {e}", self.host, hex(data)));
            e
        })
    }

    /// Like [`Client::command`], but hands back the completion code with the
    /// data instead of turning a non-zero one into an error.
    pub fn command_cc(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<(u8, Vec<u8>), String> {
        let body = self.request(netfn, cmd, data)?;
        split_ipmi_message(&body)
    }

    /// Sends one request; when the board stops answering (a BMC closes an
    /// idle session after about a minute, or it restarted) the session is
    /// opened again once with the same login and the request repeated.
    /// Failures go to the diagnostic log (`store::log`).
    fn request(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<Vec<u8>, String> {
        match self.request_once(netfn, cmd, data) {
            Ok(r) => Ok(r),
            Err(e) if e.starts_with("no answer") && !self.relogging && self.session_id != 0 => {
                crate::store::log(&format!("{} netfn {netfn:#04x} cmd {cmd:#04x}: {e}; logging in again", self.host));
                self.relogging = true;
                let fresh = Client::open(
                    &self.host,
                    &String::from_utf8_lossy(&self.name),
                    &String::from_utf8_lossy(&self.password),
                    self.suite,
                    self.timeout,
                    self.retry,
                );
                self.relogging = false;
                match fresh {
                    Ok(c) => {
                        let lun = self.lun;
                        *self = c;
                        self.lun = lun;
                        self.request_once(netfn, cmd, data).map_err(|e2| {
                            crate::store::log(&format!("{} netfn {netfn:#04x} cmd {cmd:#04x} after new login: {e2}", self.host));
                            e2
                        })
                    }
                    Err(e2) => {
                        crate::store::log(&format!("{} new login failed: {e2}", self.host));
                        Err(format!("{e} (logging in again failed: {e2})"))
                    }
                }
            }
            Err(e) => {
                crate::store::log(&format!("{} netfn {netfn:#04x} cmd {cmd:#04x}: {e}", self.host));
                Err(e)
            }
        }
    }

    /// Like [`Client::command`], addressed to one of the BMC's LUNs (0…3).
    /// Sensors whose SDR names another owner LUN must be read there.
    pub fn command_lun(&mut self, netfn: u8, lun: u8, cmd: u8, data: &[u8]) -> Result<Vec<u8>, String> {
        self.lun = lun & 0x03;
        let r = self.command(netfn, cmd, data);
        self.lun = 0;
        r
    }

    fn request_once(&mut self, netfn: u8, cmd: u8, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut msg = build_ipmi_message(netfn, cmd, self.rq_seq, data);
        if self.lun != 0 {
            msg[1] = (netfn << 2) | self.lun;
            msg[2] = checksum(&msg[..2]);
        }
        let mut attempt = 0;
        let rq_seq = self.rq_seq;
        self.rq_seq = self.rq_seq.wrapping_add(1) & 0x3f;
        loop {
            // A resend gets a fresh session sequence number (a board drops a
            // repeated one as a replay) but keeps the same request sequence.
            let pkt = self.seal(&msg);
            let started = Instant::now();
            self.socket
                .send(&pkt)
                .map_err(|e| format!("cannot send to {}: {e}", self.addr))?;
            // A board on the LAN answers in milliseconds, so a lost packet
            // is resent after 1 s, then 2 s; only the last try waits the full
            // timeout (the shipped 5 s). Before, every try waited 5 s.
            let wait = match attempt {
                0 => self.timeout.min(Duration::from_secs(1)),
                1 => self.timeout.min(Duration::from_secs(2)),
                _ => self.timeout,
            };
            match self.read_command_reply_within(rq_seq, cmd, wait) {
                Ok(reply) => {
                    self.rtt_ms = started.elapsed().as_millis();
                    self.last_answer = Instant::now();
                    return Ok(reply);
                }
                Err(e) => {
                    attempt += 1;
                    if attempt > self.retry {
                        return Err(e);
                    }
                }
            }
        }
    }

    /// Checks one received datagram against the session and returns its
    /// payload type (flags masked off) and the payload, decrypted.
    fn open_packet(&self, got: &[u8]) -> Option<(u8, Vec<u8>)> {
        if got.len() < 16 || got[4] != AUTH_TYPE_RMCP_PLUS {
            return None;
        }
        // The board addresses its answers with the session id the console
        // chose in the Open Session Request (IPMI 2.0 §13.6; ipmitool checks
        // rsp session id == console_id). The managed system's own id is
        // accepted too, for lenient firmware.
        let sid = u32::from_le_bytes([got[6], got[7], got[8], got[9]]);
        if sid != self.console_id && sid != self.session_id {
            return None;
        }
        let len = u16::from_le_bytes([got[14], got[15]]) as usize;
        if got.len() < 16 + len {
            return None;
        }
        let mut body = got[16..16 + len].to_vec();
        if got[5] & PAYLOAD_ENCRYPTED != 0 && self.conf == 1 {
            body = aes_decrypt_payload(&self.k2, &body)?;
        }
        Some((got[5] & 0x3f, body))
    }

    /// Waits for the answer to request `rq_seq`/`cmd` and returns the raw
    /// IPMI message. An error means "no usable answer" (worth a resend).
    /// SOL packets that arrive meanwhile are kept for [`Client::recv_sol`].
    fn read_command_reply_within(&mut self, rq_seq: u8, cmd: u8, wait: Duration) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + wait;
        let mut buf = [0u8; 2048];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!(
                    "no answer from {} within {:?}",
                    self.addr, wait
                ));
            }
            self.socket
                .set_read_timeout(Some(left))
                .map_err(|e| e.to_string())?;
            let n = match self.socket.recv(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    return Err(match e.kind() {
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => format!(
                            "no answer from {} within {:?}",
                            self.addr, self.timeout
                        ),
                        _ => e.to_string(),
                    })
                }
            };
            let Some((kind, body)) = self.open_packet(&buf[..n]) else {
                continue;
            };
            if kind == PAYLOAD_SOL {
                // Keep the board's console output for the SOL loop; it is
                // acknowledged there (a board resends what is never ACKed).
                if self.sol_inbox.len() < 256 {
                    self.sol_inbox.push_back(body);
                }
                continue;
            }
            if kind != PAYLOAD_IPMI {
                continue;
            }
            // A late answer to an earlier request is skipped.
            if body.len() >= 6 && (body[4] >> 2 != rq_seq || body[5] != cmd) {
                continue;
            }
            return Ok(body);
        }
    }

    // --- Serial over LAN (IPMI 2.0 §15, §24.1-24.3) ------------------------

    /// Activate Payload for SOL `instance` (NetFn App, cmd 0x48). The
    /// auxiliary byte asks for encryption and authentication (0xC0) when
    /// `encrypt` is set, nothing otherwise, as `SOL20.activatePayLoad` does.
    ///
    /// Completion codes handled:
    /// * 80h "already active" (a stale session, often the original viewer's
    ///   or an earlier run that never deactivated): Deactivate Payload, retry.
    /// * 83h/84h "cannot with/without encryption": flip the bit, retry once.
    ///
    /// The answer's payload port is honoured: when it is not the session's
    /// port (and not merely byte-swapped, a firmware bug ipmitool tolerates),
    /// SOL packets go to that port from then on.
    pub fn activate_sol(&mut self, instance: u8, encrypt: bool) -> Result<SolActivation, String> {
        let mut enc = encrypt && self.conf == 1;
        let mut took_over = false;
        let mut flipped = false;
        loop {
            let aux = if enc { 0xC0 } else { 0x00 };
            let (cc, data) = self.command_cc(
                0x06,
                CMD_ACTIVATE_PAYLOAD,
                &[PAYLOAD_SOL, instance, aux, 0, 0, 0],
            )?;
            match cc {
                0x00 => {
                    if data.len() < 10 {
                        return Err(format!(
                            "the Activate Payload answer was only {} bytes",
                            data.len()
                        ));
                    }
                    let inbound_max = u16::from_le_bytes([data[4], data[5]]);
                    let outbound_max = u16::from_le_bytes([data[6], data[7]]);
                    let mut port = u16::from_le_bytes([data[8], data[9]]);
                    let own = self.addr.port();
                    if port == 0 || port.swap_bytes() == own {
                        port = own;
                    }
                    self.sol_socket = None;
                    if port != own {
                        let mut alt = self.addr;
                        alt.set_port(port);
                        let bind = if alt.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
                        let s = UdpSocket::bind(bind)
                            .and_then(|s| s.connect(alt).map(|_| s))
                            .map_err(|e| format!("cannot open the SOL port {port}: {e}"))?;
                        self.sol_socket = Some(s);
                    }
                    self.sol_encrypted = enc;
                    self.sol_inbox.clear();
                    return Ok(SolActivation {
                        inbound_max,
                        outbound_max,
                        port,
                        encrypted: enc,
                        took_over,
                    });
                }
                0x80 if !took_over => {
                    took_over = true;
                    let _ = self.deactivate_sol(instance);
                    std::thread::sleep(Duration::from_millis(150));
                }
                0x83 if !flipped && enc => {
                    flipped = true;
                    enc = false;
                }
                0x84 if !flipped && !enc && self.conf == 1 => {
                    flipped = true;
                    enc = true;
                }
                cc => return Err(activate_payload_text(cc)),
            }
        }
    }

    /// Deactivate Payload for SOL `instance` (NetFn App, cmd 0x49). "Already
    /// deactivated" (80h) counts as done.
    pub fn deactivate_sol(&mut self, instance: u8) -> Result<(), String> {
        let (cc, _) = self.command_cc(
            0x06,
            CMD_DEACTIVATE_PAYLOAD,
            &[PAYLOAD_SOL, instance, 0, 0, 0, 0],
        )?;
        self.sol_socket = None;
        match cc {
            0x00 | 0x80 => Ok(()),
            cc => Err(completion_text(cc)),
        }
    }

    /// Get SOL Configuration Parameters (NetFn Transport 0x0C, cmd 0x22) for
    /// `param` on `channel` (0x0E = this channel). Returns the parameter data
    /// after the revision byte. Parameter 1 is SOL enable, 5/6 the bit rates.
    #[allow(dead_code)]
    pub fn sol_config(&mut self, channel: u8, param: u8) -> Result<Vec<u8>, String> {
        let data = self.command(0x0c, 0x22, &[channel & 0x0f, param, 0, 0])?;
        Ok(data.get(1..).map(|d| d.to_vec()).unwrap_or_default())
    }

    /// Sends one SOL packet, sealed like any session packet with payload
    /// type 1, encrypted when the payload was activated that way.
    pub fn send_sol(&mut self, p: &SolPacket) -> Result<(), String> {
        let enc = self.sol_encrypted;
        let pkt = self.seal_payload(PAYLOAD_SOL, &p.encode(), enc);
        let sock = self.sol_socket.as_ref().unwrap_or(&self.socket);
        sock.send(&pkt)
            .map(|_| ())
            .map_err(|e| format!("cannot send to {}: {e}", self.addr))
    }

    /// Waits up to `wait` for one SOL packet from the board. IPMI answers
    /// that turn up meanwhile (nobody is waiting for them) are dropped.
    pub fn recv_sol(&mut self, wait: Duration) -> Result<Option<SolPacket>, String> {
        while let Some(body) = self.sol_inbox.pop_front() {
            if let Some(p) = SolPacket::decode(&body) {
                return Ok(Some(p));
            }
        }
        let deadline = Instant::now() + wait;
        let mut buf = [0u8; 2048];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            // With a separate SOL port both sockets are polled in turn.
            let slice = if self.sol_socket.is_some() {
                left.min(Duration::from_millis(10))
            } else {
                left
            };
            let slice = slice.max(Duration::from_millis(1));
            let mut socks: Vec<&UdpSocket> = vec![&self.socket];
            if let Some(s) = self.sol_socket.as_ref() {
                socks.insert(0, s);
            }
            let mut got: Option<Vec<u8>> = None;
            for s in socks {
                s.set_read_timeout(Some(slice)).map_err(|e| e.to_string())?;
                match s.recv(&mut buf) {
                    Ok(n) => {
                        got = Some(buf[..n].to_vec());
                        break;
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    // An ICMP "port unreachable" from an earlier send shows up
                    // here on some systems; it is not fatal for a console.
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            let Some(raw) = got else { continue };
            if let Some((PAYLOAD_SOL, body)) = self.open_packet(&raw) {
                if let Some(p) = SolPacket::decode(&body) {
                    return Ok(Some(p));
                }
            }
        }
    }

    fn integrity_code(&self, data: &[u8]) -> Vec<u8> {
        match self.integ {
            1 => hmac_sha1(&self.k1, data)[..12].to_vec(),
            2 => hmac_md5(&self.k1, data).to_vec(),
            // HMAC-SHA256-128 (cipher suite 17)
            4 => hmac_sha256(&self.k1, data)[..16].to_vec(),
            3 => {
                let pw = padded_password(&self.password);
                let mut all = Vec::with_capacity(pw.len() * 2 + data.len());
                all.extend_from_slice(&pw);
                all.extend_from_slice(data);
                all.extend_from_slice(&pw);
                md5_of(&all).to_vec()
            }
            _ => Vec::new(),
        }
    }

    /// `RAKPTalker.closeSession`: the Close Session command (NetFn App,
    /// cmd 0x3C, the managed system's session id), sent inside the session
    /// and not waited for, so a board frees the slot at once.
    pub fn close(&mut self) {
        let msg = build_ipmi_message(0x06, 0x3c, self.rq_seq, &self.session_id.to_le_bytes());
        self.rq_seq = self.rq_seq.wrapping_add(1) & 0x3f;
        let pkt = self.seal(&msg);
        let _ = self.socket.send(&pkt);
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy, Debug, Default)]
struct ServicePorts {
    web: Option<u16>,
    console: Option<u16>,
}

static SERVICE_PORTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, ServicePorts>>> =
    std::sync::LazyLock::new(Default::default);

/// For an address with its own IPMI port: make sure its web and console
/// ports are known, signing in over IPMI once if they are not.
pub fn learn_service_ports(host: &str, user: &str, password: &str) {
    let Some((_, port)) = explicit_port(host) else { return };
    if port == mechanics::DEFAULT_RMCP_PORT || SERVICE_PORTS.lock().unwrap().contains_key(host.trim()) {
        return;
    }
    let timeout = Duration::from_secs(mechanics::DEFAULT_TIMEOUT_S as u64);
    if let Ok(mut c) = Client::open(host, user, password, mechanics::DEFAULT_CIPHER_SUITE, timeout, mechanics::DEFAULT_RETRY) {
        c.close();
    }
}

/// `host:port` with a port given (not an IPv6 address): the host and port.
pub fn explicit_port(host: &str) -> Option<(String, u16)> {
    let h = host.trim();
    let (name, port) = h.rsplit_once(':')?;
    if name.contains(':') {
        return None;
    }
    Some((name.to_string(), port.parse().ok()?))
}

/// Where a board's web interface is: its address without an IPMI port, on
/// the port it named at sign-in, else 443.
pub fn web_endpoint(host: &str) -> (String, u16) {
    match explicit_port(host) {
        Some((name, _)) => {
            let web = SERVICE_PORTS.lock().unwrap().get(host.trim()).and_then(|p| p.web);
            (name, web.unwrap_or(443))
        }
        None => (host.trim().to_string(), 443),
    }
}

/// Where a board's remote console is, for an address given with an IPMI
/// port: the host, and the port the board named (else `default`).
pub fn console_endpoint(host: &str, default: u16) -> (String, u16) {
    match explicit_port(host) {
        Some((name, _)) => {
            let p = SERVICE_PORTS.lock().unwrap().get(host.trim()).and_then(|p| p.console);
            (name, p.unwrap_or(default))
        }
        None => (host.trim().to_string(), default),
    }
}

fn resolve(host: &str) -> Result<SocketAddr, String> {
    let with_port = if host.contains(':') && !host.contains("::") {
        host.to_string()
    } else {
        format!("{host}:{}", mechanics::DEFAULT_RMCP_PORT)
    };
    let addrs: Vec<SocketAddr> = with_port
        .to_socket_addrs()
        .map_err(|e| format!("cannot look up {host}: {e}"))?
        .collect();
    addrs
        .into_iter()
        .next()
        .ok_or_else(|| format!("{host} did not resolve to an address"))
}

fn random_bytes() -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = iv_byte(i);
    }
    out
}

/// The IPMI message the original hands to `RMCPPlus.RMCPSetup`:
/// `[rsSA][netFn/LUN][checksum 1][rqSA][rqSeq/LUN][cmd][data…][checksum 2]`.
pub fn build_ipmi_message(netfn: u8, cmd: u8, rq_seq: u8, data: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(7 + data.len());
    let net_fn_lun = netfn << 2;
    m.push(BMC_ADDRESS);
    m.push(net_fn_lun);
    m.push(checksum(&[BMC_ADDRESS, net_fn_lun]));
    m.push(CONSOLE_ADDRESS);
    m.push((rq_seq & 0x3f) << 2);
    m.push(cmd);
    m.extend_from_slice(data);
    let sum = checksum(&m[3..]);
    m.push(sum);
    m
}

pub(crate) fn checksum(bytes: &[u8]) -> u8 {
    (!bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b))).wrapping_add(1)
}

/// Checks both checksums and returns the data after the completion code.
/// `checksum 1` covers the first two bytes, `checksum 2` everything from the
/// request address to the byte before it (`IPMI 2.0` §6.12).
pub fn parse_ipmi_message(body: &[u8]) -> Result<Vec<u8>, String> {
    let (cc, data) = split_ipmi_message(body)?;
    if cc != 0 {
        return Err(completion_text(cc));
    }
    Ok(data)
}

/// Checks both checksums and returns the completion code and the data.
pub fn split_ipmi_message(body: &[u8]) -> Result<(u8, Vec<u8>), String> {
    // A refusal may carry no data: header (6) + completion code + checksum.
    if body.len() < 8 {
        return Err("the IPMI answer was too short".into());
    }
    if checksum(&body[..3]) != 0 {
        return Err("the IPMI answer failed its first checksum".into());
    }
    if checksum(&body[3..]) != 0 {
        return Err("the IPMI answer failed its checksum".into());
    }
    Ok((body[6], body[7..body.len() - 1].to_vec()))
}

/// `RMCPPlus.RMCPPlusStatusCode`.
pub fn status_text(code: u8) -> String {
    const NAMES: [&str; 19] = [
        "no errors",
        "insufficient resources to create a session",
        "invalid session id",
        "invalid payload type",
        "invalid authentication algorithm",
        "invalid integrity algorithm",
        "no matching authentication payload",
        "no matching integrity payload",
        "inactive session id",
        "invalid role",
        "unauthorized role or privilege level requested",
        "insufficient resources to create a session at the requested role",
        "invalid name length",
        "unauthorized name",
        "unauthorized GUID",
        "invalid integrity check value",
        "invalid confidentiality algorithm",
        "no cipher suite match with the proposed security algorithms",
        "illegal or unrecognized parameter",
    ];
    NAMES
        .get(code as usize)
        .map(|s| format!("{s} (status code {code:02x}h)"))
        .unwrap_or_else(|| format!("status code {code:02x}h"))
}

/// Completion codes the pages can show without a lookup (`IPMI 2.0` table 5-2).
pub fn completion_text(code: u8) -> String {
    let s = match code {
        // IPMI 2.0 table 5-2, generic completion codes.
        0xc0 => "the board is busy",
        0xc1 => "this board does not support that command",
        0xc2 => "invalid command for the given LUN",
        0xc3 => "the board timed out while processing the command",
        0xc4 => "out of space",
        0xc5 => "the reservation was cancelled or is invalid",
        0xc6 => "the request data was truncated",
        0xc7 => "the request data length is invalid",
        0xc8 => "the request data field length limit was exceeded",
        0xc9 => "a parameter is out of range",
        0xca => "cannot return the number of data bytes requested",
        0xcb => "the requested sensor, data or record is not present",
        0xcc => "invalid data field in the request",
        0xcd => "the command is illegal for this sensor or record type",
        0xce => "the response could not be provided",
        0xcf => "duplicated request (the response was lost)",
        0xd0 => "the SDR repository is in update mode",
        0xd1 => "the device is in firmware update mode",
        0xd2 => "the BMC is still initialising",
        0xd3 => "the destination is unavailable",
        0xd4 => "insufficient privilege level for this command",
        0xd5 => "the command is not supported in the present state",
        0xd6 => "the command's sub-function is disabled or unavailable",
        0xff => "an unspecified error",
        _ => return format!("completion code {code:02x}h"),
    };
    format!("{s} (completion code {code:02x}h)")
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn oem_netfn_is_shifted_once() {
        // Supermicro OEM 0x30 goes out as 0xC0 (netfn << 2 | LUN 0).
        let m = build_ipmi_message(crate::ipmi_cmds::NETFN_SUPERMICRO, 0x70, 1, &[0x48]);
        assert_eq!(m[1], 0xC0);
    }

    use super::*;
    use std::net::UdpSocket;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// What the fake board's serial port saw, for the SOL tests.
    #[derive(Clone, Default)]
    pub(crate) struct FakeSol {
        /// Characters the console typed, each accepted packet once.
        pub typed: Arc<Mutex<Vec<u8>>>,
        /// Set by Deactivate Payload after a successful activation.
        pub deactivated: Arc<AtomicBool>,
        /// Number of Activate Payload requests seen.
        pub activations: Arc<AtomicUsize>,
        /// Number of SOL data packets from the console the board ignored
        /// (it drops the first one so the console has to resend).
        pub dropped: Arc<AtomicUsize>,
    }

    /// The console output the fake board sends once SOL is up, one packet
    /// per chunk; the first is sent twice, as a board does when its first
    /// copy is not ACKed in time.
    pub(crate) const FAKE_SOL_OUTPUT: [&[u8]; 3] = [b"Hello ", b"\x1b[2J\x1b[1;1HBIOS", b"\r\nSetup"];

    /// One SOL packet from the fake board, sealed with the session keys.
    fn fake_sol_packet(
        console_id: u32,
        seq: u32,
        enc: bool,
        auth: u8,
        k1: &[u8],
        k2: &[u8; 16],
        p: &SolPacket,
    ) -> Vec<u8> {
        let plain = p.encode();
        let body = if enc { aes_encrypt_payload(k2, &plain) } else { plain };
        let flags = PAYLOAD_SOL | PAYLOAD_AUTHENTICATED | if enc { PAYLOAD_ENCRYPTED } else { 0 };
        let mut out = assembled(flags, console_id, seq, &body);
        let pad = (4 - (out.len() - 4 + 2) % 4) % 4;
        out.extend(std::iter::repeat(0xff).take(pad));
        out.push(pad as u8);
        out.push(0x07);
        let code = rakp_hmac(auth, k1, &out[4..]);
        out.extend_from_slice(&code[..if auth == 1 { 12 } else { 16 }]);
        out
    }

    /// A board that also speaks SOL: the first Activate Payload is refused
    /// with 80h ("already active") until a Deactivate Payload arrives.
    pub(crate) fn fake_bmc_sol(socket: UdpSocket, password: &'static str, sol: FakeSol) {
        let _ = socket.set_read_timeout(Some(Duration::from_secs(8)));
        fake_bmc_full(socket, password, 100_000, &[1], Some(sol));
    }

    /// A minimal BMC on a loopback socket: the four RAKP messages with
    /// HMAC-SHA1 and AES-CBC-128 (cipher suite 3), then one `Get Device ID`.
    /// It is written from the IPMI 2.0 packet layout independently of the
    /// client, so a wrong offset on either side shows up as a hang or a
    /// mismatch instead of a passing test.
    fn fake_bmc(socket: UdpSocket, password: &'static str, replies: usize) {
        fake_bmc_with(socket, password, replies, &[1]);
    }

    /// `accepts`: the RAKP authentication algorithms this board allows
    /// (1 SHA1, 3 SHA256); others get "no cipher suite match".
    fn fake_bmc_with(socket: UdpSocket, password: &'static str, replies: usize, accepts: &[u8]) {
        fake_bmc_full(socket, password, replies, accepts, None);
    }

    fn fake_bmc_full(
        socket: UdpSocket,
        password: &'static str,
        replies: usize,
        accepts: &[u8],
        sol: Option<FakeSol>,
    ) {
        // SOL state: payload active, encrypted, the board's next packet
        // sequence number, the packet waiting for an ACK and what is left
        // to send, the last console packet taken.
        let mut sol_busy = true;
        let mut sol_active = false;
        let mut sol_enc = false;
        let mut sol_out_seq: u8 = 0;
        let mut sol_waiting: Option<u8> = None;
        let mut sol_script: std::collections::VecDeque<&[u8]> = std::collections::VecDeque::new();
        let mut sol_last_in: u8 = 0;
        let mut bmc_seq: u32 = 0;
        let managed_sid: u32 = 0x0000_4321;
        let rand_m = [0x40u8; 16];
        let guid = [0xABu8; 16];
        let mut console_id: u32 = 0;
        let mut auth: u8 = 1;
        let mut rand_c = [0u8; 16];
        let mut k1: Vec<u8> = Vec::new();
        let mut k2 = [0u8; 16];
        let mut buf = [0u8; 2048];
        for _ in 0..replies {
            let (n, peer) = match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(_) => return,
            };
            let pkt = &buf[..n];
            let kind = pkt[5];
            let len = u16::from_le_bytes([pkt[14], pkt[15]]) as usize;
            let body = &pkt[16..16 + len];
            let reply = match kind {
                0x10 => {
                    // Open Session Request: keep the console's id and answer
                    // with the same three algorithm proposals.
                    console_id = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                    auth = body[12];
                    if !accepts.contains(&auth) {
                        // "no cipher suite match"
                        let out = vec![1, 0x11, 0, 0, 0, 0, 0, 0];
                        let _ = socket.send_to(&assembled(0x11, 0, 0, &out), peer);
                        continue;
                    }
                    let mut out = vec![1, 0, 4, 0];
                    out.extend_from_slice(&console_id.to_le_bytes());
                    out.extend_from_slice(&managed_sid.to_le_bytes());
                    out.extend_from_slice(&body[8..16]);
                    out.extend_from_slice(&body[16..24]);
                    out.extend_from_slice(&body[24..32]);
                    assembled(0x11, managed_sid, 0, &out)
                }
                0x12 => {
                    // RAKP 1: console id, session id, the console's random
                    // number, the privilege and the user name.
                    rand_c.copy_from_slice(&body[8..24]);
                    let priv_level = body[24];
                    let name_len = body[27] as usize;
                    let mut plain = Vec::new();
                    plain.extend_from_slice(&console_id.to_le_bytes());
                    plain.extend_from_slice(&managed_sid.to_le_bytes());
                    plain.extend_from_slice(&rand_c);
                    plain.extend_from_slice(&rand_m);
                    plain.extend_from_slice(&guid);
                    plain.push(priv_level);
                    plain.push(name_len as u8);
                    plain.extend_from_slice(&body[28..28 + name_len]);
                    let kex = rakp_hmac(auth, password.as_bytes(), &plain);

                    // The keys the session will use, exactly as the client
                    // derives them.
                    let mut sik_plain = Vec::new();
                    sik_plain.extend_from_slice(&rand_c);
                    sik_plain.extend_from_slice(&rand_m);
                    sik_plain.push(priv_level);
                    sik_plain.push(name_len as u8);
                    sik_plain.extend_from_slice(&body[28..28 + name_len]);
                    let sik = rakp_hmac(auth, password.as_bytes(), &sik_plain);
                    k1 = rakp_hmac(auth, &sik, &[1u8; 20]);
                    k2.copy_from_slice(&rakp_hmac(auth, &sik, &[2u8; 20])[..16]);

                    let mut out = vec![1, 0, 4, 0];
                    out.extend_from_slice(&console_id.to_le_bytes());
                    out.extend_from_slice(&rand_m);
                    out.extend_from_slice(&guid);
                    out.extend_from_slice(&kex);
                    assembled(0x13, managed_sid, 0, &out)
                }
                0x14 => {
                    // RAKP 3 must carry the password HMAC over the managed
                    // random number, the console id, the privilege and the name.
                    let priv_level = body[8 + 20..].first().copied().unwrap_or(4);
                    let _ = priv_level;
                    let mut sik_plain = Vec::new();
                    sik_plain.extend_from_slice(&rand_c);
                    sik_plain.extend_from_slice(&rand_m);
                    sik_plain.push(4);
                    sik_plain.push(5); // "ADMIN"
                    sik_plain.extend_from_slice(b"ADMIN");
                    let sik = rakp_hmac(auth, password.as_bytes(), &sik_plain);
                    let mut v = Vec::new();
                    v.extend_from_slice(&rand_c);
                    v.extend_from_slice(&managed_sid.to_le_bytes());
                    v.extend_from_slice(&guid);
                    let icv = rakp_hmac(auth, &sik, &v);
                    let mut out = vec![1, 0, 0, 0];
                    out.extend_from_slice(&console_id.to_le_bytes());
                    out.extend_from_slice(&icv[..if auth == 1 { 12 } else { 16 }]);
                    assembled(0x15, managed_sid, 0, &out)
                }
                _ => {
                    // A session command: decrypt it, answer Get Device ID
                    // (0x06/0x01) with a fixed board, and sign the answer.
                    let encrypted = pkt[5] & 0x80 != 0;
                    let signed = pkt[5] & 0x40 != 0;
                    // A real board's checks: its own session id, a non-zero
                    // sequence number, an aligned trailer with a valid code.
                    let sid = u32::from_le_bytes([pkt[6], pkt[7], pkt[8], pkt[9]]);
                    let seq = u32::from_le_bytes([pkt[10], pkt[11], pkt[12], pkt[13]]);
                    if sid != managed_sid || seq == 0 {
                        continue;
                    }
                    if signed {
                        let code_len = if auth == 1 { 12 } else { 16 };
                        let end = n - code_len;
                        let pad = pkt[end - 2] as usize;
                        if (end - 4) % 4 != 0 || pad > 3 || 16 + len + pad + 2 != end {
                            continue;
                        }
                        let want = rakp_hmac(auth, &k1, &pkt[4..end]);
                        if want[..code_len] != pkt[end..] {
                            continue;
                        }
                    }
                    let inner = if encrypted {
                        aes_decrypt_payload(&k2, body).unwrap_or_default()
                    } else {
                        body.to_vec()
                    };
                    if kind & 0x3f == PAYLOAD_SOL {
                        let Some(log) = sol.as_ref() else { continue };
                        if !sol_active || encrypted != sol_enc {
                            continue;
                        }
                        let Some(p) = SolPacket::decode(&inner) else { continue };
                        let mut send: Vec<SolPacket> = Vec::new();
                        // The console's ACK for the board's packet: next chunk.
                        if p.ack_seq != 0 && Some(p.ack_seq) == sol_waiting {
                            sol_waiting = None;
                            if let Some(chunk) = sol_script.pop_front() {
                                sol_out_seq = sol_out_seq % 15 + 1;
                                sol_waiting = Some(sol_out_seq);
                                send.push(SolPacket {
                                    seq: sol_out_seq,
                                    data: chunk.to_vec(),
                                    ..Default::default()
                                });
                            }
                        }
                        // Console data: drop the very first packet, then take
                        // each sequence number once and ACK it.
                        if p.seq != 0 && !p.data.is_empty() {
                            if log.dropped.load(Ordering::SeqCst) == 0 {
                                log.dropped.fetch_add(1, Ordering::SeqCst);
                                continue;
                            }
                            if p.seq != sol_last_in {
                                sol_last_in = p.seq;
                                log.typed.lock().unwrap().extend_from_slice(&p.data);
                            }
                            send.push(SolPacket {
                                ack_seq: p.seq,
                                accepted: p.data.len() as u8,
                                ..Default::default()
                            });
                        }
                        for sp in send {
                            bmc_seq += 1;
                            let out = fake_sol_packet(console_id, bmc_seq, sol_enc, auth, &k1, &k2, &sp);
                            let _ = socket.send_to(&out, peer);
                        }
                        continue;
                    }
                    let cmd = inner[5];
                    let rq_seq = inner[4];
                    let mut out = vec![0x81, inner[1], 0, 0x20, rq_seq, cmd, 0];
                    let mut sol_start = false;
                    if cmd == CMD_ACTIVATE_PAYLOAD && sol.is_some() {
                        let log = sol.as_ref().unwrap();
                        log.activations.fetch_add(1, Ordering::SeqCst);
                        if sol_busy || sol_active {
                            out[6] = 0x80;
                        } else {
                            sol_active = true;
                            sol_enc = inner[8] & 0x80 != 0;
                            sol_start = true;
                            // aux data, inbound 252, outbound 252, the port
                            // this board listens on, no VLAN.
                            let port = socket.local_addr().unwrap().port();
                            out.extend_from_slice(&[0, 0, 0, 0, 252, 0, 252, 0]);
                            out.extend_from_slice(&port.to_le_bytes());
                            out.extend_from_slice(&[0xff, 0xff]);
                        }
                    } else if cmd == CMD_DEACTIVATE_PAYLOAD && sol.is_some() {
                        if sol_active {
                            sol.as_ref().unwrap().deactivated.store(true, Ordering::SeqCst);
                        }
                        sol_busy = false;
                        sol_active = false;
                    } else if cmd == 0x01 {
                        // device id, device revision, firmware 2.10, IPMI 2.0,
                        // status, manufacturer 0x000157, product 0x1234,
                        // some aid, SDR + SEL + FRU support.
                        out.extend_from_slice(&[
                            0x20, 0x03, 0x02, 0x0a, 0x02, // id, rev, fw 2.10, IPMI 2.0
                            0xb1, // SDR + SEL + FRU + chassis
                            0x57, 0x01, 0x00, // manufacturer 0x000157
                            0x34, 0x12, // product 0x1234
                            0x00, 0x00, 0x00, 0x00, // auxiliary firmware
                        ]);
                    } else if cmd == 0x2d {
                        // Get Sensor Reading: 45 counts, scanned, available.
                        out.extend_from_slice(&[45, 0xc0]);
                    } else if cmd == 0x20 {
                        // Get SDR Repository Info: one entry, plenty of room.
                        out.extend_from_slice(&[
                            0x51, 0x01, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00,
                            0x00, 0x00, 0x00,
                        ]);
                    } else if cmd == 0x22 {
                        // Reserve SDR Repository: reservation 0x1234.
                        out.extend_from_slice(&[0x34, 0x12]);
                    } else if cmd == 0x23 {
                        // Get SDR (IPMI 2.0 §33.12): 6 data bytes —
                        // reservation, record id, offset, count. Like a real
                        // board, a partial read needs the reservation and a
                        // wrong length is refused (C7h).
                        let data = &inner[6..inner.len() - 1];
                        if data.len() != 6 {
                            out[6] = 0xc7;
                        } else {
                            let reservation = u16::from_le_bytes([data[0], data[1]]);
                            let offset = data[4] as usize;
                            let want = data[5] as usize;
                            if offset != 0 && reservation != 0x1234 {
                                out[6] = 0xc5;
                            } else {
                                let record = sdr_record();
                                let next: u16 = 0xffff;
                                out.extend_from_slice(&next.to_le_bytes());
                                let end = (offset + want).min(record.len());
                                if offset < record.len() {
                                    out.extend_from_slice(&record[offset..end]);
                                }
                            }
                        }
                    }
                    let c1 = checksum(&out[..2]);
                    out[2] = c1;
                    let c2 = checksum(&out[3..]);
                    out.push(c2);
                    let sealed = if encrypted {
                        aes_encrypt_payload(&k2, &out)
                    } else {
                        out
                    };
                    // Answers carry the console's session id.
                    let mut p = assembled(pkt[5] & 0xC0, console_id, seq, &sealed);
                    if signed {
                        let pad = (4 - (p.len() - 4 + 2) % 4) % 4;
                        p.extend(std::iter::repeat(0xff).take(pad));
                        p.push(pad as u8);
                        p.push(0x07);
                        let code = rakp_hmac(auth, &k1, &p[4..]);
                        p.extend_from_slice(&code[..if auth == 1 { 12 } else { 16 }]);
                    }
                    if sol_start {
                        // The activation answer first, then the console
                        // output: the first chunk twice, as a board resends
                        // a packet whose ACK is late.
                        let _ = socket.send_to(&p, peer);
                        sol_script = FAKE_SOL_OUTPUT.iter().copied().collect();
                        let first = sol_script.pop_front().unwrap();
                        sol_out_seq = sol_out_seq % 15 + 1;
                        sol_waiting = Some(sol_out_seq);
                        let sp = SolPacket {
                            seq: sol_out_seq,
                            data: first.to_vec(),
                            ..Default::default()
                        };
                        for _ in 0..2 {
                            bmc_seq += 1;
                            let out = fake_sol_packet(console_id, bmc_seq, sol_enc, auth, &k1, &k2, &sp);
                            let _ = socket.send_to(&out, peer);
                        }
                        continue;
                    }
                    p
                }
            };
            let _ = socket.send_to(&reply, peer);
        }
    }

    /// One full sensor record: number 0x0A, degrees Celsius, M = 1, B = 0,
    /// upper critical 90, upper non-critical 80, named "CPU1Temp".
    fn sdr_record() -> Vec<u8> {
        let mut r = vec![0u8; 56];
        r[0] = 0x10;
        r[2] = 0x51;
        r[3] = 0x01;
        r[4] = 56 - 5; // bytes after the 5-byte header
        r[7] = 0x0a;
        r[12] = 0x01;
        r[21] = 0x01;
        r[24] = 0x01;
        r[37] = 0x5a;
        r[38] = 0x50;
        r[47] = 0x08 | 0xc0;
        r[48..56].copy_from_slice(b"CPU1Temp");
        r
    }

    fn assembled(kind: u8, sid: u32, seq: u32, body: &[u8]) -> Vec<u8> {
        let mut p = vec![RMCP_VERSION, RMCP_RESERVED, RMCP_SEQ, RMCP_CLASS_IPMI];
        p.extend_from_slice(&session_header(kind, sid, seq));
        p.extend_from_slice(&(body.len() as u16).to_le_bytes());
        p.extend_from_slice(body);
        p
    }

    #[test]
    fn session_negotiation_reaches_a_command() {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || fake_bmc(socket, "ADMIN", 8));

        let mut client = Client::open(
            &addr.to_string(),
            "ADMIN",
            "ADMIN",
            3,
            Duration::from_millis(1500),
            0,
        )
        .expect("the handshake did not get through");

        let device = crate::ipmi_cmds::get_device_id(&mut client).expect("a device id");
        assert_eq!(device.ipmi_major, 2, "device: {device:?}");
        assert_eq!(device.firmware_major, 2);
        assert_eq!(device.product, 0x1234);
        assert_eq!(device.manufacturer, 0x0001_57);
        assert!(device.sdr_repository && device.sel && device.fru);
    }

    #[test]
    fn sensors_come_off_the_board_with_their_calibration() {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        // open session, RAKP 1, RAKP 3, then the command traffic.
        std::thread::spawn(move || fake_bmc(socket, "ADMIN", 12));
        let mut client = Client::open(
            &addr.to_string(),
            "ADMIN",
            "ADMIN",
            3,
            Duration::from_millis(1500),
            0,
        )
        .expect("the handshake did not get through");

        let sensors = crate::readings::sensors_from(&mut client).expect("the sensor list");
        assert_eq!(sensors.len(), 1, "one record was served");
        let s = &sensors[0];
        assert_eq!(s.name, "CPU1Temp");
        assert_eq!(s.raw, 45);
        assert!((s.reading - 45.0).abs() < 1e-6);
        assert_eq!(s.high_crit, Some(90.0));
        assert_eq!(s.high_warn, Some(80.0));
        assert!(matches!(s.kind, crate::model::Kind::Temp));
    }

    #[test]
    fn a_wrong_password_is_refused_by_the_key_check() {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || fake_bmc(socket, "ADMIN", 4));
        let err = Client::open(
            &addr.to_string(),
            "ADMIN",
            "WRONG",
            3,
            Duration::from_millis(800),
            0,
        )
        .err()
        .expect("a wrong password must not open a session");
        assert!(
            err.contains("key exchange") || err.contains("password"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn message_checksums_are_valid() {
        let m = build_ipmi_message(0x06, 0x01, 0, &[]);
        assert_eq!(m.len(), 7);
        assert_eq!(checksum(&m[..3]), 0);
        assert_eq!(checksum(&m[3..]), 0);
        assert_eq!(m[0], 0x20);
        assert_eq!(m[1], 0x18);
    }

    #[test]
    fn response_parsing_strips_the_completion_code() {
        let mut body = vec![0x81, 0x1c, 0, 0x20, 0, 0x01, 0x00, 0x11, 0x22];
        body[2] = checksum(&body[..2]);
        let sum = checksum(&body[3..]);
        body.push(sum);
        assert_eq!(parse_ipmi_message(&body).unwrap(), vec![0x11, 0x22]);
        body[6] = 0xcb;
        body.pop();
        let sum = checksum(&body[3..]);
        body.push(sum);
        let e = parse_ipmi_message(&body).unwrap_err();
        assert!(e.contains("not present") && e.contains("cbh"), "{e}");
    }

    #[test]
    fn aes_payload_round_trips_and_pads_like_the_original() {
        let key = [0x11u8; 16];
        // 20 bytes: (20+1) % 16 = 5, so 11 pad bytes and one length byte.
        let payload: Vec<u8> = (0..20).collect();
        let enc = aes_encrypt_payload(&key, &payload);
        assert_eq!(enc.len(), 16 + 32);
        assert_eq!(aes_decrypt_payload(&key, &enc).unwrap(), payload);

        // 15 bytes: (15+1) % 16 = 0, so no pad bytes, just the zero length.
        let payload: Vec<u8> = (0..15).collect();
        let enc = aes_encrypt_payload(&key, &payload);
        assert_eq!(enc.len(), 16 + 16);
        assert_eq!(aes_decrypt_payload(&key, &enc).unwrap(), payload);
    }

    #[test]
    fn integrity_trailer_is_four_byte_aligned() {
        // IPMI 2.0 §13.28.4 / ipmitool: pad 0..3 so the trailer ends aligned.
        for before in 12..80usize {
            let pad = (4 - (before + 2) % 4) % 4;
            assert_eq!((before + pad + 2) % 4, 0);
            assert!(pad <= 3);
        }
    }

    /// Diagnostic against a real board: `IPMI_PROBE_HOST=1.2.3.4 cargo test
    /// -- --ignored real_board_answers`. It uses a dummy password, so it stops
    /// after RAKP 2 without sending RAKP 3: the board never sees a failed
    /// login.
    #[test]
    #[ignore]
    fn real_board_answers() {
        let host = std::env::var("IPMI_PROBE_HOST").expect("set IPMI_PROBE_HOST");
        let user = std::env::var("IPMI_PROBE_USER").unwrap_or_else(|_| "ADMIN".into());
        for suite in [3u8, SUITE_SHA256] {
            let r = Client::open_suite(&host, &user, "\u{1}probe", suite, Duration::from_secs(3), 0)
                .map(|_| ());
            match r {
                Ok(_) => println!("suite {suite}: session opened (unexpected with a dummy password)"),
                Err(e) => println!("suite {suite}: {e}"),
            }
        }
    }

    #[test]
    fn suite_17_logs_in_with_sha256() {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || fake_bmc_with(socket, "ADMIN", 8, &[3]));
        let mut client = Client::open(
            &addr.to_string(),
            "ADMIN",
            "ADMIN",
            SUITE_SHA256,
            Duration::from_millis(1500),
            0,
        )
        .expect("the SHA-256 handshake did not get through");
        let device = crate::ipmi_cmds::get_device_id(&mut client).expect("a device id");
        assert_eq!(device.product, 0x1234);
    }

    #[test]
    fn a_board_without_sha1_suites_falls_back_to_17() {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || fake_bmc_with(socket, "ADMIN", 9, &[3]));
        let mut client = Client::open(
            &addr.to_string(),
            "ADMIN",
            "ADMIN",
            3,
            Duration::from_millis(1500),
            0,
        )
        .expect("suite 3 refused, suite 17 should have been tried");
        assert_eq!(client.suite, SUITE_SHA256);
        let device = crate::ipmi_cmds::get_device_id(&mut client).expect("a device id");
        assert_eq!(device.product, 0x1234);
    }

    #[test]
    fn suite_table_matches_the_original() {
        assert_eq!(mechanics::CIPHER_SUITES.len(), 15);
        assert_eq!(mechanics::CIPHER_SUITES[3], [1, 1, 1]);
    }
}
