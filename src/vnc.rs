//! A small, dependency-free RFB (VNC) client for the KVM console page.
//!
//! BMCs — Supermicro's included — expose their remote console as an RFB
//! server on TCP 5900 (RFC 6143). The original IPMIView shipped a Java
//! applet for it; this module speaks the same protocol directly, so the
//! console picture, the mouse and the keyboard all come from the real board
//! instead of a picture of one.
//!
//! Supported: RFB 3.3 / 3.7 / 3.8, security types None (1) and VNC
//! authentication (2), Raw and CopyRect rectangles, the DesktopSize
//! pseudo-encoding (the BMC may change resolution at boot), pointer and key
//! events. Not supported: Tight/ZRLE/JPEG encodings (never requested).
//!
//! Threading: `Kvm::connect` returns immediately. One worker thread reads and
//! decodes updates into a shared `Screen`; one writer thread sends pointer and
//! key events, so a slow socket never blocks the UI.

use crate::i18n::t;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Default RFB port. Display :0 is 5900, which is where every BMC's iKVM
/// listens (`mechanics::KVM_CONSOLE_PORT`).
pub const DEFAULT_PORT: u16 = 5900;
pub const RFB_VERSION: &str = "RFB 003.008\n";

/// Shared, lockable view of the remote screen plus its connection state.
#[derive(Clone, Default)]
pub struct Screen {
    pub width: usize,
    pub height: usize,
    /// Tightly packed RGBA, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Bumped on every framebuffer change so the UI knows when to re-upload.
    pub generation: u64,
    pub name: String,
    pub connected: bool,
    pub status: String,
    pub updates: u64,
    pub bytes: u64,
    /// "VNC" or "Supermicro iKVM", once the handshake has decided.
    pub dialect: String,
    /// Video format the board uses (ATEN encoding name), if any.
    pub video: String,
    /// The board reports it has no picture (host off / no signal).
    pub no_signal: bool,
    /// Who else has this board's console open: (id, user, address).
    pub users: Vec<(String, String, String)>,
    /// Picture quality the board sends (AST2100 luminance table 1…11; 0 unknown).
    pub quality: u8,
}

/// How to log in to the console port.
#[derive(Clone, Debug)]
pub enum Login {
    /// Plain RFB: security None or the VNC DES password.
    Vnc { password: String },
    /// Supermicro / ATEN iKVM: the IPMI user name and password.
    Aten { user: String, password: String, secure: Secure },
    /// Try to tell from the security types the board offers.
    Auto { user: String, password: String, secure: Secure },
}

/// Encrypted-console settings (newer boards; see `tls.rs`).
#[derive(Clone, Debug)]
pub struct Secure {
    pub tls: crate::tls::TlsMode,
    /// Folder of an IPMIView installation (or its BMCSecurity folder) whose
    /// client certificate the board expects; empty = look in the usual places.
    pub cert_dir: String,
}

impl Default for Secure {
    fn default() -> Self {
        Secure { tls: crate::tls::TlsMode::Auto, cert_dir: String::new() }
    }
}

/// True when `host:port` greets with an RFB banner within a few seconds.
fn answers_rfb(host: &str, port: u16) -> bool {
    let Ok(addr) = resolve(host, port) else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(4)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
    let mut b = [0u8; 4];
    let ok = s.read_exact(&mut b).is_ok() && &b == b"RFB ";
    let _ = s.shutdown(Shutdown::Both);
    ok
}

/// Boards whose console only works through the HTML5 WebSocket (port 5900
/// refused the client certificates), for the rest of this run.
static HTML5_HOSTS: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// For encrypted boards: web login for the console user, then a loopback TLS
/// tunnel. Returns the address to speak RFB to and the login to use.
fn prepare_secure(
    host: &str,
    port: u16,
    login: Login,
    screen: &Arc<Mutex<Screen>>,
    stop: &Arc<AtomicBool>,
) -> Result<(String, u16, Login), String> {
    let (user, password, secure) = match &login {
        Login::Aten { user, password, secure } | Login::Auto { user, password, secure } => {
            (user.clone(), password.clone(), secure.clone())
        }
        Login::Vnc { .. } => return Ok((host.to_string(), port, login)),
    };
    use crate::tls::{self, TlsMode};
    let use_tls = match secure.tls {
        TlsMode::Off => false,
        TlsMode::On => true,
        TlsMode::Auto => {
            set_status(screen, crate::tr!("checking the console port {host}:{port}…", host = host, port = port), false);
            !answers_rfb(host, port)
        }
    };
    if !use_tls {
        return Ok((host.to_string(), port, login));
    }
    // Which client certificate the board wants: it says through the IPMI
    // port command (service 15), as IPMIView 2.25 asks it.
    set_status(screen, t("asking the board which console certificate it wants…"), false);
    let version = crate::console::fetch_port(host, &user, &password, crate::console::PORT_SERVICE_STUNNEL)
        .ok()
        .map(|p| (p & 0xFF) as u8);
    let mut attempts: Vec<(Option<std::path::PathBuf>, (&str, &str))> = tls::cert_pairs_for(version)
        .into_iter()
        .filter_map(|pair| tls::find_cert(&secure.cert_dir, pair.0, pair.1).map(|d| (Some(d), pair)))
        .collect();
    let had_cert = !attempts.is_empty();
    attempts.push((None, ("", "")));
    let config_for = |a: &(Option<std::path::PathBuf>, (&str, &str))| tls::client_config_with(a.0.as_deref().map(|d| (d, a.1)));
    let config = config_for(&attempts[0])?;
    set_status(screen, t("signing in to the board's web page for a console login…"), false);
    let (web_user, web_password) = (user.clone(), password.clone());
    let (mut user, mut password, mut port) = (user, password, port);
    match tls::fetch_web_login(host, &user, &password, config.clone()) {
        Ok(web) => {
            user = web.user;
            password = web.password;
            if let Some(p) = web.port {
                port = p;
            }
        }
        Err(e) => set_status(screen, crate::tr!("{e}; trying the IPMI login instead", e = e), false),
    }
    let mut last_err = String::new();
    let mut local = None;
    // Boards already known to refuse port 5900 go straight to HTML5.
    let html5_known = HTML5_HOSTS.lock().map(|h| h.contains(host)).unwrap_or(false);
    for a in attempts.iter().filter(|_| !html5_known) {
        let what = if a.0.is_some() { crate::tr!("certificate {name}", name = a.1 .0) } else { t("no client certificate").to_string() };
        set_status(screen, crate::tr!("opening the encrypted console on {host}:{port} ({what})…", host = host, port = port, what = what), false);
        match config_for(a).and_then(|c| tls::start_tunnel(host, port, c, stop.clone())) {
            Ok(p) => {
                local = Some(p);
                break;
            }
            Err(e) => last_err = e,
        }
    }
    // Firmware 01.8x refuses IPMIView's client certificates on the console
    // port; its own HTML5 viewer goes through a WebSocket on the web port
    // instead, signed in with a one-time token from the console page.
    if local.is_none() {
        crate::store::log(&format!("console: {host}:{port} refused ({last_err})"));
        set_status(screen, t("opening the console through the board's HTML5 route (web port 443)…"), false);
        let html5 = crate::tls::fetch_html5_login(host, &web_user, &web_password)
            .and_then(|(token, cookie)| crate::tls::start_ws_tunnel(host, &cookie, stop.clone()).map(|p| (token, p)));
        match html5 {
            Ok((token, p)) => {
                if let Ok(mut h) = HTML5_HOSTS.lock() {
                    h.insert(host.to_string());
                }
                crate::store::log(&format!("console: {host}: using the HTML5 console WebSocket"));
                if let Ok(mut s) = screen.lock() {
                    s.dialect = "Supermicro iKVM (encrypted, HTML5 route)".into();
                }
                return Ok(("127.0.0.1".to_string(), p, Login::Aten { user: token, password: String::new(), secure }));
            }
            Err(e) => last_err = crate::tr!("{earlier}; HTML5 route: {e}", earlier = last_err, e = e),
        }
    }
    let local = local.ok_or_else(|| {
        if !had_cert {
            // `t` of the constant: the certificate banner looks for the same text.
            crate::tr!("{needs}. Choose an IPMIView folder (version 2.25 or later; free from Supermicro) and connect again. ({error})",
                needs = t(crate::tls::NEEDS_CERT),
                error = last_err
            )
        } else {
            last_err
        }
    })?;
    if let Ok(mut s) = screen.lock() {
        s.dialect = "Supermicro iKVM (encrypted)".into();
    }
    Ok(("127.0.0.1".to_string(), local, Login::Aten { user, password, secure }))
}

pub enum Cmd {
    Pointer { mask: u8, x: u16, y: u16 },
    Key { keysym: u32, down: bool },
    FullUpdate,
    /// An ATEN console message built in `aten` (re-plug, picture quality).
    Raw(Vec<u8>),
    Close,
}

/// Handle held by the UI. Dropping it closes the console.
pub struct Kvm {
    pub host: String,
    pub port: u16,
    screen: Arc<Mutex<Screen>>,
    cmd: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    sock: Arc<Mutex<Option<TcpStream>>>,
    connected_at: std::time::Instant,
}

impl Kvm {
    /// Start a console session; never blocks (the TCP connect runs in the
    /// worker thread).
    pub fn connect(host: &str, port: u16, password: String) -> Kvm {
        Kvm::connect_with(host, port, Login::Vnc { password })
    }

    pub fn connect_with(host: &str, port: u16, login: Login) -> Kvm {
        let screen = Arc::new(Mutex::new(Screen {
            status: crate::tr!("connecting to {host}:{port}", host = host, port = port),
            ..Default::default()
        }));
        let (tx, rx) = channel::<Cmd>();
        let stop = Arc::new(AtomicBool::new(false));
        let sock_slot: Arc<Mutex<Option<TcpStream>>> = Arc::new(Mutex::new(None));

        let worker = {
            let screen = screen.clone();
            let stop = stop.clone();
            let sock_slot = sock_slot.clone();
            let host = host.to_string();
            std::thread::Builder::new()
                .name("rfb-reader".into())
                .spawn(move || run(host, port, login, screen, rx, stop, sock_slot))
                .ok()
        };
        if worker.is_none() {
            if let Ok(mut s) = screen.lock() {
                s.status = t("could not start the console thread").into();
            }
        }
        Kvm {
            host: host.to_string(),
            port,
            screen,
            cmd: tx,
            stop,
            sock: sock_slot,
            connected_at: std::time::Instant::now(),
        }
    }

    pub fn screen(&self) -> Screen {
        self.screen.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn shared(&self) -> Arc<Mutex<Screen>> {
        self.screen.clone()
    }

    pub fn uptime(&self) -> Duration {
        self.connected_at.elapsed()
    }

    pub fn pointer(&self, mask: u8, x: u16, y: u16) {
        let _ = self.cmd.send(Cmd::Pointer { mask, x, y });
    }

    pub fn key(&self, keysym: u32, down: bool) {
        let _ = self.cmd.send(Cmd::Key { keysym, down });
    }

    pub fn tap(&self, keysym: u32) {
        let _ = self.cmd.send(Cmd::Key { keysym, down: true });
        let _ = self.cmd.send(Cmd::Key { keysym, down: false });
    }

    /// Ask for the whole screen again (after a resize or an idle period).
    pub fn refresh(&self) {
        let _ = self.cmd.send(Cmd::FullUpdate);
    }

    /// Sends an ATEN console message (Supermicro iKVM only; checked again
    /// by the writer like everything else).
    pub fn send_raw(&self, bytes: Vec<u8>) {
        let _ = self.cmd.send(Cmd::Raw(bytes));
    }

    pub fn connected(&self) -> bool {
        self.screen.lock().map(|s| s.connected).unwrap_or(false)
    }
}

impl Drop for Kvm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd.send(Cmd::Close);
        if let Ok(slot) = self.sock.lock() {
            if let Some(s) = slot.as_ref() {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }
}

fn set_status(screen: &Arc<Mutex<Screen>>, text: impl Into<String>, connected: bool) {
    if let Ok(mut s) = screen.lock() {
        s.status = text.into();
        s.connected = connected;
    }
}

/// True when `status` is the text the `tr!` template `english` gives (in the
/// chosen language), whatever its values: the template's fixed parts appear
/// in it in order, the first at the start.
fn made_from(status: &str, english: &'static str) -> bool {
    let template = t(english);
    let mut rest = status;
    let mut matched = false;
    for (i, part) in template.split(['{', '}']).enumerate() {
        if i % 2 == 1 || part.is_empty() {
            continue;
        }
        match rest.find(part) {
            Some(at) if at == 0 || i > 0 => {
                rest = &rest[at + part.len()..];
                matched = true;
            }
            _ => return false,
        }
    }
    matched
}

/// The console's own end texts ("console closed …", "console lost …"),
/// which the closing code keeps instead of a plain "console closed".
fn console_ended(status: &str) -> bool {
    status.starts_with("console")
        || made_from(status, "console closed")
        || made_from(status, "console closed by the board")
        || made_from(status, "console lost: {e}")
}

fn resolve(host: &str, port: u16) -> Result<std::net::SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| crate::tr!("cannot resolve {host}:{port}: {e}", host = host, port = port, e = e))?
        .next()
        .ok_or_else(|| crate::tr!("{host}:{port} has no address", host = host, port = port))
}

fn run(
    host: String,
    port: u16,
    login: Login,
    screen: Arc<Mutex<Screen>>,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
    sock_slot: Arc<Mutex<Option<TcpStream>>>,
) {
    // A lab or virtual board (address with its own IPMI port): its console
    // is where it said at sign-in, and may be a standard VNC server.
    let (host, port, login) = match crate::ipmi::explicit_port(&host) {
        Some(_) => {
            if let Login::Aten { user, password, .. } | Login::Auto { user, password, .. } = &login {
                crate::ipmi::learn_service_ports(&host, user, password);
            }
            let (h, p) = crate::ipmi::console_endpoint(&host, port);
            let login = match login {
                Login::Aten { user, password, secure } => Login::Auto { user, password, secure },
                other => other,
            };
            (h, p, login)
        }
        None => (host, port, login),
    };
    let board = host.clone();
    let (host, port, login) = match prepare_secure(&host, port, login, &screen, &stop) {
        Ok(t) => t,
        Err(e) => return set_status(&screen, e, false),
    };
    let encrypted = host != board;
    let addr = match resolve(&host, port) {
        Ok(a) => a,
        Err(e) => return set_status(&screen, e, false),
    };
    let stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
        Ok(s) => s,
        Err(e) => {
            return set_status(
                &screen,
                crate::tr!("cannot reach {host}:{port} ({e}). Is the board's remote console enabled?", host = host, port = port, e = e),
                false,
            )
        }
    };
    let _ = stream.set_nodelay(true);
    let writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => return set_status(&screen, crate::tr!("socket error: {e}", e = e), false),
    };
    if let Ok(mut slot) = sock_slot.lock() {
        if let Ok(s) = stream.try_clone() {
            *slot = Some(s);
        }
    }

    let mut reader = BufReader::new(stream);
    let mut out = writer;
    let _ = out.set_read_timeout(Some(Duration::from_secs(10)));
    let init = match handshake(&mut reader, &mut out, &login) {
        Ok(i) => i,
        Err(e) => {
            let _ = out.shutdown(Shutdown::Both);
            return set_status(&screen, e, false);
        }
    };
    // An idle screen legitimately means no traffic for minutes; block until
    // the board speaks or the socket is shut down.
    let _ = reader.get_ref().set_read_timeout(None);

    if let Ok(mut s) = screen.lock() {
        s.width = init.width;
        s.height = init.height;
        s.name = init.name.clone();
        s.rgba = vec![0u8; init.width * init.height * 4];
        // Opaque black, not the zero-alpha the server leaves unused.
        for px in s.rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        s.connected = true;
        s.dialect = match (init.aten, encrypted) {
            _ if s.dialect.contains("HTML5") => s.dialect.clone(),
            (true, true) => "Supermicro iKVM (encrypted)".into(),
            (true, false) => "Supermicro iKVM".into(),
            _ => "VNC".into(),
        };
        s.status = crate::tr!("connected to {name} — {width}×{height}, {version}",
            name = if init.name.is_empty() { board.as_str() } else { init.name.as_str() },
            width = init.width,
            height = init.height,
            version = init.version
        );
    }

    let writer_stop = stop.clone();
    let writer_screen = screen.clone();
    let aten = init.aten;
    // One lock for every write to the board, so two threads can never mix
    // the bytes of two messages (the original locks the same way around each
    // message it composes).
    let wlock = Arc::new(Mutex::new(()));
    let writer_lock = wlock.clone();
    // Set by the board's mouse info (messages 0x35/0x37); the writer then
    // sends encrypted pointer events.
    let mouse_encrypted = Arc::new(AtomicBool::new(false));
    let writer_mouse = mouse_encrypted.clone();
    let _ = std::thread::Builder::new()
        .name("rfb-writer".into())
        .spawn(move || writer_loop(out, rx, writer_stop, writer_screen, aten, writer_mouse, writer_lock));

    if init.aten {
        aten_loop(&mut reader, &screen, &stop, init.width, init.height, &mouse_encrypted, &wlock);
        if !stop.load(Ordering::SeqCst) {
            stop.store(true, Ordering::SeqCst);
        }
        if let Ok(mut s) = screen.lock() {
            s.connected = false;
            if !console_ended(&s.status) {
                s.status = t("console closed").into();
            }
        }
        return;
    }

    // Reader loop: one outstanding framebuffer request at a time, with a
    // floor between requests so a server that always answers in full cannot
    // saturate the link or the UI (a real board sends nothing when the screen
    // is unchanged).
    let mut full = true;
    let mut last_request = std::time::Instant::now() - Duration::from_millis(200);
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let gap = Duration::from_millis(40).saturating_sub(last_request.elapsed());
        if !gap.is_zero() {
            std::thread::sleep(gap);
            if stop.load(Ordering::SeqCst) {
                break;
            }
        }
        let (sw, sh) = screen.lock().map(|s| (s.width, s.height)).unwrap_or((0, 0));
        if !request_update(&mut reader.get_mut(), full, sw, sh) {
            break;
        }
        last_request = std::time::Instant::now();
        full = false;
        match read_update(&mut reader) {
            Ok(rects) => {
                // After a new screen size the next request must be a full
                // one: a server (QEMU) may answer the first request with the
                // size alone, and an unchanged screen sends nothing more.
                if rects.iter().any(|r| matches!(r, Rect::Resize { .. })) {
                    full = true;
                }
                apply(&screen, rects)
            }
            Err(e) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let text = if e.kind() == io::ErrorKind::UnexpectedEof {
                    t("console closed by the board").to_string()
                } else {
                    crate::tr!("console lost: {e}", e = e)
                };
                set_status(&screen, text, false);
                stop.store(true, Ordering::SeqCst);
                break;
            }
        }
    }
    set_status(&screen, t("console closed"), false);
}

struct Init {
    width: usize,
    height: usize,
    name: String,
    version: String,
    aten: bool,
}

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
fn read_string(r: &mut impl Read, len: usize) -> io::Result<String> {
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn handshake(r: &mut impl Read, w: &mut impl Write, login: &Login) -> Result<Init, String> {
    let (password, aten_user, want_aten) = match login {
        Login::Vnc { password } => (password.as_str(), None, Some(false)),
        Login::Aten { user, password, .. } => (password.as_str(), Some(user.as_str()), Some(true)),
        Login::Auto { user, password, .. } => (password.as_str(), Some(user.as_str()), None),
    };
    let mut banner = [0u8; 12];
    r.read_exact(&mut banner)
        .map_err(|e| crate::tr!("no answer from the console port: {e}", e = e))?;
    let text = String::from_utf8_lossy(&banner).to_string();
    if !text.starts_with("RFB ") {
        return Err(crate::tr!("not an RFB server: {answer} (a BMC's console port speaks RFB; check the port number)",
            answer = format!("{:?}", text.trim_end())
        ));
    }
    let major: u32 = text[4..7].trim().parse().unwrap_or(0);
    let mut minor: u32 = text[8..11].trim().parse().unwrap_or(0);
    // "RFB 055.008": the ATEN console of firmware 01.8x behind its HTML5
    // WebSocket. Its viewer answers with the same version, then signs in
    // the ATEN way (security list, 24-byte prompt, 48-byte answer).
    let aten_55 = major == 55 && minor == 8;
    if major != 3 && !aten_55 {
        return Err(crate::tr!("unsupported RFB version {version}", version = text));
    }
    if minor > 8 {
        minor = 8;
    }
    let ours = if aten_55 {
        "RFB 055.008\n".to_string()
    } else if minor == 8 {
        RFB_VERSION.to_string()
    } else {
        format!("RFB 003.{minor:03}\n")
    };
    let want_aten = if aten_55 { Some(true) } else { want_aten };
    w.write_all(ours.as_bytes())
        .map_err(|e| crate::tr!("cannot send version: {e}", e = e))?;

    let security: u8;
    if minor >= 7 {
        let count = read_u8(r).map_err(io_msg)?;
        if count == 0 {
            let len = read_u32(r).map_err(io_msg)? as usize;
            let reason = read_string(r, len.min(4096)).map_err(io_msg)?;
            return Err(crate::tr!("the board refused the connection: {reason}", reason = reason));
        }
        let mut types = vec![0u8; count as usize];
        r.read_exact(&mut types).map_err(io_msg)?;
        // Supermicro boards offer neither None nor the VNC password; their
        // viewer simply answers with the last type in the list.
        let aten = match want_aten {
            Some(v) => v,
            None => !types.contains(&1) && !types.contains(&2),
        };
        if aten {
            let last = *types.last().unwrap_or(&16);
            w.write_all(&[last]).map_err(io_msg)?;
            crate::aten::authenticate(r, w, aten_user.unwrap_or(""), password, aten_55)?;
            let init = crate::aten::server_init(r).map_err(io_msg)?;
            if init.width > 16384 || init.height > 16384 {
                return Err(crate::tr!("the board reported an unusable screen {width}×{height}",
                    width = init.width,
                    height = init.height
                ));
            }
            return Ok(Init {
                width: init.width.max(1),
                height: init.height.max(1),
                name: init.name,
                version: format!("Supermicro iKVM (RFB 3.{minor}, security {last})"),
                aten: true,
            });
        }
        security = if types.contains(&2) && !password.is_empty() {
            2
        } else if types.contains(&1) {
            1
        } else if types.contains(&2) {
            2
        } else {
            return Err(crate::tr!("the board offers only security types {types}; this client supports None (1) and VNC password (2)",
                types = format!("{:?}", types)
            ));
        };
        w.write_all(&[security]).map_err(io_msg)?;
    } else {
        // RFB 3.3: the server picks, not the client.
        let t = read_u32(r).map_err(io_msg)?;
        match t {
            0 => {
                let len = read_u32(r).map_err(io_msg)? as usize;
                let reason = read_string(r, len.min(4096)).map_err(io_msg)?;
                return Err(crate::tr!("the board refused the connection: {reason}", reason = reason));
            }
            1 => security = 1,
            2 => security = 2,
            other => return Err(crate::tr!("unsupported RFB 3.3 security type {other}", other = other)),
        }
    }

    if security == 2 {
        let mut challenge = [0u8; 16];
        r.read_exact(&mut challenge).map_err(io_msg)?;
        let answer = crate::des::vnc_response(password, &challenge);
        w.write_all(&answer).map_err(io_msg)?;
    }
    if security == 2 || minor >= 8 {
        let result = read_u32(r).map_err(io_msg)?;
        if result != 0 {
            let reason = if minor >= 8 {
                read_u32(r)
                    .ok()
                    .map(|len| read_string(r, (len as usize).min(4096)).unwrap_or_default())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let suffix = if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            };
            return Err(if result == 2 {
                crate::tr!("too many console sessions on this board{suffix}", suffix = suffix)
            } else {
                crate::tr!("console login failed{suffix}", suffix = suffix)
            });
        }
    }

    // ClientInit: shared = 1, so opening this console does not kick out the
    // board's other viewer.
    w.write_all(&[1]).map_err(io_msg)?;

    let width = read_u16(r).map_err(io_msg)? as usize;
    let height = read_u16(r).map_err(io_msg)? as usize;
    let mut pf = [0u8; 16];
    r.read_exact(&mut pf).map_err(io_msg)?;
    let name_len = read_u32(r).map_err(io_msg)? as usize;
    let name = read_string(r, name_len.min(4096)).map_err(io_msg)?;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(crate::tr!("the board reported an unusable screen {width}×{height}", width = width, height = height));
    }

    // Ask for 32 bpp RGBA, little-endian, so decoding is a plain memcpy.
    let set_pf: [u8; 20] = [
        0, 0, 0, 0, // message type + padding
        32, 24, 0, 1, // bpp, depth, big-endian, true colour
        0, 255, 0, 255, 0, 255, // max R, G, B
        0, 8, 16, 0, 0, 0, // shifts R, G, B, padding
    ];
    w.write_all(&set_pf).map_err(io_msg)?;
    // Raw and DesktopSize only: every server must support Raw.
    let mut enc: Vec<u8> = vec![2, 0, 0, 2];
    enc.extend_from_slice(&0i32.to_be_bytes());
    enc.extend_from_slice(&(-223i32).to_be_bytes());
    w.write_all(&enc).map_err(io_msg)?;
    let _ = w.flush();

    Ok(Init {
        width,
        height,
        name,
        version: format!("RFB 3.{minor}"),
        aten: false,
    })
}

fn io_msg(e: io::Error) -> String {
    crate::tr!("protocol error: {e}", e = e)
}

/// FramebufferUpdateRequest for the whole screen. The area must be the real
/// size: a Supermicro board takes 0×0 as "everything", but a standard VNC
/// server (QEMU) then sends nothing.
fn request_update(w: &mut TcpStream, full: bool, width: usize, height: usize) -> bool {
    let (wb, hb) = ((width.min(65535) as u16).to_be_bytes(), (height.min(65535) as u16).to_be_bytes());
    let msg = [3u8, if full { 0 } else { 1 }, 0, 0, 0, 0, wb[0], wb[1], hb[0], hb[1]];
    if w.write_all(&msg).is_err() {
        return false;
    }
    let _ = w.flush();
    true
}

#[derive(Debug)]
enum Rect {
    Pixels { x: usize, y: usize, w: usize, h: usize, data: Vec<u8> },
    CopyRect { x: usize, y: usize, w: usize, h: usize, sx: usize, sy: usize },
    Resize { w: usize, h: usize },
}

/// Read one server message and return every rectangle it carries. Non-picture
/// messages (bell, colour map, clipboard) are consumed and skipped.
fn read_update(r: &mut impl Read) -> io::Result<Vec<Rect>> {
    let total_rects;
    loop {
        let msg = read_u8(r)?;
        match msg {
            0 => {
                let _padding = read_u8(r)?;
                total_rects = read_u16(r)?;
                break;
            }
            1 => {
                // SetColourMapEntries — ignored, we asked for true colour.
                let _pad = read_u8(r)?;
                let _first = read_u16(r)?;
                let count = read_u16(r)? as usize;
                let mut skip = vec![0u8; count * 6];
                r.read_exact(&mut skip)?;
            }
            2 => {
                // Bell: no rectangle follows, keep waiting for one.
            }
            3 => {
                let mut pad = [0u8; 3];
                r.read_exact(&mut pad)?;
                let len = read_u32(r)? as usize;
                let mut skip = vec![0u8; len.min(1 << 20)];
                r.read_exact(&mut skip)?;
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected server message {other}"),
                ))
            }
        }
    }

    let mut rects = Vec::new();
    for _ in 0..total_rects {
        let x = read_u16(r)? as usize;
        let y = read_u16(r)? as usize;
        let w = read_u16(r)? as usize;
        let h = read_u16(r)? as usize;
        let encoding = read_u32(r)? as i32;
        match encoding {
            0 => {
                let mut data = vec![0u8; w * h * 4];
                r.read_exact(&mut data)?;
                rects.push(Rect::Pixels { x, y, w, h, data });
            }
            1 => {
                let sx = read_u16(r)? as usize;
                let sy = read_u16(r)? as usize;
                rects.push(Rect::CopyRect { x, y, w, h, sx, sy });
            }
            -223 => rects.push(Rect::Resize { w, h }),
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("server used encoding {other}, which was never requested"),
                ))
            }
        }
    }
    Ok(rects)
}

fn blank(w: usize, h: usize) -> Vec<u8> {
    let mut v = vec![0u8; w * h * 4];
    for px in v.chunks_exact_mut(4) {
        px[3] = 255;
    }
    v
}

fn apply(screen: &Arc<Mutex<Screen>>, rects: Vec<Rect>) {
    let Ok(mut s) = screen.lock() else { return };
    let mut changed = false;
    for rect in rects {
        match rect {
            Rect::Resize { w, h } => {
                if w > 0 && h > 0 && w <= 16384 && h <= 16384 {
                    s.width = w;
                    s.height = h;
                    s.rgba = blank(w, h);
                    changed = true;
                }
            }
            Rect::Pixels { x, y, w, h, data } => {
                s.bytes += data.len() as u64;
                if x + w <= s.width && y + h <= s.height {
                    for row in 0..h {
                        let dst = ((y + row) * s.width + x) * 4;
                        let line = &mut s.rgba[dst..dst + w * 4];
                        line.copy_from_slice(&data[row * w * 4..(row + 1) * w * 4]);
                        // The fourth byte is unused padding in RFB (QEMU sends
                        // 0); the picture must be opaque.
                        for px in line.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                    changed = true;
                }
            }
            Rect::CopyRect { x, y, w, h, sx, sy } => {
                if x + w <= s.width && y + h <= s.height && sx + w <= s.width && sy + h <= s.height {
                    let mut tmp = vec![0u8; w * h * 4];
                    for row in 0..h {
                        let src = ((sy + row) * s.width + sx) * 4;
                        tmp[row * w * 4..(row + 1) * w * 4].copy_from_slice(&s.rgba[src..src + w * 4]);
                    }
                    for row in 0..h {
                        let dst = ((y + row) * s.width + x) * 4;
                        s.rgba[dst..dst + w * 4].copy_from_slice(&tmp[row * w * 4..(row + 1) * w * 4]);
                    }
                    changed = true;
                }
            }
        }
    }
    if changed {
        s.generation = s.generation.wrapping_add(1);
        s.updates = s.updates.wrapping_add(1);
    }
}

/// One video decoder per board chip (`RMDecoder::GetDecoder` 0x1b670 picks it
/// by encoding and keeps it for the session).
enum Video {
    Ast2100(crate::ast2100::Decoder),
    Hermon(crate::hermon::Decoder),
    Yarkon(crate::yarkon::Decoder),
    Pilot3(crate::pilot3::Decoder),
}

impl Video {
    fn for_encoding(encoding: u32) -> Option<Video> {
        use crate::aten::*;
        Some(match encoding {
            ENC_AST2100 => Video::Ast2100(crate::ast2100::Decoder::new()),
            ENC_HERMON => Video::Hermon(crate::hermon::Decoder::new()),
            ENC_YARKON => Video::Yarkon(crate::yarkon::Decoder::new()),
            ENC_PILOT3 => Video::Pilot3(crate::pilot3::Decoder::new()),
            _ => return None,
        })
    }

    fn decode(&mut self, data: &[u8], w: usize, h: usize, rgba: &mut [u8]) -> Result<usize, String> {
        match self {
            Video::Ast2100(d) => d.decode(data, w, h, rgba),
            Video::Hermon(d) => d.decode(data, w, h, rgba),
            Video::Yarkon(d) => d.decode(data, w, h, rgba),
            Video::Pilot3(d) => d.decode(data, w, h, rgba),
        }
    }
}

/// Reader loop for the Supermicro dialect: ask for a picture, then handle the
/// board's messages until a frame arrives; decode it into the shared screen.
fn aten_loop(
    reader: &mut BufReader<TcpStream>,
    screen: &Arc<Mutex<Screen>>,
    stop: &Arc<AtomicBool>,
    width: usize,
    height: usize,
    mouse_encrypted: &Arc<AtomicBool>,
    wlock: &Arc<Mutex<()>>,
) {
    use crate::aten::{self, Message};
    // Ask for the mouse info once, as the original does after login.
    {
        let _g = wlock.lock();
        let _ = reader.get_mut().write_all(&aten::MOUSE_INFO_REQUEST);
    }
    let mut decoder: Option<Video> = None;
    // Some Hermon boards fill the encoding only in the first update and send
    // 0 afterwards; the last non-zero value is kept.
    let mut active_encoding: u32 = 0;
    let (mut w, mut h) = (width, height);
    let mut first = true;
    let mut last_request = std::time::Instant::now() - Duration::from_millis(200);
    let mut last_head = [0xFFu8; 4];
    'outer: loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let gap = Duration::from_millis(40).saturating_sub(last_request.elapsed());
        if !gap.is_zero() {
            std::thread::sleep(gap);
        }
        let req = aten::update_request(!first, w as u16, h as u16);
        let sent = {
            let _g = wlock.lock();
            reader.get_mut().write_all(&req).and_then(|_| reader.get_mut().flush())
        };
        if sent.is_err() {
            break;
        }
        last_request = std::time::Instant::now();
        first = false;
        loop {
            let msg = match aten::read_message(reader) {
                Ok(m) => m,
                Err(e) => {
                    if !stop.load(Ordering::SeqCst) {
                        let text = if e.kind() == io::ErrorKind::UnexpectedEof {
                            t("console closed by the board").to_string()
                        } else {
                            crate::tr!("console lost: {e}", e = e)
                        };
                        set_status(screen, text, false);
                    }
                    break 'outer;
                }
            };
            match msg {
                Message::Frame { width: fw, height: fh, encoding, frame_type, payload } => {
                    let encoding = if encoding == 0 { active_encoding } else { encoding };
                    if encoding != active_encoding {
                        active_encoding = encoding;
                        decoder = Video::for_encoding(encoding);
                    }
                    let Ok(mut s) = screen.lock() else { break 'outer };
                    s.video = aten::encoding_name(encoding).to_string();
                    s.bytes += payload.len() as u64;
                    if encoding == aten::ENC_AST2100 && payload.len() >= 4 {
                        let head = [payload[0], payload[1], payload[2], payload[3]];
                        if head != last_head {
                            last_head = head;
                            crate::store::log(&format!(
                                "console video: quality Y {} UV {}, mode 0x{:04x}, {fw}x{fh}",
                                head[0],
                                head[1],
                                u16::from_be_bytes([head[2], head[3]])
                            ));
                        }
                        if (1..12).contains(&payload[0]) {
                            s.quality = payload[0];
                        }
                    }
                    if fw > 0 && fh > 0 && fw <= 16384 && fh <= 16384 && (fw != s.width || fh != s.height) {
                        s.width = fw;
                        s.height = fh;
                        s.rgba = blank(fw, fh);
                        w = fw;
                        h = fh;
                        decoder = Video::for_encoding(encoding);
                    }
                    if frame_type != 0 {
                        if !s.no_signal {
                            s.no_signal = true;
                            s.status = t("no signal — the host is off or its screen is asleep").into();
                            s.generation = s.generation.wrapping_add(1);
                        }
                    } else if payload.is_empty() {
                        // Nothing changed on the board's screen.
                    } else if let Some(dec) = decoder.as_mut() {
                        let (sw, sh) = (s.width, s.height);
                        let result = dec.decode(&payload, sw, sh, &mut s.rgba);
                        match result {
                            Ok(_) => {
                                if s.no_signal || made_from(&s.status, "connected to {name} — {width}×{height}, {version}") || made_from(&s.status, "picture decode problem: {e}") {
                                    s.status = format!("{}×{} — {}", sw, sh, aten::encoding_name(encoding));
                                }
                                s.no_signal = false;
                                s.generation = s.generation.wrapping_add(1);
                                s.updates = s.updates.wrapping_add(1);
                            }
                            Err(e) => {
                                s.status = crate::tr!("picture decode problem: {e}", e = e);
                                s.generation = s.generation.wrapping_add(1);
                            }
                        }
                    } else {
                        s.status = crate::tr!("this board sends {video} (format {code}), which this console cannot draw yet",
                            video = aten::encoding_name(encoding),
                            code = format!("0x{encoding:02x}")
                        );
                    }
                    break;
                }
                Message::MouseInfo { encrypted, .. } => {
                    mouse_encrypted.store(encrypted, Ordering::SeqCst);
                }
                Message::Privilege { state, text, .. } => {
                    let code = aten::notice_code(state);
                    if let Ok(mut s) = screen.lock() {
                        match code {
                            0 | 1 => {
                                if let Some(u) = aten::notice_user(&text) {
                                    if !s.users.contains(&u) {
                                        s.users.push(u);
                                    }
                                }
                            }
                            2 => {
                                if let Some(u) = aten::notice_user(&text) {
                                    s.users.retain(|x| *x != u);
                                }
                            }
                            3 => s.status = t("the board closed the console: the user was signed out").into(),
                            4 => s.status = t("the board closed the console: too many console sessions are open").into(),
                            8 => s.status = t("the board closed the console for a BIOS update").into(),
                            9 => s.status = t("the board closed the console for a firmware update").into(),
                            _ => {}
                        }
                    }
                }
                Message::Unknown(n) => {
                    if let Ok(mut s) = screen.lock() {
                        s.status = crate::tr!("unexpected console message {code}", code = format!("0x{n:02x}"));
                    }
                }
                _ => {}
            }
        }
    }
}

fn writer_loop(
    mut out: TcpStream,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
    screen: Arc<Mutex<Screen>>,
    aten: bool,
    mouse_encrypted: Arc<AtomicBool>,
    wlock: Arc<Mutex<()>>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    while !stop.load(Ordering::SeqCst) {
        let msg = rx.recv_timeout(Duration::from_millis(150));
        if aten {
            let bytes: Option<Vec<u8>> = match &msg {
                Ok(Cmd::Pointer { mask, x, y }) => Some(if mouse_encrypted.load(Ordering::SeqCst) {
                    crate::aten::pointer_event_encrypted(*mask, *x, *y).to_vec()
                } else {
                    crate::aten::pointer_event(*mask, *x, *y).to_vec()
                }),
                Ok(Cmd::Key { keysym, down }) => {
                    match crate::aten::keysym_to_hid(*keysym).and_then(|u| crate::aten::key_event(u, *down)) {
                        Some(b) => Some(b.to_vec()),
                        None => {
                            crate::store::log(&format!(
                                "console: key 0x{keysym:x} has no safe USB key code, not sent"
                            ));
                            None
                        }
                    }
                }
                Ok(Cmd::FullUpdate) => {
                    let (w, h) = screen
                        .lock()
                        .map(|s| (s.width as u16, s.height as u16))
                        .unwrap_or((0, 0));
                    Some(crate::aten::update_request(false, w, h).to_vec())
                }
                Ok(Cmd::Raw(b)) => Some(b.clone()),
                Ok(Cmd::Close) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => None,
            };
            if let Some(b) = bytes {
                // Last line of defence: nothing carrying the power-control
                // byte leaves this console (see `aten::MSG_POWER_CONTROL`).
                if !crate::aten::input_is_safe(&b) {
                    crate::store::log(&format!(
                        "console: held back a message containing byte 0x1a (type {}), not sent",
                        b[0]
                    ));
                    continue;
                }
                let sent = {
                    let _g = wlock.lock();
                    out.write_all(&b).and_then(|_| out.flush())
                };
                if sent.is_err() {
                    break;
                }
            }
            continue;
        }
        match msg {
            Ok(Cmd::Pointer { mask, x, y }) => {
                let b = [5u8, mask, (x >> 8) as u8, x as u8, (y >> 8) as u8, y as u8];
                if out.write_all(&b).and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
            Ok(Cmd::Key { keysym, down }) => {
                let k = keysym.to_be_bytes();
                let b = [4u8, if down { 1 } else { 0 }, 0, 0, k[0], k[1], k[2], k[3]];
                if out.write_all(&b).and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
            Ok(Cmd::FullUpdate) => {
                // The reader asks for updates itself; an extra incremental
                // request is legal and makes the server repaint sooner.
                let (sw, sh) = screen.lock().map(|s| (s.width as u16, s.height as u16)).unwrap_or((0, 0));
                let (wb, hb) = (sw.to_be_bytes(), sh.to_be_bytes());
                let msg = [3u8, 1, 0, 0, 0, 0, wb[0], wb[1], hb[0], hb[1]];
                let _ = out.write_all(&msg).and_then(|_| out.flush());
            }
            Ok(Cmd::Raw(_)) => {}
            Ok(Cmd::Close) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = out.shutdown(Shutdown::Both);
    if let Ok(mut s) = screen.lock() {
        if s.connected {
            s.connected = false;
            if !console_ended(&s.status) {
                s.status = t("console closed").into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Against a running lab board (`sh lab/mac/start.sh` or Docker):
    /// `cargo test --release lab_console -- --ignored`. Goes the app's way:
    /// board address with its IPMI port, the console port it names, then
    /// a standard VNC screen. Saves the picture to $LAB_SHOT if set.
    #[test]
    #[ignore]
    fn lab_console() {
        let board = std::env::var("LAB_BOARD").unwrap_or_else(|_| "127.0.0.1:6231".into());
        let login = Login::Aten { user: "ADMIN".into(), password: "ADMIN".into(), secure: Secure::default() };
        let kvm = Kvm::connect_with(&board, DEFAULT_PORT, login);
        let start = std::time::Instant::now();
        let mut lit = 0;
        while start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(500));
            let s = kvm.screen();
            lit = s.rgba.chunks_exact(4).filter(|p| p[0] > 40 || p[1] > 40 || p[2] > 40).count();
            if s.connected && lit > 0 {
                break;
            }
        }
        let s = kvm.screen();
        println!("{} | {}×{} | {} | lit pixels {lit}", s.status, s.width, s.height, s.dialect);
        if let Ok(path) = std::env::var("LAB_SHOT") {
            image::save_buffer(&path, &s.rgba, s.width as u32, s.height as u32, image::ColorType::Rgba8).unwrap();
        }
        assert!(s.connected && lit > 0, "{}", s.status);
    }

    use super::*;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Seen {
        pointer: Vec<(u8, u16, u16)>,
        keys: Vec<(u32, bool)>,
        pixel_format: Option<Vec<u8>>,
        encodings: Vec<i32>,
        requests: u32,
    }

    fn be16(n: u16) -> [u8; 2] {
        n.to_be_bytes()
    }

    /// A cut-down RFB server: enough of the protocol to prove the client's
    /// handshake, decoding and input encoding against real bytes on a socket.
    fn mock_server(
        listener: TcpListener,
        password: Option<&'static str>,
        seen: Arc<Mutex<Seen>>,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut buf = [0u8; 12];
            s.write_all(b"RFB 003.008\n").unwrap();
            s.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"RFB 003.008\n");

            match password {
                None => {
                    s.write_all(&[1, 1]).unwrap();
                    let mut chosen = [0u8; 1];
                    s.read_exact(&mut chosen).unwrap();
                    assert_eq!(chosen[0], 1);
                    s.write_all(&0u32.to_be_bytes()).unwrap();
                }
                Some(pw) => {
                    s.write_all(&[2, 1, 2]).unwrap();
                    let mut chosen = [0u8; 1];
                    s.read_exact(&mut chosen).unwrap();
                    assert_eq!(chosen[0], 2);
                    let challenge = [
                        0xA1, 0x2B, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0x0A, 0xBB, 0xCC,
                        0xDD, 0xEE, 0xFF, 0x10,
                    ];
                    s.write_all(&challenge).unwrap();
                    let mut answer = [0u8; 16];
                    s.read_exact(&mut answer).unwrap();
                    assert_eq!(answer, crate::des::vnc_response(pw, &challenge));
                    s.write_all(&0u32.to_be_bytes()).unwrap();
                }
            }

            let mut client_init = [0u8; 1];
            s.read_exact(&mut client_init).unwrap();
            let (w, h) = (8u16, 8u16);
            let mut init = Vec::new();
            init.extend_from_slice(&be16(w));
            init.extend_from_slice(&be16(h));
            init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0]);
            let name = b"mock BMC";
            init.extend_from_slice(&(name.len() as u32).to_be_bytes());
            init.extend_from_slice(name);
            s.write_all(&init).unwrap();

            let mut updates_sent = 0;
            loop {
                let mut head = [0u8; 1];
                if s.read_exact(&mut head).is_err() {
                    break;
                }
                match head[0] {
                    0 => {
                        let mut rest = [0u8; 19];
                        s.read_exact(&mut rest).unwrap();
                        seen.lock().unwrap().pixel_format = Some(rest.to_vec());
                    }
                    2 => {
                        let mut rest = [0u8; 3];
                        s.read_exact(&mut rest).unwrap();
                        let count = u16::from_be_bytes([rest[1], rest[2]]);
                        let mut enc = vec![0u8; count as usize * 4];
                        s.read_exact(&mut enc).unwrap();
                        let list = enc
                            .chunks_exact(4)
                            .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                            .collect::<Vec<_>>();
                        seen.lock().unwrap().encodings = list;
                    }
                    3 => {
                        let mut rest = [0u8; 9];
                        s.read_exact(&mut rest).unwrap();
                        seen.lock().unwrap().requests += 1;
                        if updates_sent == 0 {
                            // 8x8 raw picture: pixel (x,y) = (x*16, y*32, 0x40)
                            let mut msg = Vec::new();
                            msg.extend_from_slice(&[0, 0]);
                            msg.extend_from_slice(&be16(1));
                            msg.extend_from_slice(&be16(0));
                            msg.extend_from_slice(&be16(0));
                            msg.extend_from_slice(&be16(8));
                            msg.extend_from_slice(&be16(8));
                            msg.extend_from_slice(&0i32.to_be_bytes());
                            for y in 0..8u8 {
                                for x in 0..8u8 {
                                    msg.extend_from_slice(&[x * 16, y * 32, 0x40, 0xFF]);
                                }
                            }
                            s.write_all(&msg).unwrap();
                            updates_sent = 1;
                        } else if updates_sent == 1 {
                            // CopyRect: row 0 down to row 7 of the same 8x8.
                            std::thread::sleep(Duration::from_millis(120));
                            let mut msg = Vec::new();
                            msg.extend_from_slice(&[0, 0]);
                            msg.extend_from_slice(&be16(1));
                            msg.extend_from_slice(&be16(0)); // x
                            msg.extend_from_slice(&be16(7)); // y
                            msg.extend_from_slice(&be16(8)); // w
                            msg.extend_from_slice(&be16(1)); // h
                            msg.extend_from_slice(&1i32.to_be_bytes());
                            msg.extend_from_slice(&be16(0)); // src x
                            msg.extend_from_slice(&be16(0)); // src y
                            s.write_all(&msg).unwrap();
                            updates_sent = 2;
                        } else if updates_sent == 2 {
                            // The board reboots into another resolution.
                            std::thread::sleep(Duration::from_millis(400));
                            let mut msg = Vec::new();
                            msg.extend_from_slice(&[0, 0]);
                            msg.extend_from_slice(&be16(2));
                            msg.extend_from_slice(&be16(16));
                            msg.extend_from_slice(&be16(8));
                            msg.extend_from_slice(&be16(16));
                            msg.extend_from_slice(&be16(8));
                            msg.extend_from_slice(&(-223i32).to_be_bytes());
                            msg.extend_from_slice(&be16(0));
                            msg.extend_from_slice(&be16(0));
                            msg.extend_from_slice(&be16(16));
                            msg.extend_from_slice(&be16(8));
                            msg.extend_from_slice(&0i32.to_be_bytes());
                            msg.extend(std::iter::repeat([0x7Fu8, 0x11, 0x22, 0xFF]).take(16 * 8).flatten());
                            s.write_all(&msg).unwrap();
                            updates_sent = 3;
                        }
                    }
                    4 => {
                        let mut rest = [0u8; 7];
                        s.read_exact(&mut rest).unwrap();
                        let ks = u32::from_be_bytes([rest[3], rest[4], rest[5], rest[6]]);
                        seen.lock().unwrap().keys.push((ks, rest[0] == 1));
                    }
                    5 => {
                        let mut rest = [0u8; 5];
                        s.read_exact(&mut rest).unwrap();
                        let x = u16::from_be_bytes([rest[1], rest[2]]);
                        let y = u16::from_be_bytes([rest[3], rest[4]]);
                        seen.lock().unwrap().pointer.push((rest[0], x, y));
                    }
                    other => panic!("mock server got unexpected message {other}"),
                }
            }
        })
    }

    fn wait_for(f: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn console_streams_pixels_and_sends_input() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Seen>> = Arc::new(Mutex::new(Seen::default()));
        let server = mock_server(listener, None, seen.clone());

        let kvm = Kvm::connect("127.0.0.1", port, String::new());
        assert!(
            wait_for(|| {
                let s = kvm.screen();
                s.connected && s.generation >= 1
            }),
            "no framebuffer arrived: {}",
            kvm.screen().status
        );
        {
            let s = kvm.screen();
            assert!(s.width >= 8 && s.height >= 8, "screen {}×{}", s.width, s.height);
            assert_eq!(&s.rgba[0..4], &[0, 0, 0x40, 0xFF]);
            assert_eq!(&s.rgba[(3 * 8 + 2) * 4..(3 * 8 + 2) * 4 + 3], &[32, 96, 0x40]);
            assert!(s.status.contains("mock BMC"), "status: {}", s.status);
        }

        // CopyRect must move row 0 to row 7 without a repaint.
        assert!(
            wait_for(|| {
                let s = kvm.screen();
                s.width == 8 && s.generation >= 2 && s.rgba[7 * 32..7 * 32 + 3] == [0, 0, 0x40]
            }),
            "CopyRect never applied"
        );
        // Then a DesktopSize change, with pixels in the new geometry.
        assert!(
            wait_for(|| {
                let s = kvm.screen();
                s.width == 16 && s.height == 8 && s.rgba[(7 * 16 + 15) * 4] == 0x7F
            }),
            "desktop resize never applied: {}",
            kvm.screen().status
        );

        kvm.pointer(1, 5, 3);
        kvm.tap(0xFF0D);
        assert!(wait_for(|| {
            let g = seen.lock().unwrap();
            g.pointer.contains(&(1, 5, 3)) && g.keys.contains(&(0xFF0D, true))
        }));
        {
            let g = seen.lock().unwrap();
            let pf = g.pixel_format.as_ref().unwrap();
            // type byte was stripped: 3 more padding bytes, then bpp/depth
            assert_eq!((pf[3], pf[4], pf[5], pf[6]), (32, 24, 0, 1), "pixel format {pf:?}");
            assert!(g.encodings.contains(&0) && g.encodings.contains(&-223));
        }
        drop(kvm);
        let _ = server.join();
    }

    #[test]
    fn password_console_authenticates() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Seen>> = Arc::new(Mutex::new(Seen::default()));
        let server = mock_server(listener, Some("ADMIN"), seen);
        let kvm = Kvm::connect("127.0.0.1", port, "ADMIN".into());
        assert!(
            wait_for(|| kvm.screen().connected),
            "VNC authentication failed: {}",
            kvm.screen().status
        );
        drop(kvm);
        let _ = server.join();
    }

    #[test]
    fn refusal_is_reported_not_hidden() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 12];
            s.write_all(b"RFB 003.008\n").unwrap();
            s.read_exact(&mut buf).unwrap();
            let reason = b"session limit reached";
            s.write_all(&[0]).unwrap();
            s.write_all(&(reason.len() as u32).to_be_bytes()).unwrap();
            s.write_all(reason).unwrap();
            std::thread::sleep(Duration::from_millis(200));
        });
        let kvm = Kvm::connect("127.0.0.1", port, String::new());
        assert!(wait_for(|| kvm.screen().status.contains("session limit")));
        drop(kvm);
        let _ = server.join();
    }

    /// A pretend Supermicro board: ATEN login, privilege message, one AST2100
    /// frame of two colour blocks, then it records the 18-byte key events.
    #[test]
    fn supermicro_console_logs_in_decodes_video_and_sends_keys() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let keys: Arc<Mutex<Vec<(u32, bool)>>> = Arc::new(Mutex::new(Vec::new()));
        let keys_srv = keys.clone();
        let pointers: Arc<Mutex<Vec<[u8; 17]>>> = Arc::new(Mutex::new(Vec::new()));
        let pointers_srv = pointers.clone();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            s.write_all(b"RFB 003.008\n").unwrap();
            let mut v = [0u8; 12];
            s.read_exact(&mut v).unwrap();
            s.write_all(&[1, 16]).unwrap();
            let mut chosen = [0u8; 1];
            s.read_exact(&mut chosen).unwrap();
            assert_eq!(chosen[0], 16);
            s.write_all(&[0u8; 24]).unwrap();
            let mut login = [0u8; 48];
            s.read_exact(&mut login).unwrap();
            assert_eq!(&login[..5], b"ADMIN");
            assert_eq!(&login[24..30], b"secret");
            s.write_all(&0u32.to_be_bytes()).unwrap();
            let mut ci = [0u8; 1];
            s.read_exact(&mut ci).unwrap();
            assert_eq!(ci[0], 0);
            let mut init = Vec::new();
            init.extend_from_slice(&16u16.to_be_bytes());
            init.extend_from_slice(&8u16.to_be_bytes());
            init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
            init.extend_from_slice(&4u32.to_be_bytes());
            init.extend_from_slice(b"X11B");
            init.extend_from_slice(&[0u8; 12]);
            s.write_all(&init).unwrap();

            let mut sent_frame = false;
            loop {
                let mut head = [0u8; 1];
                if s.read_exact(&mut head).is_err() {
                    break;
                }
                match head[0] {
                    3 => {
                        let mut rest = [0u8; 9];
                        s.read_exact(&mut rest).unwrap();
                        if sent_frame {
                            continue;
                        }
                        // Privilege info first (type 0x39, 8 + 256 bytes).
                        let mut m = vec![0x39u8];
                        m.extend_from_slice(&1u32.to_be_bytes());
                        m.extend_from_slice(&4u32.to_be_bytes());
                        m.extend_from_slice(&[0u8; 256]);
                        // Then a frame: left block red (new colour), right block white.
                        let mut w = crate::ast2100::tests::Writer::new();
                        w.put(5, 4);
                        w.put(1, 1);
                        w.put(2, 2);
                        w.put(0x4C55FF, 24);
                        w.put(5, 4);
                        w.put(0, 1);
                        w.put(1, 2);
                        w.put(9, 4);
                        let mut payload = vec![7u8, 7, 0x01, 0xBC];
                        payload.extend(w.finish());
                        m.extend_from_slice(&[0, 0, 0, 1]);
                        for v in [0u16, 0, 16, 8] {
                            m.extend_from_slice(&v.to_be_bytes());
                        }
                        m.extend_from_slice(&0x57u32.to_be_bytes());
                        m.extend_from_slice(&0u32.to_be_bytes());
                        m.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                        m.extend(payload);
                        s.write_all(&m).unwrap();
                        sent_frame = true;
                    }
                    4 => {
                        let mut rest = [0u8; 17];
                        s.read_exact(&mut rest).unwrap();
                        let ks = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]);
                        keys_srv.lock().unwrap().push((ks, rest[1] == 1));
                    }
                    5 => {
                        let mut rest = [0u8; 17];
                        s.read_exact(&mut rest).unwrap();
                        pointers_srv.lock().unwrap().push(rest);
                    }
                    0x37 => {
                        // Mouse info request: answer "encrypt, absolute mode".
                        s.write_all(&[0x37, 1, 1, 0]).unwrap();
                    }
                    other => panic!("pretend board got message {other}"),
                }
            }
        });
        let kvm = Kvm::connect_with(
            "127.0.0.1",
            port,
            Login::Aten {
                user: "ADMIN".into(),
                password: "secret".into(),
                secure: Secure { tls: crate::tls::TlsMode::Off, cert_dir: String::new() },
            },
        );
        assert!(
            wait_for(|| kvm.screen().updates >= 1),
            "no picture: {}",
            kvm.screen().status
        );
        let s = kvm.screen();
        assert_eq!((s.width, s.height), (16, 8));
        assert_eq!(s.dialect, "Supermicro iKVM");
        assert!(s.rgba[0] > 200 && s.rgba[1] < 60, "left block {:?}", &s.rgba[0..4]);
        assert!(s.rgba[8 * 4] > 250 && s.rgba[8 * 4 + 1] > 250, "right block");
        kvm.tap(0xff0d);
        assert!(wait_for(|| keys.lock().unwrap().len() >= 2));
        // Enter reaches the board as USB key 0x28, not as keysym 0xff0d.
        assert_eq!(keys.lock().unwrap()[0], (0x28, true));
        assert_eq!(keys.lock().unwrap()[1], (0x28, false));
        // The board asked for encrypted mouse events.
        kvm.pointer(0, 100, 200);
        assert!(wait_for(|| !pointers.lock().unwrap().is_empty()));
        let p = pointers.lock().unwrap()[0];
        let want = crate::aten::pointer_event_encrypted(0, 100, 200);
        assert_eq!(p[..], want[1..], "pointer event was not encrypted");
        drop(kvm);
        let _ = server.join();
    }
}
