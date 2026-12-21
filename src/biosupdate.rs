//! Maintenance → BIOS Update, through the BMC's own BIOS upload (needs the
//! board's licence: SFT-OOB-LIC or SFT-DCMS-SINGLE, activated under
//! Maintenance → License).
//!
//! The steps are the board's own pages', read from a licensed X10 board
//! (firmware 1.82, 2026-12-21):
//!
//! 1. `BIOS_UPDATE_MISC.XML` (0,0): `MISC_INFO@RES` "0" means an update is
//!    already running;
//! 2. `main_bios_upload` (the page), whose `PageInit` says whether the
//!    licence is active;
//! 3. `BIOS_UPLOAD.XML` (0,0): the lock, `LOCK_FW_UPLOAD@RES` "1" = ours;
//! 4. `POST /cgi/bios_upload.cgi`, the image in `bios_rom` (17 MB at most).
//!    The board checks it; its errors are `LANG_BIOS_UPDATE_FAILn`;
//! 5. `main_bios_update`: when `MISC_INFO@RES` is not "0",
//!    `op.cgi op=main_biosupdate` starts writing (the board's page does this
//!    as soon as it opens; the app waits for Start instead);
//! 6. `POST /cgi/upgrade_process.cgi fwtype=1` until `<percent>` is 100;
//!    `<status>` 6, 7 or 14 is a failure;
//! 7. `BIOS_UPDATE_DONE.XML` (1,0) and `BIOS_UPDATE_MISC.XML` (1,0) close the
//!    update; the server then restarts (or powers on) to use the new BIOS.
//!
//! Cancelling before Start is the board's own cancel:
//! `op.cgi op=main_biosupdate&cancel_bu=y`, then `BIOS_UPDATE_DONE.XML` (1,0).

use crate::i18n::t;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText};

use crate::fwupdate::Flash;
use crate::model::System;
use crate::theme::*;
use crate::web::Web;
use crate::webpages::{card, danger, heading, note, pill, primary, row, secondary};
use crate::Session;

/// The largest image the board's page accepts.
const MAX_BIOS: usize = 17 * 1024 * 1024;

/// What can be told about a BIOS image before sending it: its AMI firmware ID
/// (after `$FID`, e.g. the board name and version), or why it is refused.
pub fn bios_image(data: &[u8]) -> Result<String, String> {
    if data.len() < 4 << 20 {
        return Err(t("This file is too small to be a BIOS image.").into());
    }
    if data.len() > MAX_BIOS {
        return Err(t("This file is larger than the 17 MB the board accepts.").into());
    }
    let Some(at) = data.windows(4).position(|w| w == b"$FID") else {
        return Err(t("No BIOS firmware ID ($FID) in this file: it is not an AMI BIOS image. Use the BIOS file from Supermicro's download for this board.").into());
    };
    // Printable text after the marker: board name and version.
    let tail = &data[at + 4..(at + 4 + 96).min(data.len())];
    let words: Vec<String> = tail
        .split(|b| !b.is_ascii_graphic() && *b != b' ')
        .map(|w| String::from_utf8_lossy(w).trim().to_string())
        .filter(|w| w.len() >= 3)
        .take(3)
        .collect();
    Ok(if words.is_empty() { t("AMI BIOS image").into() } else { words.join(" ") })
}

/// The board's words for a failed BIOS update (`LANG_BIOS_UPDATE_FAILn`).
fn fail_text(n: u32) -> Option<&'static str> {
    Some(match n {
        1 => t("BIOS upload failed."),
        2 => t("the file has no firmware volume header (it is not a BIOS image for this board)."),
        3 => t("the file has no firmware ID (FID) string."),
        4 => t("the BIOS is for a different board (board ID mismatch)."),
        5 => t("the board could not load its flash descriptor."),
        6 => t("abnormal BIOS region size in the flash."),
        7 => t("BIOS update failed."),
        8 => t("the BIOS image size does not match this board's flash."),
        14 => t("the BMC could not force the Management Engine (ME) into recovery mode."),
        15 => t("the BMC could not return the Management Engine (ME) to normal mode."),
        _ => return None,
    })
}

/// What the board answered to the upload: `Ok` when its answer leads on to
/// the update page and names no failure, else why not.
pub fn upload_answer(page: &str) -> Result<(), String> {
    if let Some(i) = page.find("LANG_BIOS_UPDATE_FAIL") {
        let digits: String = page[i + 21..].chars().take_while(|c| c.is_ascii_digit()).collect();
        let n = digits.parse().unwrap_or(0);
        return Err(match fail_text(n) {
            Some(why) => crate::tr!("The board refused the file: {why}", why = why),
            None => crate::tr!("The board refused the file (failure {n}).", n = n),
        });
    }
    if page.contains("main_bios_update") {
        return Ok(());
    }
    Err(t("The board's answer to the upload was not the update page, so the app stops here.").into())
}

/// The text of `<tag>…</tag>` in an answer.
fn tag_text(t: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let a = t.find(&open)? + open.len();
    let b = t[a..].find(&format!("</{tag}>"))? + a;
    Some(t[a..b].trim().to_string())
}

fn misc_res(web: &Web) -> Result<String, String> {
    let x = web.read("BIOS_UPDATE_MISC.XML", "(0,0)")?;
    Ok(x.first("MISC_INFO").map(|e| e.get("RES").to_string()).unwrap_or_default())
}

/// Closes the update on the board, as its page does at the end (and after a failure).
fn finish(web: &Web) {
    let _ = web.read("BIOS_UPDATE_DONE.XML", "(1,0)");
    let _ = web.read("BIOS_UPDATE_MISC.XML", "(1,0)");
}

/// The board's own cancel (before writing has started).
fn cancel(web: &Web) {
    let _ = web.op("main_biosupdate", &[("cancel_bu", "y".into())]);
    let _ = web.read("BIOS_UPDATE_DONE.XML", "(1,0)");
    crate::store::log(&format!("{} BIOS update: cancelled", web.host()));
}

/// Runs the update on a worker; the page reads the shared state.
pub fn start(web: Web, image: Vec<u8>, file_name: String) -> Arc<Mutex<Flash>> {
    let state = Arc::new(Mutex::new(Flash { stage: t("Starting…").into(), ..Default::default() }));
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bios-flash".into()).spawn(move || {
        let set = |f: &dyn Fn(&mut Flash)| {
            if let Ok(mut s) = st.lock() {
                f(&mut s);
            }
        };
        crate::store::log(&format!("{} BIOS update: started with {file_name} ({} bytes)", web.host(), image.len()));
        let result = run(&web, &image, &file_name, &st, &set);
        match &result {
            Ok(()) => crate::store::log(&format!("{} BIOS update: finished", web.host())),
            Err(e) => crate::store::log(&format!("{} BIOS update: stopped: {e}", web.host())),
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

fn run(web: &Web, image: &[u8], file_name: &str, state: &Arc<Mutex<Flash>>, set: &dyn Fn(&dyn Fn(&mut Flash))) -> Result<(), String> {
    let stage = |t: &str| {
        let t = t.to_string();
        set(&move |s: &mut Flash| s.stage = t.clone())
    };
    if image.len() > MAX_BIOS {
        return Err(t("The board accepts at most 17 MB.").into());
    }
    stage(t("Checking that no other update is running…"));
    crate::websettings::not_upgrading(web)?;
    if misc_res(web)? == "0" {
        return Err(t("The board says a BIOS update is already running.").into());
    }

    stage(t("Opening the board's BIOS update page…"));
    let upload_page = web.redirect("main_bios_upload", None)?.text();
    match crate::webpages::license_active(&upload_page) {
        Some(true) => {}
        Some(false) => return Err(t("The board says its licence is not active (Maintenance → License).").into()),
        None => return Err(t("The board's BIOS update page is not the one the app knows, so it stops here. Nothing was sent.").into()),
    }

    stage(t("Locking the board for the update…"));
    let lock = web.read("BIOS_UPLOAD.XML", "(0,0)")?;
    if lock.first("LOCK_FW_UPLOAD").map(|e| e.get("RES").to_string()).as_deref() != Some("1") {
        return Err(t("Another user is updating this board (the update lock is taken).").into());
    }
    set(&|s| s.in_update_mode = true);

    stage(t("Uploading the BIOS; the board checks it (nothing is written yet)…"));
    let base = std::path::Path::new(file_name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("bios.rom".into());
    let referer = format!("https://{}/cgi/url_redirect.cgi?url_name=main_bios_upload", web.host());
    let reply = web.upload_files_with("/cgi/bios_upload.cgi", &[], &[("bios_rom", &base, image)], &[("Referer", referer)], Some(Duration::from_secs(600)), true);
    let checked = match reply {
        Ok(r) => {
            let text = r.text();
            crate::store::log(&format!("{} BIOS upload answer: HTTP {}, {} bytes", web.host(), r.status, text.len()));
            let saved = crate::store::folder()
                .map(|d| d.join(format!("bios-check-{}.html", chrono::Local::now().format("%Y%m%d-%H%M%S"))))
                .and_then(|p| std::fs::write(&p, &text).ok().map(|_| p.display().to_string()))
                .unwrap_or_default();
            let res = if r.status != 200 { Err(crate::tr!("The board answered the upload with HTTP {status}.", status = r.status)) } else { upload_answer(&text) };
            if res.is_err() {
                let shown: String = text.chars().take(4000).collect();
                set(&|s| s.report = Some((shown.clone(), saved.clone())));
            }
            res
        }
        Err(e) => Err(crate::tr!("The upload failed: {e}", e = e)),
    };
    if let Err(e) = checked {
        stage(t("Cancelling the update on the board…"));
        cancel(web);
        return Err(crate::tr!("{e} Nothing was written; the update was cancelled.", e = e));
    }

    set(&|s| {
        s.awaiting = true;
        s.stage = t("The board accepted the file. Start writing, or cancel (nothing has been written).").into();
    });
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
        stage(t("Cancelling the update on the board…"));
        cancel(web);
        stage(t("Cancelled. Nothing was written."));
        return Ok(());
    }

    // Start, as the board's update page does when it opens.
    let _ = web.redirect("main_bios_update", None);
    if misc_res(web)? != "0" {
        crate::store::log(&format!("{} BIOS update: start sent", web.host()));
        web.op("main_biosupdate", &[])?;
    }
    set(&|s| {
        s.writing = true;
        s.percent = Some(0);
    });
    stage(t("Writing the BIOS — do not power off the server or reset the BMC…"));

    let started = std::time::Instant::now();
    let mut misses = 0;
    loop {
        if started.elapsed() > Duration::from_secs(30 * 60) {
            stage(t("The board has not reported the end after 30 minutes. Do not cut the power; check the board's own BIOS update page."));
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
        let t = match web.post_form("/cgi/upgrade_process.cgi", "fwtype=1") {
            Ok(r) => r.text(),
            Err(_) => {
                misses += 1;
                if misses > 60 {
                    return Err(t("The BMC stopped answering while writing. Do not cut the power; wait and check the board's own BIOS update page.").into());
                }
                continue;
            }
        };
        misses = 0;
        let pct = tag_text(&t, "percent").and_then(|p| p.parse::<u8>().ok());
        let status = tag_text(&t, "status").and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
        if matches!(status, 6 | 7 | 14) {
            finish(web);
            let why = fail_text(status).unwrap_or(crate::i18n::t("BIOS update failed."));
            return Err(crate::tr!("The board stopped the update: {why} Do not restart the server until the BIOS is checked; try the update again first.", why = why));
        }
        if let Some(p) = pct {
            set(&|s| s.percent = Some(p.min(100)));
            if p >= 100 {
                break;
            }
        }
    }
    finish(web);
    stage(t("BIOS written. The server uses it from its next start."));
    Ok(())
}

pub fn page(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    heading(
        ui,
        t("BIOS Update"),
        t("Writes a new BIOS through the BMC, without starting an operating system on the server. The board only allows this once its licence is active."),
    );
    let demo = sys.demo;

    // A running (or finished) update takes over the page.
    if let Some(job) = sess.bios_flash.clone() {
        job_card(ui, sess, &job);
        return;
    }

    crate::webpages::read_license_status(&mut sess.web, demo);
    let active = sess.web.xml.get("lic-status").and_then(|x| x.first("LICENSE")).map(|e| e.get("ACTIVE").to_string());
    card(ui, t("1 · Licence"), |ui| {
        ui.horizontal(|ui| {
            match active.as_deref() {
                Some("1") => pill(ui, t("Activated"), GREEN()),
                Some("0") => pill(ui, t("Not activated"), DIM()),
                Some(_) => {
                    ui.label(RichText::new(t("The board does not say.")).color(AMBER()));
                }
                None => {
                    ui.spinner();
                }
            }
        });
        if active.as_deref() != Some("1") {
            ui.add_space(8.0);
            ui.label(t("Your board needs a Supermicro licence key for BIOS updates through the BMC (SFT-OOB-LIC, or SFT-DCMS-SINGLE). Buy it for this board's BMC MAC address, then enter it under Maintenance → License."));
            ui.add_space(8.0);
            if secondary(ui, t("Open License"), true) {
                sess.web.tab.insert("maintenance", 6);
            }
        }
    });
    ui.add_space(12.0);
    card(ui, t("2 · BIOS file"), |ui| {
        ui.label(t("Download the BIOS for this exact board from Supermicro and unzip it. The image is the large file (often named like the board, e.g. X10DRi9.B22, or ending in .rom/.bin)."));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if secondary(ui, t("Choose BIOS file…"), !demo) {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    match std::fs::read(&path) {
                        Ok(data) => match bios_image(&data) {
                            Ok(id) => {
                                sess.web.form.insert("bios.id".into(), id);
                                sess.web.form.insert("bios.path".into(), path.display().to_string());
                                sess.web.bytes.insert("bios.image".into(), data);
                                sess.web.note = None;
                            }
                            Err(e) => {
                                sess.web.bytes.remove("bios.image");
                                sess.web.note = Some((false, e));
                            }
                        },
                        Err(e) => sess.web.note = Some((false, crate::tr!("Could not read the file: {e}", e = e))),
                    }
                }
            }
            if let (Some(p), Some(b)) = (sess.web.form.get("bios.path"), sess.web.bytes.get("bios.image")) {
                let short = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.label(RichText::new(format!("{short} · {:.1} MB", b.len() as f64 / 1_048_576.0)).color(TEXT()));
            }
        });
        if let Some(id) = sess.web.form.get("bios.id").cloned() {
            ui.add_space(6.0);
            row(ui, t("BIOS in the file"), &id);
            row(ui, t("BIOS on the board"), &sys.bmc.bios);
        }
        note(ui, &sess.web);
    });
    ui.add_space(12.0);
    card(ui, t("3 · Write the BIOS"), |ui| {
        ui.label(t("The board checks the file first; nothing is written until you press Start. Writing takes about 5–10 minutes. The server keeps running meanwhile and must restart afterwards to use the new BIOS, so plan for that."));
        ui.add_space(6.0);
        ui.label(RichText::new(t("BIOS settings may go back to their defaults with a new BIOS. Note any you changed (boot order, RAID mode, virtualisation).")).color(AMBER()));
        ui.add_space(10.0);
        let ready = !demo && active.as_deref() == Some("1") && sess.web.bytes.contains_key("bios.image") && sess.web.web.is_some();
        if primary(ui, t("Send and check…"), ready) {
            if let (Some(web), Some(image)) = (sess.web.web.clone(), sess.web.bytes.get("bios.image").cloned()) {
                let name = sess.web.form.get("bios.path").cloned().unwrap_or_default();
                sess.web.note = None;
                sess.bios_flash = Some(start(web, image, name));
            }
        }
        if !ready && !demo {
            let why = if active.as_deref() != Some("1") {
                t("Needs the licence (step 1).")
            } else if !sess.web.bytes.contains_key("bios.image") {
                t("Choose the BIOS file first (step 2).")
            } else {
                t("Sign in to the board first.")
            };
            ui.label(RichText::new(why).color(DIM()).size(11.5));
        }
    });
}

/// The update in progress: stage, Start / Cancel, progress, the end.
fn job_card(ui: &mut egui::Ui, sess: &mut Session, job: &Arc<Mutex<Flash>>) {
    let f = job.lock().map(|f| f.clone()).unwrap_or_default();
    ui.ctx().request_repaint_after(Duration::from_millis(500));
    card(ui, t("Updating the BIOS"), |ui| {
        ui.horizontal(|ui| {
            if !f.done && !f.awaiting {
                ui.spinner();
            }
            ui.label(RichText::new(&f.stage).color(TEXT()));
        });
        if let Some(p) = f.percent {
            ui.add_space(10.0);
            ui.add(egui::ProgressBar::new(p as f32 / 100.0).show_percentage().desired_width(ui.available_width().min(520.0)));
        }
        if f.writing && !f.done {
            ui.add_space(10.0);
            ui.label(RichText::new(t("Do not close this window, power off the server or reset the BMC while it writes. A BIOS written halfway leaves the server unable to start.")).color(AMBER()));
        }
        if f.awaiting {
            if let Some(id) = sess.web.form.get("bios.id") {
                ui.add_space(8.0);
                row(ui, t("BIOS in the file"), id);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if danger(ui, t("Start writing…"), true) {
                    sess.web.ask(
                        t("Write the BIOS"),
                        t("Write the new BIOS now? It takes about 5–10 minutes. Do not power off the server or reset the BMC meanwhile. The server keeps running and uses the new BIOS from its next start."),
                        "flash-start-bios",
                    );
                }
                if secondary(ui, t("Cancel"), true) {
                    if let Ok(mut g) = job.lock() {
                        g.choice = Some(false);
                    }
                }
            });
            if sess.web.take_confirmed("flash-start-bios") {
                if let Ok(mut g) = job.lock() {
                    g.choice = Some(true);
                }
            }
        }
        if let Some((text, saved)) = &f.report {
            ui.add_space(10.0);
            ui.label(RichText::new(t("What the board answered")).color(DIM()).size(11.5));
            egui::ScrollArea::vertical().max_height(160.0).id_salt("biosreport").show(ui, |ui| {
                ui.label(RichText::new(if text.is_empty() { t("(an empty page)") } else { text.as_str() }).color(TEXT()).monospace().size(11.0));
            });
            if !saved.is_empty() {
                ui.label(RichText::new(crate::tr!("Saved to {saved}", saved = saved)).color(DIM()).size(11.0));
            }
        }
        if let Some(e) = &f.error {
            ui.add_space(10.0);
            ui.label(RichText::new(e).color(RED()));
        }
        if f.done {
            let written = f.writing && f.error.is_none();
            ui.add_space(12.0);
            if written {
                ui.label(t("Restart the server now to start using the new BIOS, or later at a time that suits you."));
                ui.add_space(8.0);
            }
            let w = &mut sess.web;
            let mut close = false;
            ui.horizontal(|ui| {
                if written {
                    if danger(ui, t("Restart the server"), !w.busy("bios-power")) {
                        w.ask(t("Restart the server"), t("Restart the server now? Anything running on it stops at once (like pressing the reset button)."), "bios-reset");
                    }
                    if secondary(ui, t("Power on"), !w.busy("bios-power")) {
                        w.action("bios-power", &[], |web| {
                            web.read("SET_POWER_INFO.XML", "(1,1)")?;
                            Ok(t("Powering on the server.").into())
                        });
                    }
                }
                if secondary(ui, if written { t("Later") } else { t("Close") }, true) {
                    close = true;
                }
            });
            if w.take_confirmed("bios-reset") {
                w.action("bios-power", &[], |web| {
                    web.read("SET_POWER_INFO.XML", "(1,3)")?;
                    Ok(t("The server is restarting with the new BIOS.").into())
                });
            }
            note(ui, w);
            if close {
                sess.bios_flash = None;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_answers() {
        assert!(upload_answer("<script>location.href='../cgi/url_redirect.cgi?url_name=main_bios_update';</script>").is_ok());
        let e = upload_answer("<script>alert(lang.LANG_BIOS_UPDATE_FAIL4);</script>").unwrap_err();
        assert!(e.contains("different board"), "{e}");
        assert!(upload_answer("<html>something else</html>").is_err());
        // A failure wins over a link to the update page.
        assert!(upload_answer("LANG_BIOS_UPDATE_FAIL8 main_bios_update").is_err());
    }

    #[test]
    fn progress_tags() {
        let t = "<?xml version=\"1.0\"?><IPMI><percent> 42 </percent><status>0</status></IPMI>";
        assert_eq!(tag_text(t, "percent").as_deref(), Some("42"));
        assert_eq!(tag_text(t, "status").as_deref(), Some("0"));
        assert_eq!(tag_text(t, "other"), None);
    }

    #[test]
    fn bios_images() {
        let mut d = vec![0xFFu8; 16 << 20];
        let at = 8 << 20;
        d[at..at + 4].copy_from_slice(b"$FID");
        d[at + 4] = 4;
        d[at + 6..at + 6 + 9].copy_from_slice(b"X10DRi9 B");
        assert!(bios_image(&d).unwrap().contains("X10DRi9"));
        assert!(bios_image(&vec![0u8; 16 << 20]).is_err());
        assert!(bios_image(&vec![0u8; 20 << 20]).is_err());
    }
}

/// Against a running `bmc-sim` (board 1): licence, then the whole BIOS update.
/// `cargo test bios_against_sim -- --ignored`
#[cfg(test)]
mod sim_run {
    use super::*;

    #[test]
    #[ignore]
    fn bios_against_sim() {
        let web = Web::new("127.0.0.1:6231", "ADMIN", "ADMIN").unwrap();
        web.login().unwrap();
        let lic = |web: &Web| crate::webpages::license_active(&web.redirect("misc_license", None).unwrap().text());
        // A wrong key is refused; the simulator's key (all zeros) is accepted.
        let x = web.ipmi_raw("op=BIOS_LINCENSE_ACTIVATE.XML&r=(0,0)&bioskey0=1111&bioskey1=0&bioskey2=0&bioskey3=0&bioskey4=0&bioskey5=0").unwrap();
        assert_eq!(x.first("BIOS_LINCENSE").unwrap().get("CHECK"), "0");
        let before = lic(&web);
        let x = web.ipmi_raw("op=BIOS_LINCENSE_ACTIVATE.XML&r=(0,0)&bioskey0=0000&bioskey1=0000&bioskey2=0000&bioskey3=0000&bioskey4=0000&bioskey5=0000").unwrap();
        assert_eq!(x.first("BIOS_LINCENSE").unwrap().get("CHECK"), "1");
        assert_eq!(lic(&web), Some(true));
        eprintln!("licence before {before:?}, after Some(true)");

        // A file that is not a BIOS: refused and cancelled.
        let job = start(web.clone(), vec![0u8; 8 << 20], "junk.bin".into());
        while !job.lock().unwrap().done {
            std::thread::sleep(Duration::from_millis(200));
        }
        let f = job.lock().unwrap().clone();
        eprintln!("junk: {:?} / {}", f.error, f.stage);
        assert!(f.error.is_some() && !f.writing);

        // A BIOS image: checked, Start, progress to 100, closed.
        let mut img = vec![0xFFu8; 8 << 20];
        img[0x1000..0x1004].copy_from_slice(b"$FID");
        let job = start(web.clone(), img, "X11SSL.rom".into());
        loop {
            let f = job.lock().unwrap().clone();
            if f.awaiting {
                eprintln!("awaiting: {}", f.stage);
                job.lock().unwrap().choice = Some(true);
            }
            if f.done {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let f = job.lock().unwrap().clone();
        eprintln!("bios: {:?} / {} / {:?}", f.error, f.stage, f.percent);
        assert!(f.error.is_none() && f.writing && f.percent == Some(100));
    }
}
