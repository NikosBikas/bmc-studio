//! The Supermicro / AMI remote console, spoken directly.
//!
//! The original viewer is a Java program (`com.ami.kvm.jviewer`) that opens a
//! TCP connection to the board's KVM port and talks "IVTP": an 8-byte header,
//! control packets, and screen updates split into fragments. It is not VNC —
//! there is no RFB greeting and no VNC authentication. This module speaks the
//! board's own protocol so the console page shows the real screen.
//!
//! What the board expects, in order (from `JViewerApp.OnsendWebsessionToken`
//! and `KVMClient.onControlMessage`):
//!
//! 1. the board sends IVTP_SESSION_ACCEPTED (23),
//! 2. the viewer sends IVTP_GET_WEB_TOKEN (21) carrying the web session cookie,
//! 3. the viewer sends IVTP_VALIDATE_VIDEO_SESSION (18) carrying the 16-byte
//!    session token the IPMI side handed out, plus the viewer's own IP,
//! 4. the viewer sends IVTP_RESUME_REDIRECTION (6),
//! 5. the board answers IVTP_VALIDATE_VIDEO_SESSION_RESPONSE (19); a status of
//!    zero means the token was refused,
//! 6. screen updates arrive as IVTP_VIDEO_FRAGMENT (25), each carrying a
//!    16-bit fragment number whose top bit marks the last one.
//!

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::avica::Avica;

/// The board's KVM port. `JViewerX9.main` passes `-kvmport 7578`.
pub const IVTP_PORT: u16 = 7578;
/// The web session cookie `JViewerX9.main` passes as `-webcookie`.
pub const WEB_TOKEN: &str = "NxKhngzZYNLDDmcKVK0d5d4p6FHIol9M001";
/// Header length of every IVTP packet.
pub const HDR: usize = 8;
/// Bytes of body in the session-validation packet (the header's size field
/// says 140, but only 124 bytes follow — `VALIDATE_VIDEO_PACKET`).
pub const VALIDATE_BODY: usize = 124;
/// Where the viewer's own IP goes inside that body.
const VALIDATE_IP_AT: usize = 107;

// Packet types, from `IVTPPktHdr`.
pub const IVTP_HID_PKT: u16 = 1;
pub const IVTP_PAUSE_REDIRECTION: u16 = 4;
pub const IVTP_REFRESH_VIDEO_SCREEN: u16 = 5;
pub const IVTP_RESUME_REDIRECTION: u16 = 6;
pub const IVTP_STOP_SESSION_IMMEDIATE: u16 = 8;
pub const IVTP_BLANK_SCREEN: u16 = 9;
pub const IVTP_VALIDATE_VIDEO_SESSION: u16 = 18;
pub const IVTP_VALIDATE_VIDEO_SESSION_RESPONSE: u16 = 19;
pub const IVTP_GET_WEB_TOKEN: u16 = 21;
pub const IVTP_MAX_SESSION_CLOSING: u16 = 22;
pub const IVTP_SESSION_ACCEPTED: u16 = 23;
pub const IVTP_VIDEO_FRAGMENT: u16 = 25;
pub const IVTP_POWER_STATUS: u16 = 34;

/// The picture and connection state the console page already reads. Shared
/// with the VNC/ATEN path so the page needs no special case.
pub use crate::vnc::Screen;

/// What the page can ask the console to do.
pub enum Cmd {
    Pointer { mask: u8, x: u16, y: u16 },
    Key { usage: u8, mods: u8, down: bool },
    Refresh,
    Pause,
    Resume,
    Stop,
}

/// How to open a console.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub host: String,
    pub port: u16,
    /// The 16-character token the IPMI side gives out (`netfn 0xC0, cmd 0x70,
    /// data 0x48`, 16 bytes at offset 40 or 44 of the answer).
    pub token: String,
    /// The `-webcookie` value. Defaults to the one the original hard-codes.
    pub web_token: String,
    /// Our own address, sent with the validation packet. Taken from the
    /// socket when empty.
    pub own_ip: String,
}

impl Options {
    pub fn new(host: &str) -> Options {
        Options {
            host: host.to_string(),
            port: IVTP_PORT,
            token: String::new(),
            web_token: WEB_TOKEN.to_string(),
            own_ip: String::new(),
        }
    }
}

/// Handle held by the page. Dropping it closes the console.
pub struct Console {
    pub host: String,
    pub port: u16,
    screen: Arc<Mutex<Screen>>,
    cmd: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    sock: Arc<Mutex<Option<TcpStream>>>,
    opened_at: Instant,
}

impl Console {
    /// Open a console. Returns at once; the connection happens on its own
    /// thread so the window never freezes.
    pub fn connect(opt: Options) -> Console {
        let screen = Arc::new(Mutex::new(Screen {
            status: format!("connecting to {}:{}", opt.host, opt.port),
            ..Default::default()
        }));
        let (tx, rx) = channel::<Cmd>();
        let stop = Arc::new(AtomicBool::new(false));
        let sock_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));
        let kmods = Arc::new(Mutex::new(0u8));

        let worker = {
            let screen = screen.clone();
            let stop = stop.clone();
            let sock_slot = sock_slot.clone();
            std::thread::Builder::new()
                .name("ivtp-reader".into())
                .spawn(move || run(opt, screen, rx, stop, sock_slot, kmods))
                .ok()
        };
        if worker.is_none() {
            if let Ok(mut s) = screen.lock() {
                s.status = "could not start the console thread".into();
            }
        }
        Console {
            host: String::new(),
            port: IVTP_PORT,
            screen,
            cmd: tx,
            stop,
            sock: sock_slot,
            opened_at: Instant::now(),
        }
    }

    pub fn screen(&self) -> Screen {
        self.screen.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn shared(&self) -> Arc<Mutex<Screen>> {
        self.screen.clone()
    }

    pub fn uptime(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub fn pointer(&self, mask: u8, x: u16, y: u16) {
        let _ = self.cmd.send(Cmd::Pointer { mask, x, y });
    }

    /// `keysym` is an X11 keysym, as the rest of the program speaks.
    pub fn key(&self, keysym: u32, down: bool) {
        match ksym(keysym) {
            Some(Key::Mod(bit)) => {
                let _ = self.cmd.send(Cmd::Key {
                    usage: 0,
                    mods: bit,
                    down,
                });
            }
            Some(Key::Code(usage)) => {
                let _ = self.cmd.send(Cmd::Key {
                    usage,
                    mods: 0,
                    down,
                });
            }
            None => {}
        }
    }

    pub fn tap(&self, keysym: u32) {
        self.key(keysym, true);
        self.key(keysym, false);
    }

    pub fn refresh(&self) {
        let _ = self.cmd.send(Cmd::Refresh);
    }

    /// Stop the board sending screen updates (its "Pause Redirection").
    pub fn pause(&self) {
        let _ = self.cmd.send(Cmd::Pause);
    }

    pub fn resume(&self) {
        let _ = self.cmd.send(Cmd::Resume);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd.send(Cmd::Stop);
        if let Ok(g) = self.sock.lock() {
            if let Some(s) = g.as_ref() {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------- packets

/// Build an IVTP packet: type, size, status — all little-endian — then body.
pub fn packet(kind: u16, status: u16, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HDR + body.len());
    v.extend_from_slice(&kind.to_le_bytes());
    v.extend_from_slice(&(body.len() as i32).to_le_bytes());
    v.extend_from_slice(&status.to_le_bytes());
    v.extend_from_slice(body);
    v
}

/// The 124-byte body of the session-validation packet.
pub fn validate_body(token: &str, own_ip: &str) -> Vec<u8> {
    let mut b = vec![0u8; VALIDATE_BODY];
    b[0] = 0;
    let t = token.as_bytes();
    let n = t.len().min(16);
    b[1..1 + n].copy_from_slice(&t[..n]);
    let ip = own_ip.as_bytes();
    let room = VALIDATE_BODY - VALIDATE_IP_AT;
    let n = ip.len().min(room);
    b[VALIDATE_IP_AT..VALIDATE_IP_AT + n].copy_from_slice(&ip[..n]);
    b
}

/// The two-byte session-validation size field. The original sets 140 while
/// sending 124 body bytes; the board reads the fixed-size structure, so we
/// keep its number.
pub const VALIDATE_SIZE_FIELD: i32 = 140;

pub fn validate_packet(token: &str, own_ip: &str) -> Vec<u8> {
    let body = validate_body(token, own_ip);
    let mut v = Vec::with_capacity(HDR + body.len());
    v.extend_from_slice(&IVTP_VALIDATE_VIDEO_SESSION.to_le_bytes());
    v.extend_from_slice(&VALIDATE_SIZE_FIELD.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    v.extend_from_slice(&body);
    v
}

// ------------------------------------------------------------ HID packets

const IUSB_SIG: [u8; 8] = *b"IUSB    ";
const IUSB_HDR: usize = 32;

/// The 32-byte iUSB header both reports share, with the checksum filled in.
fn iusb_header(protocol: u8, device: u8, data_len: u8, seq: u32) -> [u8; IUSB_HDR] {
    let mut h = [0u8; IUSB_HDR];
    h[0..8].copy_from_slice(&IUSB_SIG);
    h[8] = 1; // device 1
    h[9] = 0;
    h[10] = protocol; // 16 keyboard, 32 mouse
    h[11] = 0;
    h[12..16].copy_from_slice(&(data_len as i32).to_le_bytes());
    h[16] = 0;
    h[17] = device; // 48 keyboard, 49 mouse
    h[18] = 32;
    h[19] = 0; // checksum, filled below
    h[20] = 2;
    h[21] = 1;
    h[22] = 0;
    h[23] = 0;
    h[24..28].copy_from_slice(&seq.to_le_bytes());
    h[28] = 0;
    h[29] = 0;
    h[30] = 0;
    h[31] = 0;
    // The last byte of the header is the data length again.
    h[31] = data_len;
    let mut sum = 0u8;
    for b in &h[0..IUSB_HDR] {
        sum = sum.wrapping_add(*b);
    }
    h[19] = 0u8.wrapping_sub(sum);
    h
}

fn hid_packet(protocol: u8, device: u8, data_len: u8, data: &[u8], seq: u32) -> Vec<u8> {
    let hdr = iusb_header(protocol, device, data_len, seq);
    // Body = 32-byte header, one length byte, the data, then zero padding so
    // the total is what the size field promises (32 + data_len + 1).
    let mut body = Vec::with_capacity(IUSB_HDR + 1 + data.len() + 2);
    body.extend_from_slice(&hdr);
    body.push(data_len);
    body.extend_from_slice(data);
    let want = IUSB_HDR + 1 + data.len().max(data_len as usize - 1);
    while body.len() < want {
        body.push(0);
    }
    packet(IVTP_HID_PKT, 0, &body)
}

/// An absolute mouse report: buttons, X and Y scaled to 0..32767, wheel.
/// Button bits are the board's own: 1 left, 2 right, 4 middle.
pub fn mouse_packet(mask: u8, wheel: i8, x_frac: f64, y_frac: f64, seq: u32) -> Vec<u8> {
    let buttons = mask & 0x07;
    let sx = (x_frac * 32767.0 + 0.5).clamp(0.0, 32767.0) as u16;
    let sy = (y_frac * 32767.0 + 0.5).clamp(0.0, 32767.0) as u16;
    let mut data = [0u8; 6];
    data[0] = buttons;
    data[1..3].copy_from_slice(&sx.to_le_bytes());
    data[3..5].copy_from_slice(&sy.to_le_bytes());
    data[5] = wheel as u8;
    hid_packet(32, 49, 7, &data, seq)
}

/// A keyboard report: modifier bits, an "auto key break" byte (always 0
/// here) and up to six key usages.
pub fn keyboard_packet(mods: u8, keys: &[u8], seq: u32) -> Vec<u8> {
    let mut data = [0u8; 8];
    data[0] = mods;
    data[1] = 0;
    for (i, k) in keys.iter().take(6).enumerate() {
        data[2 + i] = *k;
    }
    hid_packet(16, 48, 9, &data, seq)
}

// ------------------------------------------------------------- key mapping

pub enum Key {
    /// A modifier, carrying its bit: 1 left-ctrl, 2 left-shift, 4 left-alt,
    /// 8 left-gui, 16 right-ctrl, 32 right-shift, 64 right-alt, 128 right-gui.
    Mod(u8),
    /// A HID keyboard usage code.
    Code(u8),
}

/// X11 keysym to HID usage, so the page can keep speaking keysyms.
pub fn ksym(k: u32) -> Option<Key> {
    // Modifiers first.
    let m = match k {
        0xFFE3 | 0xFFE4 => 1,        // Control_L / _R
        0xFFE1 | 0xFFE2 => 2,        // Shift_L / _R
        0xFFE9 | 0xFFEA => 4,        // Alt_L / _R
        0xFFEB | 0xFFEC => 8,        // Super_L / _R
        _ => 0,
    };
    if m != 0 {
        return Some(Key::Mod(m));
    }
    let code = match k {
        // Letters.
        0x61..=0x7A => 0x04 + (k - 0x61) as u8,
        0x41..=0x5A => 0x04 + (k - 0x41) as u8,
        // Digits on the main row.
        0x31..=0x39 => 0x1E + (k - 0x31) as u8,
        0x30 => 0x27,
        // Punctuation.
        0x2D => 0x2D, // -
        0x3D => 0x2E, // =
        0x5B => 0x2F, // [
        0x5D => 0x30, // ]
        0x5C => 0x31, // backslash
        0x3B => 0x33, // ;
        0x27 => 0x34, // '
        0x60 => 0x35, // `
        0x2C => 0x36, // ,
        0x2E => 0x37, // .
        0x2F => 0x38, // /
        // Whitespace and editing.
        0xFF0D | 0xFF8D => 0x28, // Return, KP_Enter
        0xFF1B => 0x29,          // Escape
        0xFF08 => 0x2A,          // BackSpace
        0xFF09 | 0xFE20 => 0x2B, // Tab, ISO_Left_Tab
        0x20 => 0x2C,            // space
        0xFFE5 => 0x39,          // Caps_Lock
        0xFF63 => 0x49,          // Insert
        0xFF50 => 0x4A,          // Home
        0xFF55 => 0x4B,          // Prior / Page Up
        0xFFFF => 0x4C,          // Delete
        0xFF57 => 0x4D,          // End
        0xFF56 => 0x4E,          // Next / Page Down
        0xFF53 => 0x4F,          // Right
        0xFF51 => 0x50,          // Left
        0xFF54 => 0x51,          // Down
        0xFF52 => 0x52,          // Up
        // Function keys.
        0xFFBE..=0xFFC9 => 0x3A + (k - 0xFFBE) as u8,
        0xFF61 => 0x46, // Print
        0xFF14 => 0x47, // Scroll_Lock
        0xFF13 => 0x48, // Pause
        0xFF7F => 0x53, // Num_Lock
        // Keypad.
        0xFFAF => 0x54, // KP_Divide
        0xFFAA => 0x55, // KP_Multiply
        0xFFAD => 0x56, // KP_Subtract
        0xFFAB => 0x57, // KP_Add
        0xFFB0 => 0x62,                               // KP_0
        0xFFB1..=0xFFB9 => 0x59 + (k - 0xFFB1) as u8, // KP_1 .. KP_9
        0xFFBD => 0x67, // KP_Equal (the aten console refuses it)
        0xFFAE => 0x63, // KP_Decimal
        // Anything else typed as a printable character.
        0x21..=0x7E => print_to_usage(k as u8)?,
        _ => return None,
    };
    Some(Key::Code(code))
}

/// Shifted punctuation, for the character events the page forwards.
fn print_to_usage(c: u8) -> Option<u8> {
    Some(match c {
        b'!' | b'1' => 0x1E,
        b'@' | b'2' => 0x1F,
        b'#' | b'3' => 0x20,
        b'$' | b'4' => 0x21,
        b'%' | b'5' => 0x22,
        b'^' | b'6' => 0x23,
        b'&' | b'7' => 0x24,
        b'*' | b'8' => 0x25,
        b'(' | b'9' => 0x26,
        b')' | b'0' => 0x27,
        b'_' | b'-' => 0x2D,
        b'+' | b'=' => 0x2E,
        b'{' | b'[' => 0x2F,
        b'}' | b']' => 0x30,
        b'|' | b'\\' => 0x31,
        b':' | b';' => 0x33,
        b'"' | b'\'' => 0x34,
        b'~' | b'`' => 0x35,
        b'<' | b',' => 0x36,
        b'>' | b'.' => 0x37,
        b'?' | b'/' => 0x38,
        _ => return None,
    })
}

// ------------------------------------------------------------------ worker

fn say(shared: &Arc<Mutex<Screen>>, text: impl Into<String>) {
    if let Ok(mut s) = shared.lock() {
        s.status = text.into();
    }
}

fn run(
    opt: Options,
    shared: Arc<Mutex<Screen>>,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
    sock_slot: Arc<Mutex<Option<TcpStream>>>,
    kmods: Arc<Mutex<u8>>,
) {
    if let Ok(mut s) = shared.lock() {
        s.dialect = "Supermicro iKVM (IVTP)".into();
        s.video = "AVICA".into();
    }
    let addr = match (opt.host.as_str(), opt.port).to_socket_addrs() {
        Ok(mut it) => match it.next() {
            Some(a) => a,
            None => {
                say(&shared, format!("cannot resolve {}", opt.host));
                return;
            }
        },
        Err(e) => {
            say(&shared, format!("cannot resolve {}: {e}", opt.host));
            return;
        }
    };
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(6)) {
        Ok(s) => s,
        Err(e) => {
            say(&shared, format!("no answer from {addr}: {e}"));
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let own_ip = stream
        .local_addr()
        .map(|a: SocketAddr| a.ip().to_string())
        .unwrap_or_default();
    if let Ok(mut g) = sock_slot.lock() {
        if let Ok(c) = stream.try_clone() {
            *g = Some(c);
        }
    }
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => {
            say(&shared, format!("cannot use the socket: {e}"));
            return;
        }
    };

    // 1. The board greets with SESSION_ACCEPTED.
    say(&shared, "waiting for the board to accept the session");
    let mut first_video: Option<Vec<u8>> = None;
    match read_packet(&mut stream) {
        Ok((kind, _status, _body)) if kind == IVTP_SESSION_ACCEPTED => {}
        Ok((kind, _, body)) if kind == IVTP_VIDEO_FRAGMENT => {
            first_video = Some(body);
        }
        Ok((kind, _, _)) => say(&shared, format!("unexpected first packet (type {kind})")),
        Err(e) => {
            say(&shared, format!("the board did not answer: {e}"));
            return;
        }
    }

    // 2..4. Web token, session token, resume.
    let web = packet(IVTP_GET_WEB_TOKEN, 0, opt.web_token.as_bytes());
    if writer.write_all(&web).is_err() {
        say(&shared, "the connection dropped while greeting the board");
        return;
    }
    let val = validate_packet(&opt.token, if opt.own_ip.is_empty() { &own_ip } else { &opt.own_ip });
    if writer.write_all(&val).is_err() {
        say(&shared, "the connection dropped while validating the session");
        return;
    }
    if writer
        .write_all(&packet(IVTP_RESUME_REDIRECTION, 0, &[]))
        .is_err()
    {
        say(&shared, "the connection dropped while resuming redirection");
        return;
    }
    say(&shared, "session sent, waiting for the board's verdict");

    // 5. The verdict.
    let mut authorised = false;
    let mut frag_buf: Vec<u8> = Vec::new();
    let mut decoder = Avica::new();
    let mut frame_no = 0u64;

    if let Some(body) = first_video.take() {
        if let Some((w, h)) = handle_fragment(&mut frag_buf, &mut decoder, &body, &shared, &mut frame_no) {
            paint(&shared, &decoder, w, h, &mut 0u64);
        }
    }

    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let mut seq: u32 = 0;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // Anything the page queued for the board.
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Cmd::Stop => {
                    let _ = writer.write_all(&packet(IVTP_STOP_SESSION_IMMEDIATE, 0, &[]));
                    stop.store(true, Ordering::SeqCst);
                }
                Cmd::Refresh => {
                    let _ = writer.write_all(&packet(IVTP_REFRESH_VIDEO_SCREEN, 0, &[]));
                }
                Cmd::Pause => {
                    let _ = writer.write_all(&packet(IVTP_PAUSE_REDIRECTION, 0, &[]));
                }
                Cmd::Resume => {
                    let _ = writer.write_all(&packet(IVTP_RESUME_REDIRECTION, 0, &[]));
                    let _ = writer.write_all(&packet(IVTP_REFRESH_VIDEO_SCREEN, 0, &[]));
                }
                Cmd::Pointer { mask, x, y } => {
                    let scr = shared.lock().map(|s| (s.width, s.height)).unwrap_or((0, 0));
                    if scr.0 > 0 && scr.1 > 0 {
                        let wheel = if mask & 0x08 != 0 {
                            1i8
                        } else if mask & 0x10 != 0 {
                            -1i8
                        } else {
                            0i8
                        };
                        let fx = x as f64 / scr.0 as f64;
                        let fy = y as f64 / scr.1 as f64;
                        seq = seq.wrapping_add(1);
                        let p = mouse_packet(mask, wheel, fx, fy, seq);
                        if writer.write_all(&p).is_err() {
                            break;
                        }
                        if let Ok(mut s) = shared.lock() {
                            s.bytes += p.len() as u64;
                        }
                    }
                }
                Cmd::Key { usage, mods, down } => {
                    // Modifier state lives here, not on the shared screen.
                    let held = {
                        let mut m = kmods.lock().unwrap_or_else(|e| e.into_inner());
                        if mods != 0 {
                            if down {
                                *m |= mods;
                            } else {
                                *m &= !mods;
                            }
                        }
                        *m
                    };
                    // One key slot, as in the original viewer.
                    let keys: Vec<u8> = if usage != 0 && down { vec![usage] } else { Vec::new() };
                    seq = seq.wrapping_add(1);
                    let p = keyboard_packet(held, &keys, seq);
                    if writer.write_all(&p).is_err() {
                        break;
                    }
                    if let Ok(mut s) = shared.lock() {
                        s.bytes += p.len() as u64;
                    }
                }
            }
        }

        match read_packet(&mut stream) {
            Ok((kind, status, body)) => match kind {
                IVTP_VIDEO_FRAGMENT => {
                    if let Some((w, h)) = handle_fragment(&mut frag_buf, &mut decoder, &body, &shared, &mut frame_no) {
                        let mut gen = 0u64;
                        paint(&shared, &decoder, w, h, &mut gen);
                    }
                }
                IVTP_VALIDATE_VIDEO_SESSION_RESPONSE => {
                    if status == 0 {
                        say(&shared, "the board refused the session token");
                        if let Ok(mut s) = shared.lock() {
                            s.connected = false;
                        }
                        break;
                    }
                    authorised = true;
                    if let Ok(mut s) = shared.lock() {
                        s.connected = true;
                        s.status = "console open".into();
                    }
                    let _ = writer.write_all(&packet(IVTP_POWER_STATUS, 0, &[]));
                }
                IVTP_STOP_SESSION_IMMEDIATE | IVTP_MAX_SESSION_CLOSING => {
                    let why = match status {
                        2 => "the board closed the session".to_string(),
                        5 => "the board's redirection settings changed".to_string(),
                        7 => "the web session logged out".to_string(),
                        _ => format!("the board stopped redirection (status {status})"),
                    };
                    say(&shared, why);
                    if let Ok(mut s) = shared.lock() {
                        s.connected = false;
                    }
                    break;
                }
                IVTP_BLANK_SCREEN => {
                    if let Ok(mut s) = shared.lock() {
                        s.status = "the board blanked the screen".into();
                    }
                }
                _ => {
                    // Everything else is informational on this page.
                    let _ = body;
                }
            },
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => {
                if !stop.load(Ordering::SeqCst) {
                    say(&shared, format!("console closed: {e}"));
                }
                if let Ok(mut s) = shared.lock() {
                    s.connected = false;
                }
                break;
            }
        }
    }
    let _ = authorised;
    let _ = writer.write_all(&packet(IVTP_STOP_SESSION_IMMEDIATE, 0, &[]));
}

/// Read one whole IVTP packet: 8-byte header then its body.
fn read_packet(s: &mut TcpStream) -> std::io::Result<(u16, u16, Vec<u8>)> {
    let mut hdr = [0u8; HDR];
    s.read_exact(&mut hdr)?;
    let kind = u16::from_le_bytes([hdr[0], hdr[1]]);
    let size = i32::from_le_bytes([hdr[2], hdr[3], hdr[4], hdr[5]]);
    let status = u16::from_le_bytes([hdr[6], hdr[7]]);
    let n = if size > 0 { size as usize } else { 0 };
    let mut body = vec![0u8; n];
    if n > 0 {
        s.read_exact(&mut body)?;
    }
    Ok((kind, status, body))
}

/// Collect one fragment; when it is the last of a frame, decode the whole
/// assembled frame and report its size.
fn handle_fragment(
    buf: &mut Vec<u8>,
    dec: &mut Avica,
    body: &[u8],
    shared: &Arc<Mutex<Screen>>,
    frame_no: &mut u64,
) -> Option<(u16, u16)> {
    if body.len() < 2 {
        return None;
    }
    let frag = u16::from_le_bytes([body[0], body[1]]);
    if frag & 0x7FFF == 0 {
        buf.clear();
    }
    buf.extend_from_slice(&body[2..]);
    if let Ok(mut s) = shared.lock() {
        s.bytes += body.len() as u64;
    }
    if frag & 0x8000 == 0 {
        return None;
    }
    match dec.decode_packet(buf) {
        Ok((w, h)) => {
            *frame_no += 1;
            Some((w, h))
        }
        Err(e) => {
            // A frame we cannot follow means our two screen buffers no longer
            // match the board's. Throw them away and ask for a full repaint,
            // as the original does when its decoder throws.
            dec.reset();
            buf.clear();
            say(shared, format!("frame refused: {e}"));
            None
        }
    }
}

fn paint(shared: &Arc<Mutex<Screen>>, dec: &Avica, w: u16, h: u16, _gen: &mut u64) {
    let (wu, hu) = (w as usize, h as usize);
    let mut rgba = Vec::new();
    dec.to_rgba(wu, hu, &mut rgba);
    if let Ok(mut s) = shared.lock() {
        s.width = wu;
        s.height = hu;
        s.rgba = rgba;
        // Only a frame that actually touched rows needs a new texture.
        if !dec.changed_rows().is_empty() || s.generation == 0 {
            s.generation = s.generation.wrapping_add(1);
        }
        s.updates = s.updates.wrapping_add(1);
        if s.name.is_empty() {
            s.name = "console".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avica::{FrameHeader, FRAME_HDR};
    use std::net::TcpListener;

    /// A board's side of the conversation, written to check the client.
    fn fake_board(expect_token: &'static str) -> (u16, std::thread::JoinHandle<Vec<Vec<u8>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut seen: Vec<Vec<u8>> = Vec::new();
            // Greeting.
            s.write_all(&packet(IVTP_SESSION_ACCEPTED, 0, &[])).unwrap();
            // Web token.
            let (k1, _, b1) = read_packet(&mut s).unwrap();
            assert_eq!(k1, IVTP_GET_WEB_TOKEN);
            assert_eq!(String::from_utf8_lossy(&b1), WEB_TOKEN);
            seen.push(b1);
            // Session validation.
            let mut hdr = [0u8; HDR];
            s.read_exact(&mut hdr).unwrap();
            let kind = u16::from_le_bytes([hdr[0], hdr[1]]);
            let size = i32::from_le_bytes([hdr[2], hdr[3], hdr[4], hdr[5]]);
            assert_eq!(kind, IVTP_VALIDATE_VIDEO_SESSION);
            assert_eq!(size, VALIDATE_SIZE_FIELD);
            let mut body = vec![0u8; VALIDATE_BODY];
            s.read_exact(&mut body).unwrap();
            assert_eq!(&body[1..1 + expect_token.len()], expect_token.as_bytes());
            seen.push(body);
            // Resume.
            let (k3, _, _) = read_packet(&mut s).unwrap();
            assert_eq!(k3, IVTP_RESUME_REDIRECTION);
            // Verdict.
            s.write_all(&packet(IVTP_VALIDATE_VIDEO_SESSION_RESPONSE, 1, &[])).unwrap();

            // One key frame, 16x8, literal pixels, split over two fragments.
            let (w, h) = (16u16, 8u16);
            let mut frame = Vec::new();
            let mut body = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let px: u16 = if (x + y) % 2 == 0 { 0x7C00 } else { 0x03E0 };
                    body.extend_from_slice(&px.to_le_bytes());
                }
            }
            frame.push(2u8);
            frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
            for v in [w, h, w, h] {
                frame.extend_from_slice(&v.to_le_bytes());
            }
            frame.extend_from_slice(&body);
            let cut = frame.len() / 2;
            for (i, part) in [&frame[..cut], &frame[cut..]].iter().enumerate() {
                let mut fb = Vec::new();
                let num: u16 = i as u16 | if i == 1 { 0x8000 } else { 0 };
                fb.extend_from_slice(&num.to_le_bytes());
                fb.extend_from_slice(part);
                s.write_all(&packet(IVTP_VIDEO_FRAGMENT, 0, &fb)).unwrap();
            }

            // On validation the client asks for the power status first, as
            // `OnValidVideoSession` does.
            let (pk, _, _) = read_packet(&mut s).unwrap();
            assert_eq!(pk, IVTP_POWER_STATUS);

            // The client should send a mouse report; check its shape.
            let (mk, _, mb) = read_packet(&mut s).unwrap();
            assert_eq!(mk, IVTP_HID_PKT);
            assert_eq!(&mb[0..8], &IUSB_SIG);
            assert_eq!(mb[17], 49);
            let mut sum = 0u8;
            for b in &mb[0..32] {
                sum = sum.wrapping_add(*b);
            }
            assert_eq!(sum, 0, "the iUSB header checksum must add up to zero");
            seen.push(mb);
            seen
        });
        (port, h)
    }

    #[test]
    fn a_full_session_handshake_and_frame() {
        let (port, board) = fake_board("0123456789ABCDEF");
        let mut opt = Options::new("127.0.0.1");
        opt.port = port;
        opt.token = "0123456789ABCDEF".into();
        let c = Console::connect(opt);
        // Give the handshake and the frame time to land.
        for _ in 0..80 {
            std::thread::sleep(Duration::from_millis(50));
            let s = c.screen();
            if s.updates > 0 {
                break;
            }
        }
        let s = c.screen();
        assert_eq!((s.width, s.height), (16, 8), "frame size, status: {}", s.status);
        assert!(s.connected, "the board said yes; status was {}", s.status);
        // Checkerboard: the first pixel is red, the second green.
        assert_eq!(&s.rgba[0..3], &[255, 0, 0]);
        assert_eq!(&s.rgba[4..7], &[0, 255, 0]);

        // Now drive the mouse and let the board check the report.
        c.pointer(1, 8, 4);
        let mut seen = None;
        for _ in 0..100 {
            if board.is_finished() {
                seen = Some(board.join().unwrap());
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let seen = seen.expect("the fake board should have finished");
        assert_eq!(seen.len(), 3, "web token, validation and one mouse report");
        let mouse = seen.last().unwrap();
        // `read_packet` hands back the body, so the button byte sits after
        // the 32-byte iUSB header and its length byte.
        assert_eq!(mouse[33], 1, "left button down");
    }

    #[test]
    fn a_validation_body_is_laid_out_as_the_board_expects() {
        let b = validate_body("ABCDEFGHIJKLMNOP", "10.1.2.3");
        assert_eq!(b.len(), 124);
        assert_eq!(b[0], 0);
        assert_eq!(&b[1..17], b"ABCDEFGHIJKLMNOP");
        assert_eq!(&b[107..115], b"10.1.2.3");
        assert!(b[17..107].iter().all(|x| *x == 0));
    }

    #[test]
    fn the_frame_header_matches_the_board_layout() {
        let mut f = Vec::new();
        f.push(3u8);
        f.extend_from_slice(&1234u32.to_le_bytes());
        for v in [1920u16, 1080, 1920, 1080] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        let h = FrameHeader::parse(&f).unwrap();
        assert_eq!(h.flags, 3);
        assert_eq!(h.frame_size, 1234);
        assert_eq!((h.width(), h.height()), (1920, 1080));
        assert_eq!(FRAME_HDR, 13);
    }

    #[test]
    fn key_usages_follow_the_hid_tables() {
        assert!(matches!(ksym(0x61), Some(Key::Code(0x04)))); // 'a'
        assert!(matches!(ksym(0x31), Some(Key::Code(0x1E)))); // '1'
        assert!(matches!(ksym(0xFFE3), Some(Key::Mod(1)))); // left control
        assert!(matches!(ksym(0xFFFF), Some(Key::Code(0x4C)))); // delete
        assert!(matches!(ksym(0xFFBE), Some(Key::Code(0x3A)))); // F1
        assert!(matches!(ksym(0xFF53), Some(Key::Code(0x4F)))); // right arrow
        assert!(ksym(0x1234_5678).is_none());
    }

    #[test]
    fn mouse_coordinates_are_scaled_to_the_board_grid() {
        let p = mouse_packet(0, 0, 0.5, 1.0, 1);
        assert_eq!(p.len(), HDR + IUSB_HDR + 1 + 6);
        // X sits little-endian at body offset 41.
        let bx = u16::from_le_bytes([p[41 + 1], p[41 + 2]]);
        let by = u16::from_le_bytes([p[41 + 3], p[41 + 4]]);
        assert_eq!(bx, 16384);
        assert_eq!(by, 32767);
    }
}
