//! BMC Setting: the board's own configuration pages, each a section in a
//! side list. The first three (Network, SNMP traps, SMC RAKP) go over IPMI
//! (`pages2::bmc_setting_ipmi`); the rest use the board's web interface the
//! way its pages do (`/cgi/ipmi.cgi` reads, `/cgi/op.cgi` changes).
//!
//! Every form is filled from the board's answer once. After a save the
//! answer is dropped, so the form empties, reads again and shows what the
//! board now holds.

use eframe::egui::{self, RichText};

use crate::model::System;
use crate::theme::*;
use crate::web::{hex_num, parse_num, WebState, Xml};
use crate::webpages::{card, heading, nav_page, note, pill, primary, read, read_quiet, row, secondary, spinner_line};
use crate::Session;

const LABEL_W: f32 = 190.0;
const INPUT_W: f32 = 250.0;

// ---------------------------------------------------------------- page

const SECTIONS: [(&str, &str); 17] = [
    ("Network", "Addresses, VLAN, DNS (IPMI)"),
    ("SNMP Traps", "Community, receivers (IPMI)"),
    ("SMC RAKP", "Supermicro sign-in mode"),
    ("Date & Time", "Clock, time zone, NTP"),
    ("Alerts", "Who hears about events"),
    ("SMTP", "Mail server for alerts"),
    ("Syslog", "Send logs to a server"),
    ("SNMP Agent", "v2c communities, v3 user"),
    ("LDAP", "Sign in with LDAP"),
    ("Active Directory", "Sign in with AD, role groups"),
    ("RADIUS", "Sign in with RADIUS"),
    ("Mouse Mode", "Remote console mouse"),
    ("Dynamic DNS", "Register the BMC's name"),
    ("SSL Certificate", "The web page's certificate"),
    ("Ports", "Services and their ports"),
    ("IP Access Control", "Allow or block addresses"),
    ("Web Session", "Sign-out after idle time"),
];

pub fn bmc_setting(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    crate::webpages::confirm_window(ui.ctx(), &mut sess.web);
    let mut state = (sys, sess);
    nav_page(ui, &mut state, |s| &mut s.1.web, "bmc", &SECTIONS, |ui, (sys, sess), sel| {
        if sel < 3 {
            sess.bmc_tab = sel;
            crate::pages2::bmc_setting_ipmi(ui, sys, sess);
            return;
        }
        let sys: &System = sys;
        let w = &mut sess.web;
        if sys.demo {
            ui.label(RichText::new("Sample system: the values are examples and Save needs a real board.").color(DIM()).size(11.5));
            ui.add_space(6.0);
        }
        match sel {
            3 => date_time(ui, sys, w),
            4 => alerts(ui, sys, w),
            5 => smtp(ui, sys, w),
            6 => syslog(ui, sys, w),
            7 => snmp(ui, sys, w),
            8 => ldap(ui, sys, w),
            9 => active_directory(ui, sys, w),
            10 => radius(ui, sys, w),
            11 => mouse(ui, sys, w),
            12 => ddns(ui, sys, w),
            13 => ssl(ui, sys, w),
            14 => ports(ui, sys, w),
            15 => ip_access(ui, sys, w),
            _ => web_session(ui, sys, w),
        }
    });
}

// ---------------------------------------------------------------- form pieces

/// Reads `op` (kept under its own name). While it is missing the form
/// fields under `prefix` are forgotten, so they refill from the new answer.
fn rd(ui: &mut egui::Ui, sys: &System, w: &mut WebState, op: &'static str, prefix: &str) -> Option<Xml> {
    let x = read(ui, sys, w, op, op, "(0,0)");
    if x.is_none() {
        w.reset_form(prefix);
    }
    x
}

fn label_cell(ui: &mut egui::Ui, text: &str) {
    ui.add_sized([LABEL_W, 24.0], egui::Label::new(RichText::new(text).color(DIM())).halign(egui::Align::LEFT));
}

fn edit(ui: &mut egui::Ui, w: &mut WebState, key: &str, label: &str, init: impl FnOnce() -> String, password: bool, enabled: bool) {
    ui.horizontal(|ui| {
        label_cell(ui, label);
        let v = w.field(key, init);
        ui.add_enabled(enabled, egui::TextEdit::singleline(v).password(password).desired_width(INPUT_W));
    });
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 8.0);
        ui.label(RichText::new(text).color(DIM()).size(11.0));
    });
}

fn check(ui: &mut egui::Ui, w: &mut WebState, key: &str, label: &str, init: bool, enabled: bool) -> bool {
    let v = w.field(key, || flag(init));
    let mut b = v == "1";
    let r = ui.add_enabled(enabled, egui::Checkbox::new(&mut b, label));
    *v = flag(b);
    r.changed()
}

fn check_row(ui: &mut egui::Ui, w: &mut WebState, key: &str, label: &str, init: bool, enabled: bool) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W + 8.0);
        check(ui, w, key, label, init, enabled)
    })
    .inner
}

fn combo(ui: &mut egui::Ui, w: &mut WebState, key: &str, label: &str, options: &[(&str, &str)], init: String, enabled: bool) {
    ui.horizontal(|ui| {
        label_cell(ui, label);
        let current = w.field(key, || init).clone();
        let shown = options.iter().find(|o| o.0 == current).map(|o| o.1.to_string()).unwrap_or(current);
        ui.add_enabled_ui(enabled, |ui| {
            egui::ComboBox::from_id_salt(key.to_string())
                .width(INPUT_W)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    menu_style(ui);
                    let v = w.field(key, String::new);
                    for (val, lab) in options {
                        ui.selectable_value(v, val.to_string(), *lab);
                    }
                });
        });
    });
}

fn flag(b: bool) -> String {
    if b { "1" } else { "0" }.to_string()
}

/// A field's text, trimmed.
fn val(w: &WebState, key: &str) -> String {
    w.form.get(key).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn on(w: &WebState, key: &str) -> bool {
    w.form.get(key).map(|v| v == "1").unwrap_or(false)
}

fn fail(w: &mut WebState, text: &str) {
    w.note = Some((false, text.to_string()));
}

fn save_button(ui: &mut egui::Ui, w: &WebState, key: &str, demo: bool) -> bool {
    ui.add_space(14.0);
    let clicked = ui
        .horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            primary(ui, "Save", !demo && !w.busy(key))
        })
        .inner;
    if w.busy(key) {
        spinner_line(ui, "Saving…");
    }
    clicked
}

// Field checks shared with the command-line tool.
pub(crate) use crate::websettings::{is_email, is_ipv4, plain, port_of};

// ---------------------------------------------------------------- Date & Time

const TIME_ZONES: [(&str, &str); 39] = [
    ("-43200", "UTC−12:00"), ("-39600", "UTC−11:00"), ("-36000", "UTC−10:00"), ("-34200", "UTC−09:30"),
    ("-32400", "UTC−09:00"), ("-28800", "UTC−08:00"), ("-25200", "UTC−07:00"), ("-21600", "UTC−06:00"),
    ("-18000", "UTC−05:00"), ("-16200", "UTC−04:30"), ("-14400", "UTC−04:00"), ("-12600", "UTC−03:30"),
    ("-10800", "UTC−03:00"), ("-9000", "UTC−02:30"), ("-7200", "UTC−02:00"), ("-3600", "UTC−01:00"),
    ("0", "UTC+00:00"), ("3600", "UTC+01:00"), ("7200", "UTC+02:00 (Athens)"), ("10800", "UTC+03:00"),
    ("12600", "UTC+03:30"), ("14400", "UTC+04:00"), ("16200", "UTC+04:30"), ("18000", "UTC+05:00"),
    ("19800", "UTC+05:30"), ("20700", "UTC+05:45"), ("21600", "UTC+06:00"), ("23400", "UTC+06:30"),
    ("25200", "UTC+07:00"), ("28800", "UTC+08:00"), ("32400", "UTC+09:00"), ("34200", "UTC+09:30"),
    ("36000", "UTC+10:00"), ("37800", "UTC+10:30"), ("39600", "UTC+11:00"), ("41400", "UTC+11:30"),
    ("43200", "UTC+12:00"), ("46800", "UTC+13:00"), ("50400", "UTC+14:00"),
];

fn date_time(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Date & Time", "The BMC's clock: set it by hand or keep it in step with NTP servers. Event log times come from this clock.");
    let Some(x) = rd(ui, sys, w, "GET_DATE_TIME.XML", "dt.") else { return };
    let Some(i) = x.first("INFO").cloned() else {
        ui.label(RichText::new("The board sent no date and time.").color(RED()));
        return;
    };
    let demo = sys.demo;
    card(ui, "Board clock", |ui| {
        row(
            ui,
            "Board time now",
            &format!("{}-{:0>2}-{:0>2} {:0>2}:{:0>2}:{:0>2}", i.get("YEAR"), i.get("MONTH"), i.get("DAY"), i.get("HOUR"), i.get("MIN"), i.get("SEC")),
        );
        ui.add_space(6.0);
        combo(ui, w, "dt.tz", "Time zone", &TIME_ZONES, i.get("TIME_ZONE").to_string(), true);
        check_row(ui, w, "dt.dst", "Daylight saving time", i.get("DST_EN") != "0" && !i.get("DST_EN").is_empty(), true);
        ui.add_space(6.0);
        check_row(ui, w, "dt.ntp", "Keep in step with NTP servers", i.get("NTP") == "1", true);
        let ntp = on(w, "dt.ntp");
        edit(ui, w, "dt.ntp1", "Primary NTP server", || i.get("NTP_SERVER_PRI").to_string(), false, ntp);
        edit(ui, w, "dt.ntp2", "Secondary NTP server", || i.get("NTP_SERVER_2ND").to_string(), false, ntp);
        if i.has("NTP_SERVER_3RD") {
            edit(ui, w, "dt.ntp3", "Third NTP server", || i.get("NTP_SERVER_3RD").to_string(), false, ntp);
        } else {
            hint(ui, "This firmware has room for two NTP servers.");
        }
        if !ntp {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                label_cell(ui, "Date (year-month-day)");
                for (k, a, width) in [("dt.y", "YEAR", 48.0), ("dt.mo", "MONTH", 28.0), ("dt.d", "DAY", 28.0)] {
                    let v = w.field(k, || i.get(a).trim().trim_start_matches('0').to_string());
                    ui.add(egui::TextEdit::singleline(v).desired_width(width));
                }
            });
            ui.horizontal(|ui| {
                label_cell(ui, "Time (hours:min:sec)");
                for (k, a) in [("dt.h", "HOUR"), ("dt.mi", "MIN"), ("dt.s", "SEC")] {
                    let v = w.field(k, || i.get(a).to_string());
                    ui.add(egui::TextEdit::singleline(v).desired_width(28.0));
                }
                if ui.button("Use this computer's time").clicked() {
                    let tz: i64 = val(w, "dt.tz").parse().unwrap_or(0) + if on(w, "dt.dst") { 3600 } else { 0 };
                    let t = chrono::Utc::now() + chrono::Duration::seconds(tz);
                    use chrono::{Datelike, Timelike};
                    for (k, v) in [("dt.y", t.year() as u32), ("dt.mo", t.month()), ("dt.d", t.day()), ("dt.h", t.hour()), ("dt.mi", t.minute()), ("dt.s", t.second())] {
                        w.form.insert(k.into(), if k == "dt.y" { v.to_string() } else { format!("{v:02}") });
                    }
                }
            });
        }
        if save_button(ui, w, "dt-save", demo) {
            save_date_time(w);
        }
        note(ui, w);
    });
}

fn save_date_time(w: &mut WebState) {
    let ntp = on(w, "dt.ntp");
    let (n1, n2, n3) = (val(w, "dt.ntp1"), val(w, "dt.ntp2"), val(w, "dt.ntp3"));
    if ntp && n1.is_empty() && n2.is_empty() {
        return fail(w, "Enter at least one NTP server, or turn NTP off.");
    }
    let num = |k: &str| val(w, k).parse::<u32>().ok();
    let (y, mo, d, h, mi, s) = (num("dt.y"), num("dt.mo"), num("dt.d"), num("dt.h"), num("dt.mi"), num("dt.s"));
    let mut fields = vec![
        ("timezone", val(w, "dt.tz")),
        ("dst_en", if on(w, "dt.dst") { "1" } else { "0" }.to_string()),
        ("ntp", if ntp { "on" } else { "off" }.to_string()),
        ("ntp_server_pri", n1),
        ("ntp_server_2nd", n2),
    ];
    if w.form.contains_key("dt.ntp3") {
        fields.push(("ntp_server_3rd", n3));
    }
    if ntp {
        // The board's page sends its own clock fields even with NTP on.
        for (k, f) in [("year", "dt.y"), ("month", "dt.mo"), ("day", "dt.d"), ("hour", "dt.h"), ("min", "dt.mi"), ("sec", "dt.s")] {
            fields.push((k, val(w, f)));
        }
    } else {
        let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(s)) = (y, mo, d, h, mi, s) else {
            return fail(w, "Fill in the date and time with numbers.");
        };
        if chrono::NaiveDate::from_ymd_opt(y as i32, mo, d).is_none() || !(2000..=2099).contains(&y) {
            return fail(w, "That date does not exist.");
        }
        if h > 23 || mi > 59 || s > 59 {
            return fail(w, "Hours go up to 23, minutes and seconds up to 59.");
        }
        for (k, v) in [("year", y), ("month", mo), ("day", d), ("hour", h), ("min", mi), ("sec", s)] {
            fields.push((k, v.to_string()));
        }
    }
    w.action("dt-save", &["GET_DATE_TIME.XML"], move |web| {
        web.op("config_date_time", &fields)?;
        Ok("Date and time saved.".into())
    });
}

// ---------------------------------------------------------------- Alerts

const SEVERITIES: [(&str, &str); 6] = [
    ("0", "Disabled"),
    ("1", "Information and above"),
    ("2", "Warning and above"),
    ("3", "Critical and above"),
    ("4", "Non-recoverable"),
    ("5", "Unknown level"),
];

/// The level read back ("00", "02", …) as the list index the save uses.
fn severity_index(hex: &str) -> usize {
    match hex.to_ascii_lowercase().as_str() {
        "00" | "0" => 0,
        "02" | "2" => 1,
        "08" | "8" => 2,
        "10" => 3,
        "20" => 4,
        "ff" => 5,
        _ => 0,
    }
}

/// What `config_alert` takes for each level (not the hex it reads back).
const SEVERITY_SEND: [&str; 6] = ["00", "2", "8", "16", "32", "FF"];

fn alerts(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Alerts", "Up to 16 destinations. Each gets events at or above its level, as an SNMP trap to its IP address and/or an e-mail (through the SMTP server).");
    let Some(x) = rd(ui, sys, w, "ALERT_INFO.XML", "alert.") else { return };
    let (pet, smtp, sev) = (x.first("PET").cloned(), x.first("SMTP").cloned(), x.first("SEVERITY").cloned());
    let get = |e: &Option<crate::web::Element>, a: String| e.as_ref().map(|e| e.get(&a).trim().to_string()).unwrap_or_default();
    let sel: usize = w.form.get("alertsel").and_then(|s| s.parse().ok()).unwrap_or(0);
    card(ui, "", |ui| {
        egui::Grid::new("alert-table").num_columns(4).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
            for h in ["No.", "Level", "Trap to", "E-mail to"] {
                ui.label(RichText::new(h).size(11.5).color(DIM()).strong());
            }
            ui.end_row();
            for j in 0..16usize {
                let s = format!("{j:x}");
                let level = SEVERITIES[severity_index(&get(&sev, format!("S{s}")))].1;
                let ip = get(&pet, format!("IP{s}"));
                let mail = get(&smtp, format!("ADDR{s}"));
                let used = severity_index(&get(&sev, format!("S{s}"))) != 0;
                let text = |t: &str| RichText::new(if t.is_empty() || t == "0.0.0.0" { "—".to_string() } else { t.to_string() }).color(if used { TEXT() } else { DIM() });
                if ui.selectable_label(sel == j, text(&format!("{}", j + 1))).clicked() {
                    w.form.insert("alertsel".into(), j.to_string());
                }
                if ui.selectable_label(sel == j, text(if used { level } else { "Disabled" })).clicked() {
                    w.form.insert("alertsel".into(), j.to_string());
                }
                if ui.selectable_label(sel == j, text(&ip)).clicked() {
                    w.form.insert("alertsel".into(), j.to_string());
                }
                if ui.selectable_label(sel == j, text(&mail)).clicked() {
                    w.form.insert("alertsel".into(), j.to_string());
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(12.0);
    let s = format!("{sel:x}");
    let p = format!("alert.{sel}.");
    let demo = sys.demo;
    card(ui, &format!("Alert {}", sel + 1), |ui| {
        let level = severity_index(&get(&sev, format!("S{s}")));
        combo(ui, w, &format!("{p}sev"), "Event level", &SEVERITIES[..5], level.min(4).to_string(), true);
        edit(ui, w, &format!("{p}ip"), "SNMP trap to (IP)", || get(&pet, format!("IP{s}")).replace("0.0.0.0", ""), false, true);
        edit(ui, w, &format!("{p}mail"), "E-mail to", || get(&smtp, format!("ADDR{s}")), false, true);
        edit(ui, w, &format!("{p}sub"), "Subject", || get(&smtp, format!("SUB{s}")), false, true);
        edit(ui, w, &format!("{p}msg"), "Message", || get(&smtp, format!("MSG{s}")), false, true);
        hint(ui, "Leave the IP empty for e-mail only, or the e-mail empty for a trap only.");
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            if primary(ui, "Save", !demo && !w.busy("alert-save")) {
                save_alert(w, sel);
            }
            if secondary(ui, "Send test alert", !demo && !w.busy("alert-test")) {
                w.action("alert-test", &[], move |web| {
                    web.op("send_test_alert", &[("index", sel.to_string())])?;
                    Ok("A test alert was sent. Check that it arrived.".into())
                });
            }
            if secondary(ui, "Clear", !demo && !w.busy("alert-save")) {
                w.ask("Clear alert", &format!("Clear alert {}? It stops sending.", sel + 1), "alert-del");
            }
        });
        if w.take_confirmed("alert-del") {
            w.action("alert-save", &["ALERT_INFO.XML"], move |web| {
                web.op("config_alert", &[("index", sel.to_string()), ("fun", "d".into())])?;
                Ok(format!("Alert {} cleared.", sel + 1))
            });
        }
        if w.busy("alert-save") || w.busy("alert-test") {
            spinner_line(ui, "Sending…");
        }
        note(ui, w);
    });
}

fn save_alert(w: &mut WebState, sel: usize) {
    let p = format!("alert.{sel}.");
    let ip = val(w, &format!("{p}ip"));
    let mail = val(w, &format!("{p}mail"));
    let sub = w.form.get(&format!("{p}sub")).cloned().unwrap_or_default();
    let msg = w.form.get(&format!("{p}msg")).cloned().unwrap_or_default();
    let level: usize = val(w, &format!("{p}sev")).parse().unwrap_or(0);
    if !ip.is_empty() && !is_ipv4(&ip) {
        return fail(w, "The trap address is not an IPv4 address.");
    }
    if !mail.is_empty() && !is_email(&mail) {
        return fail(w, "The e-mail address does not look right.");
    }
    if !sub.is_ascii() || !msg.is_ascii() {
        return fail(w, "Subject and message can only use English letters (ASCII).");
    }
    if !plain(&sub) || !plain(&msg) || sub.len() > 63 || msg.len() > 63 {
        return fail(w, "Subject and message: at most 63 characters, without # or %.");
    }
    let fields = vec![
        ("ip", ip),
        ("severity", SEVERITY_SEND[level.min(5)].to_string()),
        ("mail", mail),
        ("sub", sub),
        ("msg", msg),
        ("index", sel.to_string()),
        ("fun", "m".to_string()),
    ];
    w.action("alert-save", &["ALERT_INFO.XML"], move |web| {
        web.op("config_alert", &fields)?;
        Ok(format!("Alert {} saved.", sel + 1))
    });
}

// ---------------------------------------------------------------- SMTP

fn smtp(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "SMTP", "The mail server the BMC sends alert e-mails through.");
    let Some(x) = rd(ui, sys, w, "CONFIG_INFO.XML", "smtp.") else { return };
    let Some(a) = rd(ui, sys, w, "ALERT_INFO.XML", "smtp.") else { return };
    let s = x.first("SERVICE").cloned().unwrap_or_default();
    let from = a.first("SMTP").map(|e| e.get("FROM0").trim().to_string()).unwrap_or_default();
    let demo = sys.demo;
    card(ui, "", |ui| {
        edit(ui, w, "smtp.server", "SMTP server", || s.get("SMTP_SERVER").trim().to_string(), false, true);
        edit(ui, w, "smtp.port", "Port", || s.get("SMTP_PORT").trim().to_string(), false, true);
        check_row(ui, w, "smtp.ssl", "Use SSL", !matches!(s.get("SMTP_SSL"), "0" | ""), true);
        edit(ui, w, "smtp.user", "User name", || if s.get("MAIL_USR") == "0" { String::new() } else { s.get("MAIL_USR").to_string() }, false, true);
        edit(ui, w, "smtp.pwd", "Password", || s.get("MAIL_PWD").trim().to_string(), true, true);
        hint(ui, "Leave user name and password empty for a server without sign-in.");
        edit(ui, w, "smtp.from", "Sender address", || from.clone(), false, true);
        if save_button(ui, w, "smtp-save", demo) {
            let (server, user, pwd, from) = (val(w, "smtp.server"), val(w, "smtp.user"), val(w, "smtp.pwd"), val(w, "smtp.from"));
            match port_of(&val(w, "smtp.port")) {
                None => fail(w, "The port must be a number from 1 to 65535."),
                Some(_) if server.is_empty() || server.contains(char::is_whitespace) => fail(w, "Enter the SMTP server's name or address."),
                Some(_) if !from.is_empty() && !is_email(&from) => fail(w, "The sender address does not look right."),
                Some(_) if !plain(&user) || !plain(&pwd) => fail(w, "User name and password cannot contain # or %."),
                Some(port) => {
                    let fields = vec![
                        ("auth_en", if user.is_empty() && pwd.is_empty() { "off" } else { "on" }.to_string()),
                        ("smtpSSL_en", if on(w, "smtp.ssl") { "on" } else { "off" }.to_string()),
                        ("smtpaddr", server),
                        ("smtpport", port.to_string()),
                        ("user", user),
                        ("pwd", pwd),
                        ("sender", from),
                    ];
                    w.action("smtp-save", &["CONFIG_INFO.XML", "ALERT_INFO.XML"], move |web| {
                        web.op("config_smtp", &fields)?;
                        Ok("SMTP settings saved. Send a test from Alerts to check them.".into())
                    });
                }
            }
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- Syslog

fn syslog(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Syslog", "Sends the BMC's log lines to a syslog server.");
    let Some(x) = rd(ui, sys, w, "GET_SYSLOG_CONF.XML", "sl.") else { return };
    let c = x.first("SYSLOG_CONF").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "", |ui| {
        check_row(ui, w, "sl.on", "Send logs to a syslog server", c.get("ENADIS") == "1", true);
        let en = on(w, "sl.on");
        edit(ui, w, "sl.ip", "Server address", || c.get("IPADDR1").trim().to_string(), false, en);
        edit(ui, w, "sl.port", "Port", || match c.get("PORTNUM1").trim() { "" | "0" => "514".into(), p => p.to_string() }, false, en);
        if save_button(ui, w, "sl-save", demo) {
            let ip = val(w, "sl.ip");
            let port = port_of(&val(w, "sl.port"));
            if en && !is_ipv4(&ip) {
                return fail_note(ui, w, "Enter the syslog server's IPv4 address.");
            }
            if en && port.is_none() {
                return fail_note(ui, w, "The port must be a number from 1 to 65535.");
            }
            // Servers 2 and 3 have no place on the page; they go back as they were.
            let keep = |a: &str| c.get(a).trim().to_string();
            let p2 = keep("PORTNUM2");
            let p3 = keep("PORTNUM3");
            let fields = vec![
                ("syslogport1", port.map(|p| p.to_string()).unwrap_or_else(|| "514".into())),
                ("syslogport2", if p2.is_empty() { "0".into() } else { p2 }),
                ("syslogport3", if p3.is_empty() { "0".into() } else { p3 }),
                ("syslogip1", ip),
                ("syslogip2", keep("IPADDR2")),
                ("syslogip3", keep("IPADDR3")),
                ("enable", flag(en)),
            ];
            w.action("sl-save", &["GET_SYSLOG_CONF.XML"], move |web| {
                web.op("config_syslog", &fields)?;
                Ok("Syslog settings saved.".into())
            });
        }
        note(ui, w);
    });
}

fn fail_note(ui: &mut egui::Ui, w: &mut WebState, text: &str) {
    fail(w, text);
    note(ui, w);
}

// ---------------------------------------------------------------- SNMP agent

fn snmp(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "SNMP Agent", "The BMC's own SNMP agent, for monitoring tools that read it: SNMP v2c with communities, or v3 with a user and keys. Where traps go is set under Alerts.");
    let Some(x) = rd(ui, sys, w, "SNMP_INFO.XML", "snmp.") else { return };
    let i = x.first("SNMP_INFO").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "", |ui| {
        check_row(ui, w, "snmp.on", "Turn the SNMP agent on", parse_num(i.get("SNMP_EN")) != 0, true);
        let en = on(w, "snmp.on");
        combo(ui, w, "snmp.ver", "Version", &[("v2", "SNMP v2c"), ("v3", "SNMP v3")], if parse_num(i.get("SNMP_VER")) != 0 { "v3" } else { "v2" }.into(), en);
        if val(w, "snmp.ver") == "v2" {
            edit(ui, w, "snmp.ro", "Read-only community", || i.get("SNMP_ROCOMM").to_string(), true, en);
            edit(ui, w, "snmp.rw", "Read-write community", || i.get("SNMP_RWCOMM").to_string(), true, en);
        } else {
            edit(ui, w, "snmp.user", "User name", || i.get("SNMP_USERNAME").to_string(), false, en);
            combo(ui, w, "snmp.auth", "Authentication", &[("MD5", "MD5"), ("SHA", "SHA")], if parse_num(i.get("SNMP_AUTHPROT")) != 0 { "SHA" } else { "MD5" }.into(), en);
            edit(ui, w, "snmp.authkey", "Authentication key", String::new, true, en);
            combo(ui, w, "snmp.priv", "Privacy", &[("DES", "DES"), ("AES", "AES")], if parse_num(i.get("SNMP_PRIVPROT")) != 0 { "AES" } else { "DES" }.into(), en);
            edit(ui, w, "snmp.privkey", "Privacy key", String::new, true, en);
            hint(ui, "The board never shows the keys: enter both on every save (8+ characters, with upper case, lower case and a digit).");
        }
        if save_button(ui, w, "snmp-save", demo) {
            let mut fields = vec![("en_snmp", if en { "on" } else { "off" }.to_string())];
            if en {
                if val(w, "snmp.ver") == "v2" {
                    let (ro, rw) = (val(w, "snmp.ro"), val(w, "snmp.rw"));
                    if ro.is_empty() || rw.is_empty() {
                        return fail_note(ui, w, "Enter both communities.");
                    }
                    if !plain(&ro) || !plain(&rw) {
                        return fail_note(ui, w, "Communities cannot contain # or %.");
                    }
                    fields.extend([("ver_snmp", "v2".to_string()), ("rocommunity", ro), ("rwcommunity", rw)]);
                } else {
                    let (user, ak, pk) = (val(w, "snmp.user"), val(w, "snmp.authkey"), val(w, "snmp.privkey"));
                    let strong = |k: &str| k.len() >= 8 && k.chars().any(|c| c.is_ascii_uppercase()) && k.chars().any(|c| c.is_ascii_lowercase()) && k.chars().any(|c| c.is_ascii_digit()) && plain(k);
                    if user.is_empty() {
                        return fail_note(ui, w, "SNMP v3 needs a user name.");
                    }
                    if !strong(&ak) || !strong(&pk) {
                        return fail_note(ui, w, "Both keys need 8+ characters with an upper-case letter, a lower-case letter and a digit.");
                    }
                    fields.extend([
                        ("ver_snmp", "v3".to_string()),
                        ("user_snmp", user),
                        ("authprot", val(w, "snmp.auth")),
                        ("privprot", val(w, "snmp.priv")),
                        ("authkey", ak),
                        ("privkey", pk),
                    ]);
                }
            }
            w.action("snmp-save", &["SNMP_INFO.XML"], move |web| {
                web.op("config_snmp", &fields)?;
                Ok("SNMP settings saved.".into())
            });
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- directory sign-in

/// Which other directory sign-in is on (only one may be): reads them quietly.
fn other_directory(sys: &System, w: &mut WebState, me: &str) -> Option<&'static str> {
    let ldap = read_quiet(sys, w, "CONFIG_INFO.XML", "CONFIG_INFO.XML", "(0,0)").and_then(|x| x.first("LDAP").map(|e| parse_num(e.get("LDAP_EN")) != 0)).unwrap_or(false);
    let ad = read_quiet(sys, w, "ACTIVE_DIRECTORY.XML", "ACTIVE_DIRECTORY.XML", "(0,0)").and_then(|x| x.first("AD_INFO").map(|e| parse_num(e.get("EN")) != 0)).unwrap_or(false);
    let radius = read_quiet(sys, w, "RADIUS_INFO.XML", "RADIUS_INFO.XML", "(0,0)").and_then(|x| x.first("RADIUS").map(|e| parse_num(e.get("enable")) != 0)).unwrap_or(false);
    [("LDAP", ldap), ("Active Directory", ad), ("RADIUS", radius)].into_iter().find(|(n, o)| *o && *n != me).map(|(n, _)| n)
}

fn ldap(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "LDAP", "Lets people sign in to the BMC with their LDAP account. Only one of LDAP, Active Directory and RADIUS can be on.");
    let Some(x) = rd(ui, sys, w, "CONFIG_INFO.XML", "ldap.") else { return };
    let l = x.first("LDAP").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "", |ui| {
        check_row(ui, w, "ldap.on", "Sign in with LDAP", parse_num(l.get("LDAP_EN")) != 0, true);
        let en = on(w, "ldap.on");
        if check_row(ui, w, "ldap.ssl", "Over SSL (LDAPS)", parse_num(l.get("LDAP_SSL")) != 0, en) {
            w.form.insert("ldap.port".into(), if on(w, "ldap.ssl") { "636" } else { "389" }.into());
        }
        edit(ui, w, "ldap.port", "Port", || match l.get("LDAP_PORT") { "" | "0" => "389".into(), p => p.to_string() }, false, en);
        edit(ui, w, "ldap.ip", "Server address", || l.get("LDAP_IP").to_string(), false, en);
        edit(ui, w, "ldap.binddn", "Bind DN", || l.get("BINDDN").to_string(), false, en);
        edit(ui, w, "ldap.bindpw", "Bind password", String::new, true, en);
        edit(ui, w, "ldap.base", "Search base", || l.get("BASE_DN").to_string(), false, en);
        hint(ui, "The board never shows the bind password: enter it again when you save.");
        if save_button(ui, w, "ldap-save", demo) {
            let ssl = on(w, "ldap.ssl");
            let port = val(w, "ldap.port");
            let ip = val(w, "ldap.ip");
            if en {
                let ok_ports: &[&str] = if ssl { &["636", "3269"] } else { &["389", "3268"] };
                if let Some(other) = other_directory(sys, w, "LDAP") {
                    return fail_note(ui, w, &format!("{other} is on. Turn it off first."));
                }
                if !ok_ports.contains(&port.as_str()) {
                    return fail_note(ui, w, if ssl { "With SSL the port must be 636 or 3269." } else { "Without SSL the port must be 389 or 3268." });
                }
                if !is_ipv4(&ip) {
                    return fail_note(ui, w, "Enter the LDAP server's IPv4 address.");
                }
                if val(w, "ldap.binddn").is_empty() || val(w, "ldap.base").is_empty() {
                    return fail_note(ui, w, "Enter the bind DN and the search base.");
                }
            }
            let fields = vec![
                ("en_ldap", if en { "on" } else { "off" }.to_string()),
                ("enSSL", flag(ssl)),
                ("ldapip", ip),
                ("basedn", val(w, "ldap.base")),
                ("ldapport", port.parse::<u16>().unwrap_or(389).to_string()),
                ("bind_dn", val(w, "ldap.binddn")),
                ("bind_pwd", w.form.get("ldap.bindpw").cloned().unwrap_or_default()),
            ];
            w.action("ldap-save", &["CONFIG_INFO.XML"], move |web| {
                web.op("config_ldap", &fields)?;
                Ok("LDAP settings saved.".into())
            });
        }
        note(ui, w);
    });
}

const AD_PRIVILEGES: [(&str, &str); 4] = [("4", "Administrator"), ("3", "Operator"), ("2", "User"), ("0xf", "No access")];

fn privilege_name(p: i64) -> &'static str {
    match p & 0x0F {
        1 => "Callback",
        2 => "User",
        3 => "Operator",
        4 => "Administrator",
        15 => "No access",
        _ => "Reserved",
    }
}

fn active_directory(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Active Directory", "Lets people sign in with their Windows domain account. Role groups decide what each AD group may do.");
    let Some(x) = rd(ui, sys, w, "ACTIVE_DIRECTORY.XML", "ad.") else { return };
    let i = x.first("AD_INFO").cloned().unwrap_or_default();
    let s = x.first("AD_SERVER").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "Settings", |ui| {
        check_row(ui, w, "ad.on", "Sign in with Active Directory", parse_num(i.get("EN")) != 0, true);
        let en = on(w, "ad.on");
        if check_row(ui, w, "ad.ssl", "Over SSL", i.get("EN_SSL") == "1", en) {
            w.form.insert("ad.port".into(), if on(w, "ad.ssl") { "636" } else { "389" }.into());
        }
        edit(ui, w, "ad.port", "Port", || match i.get("PORT") { "" | "0" => "389".into(), p => p.to_string() }, false, en);
        edit(ui, w, "ad.domain", "User domain", || i.get("DN").to_string(), false, en);
        edit(ui, w, "ad.timeout", "Time out (seconds)", || match i.get("TimeOut") { "" | "0" => "10".into(), t => t.to_string() }, false, en);
        for n in 1..=3 {
            edit(ui, w, &format!("ad.ip{n}"), &format!("Domain controller {n}"), || s.get(&format!("IP{n}")).trim().to_string(), false, en);
        }
        if save_button(ui, w, "ad-save", demo) {
            let ssl = on(w, "ad.ssl");
            let port = val(w, "ad.port");
            let ips: Vec<String> = (1..=3).map(|n| val(w, &format!("ad.ip{n}"))).collect();
            let timeout = val(w, "ad.timeout").parse::<u32>().ok();
            if en {
                let ok_ports: &[&str] = if ssl { &["636", "3269"] } else { &["389", "3268"] };
                if let Some(other) = other_directory(sys, w, "Active Directory") {
                    return fail_note(ui, w, &format!("{other} is on. Turn it off first."));
                }
                if !ok_ports.contains(&port.as_str()) {
                    return fail_note(ui, w, if ssl { "With SSL the port must be 636 or 3269." } else { "Without SSL the port must be 389 or 3268." });
                }
                let domain = val(w, "ad.domain");
                if domain.is_empty() || domain.contains(|c: char| "\\<>\"&?;, =$#*!@~`%^".contains(c)) {
                    return fail_note(ui, w, "Enter the user domain (no spaces or symbols such as , ; @ #).");
                }
                if !matches!(timeout, Some(10..=30)) {
                    return fail_note(ui, w, "The time out must be 10 to 30 seconds.");
                }
                if !ips.iter().any(|ip| !ip.is_empty() && ip != "0.0.0.0") {
                    return fail_note(ui, w, "Enter at least one domain controller.");
                }
                if ips.iter().any(|ip| !ip.is_empty() && !is_ipv4(ip)) {
                    return fail_note(ui, w, "Domain controllers must be IPv4 addresses.");
                }
            }
            let fields = vec![
                ("enable_ad", flag(en)),
                ("enable_ssl", flag(ssl)),
                ("port", port.parse::<u16>().unwrap_or(389).to_string()),
                ("user_domain", val(w, "ad.domain")),
                ("time_out", if en { timeout.unwrap_or(10).to_string() } else { "0".into() }),
                ("server_ip1", ips[0].clone()),
                ("server_ip2", ips[1].clone()),
                ("server_ip3", ips[2].clone()),
            ];
            w.action("ad-save", &["ACTIVE_DIRECTORY.XML"], move |web| {
                web.op("config_ad_server", &fields)?;
                Ok("Active Directory settings saved.".into())
            });
        }
        note(ui, w);
    });
    ui.add_space(12.0);
    ad_groups(ui, sys, w);
}

fn ad_groups(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    let Some(x) = rd(ui, sys, w, "ACTIVE_DIRECTORY_GROUP.XML", "adg.") else { return };
    let total = x.first("AD_GROUP_EN_NUM").map(|e| parse_num(e.get("TOTLE_NUM"))).unwrap_or(0).max(0) as usize;
    let groups: Vec<crate::web::Element> = x.all("AD_GROUP").into_iter().take(total.max(1)).cloned().collect();
    let sel: usize = w.form.get("adgsel").and_then(|s| s.parse().ok()).unwrap_or(0).min(groups.len().saturating_sub(1));
    let demo = sys.demo;
    card(ui, "Role groups", |ui| {
        egui::Grid::new("adg-table").num_columns(4).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
            for h in ["No.", "Group", "Domain", "May do"] {
                ui.label(RichText::new(h).size(11.5).color(DIM()).strong());
            }
            ui.end_row();
            for (n, g) in groups.iter().enumerate() {
                let used = !g.get("NAME").trim().is_empty();
                let cells = [
                    (n + 1).to_string(),
                    if used { g.get("NAME").to_string() } else { "—".into() },
                    if used { g.get("DN").to_string() } else { "—".into() },
                    if used { privilege_name(parse_num(g.get("PRIVILEGE"))).to_string() } else { "—".into() },
                ];
                for c in cells {
                    if ui.selectable_label(sel == n, RichText::new(c).color(if used { TEXT() } else { DIM() })).clicked() {
                        w.form.insert("adgsel".into(), n.to_string());
                    }
                }
                ui.end_row();
            }
        });
        let Some(g) = groups.get(sel).cloned() else { return };
        let used = !g.get("NAME").trim().is_empty();
        ui.add_space(12.0);
        ui.label(RichText::new(format!("Group {}{}", sel + 1, if used { "" } else { " (empty: fill in to add)" })).family(semibold()).color(TEXT()));
        ui.add_space(6.0);
        let p = format!("adg.{sel}.");
        edit(ui, w, &format!("{p}name"), "Group name", || g.get("NAME").trim().to_string(), false, true);
        edit(ui, w, &format!("{p}domain"), "Group domain", || g.get("DN").trim().to_string(), false, true);
        let priv_init = match parse_num(g.get("PRIVILEGE")) & 0x0F {
            15 => "0xf".to_string(),
            v @ 2..=4 => v.to_string(),
            _ => "2".to_string(),
        };
        combo(ui, w, &format!("{p}priv"), "May do", &AD_PRIVILEGES, priv_init, true);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            if primary(ui, if used { "Save group" } else { "Add group" }, !demo && !w.busy("adg-save")) {
                let (name, domain) = (val(w, &format!("{p}name")), val(w, &format!("{p}domain")));
                let bad = |s: &str| s.is_empty() || s.contains(|c: char| "\\<>\"&?;, =$#*!@~`%^".contains(c)) || !s.is_ascii();
                if bad(&name) || bad(&domain) {
                    fail(w, "Enter the group name and domain (no spaces or symbols such as , ; @ #).");
                } else {
                    let fields = vec![("groupname", name), ("groupidx", sel.to_string()), ("groupdomain", domain), ("new_privilege", val(w, &format!("{p}priv")))];
                    w.action("adg-save", &["ACTIVE_DIRECTORY_GROUP.XML"], move |web| {
                        web.op("config_ad_group", &fields)?;
                        Ok(if used { "Group saved." } else { "Group added." }.into())
                    });
                }
            }
            if used && secondary(ui, "Delete group", !demo && !w.busy("adg-save")) {
                w.ask("Delete role group", &format!("Delete role group {} ({})?", sel + 1, g.get("NAME").trim()), "adg-del");
            }
        });
        if w.take_confirmed("adg-del") {
            w.action("adg-save", &["ACTIVE_DIRECTORY_GROUP.XML"], move |web| {
                web.op("config_ad_group", &[("groupidx", sel.to_string())])?;
                Ok("Group deleted.".into())
            });
        }
        if w.busy("adg-save") {
            spinner_line(ui, "Saving…");
        }
    });
}

fn radius(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "RADIUS", "Lets people sign in to the BMC through a RADIUS server. Only one of LDAP, Active Directory and RADIUS can be on.");
    let Some(x) = rd(ui, sys, w, "RADIUS_INFO.XML", "rad.") else { return };
    let Some(r) = x.first("RADIUS").cloned() else {
        ui.label(RichText::new("The board sent no RADIUS settings.").color(RED()));
        return;
    };
    let demo = sys.demo;
    card(ui, "", |ui| {
        check_row(ui, w, "rad.on", "Sign in with RADIUS", parse_num(r.get("enable")) != 0, true);
        let en = on(w, "rad.on");
        edit(ui, w, "rad.ip", "Server address", || r.get("ip").to_string(), false, en);
        edit(ui, w, "rad.port", "Port", || match r.get("port") { "" | "0" => "1812".into(), p => p.to_string() }, false, en);
        edit(ui, w, "rad.secret", "Shared secret", || r.get("secret").to_string(), true, en);
        if save_button(ui, w, "rad-save", demo) {
            let (ip, secret) = (val(w, "rad.ip"), w.form.get("rad.secret").cloned().unwrap_or_default());
            let port = port_of(&val(w, "rad.port"));
            if en {
                if let Some(other) = other_directory(sys, w, "RADIUS") {
                    return fail_note(ui, w, &format!("{other} is on. Turn it off first."));
                }
                if port.is_none() {
                    return fail_note(ui, w, "The port must be a number from 1 to 65535.");
                }
                if !is_ipv4(&ip) {
                    return fail_note(ui, w, "Enter the RADIUS server's IPv4 address.");
                }
                if secret.is_empty() || secret.len() > 31 || !plain(&secret) {
                    return fail_note(ui, w, "Enter the shared secret (up to 31 characters, without # or %).");
                }
            }
            let fields = vec![
                ("enable", if en { "on" } else { "off" }.to_string()),
                ("ip", ip),
                ("secret", secret),
                ("port", port.unwrap_or(1812).to_string()),
            ];
            w.action("rad-save", &["RADIUS_INFO.XML"], move |web| {
                web.op("config_radius", &fields)?;
                Ok("RADIUS settings saved.".into())
            });
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- Mouse mode

fn mouse(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Mouse Mode", "How the remote console moves the server's mouse. Absolute suits Windows and recent Linux desktops; relative suits older Linux; single mouse hides the second pointer.");
    let Some(x) = rd(ui, sys, w, "GET_MOUSE_MODE.XML", "mouse.") else { return };
    let mode = x.first("STATE").map(|e| parse_num(e.get("MODE"))).unwrap_or(0);
    let demo = sys.demo;
    card(ui, "", |ui| {
        let current = match mode {
            1 => "Absolute",
            2 => "Relative",
            3 => "Single mouse",
            _ => "Unknown",
        };
        row(ui, "Now", current);
        ui.add_space(6.0);
        let v = w.field("mouse.mode", || mode.clamp(1, 3).to_string());
        for (k, label) in [("1", "Absolute (Windows, Ubuntu, RHEL 6 and later)"), ("2", "Relative (other Linux)"), ("3", "Single mouse")] {
            ui.horizontal(|ui| {
                ui.add_space(LABEL_W + 8.0);
                ui.radio_value(v, k.to_string(), label);
            });
        }
        if save_button(ui, w, "mouse-save", demo) {
            w.ask("Change mouse mode", "Change the mouse mode? Close any open remote console and open it again to use it.", "mouse-save");
        }
        if w.take_confirmed("mouse-save") {
            let m = val(w, "mouse.mode");
            w.action("mouse-save", &["GET_MOUSE_MODE.XML"], move |web| {
                web.op("config_mouse", &[("mouse_mode", m)])?;
                Ok("Mouse mode saved. Reopen the remote console to use it.".into())
            });
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- Dynamic DNS

fn ddns(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Dynamic DNS", "Registers the BMC's name with a DNS server that takes dynamic updates, optionally signed with a TSIG key.");
    let Some(dt) = rd(ui, sys, w, "GET_DATE_TIME.XML", "ddns.") else { return };
    if dt.first("INFO").map(|i| i.get("NTP") != "1").unwrap_or(true) {
        card(ui, "", |ui| {
            ui.label(RichText::new("The BMC needs its clock in step with NTP before it can update DNS. Turn NTP on under Date & Time first.").color(AMBER()));
        });
        return;
    }
    let Some(x) = rd(ui, sys, w, "DDNS_INFO.XML", "ddns.") else { return };
    let d = x.first("DDNS").cloned().unwrap_or_default();
    let clean = |v: &str| if v == "null" { String::new() } else { v.to_string() };
    let demo = sys.demo;
    card(ui, "", |ui| {
        check_row(ui, w, "ddns.on", "Update DNS", d.get("enable") == "true", true);
        let en = on(w, "ddns.on");
        edit(ui, w, "ddns.server", "DNS server", || clean(d.get("dns_server")), false, en);
        edit(ui, w, "ddns.host", "BMC host name", || clean(d.get("hostname")), false, en);
        check_row(ui, w, "ddns.tsig", "Sign updates with TSIG", d.get("enable_auth") == "true", true);
        if on(w, "ddns.tsig") {
            for (k, label, ext) in [("ddns.key", "TSIG .key file", "key"), ("ddns.private", "TSIG .private file", "private")] {
                ui.horizontal(|ui| {
                    label_cell(ui, label);
                    let name = w.form.get(&format!("{k}name")).cloned().unwrap_or_else(|| "none chosen".into());
                    ui.label(RichText::new(name).color(TEXT()));
                    if ui.button("Choose…").clicked() {
                        pick_file(w, k, ext, &[ext]);
                    }
                });
            }
        }
        if save_button(ui, w, "ddns-save", demo) {
            let (server, host) = (val(w, "ddns.server"), val(w, "ddns.host"));
            if en && !is_ipv4(&server) {
                return fail_note(ui, w, "Enter the DNS server's IPv4 address.");
            }
            if en && (host.is_empty() || host.len() > 63 || !plain(&host)) {
                return fail_note(ui, w, "Enter the host name (1 to 63 characters).");
            }
            let mut fields = vec![("opt_ddns", if en { "true" } else { "false" }.to_string())];
            if en {
                fields.push(("dns_server", server));
                fields.push(("hostname", host));
            }
            let tsig = on(w, "ddns.tsig");
            if tsig {
                fields.push(("enable_auth", "true".into()));
            }
            let files = if tsig {
                vec![
                    ("keyfile", w.form.get("ddns.keyname").cloned().unwrap_or_default(), w.bytes.get("ddns.key").cloned().unwrap_or_default()),
                    ("privatefile", w.form.get("ddns.privatename").cloned().unwrap_or_default(), w.bytes.get("ddns.private").cloned().unwrap_or_default()),
                ]
            } else {
                Vec::new()
            };
            w.action("ddns-save", &["DDNS_INFO.XML"], move |web| {
                let parts: Vec<(&str, &str, &[u8])> = files.iter().map(|(f, n, b)| (*f, n.as_str(), b.as_slice())).collect();
                let r = web.upload_files("/cgi/config_ddns.cgi", &fields, &parts)?;
                if r.status >= 400 {
                    return Err(format!("The board refused the settings (HTTP {}).", r.status));
                }
                Ok("Dynamic DNS settings sent; the values below are what the board now holds.".into())
            });
        }
        note(ui, w);
    });
}

/// Picks a small file into `w.bytes[key]` (name in `w.form[key + "name"]`).
fn pick_file(w: &mut WebState, key: &str, what: &str, exts: &[&str]) {
    let Some(path) = rfd::FileDialog::new().add_filter(what, exts).pick_file() else { return };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match std::fs::read(&path) {
        Ok(b) if b.len() > 64 * 1024 => fail(w, "That file is too large for a key or certificate."),
        Ok(b) => {
            w.bytes.insert(key.to_string(), b);
            w.form.insert(format!("{key}name"), name);
            w.note = None;
        }
        Err(e) => fail(w, &format!("Could not read the file: {e}")),
    }
}

// ---------------------------------------------------------------- SSL

fn ssl(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "SSL Certificate", "The certificate the BMC's web page (and this app's web requests) use. Load your own to stop browsers warning about it.");
    let Some(x) = rd(ui, sys, w, "SSL_STATUS.XML", "ssl.") else { return };
    let st = x.first("STATUS").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "Current certificate", |ui| {
        row(ui, "Valid from", st.get("VALID_FROM"));
        row(ui, "Valid until", st.get("VALID_UNTIL"));
    });
    ui.add_space(12.0);
    card(ui, "Load a new certificate", |ui| {
        for (k, label, exts) in [("ssl.cert", "Certificate (.pem, .cert)", &["pem", "cert", "crt"][..]), ("ssl.key", "Private key (.pem)", &["pem", "key"][..])] {
            ui.horizontal(|ui| {
                label_cell(ui, label);
                let name = w.form.get(&format!("{k}name")).cloned().unwrap_or_else(|| "none chosen".into());
                ui.label(RichText::new(name).color(TEXT()));
                if ui.button("Choose…").clicked() {
                    pick_file(w, k, "PEM file", exts);
                }
            });
        }
        hint(ui, "Both are PEM text files. The key must not have a passphrase.");
        ui.add_space(14.0);
        let ready = w.bytes.contains_key("ssl.cert") && w.bytes.contains_key("ssl.key");
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            if primary(ui, "Upload", ready && !demo && !w.busy("ssl-up")) {
                let cert = String::from_utf8_lossy(&w.bytes["ssl.cert"]).to_string();
                let key = String::from_utf8_lossy(&w.bytes["ssl.key"]).to_string();
                if !cert.contains("BEGIN CERTIFICATE") {
                    fail(w, "The certificate file is not a PEM certificate.");
                } else if !key.contains("PRIVATE KEY") || key.contains("ENCRYPTED") {
                    fail(w, "The key file is not an unencrypted PEM private key.");
                } else {
                    w.ask("Replace certificate", "Replace the BMC's SSL certificate with these files? Its web server restarts with the new one.", "ssl-up");
                }
            }
        });
        if w.take_confirmed("ssl-up") {
            let cert = w.bytes.remove("ssl.cert").unwrap_or_default();
            let key = w.bytes.remove("ssl.key").unwrap_or_default();
            let cn = w.form.remove("ssl.certname").unwrap_or("cert.pem".into());
            let kn = w.form.remove("ssl.keyname").unwrap_or("key.pem".into());
            // The board checks the names' endings.
            let cn = if cn.ends_with(".pem") || cn.ends_with(".cert") { cn } else { "cert.pem".into() };
            let kn = if kn.ends_with(".pem") { kn } else { "key.pem".into() };
            w.action("ssl-up", &["SSL_STATUS.XML"], move |web| {
                let r = web.upload_files("/cgi/upload_ssl.cgi", &[], &[("cert_file", &cn, &cert), ("key_file", &kn, &key)])?;
                if r.status >= 400 {
                    return Err(format!("The board refused the files (HTTP {}).", r.status));
                }
                Ok("Certificate uploaded. If the dates above do not change, reset the BMC (Maintenance → BMC Reset).".into())
            });
        }
        if w.busy("ssl-up") {
            spinner_line(ui, "Uploading…");
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- Ports

const SERVICES: [(&str, &str); 7] = [
    ("HTTP", "Web (HTTP)"),
    ("HTTPS", "Web (HTTPS)"),
    ("IKVM", "Remote console (iKVM)"),
    ("VM", "Virtual media"),
    ("SSH", "SSH"),
    ("WSMAN", "WS-Management"),
    ("SNMP", "SNMP"),
];

fn ports(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Ports", "Which network services the BMC runs and on which port.");
    let Some(x) = rd(ui, sys, w, "GETPORTSINFO.XML", "port.") else { return };
    let p = x.first("PORT_INFO").cloned().unwrap_or_default();
    let demo = sys.demo;
    card(ui, "", |ui| {
        egui::Grid::new("ports").num_columns(3).spacing([18.0, 8.0]).show(ui, |ui| {
            for h in ["Service", "On", "Port"] {
                ui.label(RichText::new(h).size(11.5).color(DIM()).strong());
            }
            ui.end_row();
            for (k, label) in SERVICES {
                ui.label(RichText::new(label).color(TEXT()));
                let init = p.get(&format!("{k}_SERVICE")) == "1" && !(k == "VM" && p.get("IKVM_SERVICE") != "1");
                let ikvm_on = k != "VM" || on(w, "port.IKVM_SERVICE");
                check(ui, w, &format!("port.{k}_SERVICE"), "", init, ikvm_on);
                if !ikvm_on {
                    w.form.insert("port.VM_SERVICE".into(), "0".into());
                }
                let v = w.field(&format!("port.{k}_PORT"), || p.get(&format!("{k}_PORT")).trim().to_string());
                ui.add(egui::TextEdit::singleline(v).desired_width(70.0));
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        let https = on(w, "port.HTTPS_SERVICE");
        check(ui, w, "port.SSL_REDIRECT", "Send HTTP visitors to HTTPS", p.get("SSL_REDIRECT") == "1" && p.get("HTTPS_SERVICE") == "1", https);
        if !https {
            w.form.insert("port.SSL_REDIRECT".into(), "0".into());
        }
        ui.add_space(6.0);
        ui.label(RichText::new("This app's web pages need HTTPS on port 443; IPMI itself (port 623) is not on this list and keeps working.").color(DIM()).size(11.0));
        ui.add_space(14.0);
        if primary(ui, "Save", !demo && !w.busy("port-save")) {
            let ports: Vec<(String, Option<u16>)> = SERVICES.iter().map(|(k, _)| (k.to_string(), port_of(&val(w, &format!("port.{k}_PORT"))))).collect();
            if ports.iter().any(|(_, p)| p.is_none()) {
                fail(w, "Every port must be a number from 1 to 65535.");
            } else if ports.iter().enumerate().any(|(i, a)| ports.iter().skip(i + 1).any(|b| a.1 == b.1)) {
                fail(w, "Two services cannot share a port.");
            } else {
                let web_changed = val(w, "port.HTTPS_PORT") != p.get("HTTPS_PORT").trim() || !on(w, "port.HTTPS_SERVICE");
                if web_changed {
                    w.ask("Change web ports", "HTTPS is going off or moving from port 443. The BMC's web page and this app's System, Maintenance and web settings pages stop working until it is back on 443. Continue?", "port-save");
                } else {
                    w.confirmed = Some("port-save".into());
                }
            }
        }
        if w.take_confirmed("port-save") {
            let mut fields: Vec<(&str, String)> = Vec::new();
            for k in ["HTTP", "HTTPS", "IKVM", "VM", "SSH", "WSMAN", "SNMP"] {
                fields.push((leak(format!("{k}_PORT")), val(w, &format!("port.{k}_PORT"))));
            }
            for k in ["HTTP", "HTTPS", "IKVM", "VM", "SSH", "SNMP", "WSMAN", "SSL_REDIRECT"] {
                let key = if k == "SSL_REDIRECT" { k.to_string() } else { format!("{k}_SERVICE") };
                fields.push((leak(key.clone()), flag(on(w, &format!("port.{key}")))));
            }
            w.action("port-save", &["GETPORTSINFO.XML"], move |web| {
                let text = web.op("config_port", &fields)?;
                let x = Xml::parse(&text);
                if let Some(s) = x.first("PORTCONF_STATUS") {
                    let busy: Vec<&str> = [
                        ("HTTP_PORT_STATUS", "HTTP"),
                        ("HTTPS_PORT_IN_USE_STATUS", "HTTPS"),
                        ("IKVM_PORT_IN_USE_STATUS", "iKVM"),
                        ("VM_PORT_IN_USE_STATUS", "virtual media"),
                        ("SSH_PORT_IN_USE_STATUS", "SSH"),
                        ("WSMAN_PORT_IN_USE_STATUS", "WS-Management"),
                        ("SNMP_PORT_IN_USE_STATUS", "SNMP"),
                    ]
                    .into_iter()
                    .filter(|(a, _)| s.get(a) == "1")
                    .map(|(_, n)| n)
                    .collect();
                    if !busy.is_empty() {
                        return Err(format!("Port already in use on the board: {}. Nothing was changed.", busy.join(", ")));
                    }
                }
                Ok("Ports saved. If the web ports changed, the BMC's web server is restarting.".into())
            });
        }
        if w.busy("port-save") {
            spinner_line(ui, "Saving…");
        }
        note(ui, w);
    });
}

/// Field names for a request built in a loop (a handful, once per save).
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

// ---------------------------------------------------------------- IP access control

fn ip_rule_ok(s: &str) -> Result<(), &'static str> {
    let Some((ip, mask)) = s.split_once('/') else { return Err("Write the rule as address/mask, for example 192.168.20.0/24.") };
    if !is_ipv4(ip) {
        return Err("The address part is not an IPv4 address.");
    }
    let mask_ok = mask.parse::<u8>().map(|m| m <= 32).unwrap_or(false) || is_ipv4(mask);
    if !mask_ok {
        return Err("The mask must be 0 to 32 or a dotted mask such as 255.255.255.0.");
    }
    Ok(())
}

fn ip_access(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "IP Access Control", "Rules that allow (ACCEPT) or block (DROP) addresses from reaching the BMC, checked in order. Anything no rule matches is let in.");
    let Some(x) = rd(ui, sys, w, "IP_ACCESS_CTRL.XML", "ipc.") else { return };
    let enabled = x.first("IP_ACCESS_CONTROL").map(|e| e.get("STATE") == "enable").unwrap_or(false);
    let rules: Vec<(String, String, String)> = x
        .all("FW_RULE")
        .into_iter()
        .map(|r| (r.get("PRIORITY").to_string(), r.get("IP").to_string(), r.get("POLICY").to_string()))
        .filter(|r| !r.1.is_empty() && r.2 != "NULL")
        .collect();
    let demo = sys.demo;
    card(ui, "", |ui| {
        ui.horizontal(|ui| {
            pill(ui, if enabled { "ON" } else { "OFF" }, if enabled { GREEN() } else { DIM() });
            ui.label(RichText::new(if enabled { "The rules are in force." } else { "The rules are kept but not used." }).color(TEXT()));
            if secondary(ui, if enabled { "Turn off" } else { "Turn on" }, !demo && !w.busy("ipc-save")) {
                if enabled {
                    w.ask("IP access control", "Turn IP access control off? Every address can reach the BMC again.", "ipc-toggle");
                } else {
                    w.ask("IP access control", "Turn IP access control on? Make sure no DROP rule matches this computer, or you lock yourself out until the BMC is reset from the server's own console.", "ipc-toggle");
                }
            }
        });
        if w.take_confirmed("ipc-toggle") {
            let mode = if enabled { "disable" } else { "enable" };
            w.action("ipc-save", &["IP_ACCESS_CTRL.XML"], move |web| {
                web.op("ip_ctrl", &[("mode", mode.to_string()), ("policy", "0".into())])?;
                Ok(format!("IP access control turned {}.", if enabled { "off" } else { "on" }))
            });
        }
    });
    ui.add_space(12.0);
    let sel: usize = w.form.get("ipcsel").and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    card(ui, &format!("Rules ({} of 10)", rules.len()), |ui| {
        if rules.is_empty() {
            ui.label(RichText::new("No rules yet.").color(DIM()));
        } else {
            egui::Grid::new("ipc-table").num_columns(3).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                for h in ["No.", "Address/mask", "Policy"] {
                    ui.label(RichText::new(h).size(11.5).color(DIM()).strong());
                }
                ui.end_row();
                for (n, (no, ip, pol)) in rules.iter().enumerate() {
                    for c in [no, ip, pol] {
                        if ui.selectable_label(sel == n, c.as_str()).clicked() {
                            w.form.insert("ipcsel".into(), n.to_string());
                            w.form.insert("ipc.ip".into(), ip.clone());
                            w.form.insert("ipc.pol".into(), pol.clone());
                        }
                    }
                    ui.end_row();
                }
            });
        }
        ui.add_space(12.0);
        let editing = rules.get(sel).cloned();
        ui.label(
            RichText::new(match &editing {
                Some((no, ..)) => format!("Rule {no}"),
                None => "New rule".to_string(),
            })
            .family(semibold())
            .color(TEXT()),
        );
        ui.add_space(6.0);
        edit(ui, w, "ipc.ip", "Address/mask", String::new, false, true);
        hint(ui, "For example 192.168.20.0/24 for a whole network, or 192.168.20.5/32 for one computer.");
        combo(ui, w, "ipc.pol", "Policy", &[("ACCEPT", "ACCEPT (allow)"), ("DROP", "DROP (block)")], "ACCEPT".into(), true);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            let label = if editing.is_some() { "Save rule" } else { "Add rule" };
            if primary(ui, label, !demo && !w.busy("ipc-save") && (editing.is_some() || rules.len() < 10)) {
                let ipinfo = val(w, "ipc.ip");
                match ip_rule_ok(&ipinfo) {
                    Err(e) => fail(w, e),
                    Ok(()) => {
                        let policy = val(w, "ipc.pol");
                        let (mode, ruleno) = match &editing {
                            Some((no, ..)) => ("modify", no.clone()),
                            None => ("add", (rules.len() + 1).to_string()),
                        };
                        let fields = vec![("mode", mode.to_string()), ("ruleno", ruleno), ("ipinfo", ipinfo), ("policy", policy)];
                        w.form.remove("ipcsel");
                        w.action("ipc-save", &["IP_ACCESS_CTRL.XML"], move |web| {
                            web.op("ip_ctrl", &fields)?;
                            Ok("Rule saved.".into())
                        });
                    }
                }
            }
            if let Some((no, ..)) = &editing {
                if secondary(ui, "Delete rule", !demo && !w.busy("ipc-save")) {
                    w.form.insert("ipc.delno".into(), no.clone());
                    w.ask("Delete rule", &format!("Delete rule {no}?"), "ipc-del");
                }
                if secondary(ui, "New rule", true) {
                    w.form.remove("ipcsel");
                    w.form.insert("ipc.ip".into(), String::new());
                    w.form.insert("ipc.pol".into(), "ACCEPT".into());
                }
            }
        });
        if w.take_confirmed("ipc-del") {
            let no = val(w, "ipc.delno");
            w.form.remove("ipcsel");
            w.action("ipc-save", &["IP_ACCESS_CTRL.XML"], move |web| {
                web.op("ip_ctrl", &[("mode", "delete".into()), ("ruleno", no)])?;
                Ok("Rule deleted.".into())
            });
        }
        if w.busy("ipc-save") {
            spinner_line(ui, "Saving…");
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- Web session

fn web_session(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, "Web Session", "How long the BMC's web page stays signed in while nobody uses it.");
    let Some(x) = rd(ui, sys, w, "GENERIC_INFO.XML", "ws.") else { return };
    let minutes = x.first("GENERIC").map(|g| hex_num(g.get("SESSION_TIMEOUT"))).unwrap_or(0);
    let demo = sys.demo;
    card(ui, "", |ui| {
        edit(ui, w, "ws.min", "Sign out after (minutes)", || minutes.to_string(), false, true);
        hint(ui, "1 to 30 minutes, or 0 to never sign out.");
        if save_button(ui, w, "ws-save", demo) {
            match val(w, "ws.min").parse::<u32>() {
                Ok(m) if m <= 30 => w.action("ws-save", &["GENERIC_INFO.XML"], move |web| {
                    web.op("config_session", &[("session_timeout", m.to_string())])?;
                    Ok("Session time out saved.".into())
                }),
                _ => fail(w, "Enter 0 to 30."),
            }
        }
        note(ui, w);
    });
}

// ---------------------------------------------------------------- sample answers

/// Answers for the sample systems (no board behind them).
pub(crate) fn sample(op: &str) -> &'static str {
    crate::web_samples::settings(op)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        assert!(is_ipv4("192.168.20.197"));
        assert!(!is_ipv4("192.168.20"));
        assert!(!is_ipv4("256.1.1.1"));
        assert!(is_email("a@b.gr") && !is_email("a@b") && !is_email("a b@c.gr"));
        assert!(ip_rule_ok("10.0.0.0/8").is_ok());
        assert!(ip_rule_ok("10.0.0.0/255.0.0.0").is_ok());
        assert!(ip_rule_ok("10.0.0.0/33").is_err());
        assert!(ip_rule_ok("10.0.0.0").is_err());
        assert_eq!(severity_index("08"), 2);
        assert_eq!(SEVERITY_SEND[severity_index("10")], "16");
    }

    #[test]
    fn samples_parse() {
        for op in ["GET_DATE_TIME.XML", "ALERT_INFO.XML", "CONFIG_INFO.XML", "ACTIVE_DIRECTORY_GROUP.XML", "IP_ACCESS_CTRL.XML"] {
            assert!(!Xml::parse(sample(op)).is_empty(), "{op}");
        }
        let x = Xml::parse(sample("ALERT_INFO.XML"));
        assert_eq!(x.first("PET").unwrap().get("IP0"), "192.168.20.10");
        assert_eq!(x.all("FW_RULE").len(), 0);
        assert_eq!(Xml::parse(sample("IP_ACCESS_CTRL.XML")).all("FW_RULE").len(), 1);
    }
}
