//! The board's web interface (`/cgi/*.cgi` over HTTPS), for the features
//! IPMI over LAN does not reach: system dashboard, hardware inventory, alerts,
//! directory sign-in, ports, access control, maintenance and so on.
//!
//! The browser pages talk to the board the same way:
//! * reads  — `POST /cgi/ipmi.cgi` with `op=NAME.XML&r=(a,b)`; the answer is
//!   XML with every value in an attribute;
//! * writes — `POST /cgi/op.cgi` with `op=name&field=value…`, or a dedicated
//!   CGI (`config_ddns.cgi`, `upload_ssl.cgi`, …);
//! * sign-in — `POST /cgi/login.cgi` with `name` and `pwd`, giving a `SID`
//!   cookie that every later request carries.
//!
//! A [`Web`] is cheap to clone and safe to use from worker threads; when the
//! board drops the session (it does after its web timeout) the next request
//! signs in again once and retries.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use rustls::ClientConfig;

#[derive(Clone)]
pub struct Web {
    host: String,
    user: String,
    password: String,
    config: Arc<ClientConfig>,
    cookie: Arc<Mutex<String>>,
    /// Newer firmware (X11 01.8x and later) refuses ipmi.cgi requests
    /// without the session's security token, sent as a `CSRF_TOKEN` header
    /// as the board's own pages do. Empty on older firmware: nothing is sent.
    csrf: Arc<Mutex<String>>,
}

/// One HTTP answer: status, content type and the raw body.
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub headers: String,
    pub body: Vec<u8>,
}

impl Reply {
    /// A cookie value the board set in this answer (`RELOAD=1` and the like).
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.headers
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
            .filter_map(|v| v.split(';').next().map(str::to_string))
            .find_map(|c| c.strip_prefix(&format!("{name}=")).map(str::to_string))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).trim().to_string()
    }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'(' | b')' | b',' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `a=1&b=2`, each value URL-encoded.
pub fn form(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={}", url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

impl Web {
    pub fn new(host: &str, user: &str, password: &str) -> Result<Web, String> {
        Ok(Web {
            host: host.trim().to_string(),
            user: user.trim().to_string(),
            password: password.to_string(),
            config: crate::tls::client_config(None)?,
            cookie: Arc::new(Mutex::new(String::new())),
            csrf: Arc::new(Mutex::new(String::new())),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn host_header(&self) -> String {
        let (host, port) = crate::ipmi::web_endpoint(&self.host);
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        if port == 443 { host } else { format!("{host}:{port}") }
    }

    /// Signs in and keeps the session cookie.
    pub fn login(&self) -> Result<(), String> {
        crate::ipmi::learn_service_ports(&self.host, &self.user, &self.password);
        let body = form(&[("name", self.user.clone()), ("pwd", self.password.clone())]);
        let (status, head, _) = self.exchange("POST", "/cgi/login.cgi", Some(("application/x-www-form-urlencoded", body.as_bytes())), false)?;
        let cookie = head
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
            .filter_map(|v| v.split(';').next().map(str::to_string))
            .filter(|c| c.starts_with("SID=") && c.len() > 4)
            .last()
            .unwrap_or_default();
        if cookie.is_empty() {
            return Err(format!("the board's web sign-in was refused (HTTP {status}); check the ID and password"));
        }
        *self.cookie.lock().unwrap() = cookie;
        self.csrf.lock().unwrap().clear();
        self.fetch_csrf();
        Ok(())
    }

    /// Reads the session's security token from the board's top menu page
    /// (`SmcCsrfInsert ("CSRF_TOKEN", "…")`). Older firmware has none, and
    /// then nothing changes.
    fn fetch_csrf(&self) -> bool {
        let found = self
            .exchange("GET", "/cgi/url_redirect.cgi?url_name=topmenu", None, true)
            .ok()
            .and_then(|(_, _, body)| page_csrf(&body));
        match found {
            Some(t) => {
                *self.csrf.lock().unwrap() = t;
                true
            }
            None => false,
        }
    }

    /// Puts a certificate and key on the board as its SSL page does, and
    /// returns once the board has checked them. The page renames its two
    /// file fields to where each file goes on the board (`/tmp/cert.pem`
    /// and `/tmp/key.pem` on X10 firmware) and adds its security token as
    /// a form field; anything else is refused with HTTP 403.
    pub fn upload_ssl(&self, cert: &[u8], key: &[u8]) -> Result<(), String> {
        self.upload_ssl_as(cert, key, "application/octet-stream")
    }

    pub(crate) fn upload_ssl_as(&self, cert: &[u8], key: &[u8], file_type: &str) -> Result<(), String> {
        let page = "/cgi/url_redirect.cgi?url_name=config_ssl";
        let html = self.request_raw("GET", page, None, &[], None)?;
        let (cert_field, key_field) = ssl_field_names(&html.text());
        let token = page_csrf(&html.body);
        let boundary = format!(
            "----BmcStudio{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        );
        // In the page's order: the two files, then the token it appends.
        let mut body = Vec::new();
        for (field, name, data) in [(cert_field.as_str(), "cert.pem", cert), (key_field.as_str(), "key.pem", key)] {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n\
                     Content-Type: {file_type}\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        if let Some(t) = &token {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"CSRF_TOKEN\"\r\n\r\n{t}\r\n").as_bytes());
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let ct = format!("multipart/form-data; boundary={boundary}");
        let referer = format!("https://{}{page}", self.host_header());
        let r = self.request_raw("POST", "/cgi/upload_ssl.cgi", Some((&ct, &body)), &[("Referer", referer)], None)?;
        if r.status >= 400 {
            return Err(format!("The board refused the upload (HTTP {}).", r.status));
        }
        let x = self.read("SSL_VALIDATE.XML", "(0,0)")?;
        match x.first("SSL_INFO").map(|e| e.get("VALIDATE").trim().to_string()).as_deref() {
            Some("1") => Ok(()),
            Some(_) => Err("The board checked the certificate and did not accept it; it keeps the one it has.".into()),
            None => Err("The board did not say whether it accepted the certificate.".into()),
        }
    }

    /// The names of the cookies held (never their values), for the log.
    pub fn cookie_names(&self) -> String {
        let jar = self.cookie.lock().unwrap();
        jar.split(';').filter_map(|c| c.trim().split_once('=').map(|(k, _)| k.to_string())).collect::<Vec<_>>().join(", ")
    }

    pub fn logout(&self) {
        if !self.cookie.lock().unwrap().is_empty() {
            let _ = self.exchange("GET", "/cgi/logout.cgi", None, true);
            self.cookie.lock().unwrap().clear();
        }
        self.csrf.lock().unwrap().clear();
    }

    fn signed_in(&self) -> Result<(), String> {
        if self.cookie.lock().unwrap().is_empty() {
            self.login()?;
        }
        Ok(())
    }

    /// One request; signs in first if needed, and once more if the board
    /// answers with its sign-in page (the session timed out).
    pub fn request(&self, method: &str, path: &str, body: Option<(&str, &[u8])>) -> Result<Reply, String> {
        self.request_ex(method, path, body, &[], None)
    }

    /// One signed-in request whose answer is returned as it is: no sign-in
    /// page detection and no retry. For firmware update steps, where a
    /// repeat would send the image twice and the answer must be seen.
    pub fn request_raw(
        &self,
        method: &str,
        path: &str,
        body: Option<(&str, &[u8])>,
        extra: &[(&str, String)],
        wait: Option<std::time::Duration>,
    ) -> Result<Reply, String> {
        self.signed_in()?;
        let (status, head, raw) = self.exchange_ex(method, path, body, true, extra, wait)?;
        let content_type = header(&head, "content-type").unwrap_or_default();
        Ok(Reply { status, content_type, headers: head, body: raw })
    }

    /// `request` with extra headers and an optional longer wait.
    pub fn request_ex(
        &self,
        method: &str,
        path: &str,
        body: Option<(&str, &[u8])>,
        extra: &[(&str, String)],
        wait: Option<std::time::Duration>,
    ) -> Result<Reply, String> {
        self.signed_in()?;
        let mut tries = 0;
        loop {
            let (status, head, raw) = self.exchange_ex(method, path, body, true, extra, wait)?;
            let content_type = header(&head, "content-type").unwrap_or_default();
            let expired = looks_like_login_page(&content_type, &raw);
            if expired && tries == 0 {
                tries += 1;
                self.cookie.lock().unwrap().clear();
                self.login()?;
                continue;
            }
            if expired {
                return Err("the board keeps asking to sign in again; check the ID and password".into());
            }
            // 403 on newer firmware: the security token is missing or stale.
            if status == 403 && tries < 2 && self.fetch_csrf() {
                tries = 2;
                continue;
            }
            return Ok(Reply { status, content_type, headers: head, body: raw });
        }
    }

    pub fn post_form(&self, path: &str, fields: &str) -> Result<Reply, String> {
        self.request("POST", path, Some(("application/x-www-form-urlencoded", fields.as_bytes())))
    }

    /// `ipmi.cgi` read: `op=NAME.XML&r=(a,b)`.
    pub fn read(&self, op: &str, r: &str) -> Result<Xml, String> {
        let reply = self.post_form("/cgi/ipmi.cgi", &format!("op={op}&r={r}"))?;
        let text = reply.text();
        if reply.status != 200 {
            return Err(format!("{op}: HTTP {}", reply.status));
        }
        if !text.contains('<') {
            return Err(format!("{op}: the board answered without data ({})", short(&text)));
        }
        Ok(Xml::parse(&text))
    }

    /// `ipmi.cgi` with a raw parameter string (`NAME.XML=(…)&time_stamp=…`).
    pub fn ipmi_raw(&self, params: &str) -> Result<Xml, String> {
        let reply = self.post_form("/cgi/ipmi.cgi", params)?;
        if reply.status != 200 {
            return Err(format!("HTTP {}", reply.status));
        }
        Ok(Xml::parse(&reply.text()))
    }

    /// `op.cgi` write: `op=name&field=value…`. Returns the answer text.
    pub fn op(&self, op: &str, fields: &[(&str, String)]) -> Result<String, String> {
        let mut all = vec![("op", op.to_string())];
        all.extend(fields.iter().cloned());
        let reply = self.post_form("/cgi/op.cgi", &form(&all))?;
        if reply.status != 200 {
            return Err(format!("{op}: HTTP {}", reply.status));
        }
        Ok(reply.text())
    }

    /// A page or file by `url_redirect.cgi` name (`Snapshot`, `save_config.bin`, …).
    pub fn redirect(&self, name: &str, url_type: Option<&str>) -> Result<Reply, String> {
        let mut path = format!("/cgi/url_redirect.cgi?url_name={name}");
        if let Some(t) = url_type {
            path.push_str(&format!("&url_type={t}"));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        path.push_str(&format!("&time_stamp={stamp}"));
        self.request("GET", &path, None)
    }

    /// Multipart upload: extra text fields, then one file field.
    pub fn upload(
        &self,
        path: &str,
        fields: &[(&str, String)],
        file_field: &str,
        file_name: &str,
        data: &[u8],
    ) -> Result<Reply, String> {
        self.upload_files(path, fields, &[(file_field, file_name, data)])
    }

    /// Multipart upload with several file fields: (field, file name, bytes).
    pub fn upload_files(&self, path: &str, fields: &[(&str, String)], files: &[(&str, &str, &[u8])]) -> Result<Reply, String> {
        self.upload_files_ex(path, fields, files, &[], None)
    }

    /// `upload_files` with extra headers and a longer wait for the answer.
    pub fn upload_files_ex(
        &self,
        path: &str,
        fields: &[(&str, String)],
        files: &[(&str, &str, &[u8])],
        extra: &[(&str, String)],
        wait: Option<std::time::Duration>,
    ) -> Result<Reply, String> {
        self.upload_files_with(path, fields, files, extra, wait, false)
    }

    /// `upload_files_ex`; `raw` returns the board's answer as it is (no
    /// sign-in retry, so the file is never sent twice).
    pub fn upload_files_with(
        &self,
        path: &str,
        fields: &[(&str, String)],
        files: &[(&str, &str, &[u8])],
        extra: &[(&str, String)],
        wait: Option<std::time::Duration>,
        raw: bool,
    ) -> Result<Reply, String> {
        let boundary = format!(
            "----IpmiConsole{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let mut body = Vec::new();
        for (k, v) in fields {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        }
        for (file_field, file_name, data) in files {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n",
                    file_name.replace('"', "")
                )
                .as_bytes(),
            );
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let ct = format!("multipart/form-data; boundary={boundary}");
        if raw {
            self.request_raw("POST", path, Some((&ct, &body)), extra, wait)
        } else {
            self.request_ex("POST", path, Some((&ct, &body)), extra, wait)
        }
    }

    /// One HTTP/1.0 exchange over TLS: (status, headers, body bytes).
    fn exchange(
        &self,
        method: &str,
        path: &str,
        body: Option<(&str, &[u8])>,
        with_cookie: bool,
    ) -> Result<(u16, String, Vec<u8>), String> {
        self.exchange_ex(method, path, body, with_cookie, &[], None)
    }

    /// `exchange` with extra headers (a `Referer` here replaces the usual
    /// one) and, for slow answers, a longer wait than the usual 10 s.
    fn exchange_ex(
        &self,
        method: &str,
        path: &str,
        body: Option<(&str, &[u8])>,
        with_cookie: bool,
        extra: &[(&str, String)],
        wait: Option<std::time::Duration>,
    ) -> Result<(u16, String, Vec<u8>), String> {
        let host = self.host_header();
        let referer = extra
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("referer"))
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| format!("https://{host}/cgi/url_redirect.cgi?url_name=mainmenu"));
        let mut req = format!(
            "{method} {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0 (BMC Studio)\r\n\
             Referer: {referer}\r\nConnection: close\r\n"
        );
        for (k, v) in extra.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("referer")) {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if with_cookie {
            let c = self.cookie.lock().unwrap().clone();
            if !c.is_empty() {
                req.push_str(&format!("Cookie: {c}\r\n"));
            }
            let t = self.csrf.lock().unwrap().clone();
            if !t.is_empty() && !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("csrf_token")) {
                req.push_str(&format!("CSRF_TOKEN: {t}\r\n"));
            }
        }
        if let Some((ct, b)) = body {
            req.push_str(&format!("Content-Type: {ct}\r\nContent-Length: {}\r\n", b.len()));
        }
        req.push_str("\r\n");
        let mut tls = connect_with_retry(&self.host, self.config.clone())?;
        if let Some(w) = wait {
            let _ = tls.sock.set_read_timeout(Some(w));
        }
        tls.write_all(req.as_bytes()).map_err(|e| format!("web request failed: {e}"))?;
        if let Some((_, b)) = body {
            for chunk in b.chunks(16 * 1024) {
                tls.write_all(chunk).map_err(|e| format!("web upload failed: {e}"))?;
            }
        }
        tls.flush().map_err(|e| format!("web request failed: {e}"))?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match tls.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e)
                    if !raw.is_empty()
                        && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
                {
                    break
                }
                Err(e) => return Err(format!("web answer failed: {e}")),
            }
            if raw.len() > 64 << 20 {
                break;
            }
        }
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n");
        let (head, body) = match split {
            Some(i) => (String::from_utf8_lossy(&raw[..i]).to_string(), raw[i + 4..].to_vec()),
            None => (String::from_utf8_lossy(&raw).to_string(), Vec::new()),
        };
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if with_cookie {
            self.keep_cookies(&head);
            // Pages carry the current token; keep it up to date.
            if let Some(t) = page_csrf(&body) {
                *self.csrf.lock().unwrap() = t;
            }
        }
        Ok((status, head, body))
    }

    /// Like a browser: cookies the board sets during a session (e.g. the
    /// firmware update's `upg_key`) are sent back with later requests;
    /// emptied or expired ones are dropped. The sign-in cookie itself only
    /// changes through `login`.
    fn keep_cookies(&self, head: &str) {
        let set: Vec<(String, String)> = head
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
            .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
            .filter_map(|v| {
                let expired = v.to_ascii_lowercase().contains("expires=thu, 01 jan 1970") || v.to_ascii_lowercase().contains("max-age=0");
                let first = v.split(';').next()?.trim().to_string();
                let (k, val) = first.split_once('=')?;
                let val = if expired { String::new() } else { val.trim().to_string() };
                Some((k.trim().to_string(), val))
            })
            .filter(|(k, _)| k != "SID")
            .collect();
        if set.is_empty() {
            return;
        }
        let mut jar = self.cookie.lock().unwrap();
        if jar.is_empty() {
            return;
        }
        let mut parts: Vec<(String, String)> = jar
            .split(';')
            .filter_map(|c| c.trim().split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        for (k, v) in set {
            parts.retain(|(pk, _)| *pk != k);
            if !v.is_empty() && v != "deleted" {
                parts.push((k, v));
            }
        }
        *jar = parts.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    }
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

/// The board's answer when the session is gone: its sign-in page (or the
/// small script page that sends the browser there).
/// Connects to the board's web port, trying again twice when it cannot be
/// reached (after the Mac wakes, the network needs a few seconds). Nothing
/// has been sent yet, so a retry is always safe.
fn connect_with_retry(
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>, String> {
    let mut wait = std::time::Duration::from_secs(2);
    let mut tries = 0;
    loop {
        let (name, port) = crate::ipmi::web_endpoint(host);
        match crate::tls::connect_tls(&name, port, config.clone()) {
            // A refused connection is an answer (nothing listens there):
            // waiting won't change it. Timeouts and missing routes might.
            Err(e) if tries < 2 && is_unreachable(&e) && !e.to_ascii_lowercase().contains("refused") => {
                tries += 1;
                std::thread::sleep(wait);
                wait *= 2;
            }
            other => return other,
        }
    }
}

/// The board could not be reached at all (network down, asleep, rebooting).
pub fn is_unreachable(e: &str) -> bool {
    e.starts_with("cannot reach") || e.starts_with("cannot resolve") || e.contains("has no address")
}

/// The security token in a board page: `SmcCsrfInsert ("CSRF_TOKEN", "…")`.
/// The names the SSL page's certificate and key fields are sent under: the
/// form's own (`cert_file`, `key_file`), unless the page's script renames
/// them (`sslcrt.setAttribute('NAME', '/tmp/cert.pem')`, commented out on
/// some firmware, which then keeps the form's names).
pub(crate) fn ssl_field_names(html: &str) -> (String, String) {
    let attr = |tag_id: &str| -> Option<String> {
        let at = html.find(&format!("id=\"{tag_id}\""))?;
        let start = html[..at].rfind("<input")?;
        let tag = &html[start..html[start..].find('>').map(|e| start + e)?];
        let n = tag.find("name=\"")? + 6;
        Some(tag[n..].split('"').next()?.to_string())
    };
    let renamed = |var: &str| -> Option<String> {
        html.lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//"))
            .find_map(|l| l.strip_prefix(&format!("{var}.setAttribute('NAME', '"))?.split('\'').next().map(str::to_string))
    };
    let cert = renamed("sslcrt").or_else(|| attr("sslcrt_file")).unwrap_or_else(|| "cert_file".into());
    let key = renamed("privkey").or_else(|| attr("privkey_file")).unwrap_or_else(|| "key_file".into());
    (cert, key)
}

pub(crate) fn page_csrf(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let i = text.find("SmcCsrfInsert")?;
    let rest = &text[i..];
    let rest = &rest[rest.find("CSRF_TOKEN")? + "CSRF_TOKEN".len()..];
    // `", "TOKEN")`: the token is the third piece between quotes.
    let token = rest.split('"').nth(2)?.trim();
    (!token.is_empty() && token.len() < 200 && !token.contains(char::is_whitespace)).then(|| token.to_string())
}

fn looks_like_login_page(content_type: &str, body: &[u8]) -> bool {
    if !content_type.to_ascii_lowercase().contains("html") || body.len() > 8192 {
        return false;
    }
    let t = String::from_utf8_lossy(body).to_ascii_lowercase();
    t.contains("login.cgi") || (t.contains("url_name=logout") && t.len() < 1200) || t.contains("sessiontimeout")
}

fn short(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        "empty answer".into()
    } else if s.chars().count() > 80 {
        format!("{}…", s.chars().take(80).collect::<String>())
    } else {
        s.to_string()
    }
}

/// The board's XML answers carry everything in attributes; this keeps every
/// element (by tag, in document order) with its attributes and text.
#[derive(Clone, Debug, Default)]
pub struct Xml {
    pub items: Vec<Element>,
}

#[derive(Clone, Debug, Default)]
pub struct Element {
    pub tag: String,
    pub attrs: HashMap<String, String>,
    pub text: String,
}

impl Element {
    pub fn get(&self, name: &str) -> &str {
        self.attrs.get(name).map(String::as_str).unwrap_or("")
    }
    pub fn num(&self, name: &str) -> i64 {
        parse_num(self.get(name))
    }
    pub fn has(&self, name: &str) -> bool {
        self.attrs.contains_key(name)
    }
}

/// Decimal, or hexadecimal with or without `0x`, as the board writes them.
pub fn parse_num(v: &str) -> i64 {
    let v = v.trim();
    if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).unwrap_or(0);
    }
    v.parse().unwrap_or(0)
}

pub fn hex_num(v: &str) -> i64 {
    let v = v.trim();
    let v = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")).unwrap_or(v);
    i64::from_str_radix(v, 16).unwrap_or(0)
}

pub fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

impl Xml {
    pub fn parse(text: &str) -> Xml {
        let mut items: Vec<Element> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] != b'<' {
                let end = text[i..].find('<').map(|k| i + k).unwrap_or(b.len());
                if let Some(&top) = open.last() {
                    let t = text[i..end].trim();
                    if !t.is_empty() {
                        items[top].text.push_str(&unescape(t));
                    }
                }
                i = end;
                continue;
            }
            if text[i..].starts_with("<?") || text[i..].starts_with("<!") {
                i = text[i..].find('>').map(|k| i + k + 1).unwrap_or(b.len());
                continue;
            }
            let Some(close) = find_tag_end(text, i) else { break };
            let inner = &text[i + 1..close];
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim();
                if let Some(pos) = open.iter().rposition(|&k| items[k].tag == name) {
                    open.truncate(pos);
                }
            } else {
                let self_closing = inner.ends_with('/');
                let inner = inner.trim_end_matches('/');
                let (tag, rest) = match inner.find(|c: char| c.is_whitespace()) {
                    Some(k) => (&inner[..k], &inner[k..]),
                    None => (inner, ""),
                };
                items.push(Element { tag: tag.to_string(), attrs: parse_attrs(rest), text: String::new() });
                if !self_closing {
                    open.push(items.len() - 1);
                }
            }
            i = close + 1;
        }
        Xml { items }
    }

    pub fn all(&self, tag: &str) -> Vec<&Element> {
        self.items.iter().filter(|e| e.tag.eq_ignore_ascii_case(tag)).collect()
    }

    pub fn first(&self, tag: &str) -> Option<&Element> {
        self.items.iter().find(|e| e.tag.eq_ignore_ascii_case(tag))
    }

    /// Text of the root element (answers like `<IPMI>0</IPMI>`).
    pub fn root_text(&self) -> String {
        self.items.first().map(|e| e.text.clone()).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

fn find_tag_end(text: &str, from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (k, &c) in text.as_bytes()[from..].iter().enumerate() {
        match (quote, c) {
            (None, b'"') | (None, b'\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, b'>') => return Some(from + k),
            _ => {}
        }
    }
    None
}

fn parse_attrs(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let name = s[start..i].to_string();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            if !name.is_empty() {
                out.insert(name, String::new());
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let q = b[i];
        let value = if q == b'"' || q == b'\'' {
            let end = s[i + 1..].find(q as char).map(|k| i + 1 + k).unwrap_or(b.len());
            let v = &s[i + 1..end.min(s.len())];
            i = (end + 1).min(b.len());
            v
        } else {
            let st = i;
            while i < b.len() && !b[i].is_ascii_whitespace() {
                i += 1;
            }
            &s[st..i]
        };
        if !name.is_empty() {
            out.insert(name, unescape(value));
        }
    }
    out
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn reads_attributes_and_nesting() {
        let x = Xml::parse(
            "<?xml version=\"1.0\"?>\n<IPMI><GENERIC_INFO><GENERIC BMC_IP=\"192.168.1.5\" \
             IPMIFW_VERSION='0325' NAME=\"a &amp; b\"/></GENERIC_INFO></IPMI>",
        );
        let g = x.first("GENERIC").unwrap();
        assert_eq!(g.get("BMC_IP"), "192.168.1.5");
        assert_eq!(g.get("IPMIFW_VERSION"), "0325");
        assert_eq!(g.get("NAME"), "a & b");
        assert_eq!(x.all("GENERIC_INFO").len(), 1);
    }

    #[test]
    fn keeps_root_text() {
        let x = Xml::parse("<?xml version=\"1.0\"?><root>0</root>");
        assert_eq!(x.root_text(), "0");
    }

    #[test]
    fn a_greater_than_inside_a_value_does_not_end_the_tag() {
        let x = Xml::parse("<A v=\"x>y\" w=\"2\"/>");
        assert_eq!(x.first("A").unwrap().get("v"), "x>y");
        assert_eq!(x.first("A").unwrap().num("w"), 2);
    }

    #[test]
    fn numbers_in_both_bases() {
        assert_eq!(parse_num("0x1F"), 31);
        assert_eq!(parse_num("42"), 42);
        assert_eq!(hex_num("ff"), 255);
    }

    #[test]
    fn form_encodes_values() {
        assert_eq!(form(&[("op", "x".into()), ("v", "a b&c".into())]), "op=x&v=a%20b%26c");
    }

    #[test]
    fn spots_the_sign_in_page() {
        assert!(looks_like_login_page("text/html", b"<form action=\"/cgi/login.cgi\">"));
        // Security token (firmware 01.8x); older pages have none.
        assert_eq!(page_csrf(br#"<script>SmcCsrfInsert ("CSRF_TOKEN", "Ab+c/9=");</script>"#).as_deref(), Some("Ab+c/9="));
        assert_eq!(page_csrf(b"<script>function SmcCsrfInsert (name, token) {}</script>"), None);
        assert_eq!(page_csrf(b"<html>old firmware page</html>"), None);
        assert!(!looks_like_login_page("text/xml", b"<IPMI/>"));
    }
}

/// What a background web request brings back.
pub enum Done {
    Xml(Xml),
    Bytes(Vec<u8>),
    Text(String),
}

/// A session's web side: the signed-in board, answers kept per key, the
/// requests still running, and the last action's outcome for the page.
#[derive(Default)]
pub struct WebState {
    /// Set while BMC firmware is being written: every change to the board
    /// is refused with this reason (reads still work).
    pub locked: Option<String>,
    pub web: Option<Web>,
    pub xml: HashMap<String, Xml>,
    pub bytes: HashMap<String, Vec<u8>>,
    pub text: HashMap<String, String>,
    pub errors: HashMap<String, String>,
    /// Reads that failed because the board was unreachable are tried again
    /// by themselves after this moment (e.g. after the Mac wakes).
    pub retry_at: HashMap<String, std::time::Instant>,
    pending: HashMap<String, std::sync::mpsc::Receiver<(Result<Done, String>, Vec<String>)>>,
    /// The outcome of the last change, shown under the page's buttons.
    pub note: Option<(bool, String)>,
    /// Form fields being edited, by name (filled from the board's answer once).
    pub form: HashMap<String, String>,
    /// Which sub-page each page shows.
    pub tab: HashMap<&'static str, usize>,
    /// A question waiting for OK / Cancel: (title, text, action id).
    pub confirm: Option<(String, String, String)>,
    /// An action the user confirmed, for the page to run on its next frame.
    pub confirmed: Option<String>,
    /// When each kept answer arrived (for "updated N s ago" and auto refresh).
    pub when: HashMap<String, std::time::Instant>,
}

impl WebState {
    pub fn busy(&self, key: &str) -> bool {
        self.pending.contains_key(key)
    }

    pub fn any_busy(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Runs `job` on a worker under `key`, unless it is already running.
    /// `invalidate` lists cached keys to drop (and so read again) once it
    /// finishes; a change usually invalidates the read it changed.
    pub fn spawn<F>(&mut self, key: &str, invalidate: &[&str], job: F) -> bool
    where
        F: FnOnce(&Web) -> Result<Done, String> + Send + 'static,
    {
        if self.pending.contains_key(key) {
            return false;
        }
        let Some(web) = self.web.clone() else {
            self.errors.insert(key.to_string(), "not signed in to the board's web interface".into());
            return false;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let inval: Vec<String> = invalidate.iter().map(|s| s.to_string()).collect();
        let spawned = std::thread::Builder::new()
            .name(format!("web-{key}"))
            .spawn(move || {
                let r = job(&web);
                let _ = tx.send((r, inval));
            })
            .is_ok();
        if spawned {
            self.errors.remove(key);
            self.pending.insert(key.to_string(), rx);
        }
        spawned
    }

    /// Reads `op` once (until invalidated) and keeps the XML under `key`.
    pub fn ensure_read(&mut self, key: &str, op: &'static str, r: &'static str) {
        if self.retry_at.get(key).is_some_and(|t| std::time::Instant::now() >= *t) {
            self.retry_at.remove(key);
            self.errors.remove(key);
        }
        if self.xml.contains_key(key) || self.errors.contains_key(key) || self.pending.contains_key(key) {
            return;
        }
        self.spawn(key, &[], move |w| w.read(op, r).map(Done::Xml));
    }

    /// Reads again even when an answer is kept.
    pub fn refresh(&mut self, key: &str, op: &'static str, r: &'static str) {
        self.errors.remove(key);
        self.spawn(key, &[], move |w| w.read(op, r).map(Done::Xml));
    }

    /// A change: the answer text becomes the page note.
    pub fn action<F>(&mut self, key: &str, invalidate: &[&str], job: F)
    where
        F: FnOnce(&Web) -> Result<String, String> + Send + 'static,
    {
        if let Some(why) = &self.locked {
            self.note = Some((false, why.clone()));
            return;
        }
        self.note = None;
        self.spawn(key, invalidate, move |w| job(w).map(Done::Text));
    }

    /// Collects finished requests. True when something changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let keys: Vec<String> = self.pending.keys().cloned().collect();
        for key in keys {
            let got = match self.pending.get(&key).map(|rx| rx.try_recv()) {
                Some(Ok(v)) => Some(v),
                Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    Some((Err("the request stopped unexpectedly".to_string()), Vec::new()))
                }
            };
            let Some((result, inval)) = got else { continue };
            self.pending.remove(&key);
            changed = true;
            for k in inval {
                self.xml.remove(&k);
                self.errors.remove(&k);
            }
            match result {
                Ok(Done::Xml(x)) => {
                    self.when.insert(key.clone(), std::time::Instant::now());
                    self.xml.insert(key, x);
                }
                Ok(Done::Bytes(b)) => {
                    self.when.insert(key.clone(), std::time::Instant::now());
                    self.bytes.insert(key, b);
                }
                Ok(Done::Text(t)) => {
                    self.note = Some((true, t.clone()));
                    self.text.insert(key, t);
                }
                Err(e) => {
                    if is_unreachable(&e) {
                        self.retry_at.insert(key.clone(), std::time::Instant::now() + std::time::Duration::from_secs(10));
                    }
                    self.note = Some((false, e.clone()));
                    self.errors.insert(key, e);
                }
            }
        }
        changed
    }

    /// Keeps a sample answer for a sample system (no board behind it).
    pub fn sample(&mut self, key: &str, xml: &str) {
        if !self.xml.contains_key(key) {
            self.xml.insert(key.to_string(), Xml::parse(xml));
            self.when.insert(key.to_string(), std::time::Instant::now());
        }
    }

    /// A form field, filled from `init` the first time it is asked for.
    pub fn field(&mut self, name: &str, init: impl FnOnce() -> String) -> &mut String {
        self.form.entry(name.to_string()).or_insert_with(init)
    }

    /// Forgets form fields starting with `prefix` (to refill them from a new read).
    pub fn reset_form(&mut self, prefix: &str) {
        self.form.retain(|k, _| !k.starts_with(prefix));
    }

    pub fn ask(&mut self, title: &str, text: &str, action: &str) {
        // Only the firmware page's own Start/Cancel may ask while it writes.
        if let Some(why) = &self.locked {
            if !action.starts_with("flash-start") {
                self.note = Some((false, why.clone()));
                return;
            }
        }
        self.confirm = Some((title.to_string(), text.to_string(), action.to_string()));
    }

    /// True once, on the frame after the user pressed OK for `action`.
    pub fn take_confirmed(&mut self, action: &str) -> bool {
        if self.confirmed.as_deref() == Some(action) {
            self.confirmed = None;
            true
        } else {
            false
        }
    }

    /// Drops the board and everything read from it (sign-out).
    pub fn clear(&mut self) {
        if let Some(w) = self.web.take() {
            let _ = std::thread::Builder::new().name("web-logout".into()).spawn(move || w.logout());
        }
        *self = WebState::default();
    }
}

/// `BMC_HOST`, `BMC_USER`, `BMC_PASS` and `BMC_PAGE` set: prints a page of the
/// board's own web interface (and `BMC_JS`, a script it loads) to look at.
#[cfg(test)]
mod page_dump {
    #[test]
    #[ignore]
    fn dump_board_page() {
        let e = |k: &str| std::env::var(k).unwrap();
        let web = super::Web::new(&e("BMC_HOST"), &e("BMC_USER"), &e("BMC_PASS")).unwrap();
        web.login().unwrap();
        for path in [format!("/cgi/url_redirect.cgi?url_name={}", e("BMC_PAGE"))].into_iter().chain(std::env::var("BMC_JS").ok()) {
            let r = web.request_raw("GET", &path, None, &[], None).unwrap();
            println!("==== {path} ({})\n{}", r.status, r.text());
        }
    }
}


#[cfg(test)]
mod ssl_fields {
    #[test]
    fn reads_the_ssl_pages_field_names() {
        let form = r#"<input type="file" name="cert_file" id="sslcrt_file" /> <input type="file" name="key_file" id="privkey_file" />"#;
        // This board's page: the renaming is commented out.
        let x10 = format!("//  sslcrt.setAttribute('NAME', '/tmp/cert.pem');\n//  privkey.setAttribute('NAME', '/tmp/key.pem');\n{form}");
        assert_eq!(super::ssl_field_names(&x10), ("cert_file".into(), "key_file".into()));
        let renamed = format!("    sslcrt.setAttribute('NAME', '/etc/actualcert.pem?16384');\n    privkey.setAttribute('NAME', '/etc/actualprivkey.pem?16384');\n{form}");
        assert_eq!(super::ssl_field_names(&renamed), ("/etc/actualcert.pem?16384".into(), "/etc/actualprivkey.pem?16384".into()));
        assert_eq!(super::ssl_field_names(""), ("cert_file".into(), "key_file".into()));
    }

}

/// `BMC_*` and `CERT`, `KEY` (files) set: uploads them as the SSL page does
/// and prints whether the board accepts them. The board only switches to
/// an accepted certificate after a BMC reset.
#[cfg(test)]
mod ssl_try {
    #[test]
    #[ignore]
    fn try_ssl_files() {
        let e = |k: &str| std::env::var(k).unwrap();
        let web = super::Web::new(&e("BMC_HOST"), &e("BMC_USER"), &e("BMC_PASS")).unwrap();
        web.login().unwrap();
        let cert = std::fs::read(e("CERT")).unwrap();
        let key = std::fs::read(e("KEY")).unwrap();
        let ct = std::env::var("CT").unwrap_or("application/octet-stream".into());
        println!("RESULT {:?}", web.upload_ssl_as(&cert, &key, &ct));
        let x = web.post_form("/cgi/ipmi.cgi", "op=SSL_VALIDATE.XML&r=(0,0)").unwrap();
        println!("VALIDATE {}", x.text().trim());
    }
}
