//! Encrypted console for newer Supermicro boards.
//!
//! IPMIView does not speak TLS itself: when the board reports a "stunnel"
//! version (OEM port service 0x0F), it starts a local stunnel that accepts
//! plain RFB on 127.0.0.1 and forwards it over TLS to the board's console
//! port, then points the viewer at the local end (`iKVMLunchar.launchKVM`,
//! `StunnelUtility.addHostTolConfig`). From stunnel version 11 the console
//! login is not the IPMI user but a temporary one the board hands out in its
//! Java launch file after a web login (`KVMSessionConnection.getLoginUser`:
//! POST /cgi/login.cgi `name=…&pwd=…`, then
//! GET /cgi/url_redirect.cgi?url_name=ikvm&url_type=jwsk, `<argument>` list:
//! board address, user, password, host name, console port, media port …).
//!
//! This module does the same in-process: a loopback tunnel thread and a tiny
//! HTTPS client. CA mode 1 boards want the client certificate that ships with
//! IPMIView (`BMCSecurity/client.crt` + `client.key`); it is never bundled
//! here, only read at run time from an IPMIView installation on this computer
//! (or a folder the person names).

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// Try plain RFB first; fall back to TLS if the port does not answer RFB.
    Auto,
    Off,
    On,
}

/// Board certificates are self-signed per board; IPMIView's stunnel checks
/// them against a file it ships, which cannot be reproduced here, so the
/// tunnel accepts the board's certificate as stunnel with `verify = 0` would.
#[derive(Debug)]
struct AcceptBoardCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptBoardCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Folders an installed IPMIView may keep its stunnel certificates in.
fn security_dirs(extra: &str) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let extra = extra.trim();
    if !extra.is_empty() {
        let p = PathBuf::from(extra);
        candidates.push(p.join("BMCSecurity"));
        // IPMIView.app chosen on a Mac.
        candidates.push(p.join("Contents/Resources/IPMIView/BMCSecurity"));
        candidates.push(p.join("IPMIView/BMCSecurity"));
        candidates.push(p);
    }
    // The app's own copy first: no other folder is opened once it exists
    // (macOS asks before an app reads Downloads).
    if let Some(own) = own_security_dir() {
        candidates.push(own);
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let tail = "Contents/Resources/IPMIView/BMCSecurity";
    candidates.push(PathBuf::from("/Applications/IPMIView.app").join(tail));
    if let Some(h) = &home {
        candidates.push(h.join("Applications/IPMIView.app").join(tail));
        candidates.push(h.join("IPMIView/BMCSecurity"));
        candidates.push(h.join("SUPERMICRO/IPMIView/BMCSecurity"));
        // An unpacked IPMIView download (the Linux/Windows bundles), newest first.
        for base in [h.join("Downloads"), h.join("Applications")] {
            let mut found: Vec<PathBuf> = std::fs::read_dir(&base)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("IPMIView"))
                .map(|e| e.path().join("BMCSecurity"))
                .collect();
            found.sort();
            found.reverse();
            candidates.extend(found);
        }
    }
    candidates.push(PathBuf::from(r"C:\Program Files\SUPERMICRO\IPMIView\BMCSecurity"));
    candidates.push(PathBuf::from(r"C:\Program Files (x86)\SUPERMICRO\IPMIView\BMCSecurity"));
    candidates.push(PathBuf::from("/opt/SUPERMICRO/IPMIView/BMCSecurity"));
    candidates
}

/// Where an installed IPMIView keeps its stunnel certificates.
pub fn find_bmc_security(extra: &str) -> Option<PathBuf> {
    find_cert(extra, "client.crt", "client.key")
}

/// The first IPMIView certificate folder holding `crt` and `key`. Found
/// elsewhere, the certificates are copied into the app's own folder.
pub fn find_cert(extra: &str, crt: &str, key: &str) -> Option<PathBuf> {
    let own = own_security_dir();
    if let Some(o) = own.as_ref().filter(|o| o.join(crt).is_file() && o.join(key).is_file()) {
        return Some(o.clone());
    }
    let found = security_dirs(extra).into_iter().find(|p| p.join(crt).is_file() && p.join(key).is_file())?;
    if let Some(o) = own.filter(|o| *o != found) {
        keep_copy(&found, &o);
    }
    Some(found)
}

/// Takes IPMIView's client certificates from a folder the user chose (an
/// IPMIView folder, its BMCSecurity folder or IPMIView.app) into the app's
/// own folder. Says what was found, or why nothing was.
pub fn adopt_ipmiview(chosen: &Path) -> Result<String, String> {
    let extra = chosen.to_string_lossy().to_string();
    let found = [CERT_V17, CERT_OLD]
        .iter()
        .find_map(|(crt, key)| security_dirs(&extra).into_iter().take(4).find(|p| p.join(crt).is_file() && p.join(key).is_file()))
        .ok_or_else(|| {
            format!(
                "no IPMIView client certificate in {} (look for the folder that holds BMCSecurity)",
                chosen.display()
            )
        })?;
    let own = own_security_dir().ok_or("no settings folder on this computer")?;
    keep_copy(&found, &own);
    Ok(format!("IPMIView's console certificates are now kept by the app (from {})", found.display()))
}

/// Text the console shows when a board wants IPMIView's certificate and
/// none was found; the console window offers the folder picker for it.
pub const NEEDS_CERT: &str = "This board's encrypted console needs the client certificate that comes with Supermicro's IPMIView";

/// `BMCSecurity` in the app's settings folder.
fn own_security_dir() -> Option<PathBuf> {
    crate::store::folder().map(|d| d.join("BMCSecurity"))
}

/// Copies IPMIView's certificate files (*.crt, *.key, *.pem) from `from`.
fn keep_copy(from: &std::path::Path, to: &std::path::Path) {
    if std::fs::create_dir_all(to).is_err() {
        return;
    }
    let mut n = 0;
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let name = e.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if e.path().is_file() && [".crt", ".key", ".pem"].iter().any(|x| lower.ends_with(x)) && std::fs::copy(e.path(), to.join(&name)).is_ok() {
            n += 1;
        }
    }
    crate::store::log(&format!("console: kept a copy of {n} IPMIView certificate files in the settings folder"));
}

/// IPMIView's original client certificate (expired 17 May 2026) and the
/// one IPMIView 2.25 added for newer firmware (valid until 2041).
pub const CERT_OLD: (&str, &str) = ("client.crt", "client.key");
pub const CERT_V17: (&str, &str) = ("client_v17.crt", "client_v17.key");

/// The client certificates to offer, best first, for the stunnel version a
/// board reports (port-service 15). IPMIView 2.25 maps it to a "CA mode"
/// (`StunnelParameterBuilder.getCAMode`): 17 → the v17 pair; 1, 3, 15 and
/// 21 → no client certificate; anything else → the original pair. When the
/// board does not say, both are tried.
pub fn cert_pairs_for(version: Option<u8>) -> Vec<(&'static str, &'static str)> {
    match version {
        Some(17) => vec![CERT_V17, CERT_OLD],
        // IPMIView offers no certificate for these, but X11 firmware 01.82
        // reports one of them and still requires it (TLS alert 40 without).
        // A board that does not ask for a certificate never receives one.
        Some(1 | 3 | 15 | 21) => vec![CERT_V17, CERT_OLD],
        _ => vec![CERT_OLD, CERT_V17],
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// TLS settings for the console tunnel and the web login.
pub fn client_config(cert_dir: Option<&Path>) -> Result<Arc<ClientConfig>, String> {
    client_config_with(cert_dir.map(|d| (d, CERT_OLD)))
}

/// TLS settings offering the certificate pair `(dir, (crt, key))`, or none.
pub fn client_config_with(cert: Option<(&Path, (&str, &str))>) -> Result<Arc<ClientConfig>, String> {
    let prov = provider();
    let builder = ClientConfig::builder_with_provider(prov.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptBoardCertificate(prov)));
    let config = match cert {
        Some((dir, (crt, key))) => {
            let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(dir.join(crt))
                .map_err(|e| format!("cannot read {crt}: {e}"))?
                .filter_map(Result::ok)
                .collect();
            let key = PrivateKeyDer::from_pem_file(dir.join(key))
                .map_err(|e| format!("cannot read {key}: {e}"))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| format!("client certificate rejected: {e}"))?
        }
        None => builder.with_no_client_auth(),
    };
    Ok(Arc::new(config))
}

fn server_name(host: &str) -> Result<ServerName<'static>, String> {
    ServerName::try_from(host.trim_matches(|c| c == '[' || c == ']').to_string())
        .map_err(|e| format!("bad host name {host}: {e}"))
}

pub(crate) fn connect_tls(
    host: &str,
    port: u16,
    config: Arc<ClientConfig>,
) -> Result<StreamOwned<ClientConnection, TcpStream>, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host} has no address"))?;
    let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("cannot reach {host}:{port}: {e}"))?;
    let _ = sock.set_nodelay(true);
    let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
    let conn = ClientConnection::new(config, server_name(host)?).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, sock);
    // Drive the handshake now so certificate problems surface as a message.
    while tls.conn.is_handshaking() {
        tls.conn
            .complete_io(&mut tls.sock)
            .map_err(|e| format!("secure console handshake with {host}:{port} failed: {e}"))?;
    }
    Ok(tls)
}

/// Start a loopback tunnel to `host:port` over TLS and return the local port.
/// The tunnel serves one connection and ends with it (or when `stop` is set).
pub fn start_tunnel(
    host: &str,
    port: u16,
    config: Arc<ClientConfig>,
    stop: Arc<AtomicBool>,
) -> Result<u16, String> {
    let mut tls = connect_tls(host, port, config)?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("cannot open a local tunnel: {e}"))?;
    let local_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    std::thread::Builder::new()
        .name("kvm-tls-tunnel".into())
        .spawn(move || {
            let _ = listener.set_nonblocking(false);
            let Ok((mut local, _)) = listener.accept() else { return };
            let _ = local.set_nodelay(true);
            let _ = local.set_read_timeout(Some(Duration::from_millis(4)));
            let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(8)));
            let mut buf = vec![0u8; 64 * 1024];
            let idle = |e: &io::Error| matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                match local.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tls.write_all(&buf[..n]).and_then(|_| tls.flush()).is_err() {
                            break;
                        }
                    }
                    Err(e) if idle(&e) => {}
                    Err(_) => break,
                }
                // Drain everything the board has sent so far.
                loop {
                    match tls.read(&mut buf) {
                        Ok(0) => {
                            let _ = local.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                        Ok(n) => {
                            if local.write_all(&buf[..n]).is_err() {
                                return;
                            }
                        }
                        Err(e) if idle(&e) => break,
                        Err(_) => {
                            let _ = local.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                    }
                }
            }
            let _ = local.shutdown(std::net::Shutdown::Both);
        })
        .map_err(|e| e.to_string())?;
    Ok(local_port)
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One HTTP/1.0 exchange over TLS; returns (status, headers, body).
fn https(
    host: &str,
    port: u16,
    config: Arc<ClientConfig>,
    request: &str,
) -> Result<(u16, String, String), String> {
    let mut tls = connect_tls(host, port, config)?;
    tls.write_all(request.as_bytes())
        .and_then(|_| tls.flush())
        .map_err(|e| format!("web request failed: {e}"))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            // Many boards close without a TLS close_notify.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) if !raw.is_empty() && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            Err(e) => return Err(format!("web answer failed: {e}")),
        }
        if raw.len() > 4 << 20 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((status, head.to_string(), body.to_string()))
}

/// The console login a newer board hands out after a web login.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebLogin {
    pub user: String,
    pub password: String,
    pub port: Option<u16>,
}

/// Pull the `<argument>` values out of a Java launch file.
pub fn jnlp_arguments(jnlp: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = jnlp;
    while let Some(start) = rest.find("<argument>") {
        let after = &rest[start + "<argument>".len()..];
        let Some(end) = after.find("</argument>") else { break };
        out.push(after[..end].trim().to_string());
        rest = &after[end + "</argument>".len()..];
    }
    out
}

/// `getLoginValue`: the argument equal to the board address is index 0, the
/// next two are user and password; failing that, user and password sit 8 and
/// 7 places before the "5900" argument.
pub fn login_from_jnlp(jnlp: &str, board: &str) -> Option<WebLogin> {
    let args = jnlp_arguments(jnlp);
    let board = board.trim().trim_matches(|c| c == '[' || c == ']');
    if let Some(i) = args.iter().position(|a| a.trim_matches(|c| c == '[' || c == ']') == board) {
        if i + 2 < args.len() {
            // Older launch files: host, user, password, null, KVM port, VM
            // port, … (8 entries). Firmware 01.8x: host, user, password,
            // id, two session ports, three flags, KVM port, VM port (11).
            let at = if args.len() >= i + 11 { i + 9 } else { i + 4 };
            let port = args.get(at).and_then(|p| p.parse().ok());
            return Some(WebLogin { user: args[i + 1].clone(), password: args[i + 2].clone(), port });
        }
    }
    let k = args.iter().position(|a| a == "5900")?;
    if k >= 8 {
        return Some(WebLogin { user: args[k - 8].clone(), password: args[k - 7].clone(), port: Some(5900) });
    }
    None
}

/// Web login + launch-file download, as `KVMSessionConnection.getLoginUser`.
pub fn fetch_web_login(host: &str, user: &str, password: &str, config: Arc<ClientConfig>) -> Result<WebLogin, String> {
    let https_port = 443;
    let host_header = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let body = format!("name={}&pwd={}", url_encode(user), url_encode(password));
    let login = format!(
        "POST /cgi/login.cgi HTTP/1.0\r\nHost: {host_header}\r\nUser-Agent: Mozilla/5.0\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let (status, head, _) = https(host, https_port, config.clone(), &login)?;
    let cookie = head
        .lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
        .filter_map(|v| v.split(';').next().map(str::to_string))
        .filter(|c| c.starts_with("SID=") && c.len() > 4)
        .collect::<Vec<_>>()
        .join("; ");
    if cookie.is_empty() {
        return Err(format!("the board's web login was refused (HTTP {status})"));
    }
    let get = format!(
        "GET /cgi/url_redirect.cgi?url_name=ikvm&url_type=jwsk HTTP/1.0\r\nHost: {host_header}\r\n\
         User-Agent: Mozilla/5.0\r\nCookie: {cookie}\r\n\
         Referer: https://{host_header}/cgi/url_redirect.cgi?url_name=mainmenu\r\nConnection: close\r\n\r\n"
    );
    let (status, _, jnlp) = https(host, https_port, config, &get)?;
    login_from_jnlp(&jnlp, host).ok_or_else(|| {
        format!(
            "the board did not hand out a console login (HTTP {status}); set its KVM interface to \
             \"JAVA plug-in\" in the BMC web page"
        )
    })
}

/// The HTML5 console's login (firmware 01.8x): signs in to the web page,
/// opens the console page and returns its one-time token (`entry_value`)
/// and the web session cookie the WebSocket needs.
pub fn fetch_html5_login(host: &str, user: &str, password: &str) -> Result<(String, String), String> {
    let config = client_config(None)?;
    let host_header = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let body = format!("name={}&pwd={}", url_encode(user), url_encode(password));
    let login = format!(
        "POST /cgi/login.cgi HTTP/1.0\r\nHost: {host_header}\r\nUser-Agent: Mozilla/5.0\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let (status, head, _) = https(host, 443, config.clone(), &login)?;
    let cookie = head
        .lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
        .filter_map(|v| v.split(';').next().map(str::to_string))
        .filter(|c| c.starts_with("SID=") && c.len() > 4)
        .last()
        .ok_or_else(|| format!("the board's web login was refused (HTTP {status})"))?;
    let get = format!(
        "GET /cgi/url_redirect.cgi?url_name=man_ikvm_html5_bootstrap HTTP/1.0\r\nHost: {host_header}\r\n\
         User-Agent: Mozilla/5.0\r\nCookie: {cookie}\r\n\
         Referer: https://{host_header}/cgi/url_redirect.cgi?url_name=mainmenu\r\nConnection: close\r\n\r\n"
    );
    let (status, _, page) = https(host, 443, config, &get)?;
    let token = html5_token(&page)
        .ok_or_else(|| format!("the board's HTML5 console page has no console login (HTTP {status})"))?;
    Ok((token, cookie))
}

/// `<input type="hidden" id="entry_value" value="…">` of the console page.
pub fn html5_token(page: &str) -> Option<String> {
    let i = page.find("id=\"entry_value\"")?;
    let tag_start = page[..i].rfind('<')?;
    let tag_end = i + page[i..].find('>')?;
    let tag = &page[tag_start..tag_end];
    let v = tag.find("value=\"")? + 7;
    let token = &tag[v..v + tag[v..].find('"')?];
    (!token.is_empty()).then(|| token.to_string())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Four not-guessable-enough bytes for WebSocket masking (masking is a
/// proxy-cache safeguard, not secrecy; TLS protects the stream).
fn mask_key(seed: &mut u64) -> [u8; 4] {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed as u32).to_be_bytes()
}

/// One masked binary WebSocket frame (client to server), or a pong.
fn ws_frame(opcode: u8, payload: &[u8], key: [u8; 4]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    let n = payload.len();
    if n < 126 {
        f.push(0x80 | n as u8);
    } else if n <= 0xFFFF {
        f.push(0x80 | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    f.extend_from_slice(&key);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
    f
}

/// Server frames complete in `buf`: (opcode, payload) each, and how many
/// bytes they took.
fn ws_parse(buf: &[u8]) -> (Vec<(u8, Vec<u8>)>, usize) {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let b = &buf[at..];
        if b.len() < 2 {
            break;
        }
        let opcode = b[0] & 0x0F;
        let masked = b[1] & 0x80 != 0;
        let (len, mut head) = match b[1] & 0x7F {
            126 if b.len() >= 4 => (u16::from_be_bytes([b[2], b[3]]) as usize, 4),
            127 if b.len() >= 10 => (u64::from_be_bytes(b[2..10].try_into().unwrap()) as usize, 10),
            126 | 127 => break,
            n => (n as usize, 2),
        };
        let key = if masked {
            if b.len() < head + 4 {
                break;
            }
            head += 4;
            Some([b[head - 4], b[head - 3], b[head - 2], b[head - 1]])
        } else {
            None
        };
        if b.len() < head + len {
            break;
        }
        let mut payload = b[head..head + len].to_vec();
        if let Some(k) = key {
            payload.iter_mut().enumerate().for_each(|(i, x)| *x ^= k[i % 4]);
        }
        out.push((opcode, payload));
        at += head + len;
    }
    (out, at)
}

/// Like `start_tunnel`, through the board's HTML5 console WebSocket
/// (`wss://board:443/`, binary frames). The local side carries the plain
/// console stream.
pub fn start_ws_tunnel(host: &str, cookie: &str, stop: Arc<AtomicBool>) -> Result<u16, String> {
    let mut tls = connect_tls(host, 443, client_config(None)?)?;
    let host_header = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        | 1;
    let mut key = Vec::new();
    for _ in 0..4 {
        key.extend_from_slice(&mask_key(&mut seed));
    }
    let req = format!(
        "GET / HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\nOrigin: https://{host_header}\r\n\
         User-Agent: Mozilla/5.0\r\nCookie: {cookie}\r\n\r\n",
        base64(&key)
    );
    tls.write_all(req.as_bytes()).and_then(|_| tls.flush()).map_err(|e| format!("console WebSocket: {e}"))?;
    let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(10)));
    let mut pending = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let head_end = loop {
        if let Some(i) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if pending.len() > 16 * 1024 {
            return Err("console WebSocket: answer too long".into());
        }
        let n = tls.read(&mut buf).map_err(|e| format!("console WebSocket: {e}"))?;
        if n == 0 {
            return Err("console WebSocket: the board closed the connection".into());
        }
        pending.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&pending[..head_end]).to_string();
    if !head.lines().next().is_some_and(|l| l.contains(" 101")) {
        return Err(format!(
            "the board refused the HTML5 console connection ({})",
            head.lines().next().unwrap_or("no answer").trim()
        ));
    }
    pending.drain(..head_end);

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("cannot open a local tunnel: {e}"))?;
    let local_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    std::thread::Builder::new()
        .name("kvm-ws-tunnel".into())
        .spawn(move || {
            let Ok((mut local, _)) = listener.accept() else { return };
            let _ = local.set_nodelay(true);
            let _ = local.set_read_timeout(Some(Duration::from_millis(4)));
            let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(8)));
            let idle = |e: &io::Error| matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
            let close = |local: &mut TcpStream| {
                let _ = local.shutdown(std::net::Shutdown::Both);
            };
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                match local.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let f = ws_frame(2, &buf[..n], mask_key(&mut seed));
                        if tls.write_all(&f).and_then(|_| tls.flush()).is_err() {
                            break;
                        }
                    }
                    Err(e) if idle(&e) => {}
                    Err(_) => break,
                }
                // Board → local: unwrap every complete frame.
                loop {
                    let (frames, used) = ws_parse(&pending);
                    pending.drain(..used);
                    for (op, payload) in frames {
                        match op {
                            0 | 1 | 2 => {
                                if local.write_all(&payload).is_err() {
                                    return;
                                }
                            }
                            8 => {
                                close(&mut local);
                                return;
                            }
                            9 => {
                                let _ = tls.write_all(&ws_frame(10, &payload, mask_key(&mut seed))).and_then(|_| tls.flush());
                            }
                            _ => {}
                        }
                    }
                    match tls.read(&mut buf) {
                        Ok(0) => {
                            close(&mut local);
                            return;
                        }
                        Ok(n) => pending.extend_from_slice(&buf[..n]),
                        Err(e) if idle(&e) => break,
                        Err(_) => {
                            close(&mut local);
                            return;
                        }
                    }
                }
            }
            let _ = tls.write_all(&ws_frame(8, &[], mask_key(&mut seed)));
            close(&mut local);
        })
        .map_err(|e| e.to_string())?;
    Ok(local_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "<jnlp><application-desc main-class=\"tw.com.aten.ikvm.KVMMain\">\
        <argument>10.0.0.7</argument><argument>Qx7aZ1</argument><argument>Pw9kL2</argument>\
        <argument>null</argument><argument>5900</argument><argument>623</argument>\
        <argument>2</argument><argument>0</argument></application-desc></jnlp>";

    #[test]
    fn launch_file_login_is_found_by_board_address() {
        let l = login_from_jnlp(SAMPLE, "10.0.0.7").unwrap();
        assert_eq!(l, WebLogin { user: "Qx7aZ1".into(), password: "Pw9kL2".into(), port: Some(5900) });
    }

    #[test]
    fn html5_console_token_and_websocket_frames() {
        let page = r#"<form><input type="hidden" id="entry_value" value="example+/token=="> <div id="dialog">"#;
        assert_eq!(html5_token(page).as_deref(), Some("example+/token=="));
        assert_eq!(html5_token("<html>old firmware</html>"), None);
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        // A masked client frame unmasks back to its payload.
        let f = ws_frame(2, b"RFB 003.008\n", [1, 2, 3, 4]);
        let (frames, used) = ws_parse(&f);
        assert_eq!(used, f.len());
        assert_eq!(frames, vec![(2, b"RFB 003.008\n".to_vec())]);
        // Server frames: unmasked, 16-bit length, split across reads.
        let mut srv = vec![0x82, 126, 0x01, 0x00];
        srv.extend(vec![7u8; 256]);
        srv.extend([0x82, 2, 9, 9]);
        let (frames, used) = ws_parse(&srv[..100]);
        assert!(frames.is_empty() && used == 0);
        let (frames, used) = ws_parse(&srv);
        assert_eq!(used, srv.len());
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].1.len(), 256);
    }

    #[test]
    fn newer_launch_file_gives_the_kvm_port() {
        // Layout of X11 firmware 01.82 (values made up).
        let jnlp = "<application-desc main-class=\"tw.com.aten.ikvm.KVMMain\">\
            <argument>192.168.1.5</argument><argument>example-user</argument><argument>example-pw</argument>\
            <argument>example-id</argument><argument>63630</argument><argument>63631</argument>\
            <argument>0</argument><argument>0</argument><argument>1</argument>\
            <argument>5900</argument><argument>623</argument></application-desc>";
        let l = login_from_jnlp(jnlp, "192.168.1.5").unwrap();
        assert_eq!(l, WebLogin { user: "example-user".into(), password: "example-pw".into(), port: Some(5900) });
    }

    #[test]
    fn launch_file_login_falls_back_to_the_port_position() {
        let jnlp = "<argument>a</argument><argument>b</argument><argument>U</argument>\
            <argument>P</argument><argument>x</argument><argument>x</argument><argument>x</argument>\
            <argument>x</argument><argument>x</argument><argument>x</argument><argument>5900</argument>";
        let l = login_from_jnlp(jnlp, "192.168.1.1").unwrap();
        assert_eq!((l.user.as_str(), l.password.as_str()), ("U", "P"));
    }

    #[test]
    fn form_values_are_percent_encoded() {
        assert_eq!(url_encode("a b&c=d"), "a+b%26c%3Dd");
    }

    #[test]
    fn certificate_choice_follows_ipmiview() {
        assert_eq!(cert_pairs_for(Some(17))[0], CERT_V17);
        assert_eq!(cert_pairs_for(Some(21))[0], CERT_V17);
        assert_eq!(cert_pairs_for(Some(11))[0], CERT_OLD);
        assert_eq!(cert_pairs_for(None).len(), 2);
    }

    #[test]
    fn tls_config_builds_without_a_client_certificate() {
        assert!(client_config(None).is_ok());
    }
}

#[cfg(test)]
mod live_handshake {
    /// `KVM_TLS_HOST=192.168.20.197 cargo test live_tls -- --ignored --nocapture`:
    /// the console port's TLS handshake with each certificate (no sign-in).
    #[test]
    #[ignore]
    fn live_tls() {
        let Ok(host) = std::env::var("KVM_TLS_HOST") else { return };
        let dir = super::own_security_dir().unwrap();
        for pair in [Some(super::CERT_V17), Some(super::CERT_OLD), None] {
            let cfg = super::client_config_with(pair.map(|p| (dir.as_path(), p))).unwrap();
            let r = super::connect_tls(&host, 5900, cfg).and_then(|mut t| {
                use std::io::Read;
                let _ = t.sock.set_read_timeout(Some(std::time::Duration::from_secs(3)));
                let mut b = [0u8; 16];
                t.read(&mut b).map(|n| format!("ok, {n} bytes: {:?}", String::from_utf8_lossy(&b[..n]))).map_err(|e| e.to_string())
            });
            println!("{:?}: {r:?}", pair.map(|p| p.0));
        }
    }
}
