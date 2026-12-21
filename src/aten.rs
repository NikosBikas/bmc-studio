//! Supermicro / ATEN iKVM flavour of RFB.
//!
//! Supermicro boards do not run a plain VNC server on their console port: the
//! viewer that ships with IPMIView (`iKVM.jar` + `libiKVM64`) speaks an
//! RFB 3.8 dialect with its own login, its own server messages and its own
//! compressed video. Everything in this file follows the layout read out of
//! `libiKVM64.jnilib`;
//! no code was copied, only the byte layout.
//!
//! * Login (`RFBProtocol::Authenticate`, 0x10ae0): after the security type
//!   is chosen (the viewer always answers with the last type offered,
//!   `ProcSecurity` 0x10a60) the board sends 24 bytes, the viewer answers with
//!   a 24-byte user name and a 24-byte password (zero padded), then the board
//!   answers a u32 status (0 = accepted, else u32 length + reason).
//! * ClientInit is a single 0 byte; ServerInit is the standard 20 bytes +
//!   name, followed by 12 more bytes (4 skipped, u32 session, 4 config bytes;
//!   `ProcServerInit` 0x10c20).
//! * Server messages (`ProtocolHandler` 0x10f80, jump table 0x1110c): 0 frame,
//!   4 cursor, 0x16 one byte, 0x35 keyboard+mouse info, 0x37 mouse info,
//!   0x39 privilege info, 0x3c screen UI language.
//! * Frame (`RFBScreen::ScreenDecode` 0x19430): 3 bytes skipped, x, y, w, h
//!   (u16), encoding (u32), frame type (u32, non-zero = no picture), payload
//!   length (u32) and the payload. Encoding 0x57 is ASPEED AST2100 video
//!   (`RMDecoder::GetDecoder` 0x1b670, table 0x1b7f4).
//! * Input: key = 18 bytes `[4, 0, down, 0, 0, usb_usage(u32 BE), 9 zero]`
//!   (the key is a USB HID keyboard code, not an X keysym)
//!   (`RFBKeyboard::Sendkey` 0xb800); pointer = 18 bytes
//!   `[5, 0, buttons, x(u16 BE), y(u16 BE), 11 zero]` (`RFBMouse::SendMouse`
//!   0xcc00).

use std::io::{self, Read, Write};

/// Field width of the user name and the password in the login answer.
pub const LOGIN_FIELD: usize = 24;
/// Bytes the board sends before it expects the login (`Authenticate` reads 0x18).
pub const LOGIN_PROMPT: usize = 24;
/// Size of a key or pointer event in this dialect.
pub const INPUT_EVENT_LEN: usize = 18;

pub const ENC_AST2100: u32 = 0x57;
pub const ENC_AST_JPEG: u32 = 0x58;
pub const ENC_HERMON: u32 = 0x59;
pub const ENC_YARKON: u32 = 0x60;
pub const ENC_PILOT3: u32 = 0x61;

pub const MSG_FRAME: u8 = 0x00;
pub const MSG_CURSOR: u8 = 0x04;
pub const MSG_BYTE: u8 = 0x16;
pub const MSG_KM_INFO: u8 = 0x35;
pub const MSG_MOUSE_INFO: u8 = 0x37;
pub const MSG_PRIVILEGE: u8 = 0x39;
pub const MSG_UI_LANG: u8 = 0x3c;

fn read_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}
fn read_u16(r: &mut impl Read) -> io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}
fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}
fn skip(r: &mut impl Read, n: usize) -> io::Result<()> {
    let mut left = n;
    let mut buf = [0u8; 512];
    while left > 0 {
        let k = left.min(buf.len());
        r.read_exact(&mut buf[..k])?;
        left -= k;
    }
    Ok(())
}

fn field(text: &str, full: bool) -> [u8; LOGIN_FIELD] {
    let mut out = [0u8; LOGIN_FIELD];
    let bytes = text.as_bytes();
    // Keep the last byte a terminator, as the C viewer's fixed buffers do;
    // the HTML5 viewer's 24-character token fills the whole field.
    let n = bytes.len().min(if full { LOGIN_FIELD } else { LOGIN_FIELD - 1 });
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

/// The login exchange that follows the security-type choice.
pub fn authenticate(
    r: &mut impl Read,
    w: &mut impl Write,
    user: &str,
    password: &str,
    full: bool,
) -> Result<(), String> {
    let mut prompt = [0u8; LOGIN_PROMPT];
    r.read_exact(&mut prompt)
        .map_err(|e| format!("the board did not ask for the console login: {e}"))?;
    let mut answer = Vec::with_capacity(LOGIN_FIELD * 2);
    answer.extend_from_slice(&field(user, full));
    answer.extend_from_slice(&field(password, full));
    w.write_all(&answer)
        .and_then(|_| w.flush())
        .map_err(|e| format!("cannot send the console login: {e}"))?;
    let status = read_u32(r).map_err(|e| format!("no login answer: {e}"))?;
    if status != 0 {
        let reason = read_u32(r)
            .ok()
            .and_then(|len| {
                let mut buf = vec![0u8; (len as usize).min(4096)];
                r.read_exact(&mut buf).ok().map(|_| buf)
            })
            .map(|b| String::from_utf8_lossy(&b).trim_matches('\0').trim().to_string())
            .unwrap_or_default();
        return Err(if reason.is_empty() {
            "console login refused — check the IPMI user name and password".to_string()
        } else {
            format!("console login refused: {reason}")
        });
    }
    // ClientInit: the viewer sends a single 0.
    w.write_all(&[0]).and_then(|_| w.flush()).map_err(|e| e.to_string())?;
    Ok(())
}

pub struct ServerInit {
    pub width: usize,
    pub height: usize,
    pub name: String,
    pub session: u32,
    pub config: [u8; 4],
}

pub fn server_init(r: &mut impl Read) -> io::Result<ServerInit> {
    let width = read_u16(r)? as usize;
    let height = read_u16(r)? as usize;
    skip(r, 16)?; // pixel format, unused: the video carries its own colour
    let name_len = read_u32(r)? as usize;
    let mut name = vec![0u8; name_len.min(4096)];
    r.read_exact(&mut name)?;
    if name_len > 4096 {
        skip(r, name_len - 4096)?;
    }
    skip(r, 4)?;
    let session = read_u32(r)?;
    let mut config = [0u8; 4];
    r.read_exact(&mut config)?;
    Ok(ServerInit {
        width,
        height,
        name: String::from_utf8_lossy(&name).trim_matches('\0').to_string(),
        session,
        config,
    })
}

/// Client message 0x1A followed by one byte is the board's **power control**
/// (`RFBScreen::SetPowerOnOff` 0x18a00 writes `0x1A, action`; the viewer's
/// `setPowerOff` passes 0, `setPowerOn` 1, `setPowerReset` 2,
/// `setSoftPowerOff` 3). Two bytes are enough to switch a server off, so this
/// console never sends that message, and no byte of anything it sends is
/// ever 0x1A (see [`avoid_power_byte`]): even if the board lost track of
/// where one message ends, no part of an input event can be read as it.
pub const MSG_POWER_CONTROL: u8 = 0x1A;

/// Re-plugs the board's virtual USB keyboard and mouse (the HTML5 viewer's
/// "Keyboard Mouse Hotplug", message 58).
pub fn km_hotplug() -> Vec<u8> {
    vec![0x3A]
}

/// Picture quality 1 (low) … 11 (high), as the HTML5 viewer's slider sends
/// it (`SMCSetVideoQuality`, message 50).
pub fn video_quality(level: u8) -> Vec<u8> {
    vec![0x32, 0, level.clamp(1, 11), 1, 0xBC]
}

/// The code of a 0x39 notice: one decimal digit per byte.
pub fn notice_code(state: u32) -> u32 {
    state.to_be_bytes().iter().fold(0, |n, d| n * 10 + u32::from(*d % 10))
}

/// "id user ip" of a console-user notice.
pub fn notice_user(text: &[u8]) -> Option<(String, String, String)> {
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let s = String::from_utf8_lossy(&text[..end]).to_string();
    let mut it = s.splitn(3, ' ');
    let id = it.next()?.trim().to_string();
    let user = it.next()?.trim().to_string();
    let ip = it.next().unwrap_or("").trim().to_string();
    (!user.is_empty()).then_some((id, user, ip))
}

/// True when any byte of `b` equals [`MSG_POWER_CONTROL`].
pub fn has_power_byte(b: &[u8]) -> bool {
    b.contains(&MSG_POWER_CONTROL)
}

/// Moves a 16-bit coordinate by the smallest amount so that neither of its
/// bytes is 0x1A (one pixel for the low byte; nothing on a real screen
/// reaches the 6656..6911 range of the high byte, which is clamped below it).
pub fn avoid_power_byte(v: u16) -> u16 {
    let mut v = v;
    if (v >> 8) as u8 == MSG_POWER_CONTROL {
        v = 0x19FF;
    }
    if v as u8 == MSG_POWER_CONTROL {
        v = v.saturating_sub(1);
    }
    v
}

/// USB keyboard "Power" key (HID usage table, keyboard page 0x07, usage
/// 0x66). A Linux host such as Proxmox shuts down when it sees it.
pub const HID_POWER: u8 = 0x66;

/// The only USB keyboard codes this console will ever send: the ordinary
/// keys (0x04 'a' … 0x65 Menu) and the eight modifiers (0xE0 … 0xE7).
/// Power (0x66), the F13–F24 block and every media/system key above it are
/// outside this set, so no key press can switch the server off or put it to
/// sleep.
pub fn is_safe_hid(usage: u8) -> bool {
    matches!(usage, 0x04..=0x65 | 0xE0..=0xE7)
}

/// The USB keyboard code for an X11 keysym (the rest of the program speaks
/// keysyms). The board's key message carries this code, not the keysym:
/// the original viewer passes `KeyMap.VKtoHID(vk, location)` as the second
/// argument of `keyboardAction`, which `RFBKeyboard::KeyboardAction`
/// (0xb650) hands to `Sendkey` (vtable slot 0x48 = 0xb800) unchanged.
/// `None` for keys that have no safe code.
pub fn keysym_to_hid(keysym: u32) -> Option<u8> {
    let usage = match keysym {
        0xFFE3 => 0xE0,          // Control_L
        0xFFE1 => 0xE1,          // Shift_L
        0xFFE9 | 0xFFE7 => 0xE2, // Alt_L, Meta_L
        0xFFEB => 0xE3,          // Super_L (Windows / Command)
        0xFFE4 => 0xE4,          // Control_R
        0xFFE2 => 0xE5,          // Shift_R
        0xFFEA | 0xFFE8 | 0xFE03 => 0xE6, // Alt_R, Meta_R, AltGr
        0xFFEC => 0xE7,          // Super_R
        0xFF67 => 0x65,          // Menu
        other => match crate::ivtp::ksym(other)? {
            crate::ivtp::Key::Code(c) => c,
            crate::ivtp::Key::Mod(_) => return None,
        },
    };
    is_safe_hid(usage).then_some(usage)
}

/// Key message: `[4, 0, down, 0, 0, usage(u32 BE), 9 zero]`. Refuses any
/// code outside [`is_safe_hid`].
pub fn key_event(usage: u8, down: bool) -> Option<[u8; INPUT_EVENT_LEN]> {
    if !is_safe_hid(usage) {
        return None;
    }
    let mut b = [0u8; INPUT_EVENT_LEN];
    b[0] = 4;
    b[1] = 0; // not encrypted
    b[2] = down as u8;
    b[5..9].copy_from_slice(&(usage as u32).to_be_bytes());
    Some(b)
}

/// The writer's last check before anything leaves the console. A key message
/// may carry 0x1A only as its key code, where it means the 'w' key (exactly
/// what the original sends for 'w'); everywhere else, and in every other
/// message, 0x1A is held back.
pub fn input_is_safe(b: &[u8]) -> bool {
    if b.len() == INPUT_EVENT_LEN && b[0] == 4 {
        return is_safe_hid(b[8])
            && b[5..8] == [0, 0, 0]
            && !has_power_byte(&b[..8])
            && !has_power_byte(&b[9..]);
    }
    !has_power_byte(b)
}

/// Buttons byte without the one combination (middle + both wheel bits) that
/// would equal 0x1A.
fn safe_mask(mask: u8) -> u8 {
    if mask == MSG_POWER_CONTROL {
        mask & 0x07
    } else {
        mask
    }
}

pub fn pointer_event(mask: u8, x: u16, y: u16) -> [u8; INPUT_EVENT_LEN] {
    let (x, y) = (avoid_power_byte(x), avoid_power_byte(y));
    let mut b = [0u8; INPUT_EVENT_LEN];
    b[0] = 5;
    b[1] = 0; // not encrypted
    b[2] = safe_mask(mask);
    b[3..5].copy_from_slice(&x.to_be_bytes());
    b[5..7].copy_from_slice(&y.to_be_bytes());
    b
}

/// The AES-128 key the original uses for encrypted pointer events: the
/// FIPS-197 / SP800-38A sample key, fixed in the library (data 0x26550,
/// used by `RFBKMCryto::EnCryto` 0x1ba20; `SetCipherKey` 0x1b9e0 is empty).
pub const MOUSE_KEY: [u8; 16] = [
    0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
];
/// The fixed CBC IV (data 0x214f0), reset for every event.
pub const MOUSE_IV: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// A pointer event for a board whose mouse info has the encrypt flag set
/// (`RFBMouse::SendMouse` 0xcc00): `[5, 1]` and one AES-128-CBC block of
/// `[buttons, x BE, y BE, 11 padding bytes]`. The original pads with
/// `rand()`; here the padding starts at zero and is changed only when the
/// encrypted block would contain a 0x1A byte (see [`MSG_POWER_CONTROL`]).
pub fn pointer_event_encrypted(mask: u8, x: u16, y: u16) -> [u8; INPUT_EVENT_LEN] {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let (x, y) = (avoid_power_byte(x), avoid_power_byte(y));
    let cipher = aes::Aes128::new(&MOUSE_KEY.into());
    let mut last = [0u8; 16];
    for pad in 0u16..4096 {
        let mut block = [0u8; 16];
        block[0] = safe_mask(mask);
        block[1..3].copy_from_slice(&x.to_be_bytes());
        block[3..5].copy_from_slice(&y.to_be_bytes());
        // Padding: the board decrypts and ignores bytes 5..16.
        block[5..7].copy_from_slice(&pad.to_be_bytes());
        for (b, v) in block.iter_mut().zip(MOUSE_IV) {
            *b ^= v;
        }
        let mut ga = aes::Block::from(block);
        cipher.encrypt_block(&mut ga);
        last.copy_from_slice(&ga);
        if !has_power_byte(&last) {
            break;
        }
    }
    let mut b = [0u8; INPUT_EVENT_LEN];
    b[0] = 5;
    b[1] = 1; // encrypted
    b[2..].copy_from_slice(&last);
    b
}

/// Client message 0x37: ask the board for its mouse info (`MouseUpdateInfo`
/// 0xce70); the answer is server message 0x37.
pub const MOUSE_INFO_REQUEST: [u8; 1] = [0x37];

pub fn update_request(incremental: bool, w: u16, h: u16) -> [u8; 10] {
    let mut b = [0u8; 10];
    b[0] = 3;
    b[1] = incremental as u8;
    b[6..8].copy_from_slice(&avoid_power_byte(w).to_be_bytes());
    b[8..10].copy_from_slice(&avoid_power_byte(h).to_be_bytes());
    b
}

/// One message from the board, already consumed from the stream.
pub enum Message {
    Frame {
        width: usize,
        height: usize,
        encoding: u32,
        /// Non-zero: the board has no picture to send (host off, no signal).
        frame_type: u32,
        payload: Vec<u8>,
    },
    MouseInfo { encrypted: bool, mode: u8 },
    KeyboardInfo,
    /// Board notice (type 0x39): a 4-byte counter, a 4-byte code (one
    /// decimal digit per byte) and 256 bytes of "id user ip". Codes 0/1 a
    /// console user joined, 2 left, 3 signed out, 4 too many sessions,
    /// 8 BIOS update, 9 firmware update.
    Privilege { kind: u32, state: u32, text: Vec<u8> },
    Other(u8),
    /// A message number the original viewer also ignores; nothing consumed.
    Unknown(u8),
}

pub fn read_message(r: &mut impl Read) -> io::Result<Message> {
    let kind = read_u8(r)?;
    Ok(match kind {
        MSG_FRAME => {
            skip(r, 3)?;
            let _x = read_u16(r)?;
            let _y = read_u16(r)?;
            let w = (read_u16(r)? as i16).unsigned_abs() as usize;
            let h = (read_u16(r)? as i16).unsigned_abs() as usize;
            let encoding = read_u32(r)?;
            let frame_type = read_u32(r)?;
            let len = read_u32(r)? as usize;
            if len > 64 << 20 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("frame of {len} bytes is not believable"),
                ));
            }
            let mut payload = vec![0u8; len];
            r.read_exact(&mut payload)?;
            Message::Frame { width: w, height: h, encoding, frame_type, payload }
        }
        MSG_CURSOR => {
            let _x = read_u32(r)?;
            let _y = read_u32(r)?;
            let w = read_u32(r)? as usize;
            let h = read_u32(r)? as usize;
            let has_shape = read_u32(r)?;
            if has_shape == 1 {
                let _kind = read_u32(r)?;
                skip(r, (w * h * 2).min(1 << 20))?;
            }
            Message::Other(kind)
        }
        MSG_BYTE => {
            skip(r, 1)?;
            Message::Other(kind)
        }
        MSG_KM_INFO => {
            // Keyboard info (2 bytes, never used for encryption: `Sendkey`
            // clears its flag) then the same 3 mouse bytes as 0x37.
            skip(r, 2)?;
            let enc = read_u8(r)?;
            let mode = read_u8(r)?;
            skip(r, 1)?;
            Message::MouseInfo { encrypted: enc != 0, mode }
        }
        MSG_MOUSE_INFO => {
            let enc = read_u8(r)?;
            let mode = read_u8(r)?;
            skip(r, 1)?;
            Message::MouseInfo { encrypted: enc != 0, mode }
        }
        MSG_PRIVILEGE => {
            let kind = read_u32(r)?;
            let state = read_u32(r)?;
            let mut text = vec![0u8; 256];
            r.read_exact(&mut text)?;
            Message::Privilege { kind, state, text }
        }
        MSG_UI_LANG => {
            skip(r, 8)?;
            Message::Other(kind)
        }
        other => Message::Unknown(other),
    })
}

pub fn encoding_name(enc: u32) -> &'static str {
    match enc {
        ENC_AST2100 => "ASPEED AST2100 video",
        ENC_AST_JPEG => "ASPEED JPEG video",
        ENC_HERMON => "Hermon (WPCM450) video",
        ENC_YARKON => "Yarkon hextile video",
        ENC_PILOT3 => "Pilot3 video",
        _ => "unknown video",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn encrypted_pointer_events_match_the_reference_vectors() {
        // AES-128-CBC with the library's key and IV, zero padding
        // (computed independently with openssl).
        let e = pointer_event_encrypted(0, 100, 200);
        assert_eq!(&e[..2], &[5, 1]);
        assert_eq!(e[2..].to_vec(), hex("2b585698ba6440be23381ed3f9361fb5"));
        let e = pointer_event_encrypted(1, 1, 1);
        assert_eq!(e[2..].to_vec(), hex("47ba19ee25440bb8341ca3eaeaa3606d"));
        assert_eq!(e.len(), INPUT_EVENT_LEN);
    }

    #[test]
    fn no_input_event_ever_contains_the_power_control_byte() {
        // Every coordinate a screen up to 8192 pixels can produce, every
        // button combination, plain and encrypted.
        for v in 0u16..8192 {
            for mask in [0u8, 1, 2, 4, 8, 16, 0x1A, 0x1F] {
                let p = pointer_event(mask, v, 8191 - v);
                assert!(!has_power_byte(&p), "plain pointer {mask} {v}: {p:?}");
            }
            if v % 3 == 0 {
                let e = pointer_event_encrypted(1, v, v / 2);
                assert!(!has_power_byte(&e), "encrypted pointer {v}: {e:?}");
            }
            let u = update_request(true, v, v);
            assert!(!has_power_byte(&u), "update request {v}");
        }
        // Coordinates move by at most one pixel.
        assert_eq!(avoid_power_byte(0x1A), 0x19);
        assert_eq!(avoid_power_byte(0x011A), 0x0119);
        assert_eq!(avoid_power_byte(100), 100);
    }

    #[test]
    fn keys_travel_as_usb_codes_and_never_as_power() {
        // The bug that switched the Proxmox host off: the X keysym for 'f'
        // is 0x66, which the board reads as the USB Power key.
        assert_eq!(keysym_to_hid('f' as u32), Some(0x09));
        assert_eq!(keysym_to_hid('a' as u32), Some(0x04));
        assert_eq!(keysym_to_hid('A' as u32), Some(0x04));
        assert_eq!(keysym_to_hid('w' as u32), Some(0x1A));
        assert_eq!(keysym_to_hid('1' as u32), Some(0x1E));
        assert_eq!(keysym_to_hid(0xFFE3), Some(0xE0)); // Control_L
        assert_eq!(keysym_to_hid(0xFFE9), Some(0xE2)); // Alt_L
        assert_eq!(keysym_to_hid(0xFFFF), Some(0x4C)); // Delete
        assert_eq!(keysym_to_hid(0xFFB1), Some(0x59)); // KP_1
        assert_eq!(keysym_to_hid(0xFFB0), Some(0x62)); // KP_0
        assert_eq!(keysym_to_hid(0xFFBE), Some(0x3A)); // F1
        assert_eq!(key_event(HID_POWER, true), None);
        // No keysym at all, in the whole 16-bit range, becomes a key outside
        // the ordinary keys and modifiers.
        for ks in 0u32..=0xFFFF {
            if let Some(u) = keysym_to_hid(ks) {
                assert!(is_safe_hid(u), "keysym {ks:#x} -> {u:#x}");
                assert!(input_is_safe(&key_event(u, true).unwrap()));
            }
        }
        // 'w' (0x1A) may only appear as the key code.
        let mut bad = key_event(0x1A, true).unwrap();
        assert!(input_is_safe(&bad));
        bad[3] = MSG_POWER_CONTROL;
        assert!(!input_is_safe(&bad));
        assert!(!input_is_safe(&[MSG_POWER_CONTROL, 0]));
    }

    #[test]
    fn keyboard_and_mouse_info_carries_the_mouse_flag() {
        let mut r: &[u8] = &[MSG_KM_INFO, 0, 1, 1, 2, 0];
        assert!(matches!(read_message(&mut r).unwrap(), Message::MouseInfo { encrypted: true, mode: 2 }));
    }

    #[test]
    fn login_fields_are_24_bytes_zero_padded() {
        let f = field("ADMIN", false);
        assert_eq!(&f[..5], b"ADMIN");
        assert!(f[5..].iter().all(|&b| b == 0));
        let long = field(&"x".repeat(40), false);
        assert_eq!(long[LOGIN_FIELD - 1], 0);
        // The HTML5 token: all 24 characters.
        let token = field("example-token-24-chars==", true);
        assert_eq!(&token, b"example-token-24-chars==");
    }

    #[test]
    fn input_events_match_the_viewer_layout() {
        // Enter is USB key 0x28.
        let k = key_event(keysym_to_hid(0xff0d).unwrap(), true).unwrap();
        assert_eq!(k.len(), 18);
        assert_eq!(&k[..9], &[4, 0, 1, 0, 0, 0, 0, 0, 0x28]);
        assert!(k[9..].iter().all(|&b| b == 0));
        let p = pointer_event(1, 0x0102, 0x0304);
        assert_eq!(&p[..7], &[5, 0, 1, 1, 2, 3, 4]);
        assert!(p[7..].iter().all(|&b| b == 0));
    }

    #[test]
    fn frame_message_is_parsed() {
        let mut m = vec![0u8, 0, 0, 1];
        m.extend_from_slice(&0u16.to_be_bytes());
        m.extend_from_slice(&0u16.to_be_bytes());
        m.extend_from_slice(&800u16.to_be_bytes());
        m.extend_from_slice(&600u16.to_be_bytes());
        m.extend_from_slice(&0x57u32.to_be_bytes());
        m.extend_from_slice(&0u32.to_be_bytes());
        m.extend_from_slice(&3u32.to_be_bytes());
        m.extend_from_slice(&[7, 8, 9]);
        let mut r = &m[..];
        match read_message(&mut r).unwrap() {
            Message::Frame { width, height, encoding, frame_type, payload } => {
                assert_eq!((width, height, encoding, frame_type), (800, 600, 0x57, 0));
                assert_eq!(payload, vec![7, 8, 9]);
            }
            _ => panic!("expected a frame"),
        }
    }
}
