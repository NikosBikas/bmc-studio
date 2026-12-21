//! BMC firmware update over the board's web interface, done the way
//! Supermicro's IPMIView 2.25 does it for ATEN boards
//! (`ATENFlash.flashWorker`):
//!
//! 1. read the CSRF token from the System page (old firmware has none);
//! 2. open `main_fw_upload`: this alone puts the BMC in update mode;
//! 3. wait 10 s, then upload the image to `/cgi/firmware_upload.cgi`
//!    (`FileType=3`, `preserve_config=0|1`, file in `FS_Whatever`); the
//!    board checks it and starts writing by itself;
//! 4. read `/cgi/upgrade_process.cgi` once a second until `<percent>` is 100
//!    (or the board stops answering once it has started: it is restarting);
//! 5. wait for the board to come back.
//!
//! IPMIView sends nothing to leave update mode when something fails; the
//! page offers a BMC reset (IPMI cold reset) for that.
//!
//! The 2015 X10 firmware (captured 2026-12-18) does it differently, and the
//! app follows the board:
//!
//! 1. `ipmi.cgi op=LOCK_UPLOAD_FW.XML&r=(0,0)` → `LOCK_FW_UPLOAD@RES` "1"
//!    (anything else: another user is updating);
//! 2. open `main_fw_upload` (closes every KVM session);
//! 3. `POST /cgi/oem_firmware_upload.cgi`, the image in `fw_image` (.bin,
//!    33 MB at most);
//! 4. the answer is the board's "Upgradeable Modules" page with Preserve
//!    Configuration / Preserve SDR and Start Upgrade. Writing only starts
//!    from there; cancelling is `url_name=main_fw_reset` (the BMC restarts).
//!
//! Until that page's Start request is known, the app stops at step 4: it
//! keeps the page, cancels, and writes nothing.

use crate::i18n::t;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText};

use crate::model::System;
use crate::theme::*;
use crate::web::Web;
use crate::webpages::{card, danger, heading, pill, primary, read, row, secondary, spinner_line};
use crate::Session;

/// What the page shows while a flash runs.
#[derive(Default, Clone)]
pub struct Flash {
    /// The current step, in words.
    pub stage: String,
    /// Written so far (0–100), once the board reports it.
    pub percent: Option<u8>,
    pub done: bool,
    pub error: Option<String>,
    /// True once the board has been put in update mode (a failure after this
    /// may need a BMC reset).
    pub in_update_mode: bool,
    /// What the board said about the uploaded file (check run), and where
    /// its page was saved.
    pub report: Option<(String, String)>,
    /// The versions the board reports for the uploaded file: (now, new).
    pub versions: Option<(String, String)>,
    /// The board has checked the file and waits for Start or Cancel.
    pub awaiting: bool,
    /// The user's choice while `awaiting`: Some(true) start, Some(false) cancel.
    pub choice: Option<bool>,
    /// Keep the SDR (sensor records) when writing; the board's default.
    pub keep_sdr: bool,
    /// Writing has started (from here nothing may be sent but progress reads).
    pub writing: bool,
}

/// The version inside a BMC image and which kind of image it is, found the
/// way IPMIView checks files before sending them. `Err` for anything that is
/// not an ATEN BMC image.
pub fn image_version(data: &[u8]) -> Result<(String, &'static str), String> {
    if data.len() < 1 << 20 {
        return Err(t("This file is too small to be a BMC firmware image.").into());
    }
    if data.len() > 64 << 20 {
        return Err(t("This file is too large to be a BMC firmware image.").into());
    }
    // AST2500 (most X11) images: "SMCIs_FW" with 'A' 0x01 at the end of the header.
    if let Some(v) = scan(data, 32, |b| &b[0..8] == b"SMCIs_FW" && b[30] == b'A' && b[31] == 0x01) {
        return Ok((v, "X11 (AST2500)"));
    }
    // AST2400 (X11) images: "ATENs_FW" with 0x31 0x01 at the end of the header.
    if let Some(v) = scan(data, 32, |b| &b[0..8] == b"ATENs_FW" && b[30] == 0x31 && b[31] == 0x01) {
        return Ok((v, "X11 (AST2400)"));
    }
    // X10 (ASPEED) images: an "ATEN" header block in the second half.
    if let Some(v) = scan(data, 16, |b| &b[0..4] == b"ATEN") {
        return Ok((v, "X10 (ASPEED)"));
    }
    // X9 images: exactly 16 MB, "ATEN" 80 bytes before each 64 KB boundary.
    if data.len() == 16 << 20 {
        let mut found = None;
        for i in 0..data.len() / 65536 {
            let at = (i + 1) * 65536 - 80;
            let b = &data[at..at + 16];
            if &b[3..7] == b"ATEN" {
                found = Some(format!("{}.{:02X}", b[11] as i8, b[12]));
            }
        }
        if let Some(v) = found {
            return Ok((if v == "30.30" { "00.00".into() } else { v }, "X9 (Renesas)"));
        }
    }
    Err(t("This is not a Supermicro BMC firmware image (no firmware header found). Use the .bin from Supermicro's BMC firmware download for this board.").into())
}

/// IPMIView's header scan: blocks of `B` bytes in the file's second half,
/// halving `B` from 4096 down to 64 until a header matches.
fn scan(data: &[u8], len: usize, ok: impl Fn(&[u8]) -> bool) -> Option<String> {
    let mut block = 4096usize;
    while block >= 64 {
        let n = data.len() / block;
        if n >= 2 {
            for i in n / 2..n - 1 {
                let at = (i + 1) * block;
                if at + len > data.len() {
                    break;
                }
                let b = &data[at..at + len];
                if ok(b) {
                    return Some(format!("{}.{:02X}", b[8] as i8, b[9]));
                }
            }
        }
        block /= 2;
    }
    None
}

/// "0325" (as the board's web page reports it) → "3.25"-style, to compare
/// with an image's version ("3.25" / "03.25").
pub fn same_version(board: &str, image: &str) -> bool {
    let norm = |v: &str| -> Option<(i64, i64)> {
        let v = v.trim();
        let (a, b) = if let Some((a, b)) = v.split_once('.') {
            (a.to_string(), b.to_string())
        } else if v.len() == 4 {
            (v[..2].to_string(), v[2..].to_string())
        } else {
            return None;
        };
        Some((a.parse().ok()?, i64::from_str_radix(b.trim(), 16).ok()?))
    };
    matches!((norm(board), norm(image)), (Some(x), Some(y)) if x == y)
}

/// Runs the update on a worker; the page reads the shared state.
pub fn start_flash(web: Web, image: Vec<u8>, file_name: String, preserve: bool) -> Arc<Mutex<Flash>> {
    let state = Arc::new(Mutex::new(Flash { stage: t("Starting…").into(), keep_sdr: true, ..Default::default() }));
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bmc-flash".into()).spawn(move || {
        let set = |f: &dyn Fn(&mut Flash)| {
            if let Ok(mut s) = st.lock() {
                f(&mut s);
            }
        };
        crate::store::log(&format!("{} firmware update: started with {file_name} ({} bytes, keep settings {preserve})", web.host(), image.len()));
        let result = board_run(&web, &image, &file_name, preserve, &st, &set);
        match &result {
            Ok(()) => crate::store::log(&format!("{} firmware update: finished", web.host())),
            Err(e) => crate::store::log(&format!("{} firmware update: failed: {e}", web.host())),
        }
        set(&|s| {
            s.done = true;
            if let Err(e) = &result {
                s.error = Some(e.clone());
            }
        });
    });
    state
}

/// The board's own steps (X11 AST2400 / ATEN firmware): lock, upload,
/// let the board check the file and show its versions, then wait for the
/// user to choose Start (`op=main_fwupdate`) or Cancel (`op=main_bmcreset`,
/// what the board's own cancel page sends).
fn board_run(
    web: &Web,
    image: &[u8],
    file_name: &str,
    preserve: bool,
    state: &Arc<Mutex<Flash>>,
    set: &dyn Fn(&dyn Fn(&mut Flash)),
) -> Result<(), String> {
    let stage = |t: &str| {
        let t = t.to_string();
        set(&move |s: &mut Flash| s.stage = t.clone())
    };
    if image.len() > 33 << 20 {
        return Err(t("The board accepts at most 33 MB.").into());
    }
    stage(t("Checking that no other update is running…"));
    crate::webpages::not_upgrading(web)?;

    stage(t("Locking the board for the update…"));
    let lock = web.read("LOCK_UPLOAD_FW.XML", "(0,0)")?;
    let res = lock.first("LOCK_FW_UPLOAD").map(|e| e.get("RES").to_string()).unwrap_or_default();
    if res != "1" {
        return Err(t("Another user is updating this board (the update lock is taken). Wait for the BMC to restart.").into());
    }
    set(&|s| s.in_update_mode = true);

    // From here every failure leaves update mode the board's way.
    let result = upload_and_choose(web, image, file_name, preserve, state, set);
    if !state.lock().map(|s| s.writing).unwrap_or(false) {
        if let Err(e) = &result {
            stage(t("Leaving update mode: the BMC restarts…"));
            crate::store::log(&format!("{} firmware update: cancelled after: {e}", web.host()));
        }
        if result.is_err() || state.lock().map(|s| s.choice == Some(false)).unwrap_or(true) {
            cancel(web, &stage);
        }
    }
    result
}

fn upload_and_choose(
    web: &Web,
    image: &[u8],
    file_name: &str,
    preserve: bool,
    state: &Arc<Mutex<Flash>>,
    set: &dyn Fn(&dyn Fn(&mut Flash)),
) -> Result<(), String> {
    let stage = |t: &str| {
        let t = t.to_string();
        set(&move |s: &mut Flash| s.stage = t.clone())
    };
    let page = |name: &str| format!("/cgi/url_redirect.cgi?url_name={name}");
    stage(t("Entering update mode…"));
    let upload_page = web.request_raw("GET", &page("main_fw_upload"), None, &[], None)?;
    save_page(web, "fw-upload-page", &upload_page.text());

    stage(t("Uploading the firmware; the board checks it (nothing is written yet)…"));
    let base = std::path::Path::new(file_name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("firmware.bin".into());
    let referer = format!("https://{}/cgi/url_redirect.cgi?url_name=main_fw_upload", web.host());
    let reply = web.upload_files_with(
        "/cgi/oem_firmware_upload.cgi",
        &[],
        &[("fw_image", &base, image)],
        &[("Referer", referer)],
        Some(Duration::from_secs(600)),
        true,
    )?;
    let answer = reply.text();
    let saved = save_page(web, "fw-check", &answer);
    if reply.status != 200 || !answer.contains("main_fwupdate") {
        let text = visible_text(&answer);
        set(&|s| s.report = Some((text.clone(), saved.clone())));
        return Err(crate::tr!("The board did not accept the file (HTTP {status}; its answer is below). Nothing was written.", status = reply.status));
    }

    // The versions, as the board's own check page reads them.
    let x = web.read("UPLOAD_FW_VERSION.XML", "(0,0)")?;
    let fw = |a: &str| {
        let v = x.first("FW_VERSION").map(|e| e.get(a).trim().to_string()).unwrap_or_default();
        if v.len() > 2 { format!("{}.{}", &v[..2], &v[2..]) } else { v }
    };
    let (old, new) = (fw("OLD"), fw("NEW"));
    crate::store::log(&format!("{} firmware check: board has {old}, file is {new}", web.host()));
    set(&|s| {
        s.versions = Some((old.clone(), new.clone()));
        s.awaiting = true;
        s.stage = t("The board checked the file. Start the update, or cancel (nothing has been written).").into();
    });

    // Wait for the choice (15 minutes, then cancel).
    let mut start = false;
    for _ in 0..(15 * 60 * 4) {
        match state.lock().ok().and_then(|s| s.choice) {
            Some(c) => {
                start = c;
                break;
            }
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    set(&|s| s.awaiting = false);
    if !start {
        set(&|s| s.choice = Some(false));
        return Ok(());
    }

    // Start, exactly as the board's Start Upgrade button.
    let keep_sdr = state.lock().map(|s| s.keep_sdr).unwrap_or(true);
    let fields = format!("op=main_fwupdate&preserve_config={}&preserve_sdr={}", u8::from(preserve), u8::from(keep_sdr));
    crate::store::log(&format!("{} firmware update: start sent ({fields})", web.host()));
    set(&|s| {
        s.writing = true;
        s.percent = Some(0);
    });
    stage(t("Writing the firmware — do not power off the server or reset the BMC…"));
    let _ = web.request_raw("POST", "/cgi/op.cgi", Some(("application/x-www-form-urlencoded", fields.as_bytes())), &[], Some(Duration::from_secs(30)));
    std::thread::sleep(Duration::from_secs(1));
    if let Ok(r) = web.request_raw("GET", &page("main_fw_upgrade"), None, &[], Some(Duration::from_secs(15))) {
        save_page(web, "fw-upgrade-page", &r.text());
    }

    // Progress: read only. The board restarts by itself when it is done.
    let started = std::time::Instant::now();
    let mut gone = 0;
    let mut logged = false;
    loop {
        if started.elapsed() > Duration::from_secs(20 * 60) {
            stage(t("No answer from the BMC for a long time. Do not cut the power; wait, then check whether it comes back."));
            return Ok(());
        }
        match web.request_raw("GET", "/cgi/upgrade_process.cgi", None, &[], Some(Duration::from_secs(10))) {
            Ok(r) => {
                gone = 0;
                let t = r.text();
                if !logged {
                    save_page(web, "fw-progress", &t);
                    logged = true;
                }
                if let Some(p) = parse_percent(&t).or_else(|| parse_percent(&format!(" {t}"))) {
                    set(&|s| s.percent = Some(p.min(100)));
                }
            }
            Err(_) => {
                gone += 1;
                if gone >= 3 {
                    break; // the BMC is restarting with the new firmware
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    set(&|s| s.percent = Some(100));
    stage(t("The BMC is restarting with the new firmware…"));
    for _ in 0..120 {
        std::thread::sleep(Duration::from_secs(5));
        if answers(web.host()) {
            stage(t("Done. The BMC restarted; sign in again to see the new version."));
            return Ok(());
        }
    }
    stage(t("Written. The BMC has not answered yet; give it a few more minutes before anything else."));
    Ok(())
}

/// Leaves update mode the way the board's own cancel page does: a BMC
/// reset through the web interface, then waits for the restart.
fn cancel(web: &Web, stage: &dyn Fn(&str)) {
    stage(t("Cancelling: the BMC leaves update mode and restarts (about a minute)…"));
    let _ = web.request_raw("POST", "/cgi/op.cgi", Some(("application/x-www-form-urlencoded", b"op=main_bmcreset")), &[], Some(Duration::from_secs(15)));
    crate::store::log(&format!("{} firmware update: BMC reset sent to leave update mode", web.host()));
    // Down first, then up again.
    let mut went_down = false;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_secs(3));
        let up = answers(web.host());
        if !up {
            went_down = true;
        } else if went_down {
            stage(t("Cancelled. The BMC restarted on its old firmware; nothing was written."));
            return;
        }
    }
    stage(if went_down {
        t("Cancelled; the BMC is still starting. Give it a minute.")
    } else {
        t("The BMC did not restart. Use Maintenance → BMC Reset to leave update mode.")
    });
}

/// Keeps a page the board sent during an update in the app's folder (with
/// the cookies the app held, names only), for checking afterwards.
fn save_page(web: &Web, what: &str, page: &str) -> String {
    let saved = crate::store::folder()
        .map(|d| d.join(format!("{what}-{}.html", chrono::Local::now().format("%Y%m%d-%H%M%S"))))
        .and_then(|p| std::fs::write(&p, page).ok().map(|_| p.display().to_string()))
        .unwrap_or_default();
    crate::store::log(&format!("{} {what}: {} bytes, cookies held: {}", web.host(), page.len(), web.cookie_names()));
    saved
}

/// The readable text of an HTML page (scripts and tags removed).
fn visible_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let lower = tail.get(..8).unwrap_or("").to_ascii_lowercase();
        let end_tag = if lower.starts_with("<script") { Some("</script>") } else if lower.starts_with("<style") { Some("</style>") } else { None };
        rest = match end_tag {
            Some(e) => tail.to_ascii_lowercase().find(e).map(|j| &tail[j + e.len()..]).unwrap_or(""),
            None => tail.find('>').map(|j| &tail[j + 1..]).unwrap_or(""),
        };
        out.push(' ');
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ").replace("&nbsp;", " ")
}

/// IPMIView's sequence (newer ATEN firmware). Not used on this board.
#[allow(dead_code)]
fn run(web: &Web, image: &[u8], file_name: &str, preserve: bool, set: &dyn Fn(&dyn Fn(&mut Flash))) -> Result<(), String> {
    let stage = |t: &str| {
        let t = t.to_string();
        set(&move |s: &mut Flash| s.stage = t.clone())
    };
    stage(t("Checking that no other update is running…"));
    crate::webpages::not_upgrading(web)?;

    // The CSRF token newer firmware wants on the upload (absent on old boards).
    stage(t("Signing in…"));
    let page = web.redirect("sys_info", None)?.text();
    let token = csrf_token(&page);

    stage(t("Entering update mode…"));
    let _ = web.redirect("main_fw_upload", None)?;
    set(&|s| s.in_update_mode = true);
    std::thread::sleep(Duration::from_secs(10));

    stage(t("Uploading the firmware (the board checks it before writing)…"));
    let referer = format!("https://{}", web.host());
    let mut headers = vec![("Referer", referer)];
    if !token.is_empty() {
        headers.push(("CSRF_TOKEN", token));
    }
    let base = std::path::Path::new(file_name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("firmware.bin".into());
    let reply = web.upload_files_ex(
        "/cgi/firmware_upload.cgi",
        &[("FileType", "3".into()), ("preserve_config", if preserve { "1" } else { "0" }.into())],
        &[("FS_Whatever", &base, image)],
        &headers,
        Some(Duration::from_secs(600)),
    )?;
    match reply.status {
        403 => return Err(t("The board refused the upload (security token). Nothing was written.").into()),
        500 => return Err(t("The board had an internal error with the upload. Nothing was written.").into()),
        _ => {}
    }
    let body = reply.text();
    for (needle, msg) in [
        ("Update package type mismatch!", t("The board says this is the wrong kind of firmware for it.")),
        ("Another user is updating!", t("Someone else is updating this board. Wait for the BMC to restart.")),
        ("This update package is not compatible", t("The board says this firmware is not compatible with it.")),
        ("Update package verification failed!", t("The board says the firmware file is damaged (verification failed).")),
        ("downgrade to this update package version!", t("The board does not allow going back to this older version.")),
    ] {
        if body.contains(needle) {
            return Err(crate::tr!("{msg} Nothing was written; reset the BMC to leave update mode.", msg = msg));
        }
    }

    // Progress: the board writes by itself from here.
    stage(t("Writing the firmware — do not turn off the server or the BMC…"));
    set(&|s| s.percent = Some(0));
    let mut pct: u8 = 0;
    let mut bad = 0;
    let mut failures = 0;
    while pct != 100 {
        let got = web
            .request_ex("GET", "/cgi/upgrade_process.cgi", None, &[], Some(Duration::from_secs(10)))
            .map(|r| r.text())
            .and_then(|t| parse_percent(&t).ok_or_else(|| crate::i18n::t("no progress in the answer").to_string()));
        match got {
            Ok(p) => {
                pct = p.min(100);
                failures = 0;
                set(&|s| s.percent = Some(pct));
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(e) => {
                if pct == 0 {
                    bad += 1;
                    if bad > 6 {
                        return Err(crate::tr!("The board does not report its progress ({e}). Wait a minute, then reset the BMC if it does not come back.", e = e));
                    }
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                // Once writing has started, a board that stops answering is restarting.
                failures += 1;
                if failures >= 3 {
                    stage(t("The BMC is restarting…"));
                    std::thread::sleep(Duration::from_secs((100 - pct as u64) * 3));
                    break;
                }
            }
        }
    }
    set(&|s| s.percent = Some(100));
    stage(t("Waiting for the BMC to restart…"));
    std::thread::sleep(Duration::from_secs(10));
    for _ in 0..40 {
        if answers(web.host()) {
            // Up again (it may still be finishing its start-up).
            stage(t("Done. The BMC restarted with the new firmware; connect again."));
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    stage(t("Written. The BMC has not answered yet; give it a few more minutes, then connect again."));
    Ok(())
}

/// IPMIView's rule: skip 12 characters after `CSRF_TOKEN` (`CSRF_TOKEN",`),
/// then take the next quoted text.
fn csrf_token(page: &str) -> String {
    let Some(i) = page.find("CSRF_TOKEN") else { return String::new() };
    let Some(rest) = page.get(i + 12..) else { return String::new() };
    let mut parts = rest.split('"');
    parts.next();
    parts.next().unwrap_or("").to_string()
}

fn parse_percent(t: &str) -> Option<u8> {
    let i = t.find("<percent")?;
    if i == 0 {
        return None;
    }
    let rest = &t[i..];
    let a = rest.find('>')? + 1;
    let b = rest.find("</percent>")?;
    rest.get(a..b)?.trim().parse().ok()
}

/// True when the BMC's web port accepts a connection again.
fn answers(host: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    (host, 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok())
        .unwrap_or(false)
}

/// Maintenance → Firmware Update.
pub fn page(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    heading(
        ui,
        t("Firmware Update"),
        t("Installs new BMC firmware with the board's own steps: the BMC goes into update mode, checks the file, writes it and restarts. The server itself keeps running."),
    );
    let demo = sys.demo;
    let generic = read(ui, sys, &mut sess.web, "GENERIC_INFO.XML", "GENERIC_INFO.XML", "(0,0)");
    let current = generic
        .as_ref()
        .and_then(|x| x.first("GENERIC").map(|g| (g.get("IPMIFW_VERSION").to_string(), g.get("IPMIFW_BLDTIME").to_string())))
        .unwrap_or_default();

    // A running (or finished) update takes over the page.
    if let Some(job) = sess.flash.clone() {
        let f = job.lock().map(|f| f.clone()).unwrap_or_default();
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        card(ui, t("Updating"), |ui| {
            ui.horizontal(|ui| {
                if !f.done {
                    ui.spinner();
                }
                ui.label(RichText::new(&f.stage).color(TEXT()));
            });
            if let Some(p) = f.percent {
                ui.add_space(10.0);
                ui.add(egui::ProgressBar::new(p as f32 / 100.0).show_percentage().desired_width(ui.available_width().min(520.0)));
            }
            if !f.done {
                ui.add_space(10.0);
                ui.label(RichText::new(t("Do not close this window, power off the server or reset the BMC while it writes. It takes about 5–10 minutes.")).color(AMBER()));
            }
            if let Some((now, new)) = &f.versions {
                ui.add_space(10.0);
                row(ui, t("Module"), t("IPMI firmware"));
                row(ui, t("On the board now"), now);
                row(ui, t("In the file"), new);
            }
            if f.awaiting {
                ui.add_space(10.0);
                ui.label(RichText::new(crate::tr!("Settings: {state}.",
                    state = if sess.flash_keep { t("kept (network, users, alerts)") } else { t("reset to factory defaults") }
                )).color(if sess.flash_keep { DIM() } else { AMBER() }));
                let mut sdr = f.keep_sdr;
                if ui.checkbox(&mut sdr, t("Keep the sensor records (SDR)")).changed() {
                    if let Ok(mut g) = job.lock() {
                        g.keep_sdr = sdr;
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if danger(ui, t("Start update…"), true) {
                        sess.web.ask(
                            t("Start the BMC update"),
                            t("Write the new firmware now? It takes about 5–10 minutes and the BMC restarts at the end. Do not power off the server or reset the BMC meanwhile. The server and Proxmox keep running."),
                            "flash-start",
                        );
                    }
                    if secondary(ui, t("Cancel"), true) {
                        if let Ok(mut g) = job.lock() {
                            g.choice = Some(false);
                        }
                    }
                });
                if sess.web.take_confirmed("flash-start") {
                    if let Ok(mut g) = job.lock() {
                        g.choice = Some(true);
                    }
                }
            }
            if let Some((text, saved)) = &f.report {
                ui.add_space(10.0);
                ui.label(RichText::new(t("What the board answered")).color(DIM()).size(11.5));
                egui::ScrollArea::vertical().max_height(160.0).id_salt("fwreport").show(ui, |ui| {
                    ui.label(RichText::new(if text.is_empty() { t("(an empty page)") } else { text.as_str() }).color(TEXT()).monospace().size(11.0));
                });
                if !saved.is_empty() {
                    ui.label(RichText::new(crate::tr!("Saved to {saved}", saved = saved)).color(DIM()).size(11.0));
                }
            }
            if let Some(e) = &f.error {
                ui.add_space(10.0);
                ui.label(RichText::new(e).color(RED()));
                if f.in_update_mode {
                    ui.add_space(6.0);
                    ui.label(RichText::new(t("The BMC may still be in update mode. Resetting it brings it back to normal with the old firmware.")).color(DIM()));
                }
            }
            if f.done {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if secondary(ui, t("Close"), true) {
                        sess.flash = None;
                        sess.flash_file = None;
                        sess.web.xml.remove("GENERIC_INFO.XML");
                    }
                    if f.error.is_some() && f.in_update_mode && !f.writing && danger(ui, t("Reset BMC"), crate::live::connected(sess) || sess.web.web.is_some()) {
                        reset_bmc(sys, sess);
                    }
                });
            }
        });
        return;
    }

    card(ui, t("Installed now"), |ui| {
        row(ui, t("Firmware"), &crate::webpages::fw_version(&current.0));
        row(ui, t("Built"), &current.1);
    });
    ui.add_space(12.0);
    let mut start = false;
    card(ui, t("New firmware"), |ui| {
        ui.label(t("Download the BMC firmware for this exact board from Supermicro, unzip it and choose the .bin file."));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if secondary(ui, t("Choose .bin file…"), !demo) {
                if let Some(path) = rfd::FileDialog::new().add_filter(t("BMC firmware"), &["bin"]).pick_file() {
                    let name = path.display().to_string();
                    match std::fs::read(&path) {
                        Ok(data) => match image_version(&data) {
                            Ok((v, kind)) => {
                                sess.flash_file = Some((name, data, v, kind));
                                sess.web.note = None;
                            }
                            Err(e) => {
                                sess.flash_file = None;
                                sess.web.note = Some((false, e));
                            }
                        },
                        Err(e) => sess.web.note = Some((false, crate::tr!("Could not read the file: {e}", e = e))),
                    }
                }
            }
            if let Some((name, data, ..)) = &sess.flash_file {
                let short = std::path::Path::new(name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.label(RichText::new(format!("{short} · {:.1} MB", data.len() as f64 / 1_048_576.0)).color(TEXT()));
            }
        });
        if let Some((_, _, v, kind)) = &sess.flash_file {
            ui.add_space(8.0);
            row(ui, t("Version in the file"), &crate::tr!("{v} ({kind} image)", v = v, kind = kind));
            if same_version(&current.0, v) {
                ui.horizontal(|ui| {
                    pill(ui, t("SAME VERSION"), AMBER());
                    ui.label(RichText::new(t("The board already runs this version.")).color(DIM()));
                });
            }
        }
        ui.add_space(8.0);
        ui.checkbox(&mut sess.flash_keep, t("Keep the BMC's settings (network, users, alerts)"));
        if !sess.flash_keep {
            ui.label(RichText::new(t("Unticked, the BMC starts with factory settings: its IP address and passwords may change and you may lose the connection.")).color(AMBER()).size(11.5));
        }
        ui.add_space(12.0);
        ui.label(
            RichText::new(t("Before you start: save a configuration backup (Configuration Backup), and make sure someone can reach the server if the BMC does not come back."))
                .color(DIM())
                .size(11.5),
        );
        ui.add_space(10.0);
        let ready = sess.flash_file.is_some() && sess.web.web.is_some() && !demo;
        ui.label(
            RichText::new(t("The board checks the file first and shows both versions. Nothing is written until you press Start; Cancel restarts the BMC on its old firmware."))
                .color(DIM())
                .size(11.5),
        );
        ui.add_space(8.0);
        if primary(ui, t("Upload firmware…"), ready) {
            let (_, _, v, _) = sess.flash_file.as_ref().unwrap();
            sess.web.ask(
                t("Upload BMC firmware"),
                &crate::tr!("Upload firmware {v} to {ip}? The BMC enters update mode (consoles and web sessions to it close) and checks the file. You then see both versions and choose Start or Cancel. The server keeps running.",
                    v = v,
                    ip = sys.ip
                ),
                "flash",
            );
        }
        if sess.web.take_confirmed("flash") {
            start = true;
        }
        crate::webpages::note(ui, &sess.web);
    });
    if start {
        if let (Some(web), Some((name, data, ..))) = (sess.web.web.clone(), sess.flash_file.clone()) {
            sess.flash = Some(start_flash(web, data, name, sess.flash_keep));
        }
    }
    ui.add_space(12.0);
    card(ui, t("BMC stuck in update mode?"), |ui| {
        ui.label(t("If an earlier update stopped halfway, the BMC stays in update mode until it restarts. A reset brings it back with the firmware it had."));
        ui.add_space(10.0);
        if secondary(ui, t("Reset BMC"), !demo && (crate::live::connected(sess) || sess.web.web.is_some())) {
            sess.web.ask(t("Reset BMC"), t("Restart the BMC now? It leaves update mode and is unreachable for about a minute. The server keeps running."), "flash-reset");
        }
        if sess.web.take_confirmed("flash-reset") {
            reset_bmc(sys, sess);
        }
        if sess.web.busy("bmcreset") {
            spinner_line(ui, t("Restarting the BMC…"));
        }
        crate::webpages::note(ui, &sess.web);
    });
}

/// Why changes to the board are refused right now: firmware is being written
/// (from Start until the BMC is back). None otherwise.
pub fn lock_reason(sess: &Session) -> Option<String> {
    let writing = |j: &Option<Arc<Mutex<Flash>>>| j.as_ref().and_then(|j| j.lock().ok().map(|f| f.writing && !f.done)).unwrap_or(false);
    if writing(&sess.bios_flash) {
        return Some(t("Not now: the BIOS is being written. Power, resets and settings are locked until the update has finished, so it cannot be interrupted by mistake.").to_string());
    }
    writing(&sess.flash).then(|| {
        t("Not now: the BMC firmware is being written. Power, resets and settings are locked until the update has finished, so it cannot be interrupted by mistake.").to_string()
    })
}

/// Restarts the BMC: through the web interface when signed in (what the
/// board's own cancel does, and it works in update mode), else over IPMI.
fn reset_bmc(sys: &mut System, sess: &mut Session) {
    if sess.web.web.is_some() {
        sess.web.action("bmcreset", &[], |web| {
            web.op("main_bmcreset", &[])?;
            Ok(t("The BMC is restarting. Wait about a minute, then sign in again.").into())
        });
        sess.status = t("Restarting the BMC…").into();
    } else {
        crate::live::start_action(sys, sess, t("Resetting the BMC"), t("Could not reset the BMC"), Box::new(crate::live::bmc_cold_reset));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_with(at: usize, header: &[u8]) -> Vec<u8> {
        let mut d = vec![0xFFu8; 16 << 20];
        d[at..at + header.len()].copy_from_slice(header);
        d
    }

    #[test]
    fn finds_x10_header() {
        let mut h = b"ATEN".to_vec();
        h.extend_from_slice(&[0, 0, 0, 0, 3, 0x25, 0, 0, 0, 0, 0, 0]);
        let d = image_with(12 << 20, &h);
        assert_eq!(image_version(&d).unwrap(), ("3.25".to_string(), "X10 (ASPEED)"));
    }

    #[test]
    fn finds_ast2400_header() {
        let mut h = b"ATENs_FW".to_vec();
        h.extend_from_slice(&[1, 0x73]);
        h.resize(32, 0);
        h[30] = 0x31;
        h[31] = 0x01;
        let d = image_with(14 << 20, &h);
        assert_eq!(image_version(&d).unwrap(), ("1.73".to_string(), "X11 (AST2400)"));
    }

    #[test]
    fn finds_ast2500_header() {
        let mut h = b"SMCIs_FW".to_vec();
        h.extend_from_slice(&[1, 0x74]);
        h.resize(32, 0);
        h[30] = b'A';
        h[31] = 0x01;
        let d = image_with(13 << 20, &h);
        assert_eq!(image_version(&d).unwrap(), ("1.74".to_string(), "X11 (AST2500)"));
    }

    #[test]
    fn refuses_other_files() {
        assert!(image_version(&vec![0u8; 16 << 20]).is_err());
        assert!(image_version(&[0u8; 1000]).is_err());
    }

    #[test]
    fn page_text() {
        let html = "<html><head><script>var a='<b>';</script><style>p{}</style></head><body><p>Upgradeable&nbsp;Modules</p><td>BMC</td> <td>3.25</td></body></html>";
        assert_eq!(visible_text(html), "Upgradeable Modules BMC 3.25");
    }

    #[test]
    fn progress_and_versions() {
        assert_eq!(parse_percent("<?xml?><IPMI><percent>42</percent></IPMI>"), Some(42));
        assert_eq!(parse_percent("<percent>5</percent>"), None);
        assert!(same_version("0325", "3.25"));
        assert!(same_version("0173", "01.73"));
        assert!(!same_version("0325", "3.26"));
        assert_eq!(csrf_token(r#"SmcCsrfInsert ("CSRF_TOKEN", "abc123");"#), "abc123");
        assert_eq!(csrf_token("nothing here"), "");
    }
}
