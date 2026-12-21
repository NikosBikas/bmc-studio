//! The console the window opens, whichever protocol the board speaks.
//!
//! A Supermicro board exposes two quite different remote consoles depending
//! on its generation:
//!
//! * the AMI "IVTP" console on TCP 7578, which the bundled Java viewer
//!   (`JViewerX9`, `com.ami.kvm.jviewer`) speaks;
//! * an RFB/ATEN console on TCP 5900 for the boards whose firmware carries
//!   ATEN's viewer.
//!
//! This type hides the difference so the console page draws both the same
//! way. It also carries the one piece the IVTP console needs and cannot
//! invent: the 16-byte session token, which comes out of an IPMI command.

use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use crate::ivtp;
use crate::vnc::{Kvm, Screen};

/// Which console a system is opening.
pub enum Console {
    /// RFB / ATEN console (`vnc.rs`).
    Vnc(Kvm),
    /// Supermicro's own IVTP console (`ivtp.rs`).
    Ivtp(ivtp::Console),
}

impl Console {
    pub fn screen(&self) -> Screen {
        match self {
            Console::Vnc(k) => k.screen(),
            Console::Ivtp(c) => c.screen(),
        }
    }

    pub fn shared(&self) -> Arc<Mutex<Screen>> {
        match self {
            Console::Vnc(k) => k.shared(),
            Console::Ivtp(c) => c.shared(),
        }
    }

    pub fn pointer(&self, mask: u8, x: u16, y: u16) {
        match self {
            Console::Vnc(k) => k.pointer(mask, x, y),
            Console::Ivtp(c) => c.pointer(mask, x, y),
        }
    }

    pub fn key(&self, keysym: u32, down: bool) {
        match self {
            Console::Vnc(k) => k.key(keysym, down),
            Console::Ivtp(c) => c.key(keysym, down),
        }
    }

    pub fn tap(&self, keysym: u32) {
        match self {
            Console::Vnc(k) => k.tap(keysym),
            Console::Ivtp(c) => c.tap(keysym),
        }
    }

    pub fn refresh(&self) {
        match self {
            Console::Vnc(k) => k.refresh(),
            Console::Ivtp(c) => c.refresh(),
        }
    }

    /// Ask the board to stop sending screen updates. Only the board's own
    /// console has that command; an RFB server has no equivalent.
    /// The Supermicro iKVM extras (user list, re-plug, picture quality)
    /// exist: an ATEN console on an ASPEED board.
    pub fn aten_extras(&self) -> bool {
        match self {
            // Only the small fields: no copy of the picture.
            Console::Vnc(k) => k.shared().lock().map(|s| s.dialect.contains("Supermicro") && s.connected).unwrap_or(false),
            Console::Ivtp(_) => false,
        }
    }

    pub fn send_aten(&self, bytes: Vec<u8>) {
        if let Console::Vnc(k) = self {
            k.send_raw(bytes);
        }
    }

    pub fn pause(&self) {
        if let Console::Ivtp(c) = self {
            c.pause();
        }
    }

    pub fn resume(&self) {
        if let Console::Ivtp(c) = self {
            c.resume();
        }
    }
}

/// The IPMI command that hands out a console token: netfn 0x30, command
/// 0x70, one byte 0x48 (`getKVMSessionTokenSH7757Command`). The answer is a
/// 57- or 61-byte structure whose last 17 bytes are the 16-byte token and a
/// trailing byte, which is why the original reads it at offset 40 or 44.
/// Supermicro's OEM network function 0x30. IPMIView passes it already
/// shifted with the LUN (0xC0); `build_ipmi_message` does the shifting here.
pub const KVM_TOKEN_NETFN: u8 = crate::ipmi_cmds::NETFN_SUPERMICRO;
pub const KVM_TOKEN_CMD: u8 = 0x70;
pub const KVM_TOKEN_SELECTOR: u8 = 0x48;

/// Ask a board for a console token, using the IPMI login the window already
/// has. Blocks for at most a few seconds.
pub fn fetch_token(host: &str, user: &str, password: &str) -> Result<String, String> {
    let timeout = Duration::from_secs(crate::mechanics::DEFAULT_TIMEOUT_S as u64);
    let mut client = crate::ipmi::Client::open(
        host,
        user,
        password,
        crate::mechanics::DEFAULT_CIPHER_SUITE,
        timeout,
        crate::mechanics::DEFAULT_RETRY,
    )?;
    let data = client.command(KVM_TOKEN_NETFN, KVM_TOKEN_CMD, &[KVM_TOKEN_SELECTOR]);
    client.close();
    let data = data?;
    token_from_answer(&data)
}

/// Pull the token out of the answer. The original picks offset 40 from a
/// 57-byte answer and 44 from a 61-byte one; both are "17 bytes from the
/// end", so a board that trims the completion code still lands right.
pub fn token_from_answer(data: &[u8]) -> Result<String, String> {
    if data.len() < 17 {
        return Err(format!(
            "the board's console token answer was only {} bytes",
            data.len()
        ));
    }
    let start = data.len() - 17;
    let raw = &data[start..start + 16];
    let text: String = raw
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| if c.is_ascii_graphic() { *c as char } else { '?' })
        .collect();
    if text.is_empty() {
        return Err("the board returned an empty console token".into());
    }
    Ok(text)
}

/// The IPMI command that reports which port a board puts a service on:
/// netfn 0x30, command 0x70, `0x67 0x00 <service>`, answered with a
/// little-endian 16-bit port. Service 2 is the KVM console. This is how the
/// original finds a console port that is not the default.
pub fn fetch_port(host: &str, user: &str, password: &str, service: u8) -> Result<u16, String> {
    let timeout = Duration::from_secs(crate::mechanics::DEFAULT_TIMEOUT_S as u64);
    let mut client = crate::ipmi::Client::open(
        host,
        user,
        password,
        crate::mechanics::DEFAULT_CIPHER_SUITE,
        timeout,
        crate::mechanics::DEFAULT_RETRY,
    )?;
    let data = client.command(KVM_TOKEN_NETFN, KVM_TOKEN_CMD, &[0x67, 0x00, service]);
    client.close();
    let data = data?;
    if data.len() < 2 {
        return Err("the board sent no port".into());
    }
    Ok(u16::from_le_bytes([data[0], data[1]]))
}

/// Which service number asks for the console port (`IPMIOEMPortServiceCommand`
/// callers pass 2 for the KVM screen and 15 for the TLS tunnel).
pub const PORT_SERVICE_KVM: u8 = 2;
/// Service 15 answers with the board's stunnel version in its first byte,
/// which decides the console's client certificate (`tls::cert_pairs_for`).
pub const PORT_SERVICE_STUNNEL: u8 = 15;

/// Starts the error a board without an IVTP console gets, so the page can
/// switch to the RFB (ATEN iKVM) console on 5900 by itself.
pub const NO_IVTP: &str = "this board has no IVTP console";

/// True when nothing listens on the IVTP port but 5900 greets with "RFB".
fn speaks_rfb_instead(host: &str, ivtp_port: u16) -> bool {
    use std::io::Read;
    use std::net::{TcpStream, ToSocketAddrs};
    let open = |port: u16| -> Option<TcpStream> {
        let addr = (host, port).to_socket_addrs().ok()?.next()?;
        TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()
    };
    if open(ivtp_port).is_some() {
        return false;
    }
    let Some(mut s) = open(crate::vnc::DEFAULT_PORT) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut banner = [0u8; 4];
    s.read_exact(&mut banner).is_ok() && &banner == b"RFB "
}

/// Open an IVTP console: fetch the token with the IPMI login, then connect.
/// Runs on its own thread and hands the console back through a channel, so
/// the window keeps drawing while the board answers.
pub fn open_ivtp_in_background(
    host: String,
    port: u16,
    user: String,
    password: String,
    token: String,
) -> mpsc::Receiver<Result<ivtp::Console, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("ivtp-open".into())
        .spawn(move || {
            if speaks_rfb_instead(&host, if port == 0 { ivtp::IVTP_PORT } else { port }) {
                let _ = tx.send(Err(format!(
                    "{NO_IVTP} (port {} is closed, 5900 answers as Supermicro iKVM)",
                    if port == 0 { ivtp::IVTP_PORT } else { port }
                )));
                return;
            }
            let answer = if token.trim().is_empty() {
                fetch_token(&host, &user, &password)
            } else {
                Ok(token.trim().to_string())
            };
            // A port of zero means "ask the board which one it uses".
            let port = if port == 0 {
                fetch_port(&host, &user, &password, PORT_SERVICE_KVM)
                    .unwrap_or(ivtp::IVTP_PORT)
            } else {
                port
            };
            let sent = match answer {
                Ok(t) => {
                    let mut opt = ivtp::Options::new(&host);
                    opt.port = port;
                    opt.token = t;
                    Ok(ivtp::Console::connect(opt))
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(sent);
        })
        .ok();
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_57_byte_answer_yields_the_token_at_offset_40() {
        let mut d = vec![0x11u8; 57];
        d[40..56].copy_from_slice(b"ABCDEFGHIJKLMNOP");
        assert_eq!(token_from_answer(&d).unwrap(), "ABCDEFGHIJKLMNOP");
    }

    #[test]
    fn a_61_byte_answer_yields_the_token_at_offset_44() {
        let mut d = vec![0x22u8; 61];
        d[44..60].copy_from_slice(b"0123456789abcdef");
        assert_eq!(token_from_answer(&d).unwrap(), "0123456789abcdef");
    }

    #[test]
    fn a_short_answer_is_refused_rather_than_guessed() {
        assert!(token_from_answer(&[1, 2, 3]).is_err());
    }

    #[test]
    fn a_token_with_a_trailing_nul_is_trimmed() {
        let mut d = vec![0u8; 57];
        d[40..47].copy_from_slice(b"TOKEN12");
        assert_eq!(token_from_answer(&d).unwrap(), "TOKEN12");
    }
}
