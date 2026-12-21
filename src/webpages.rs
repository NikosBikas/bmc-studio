//! Pages served by the board's web interface: System (summary, hardware,
//! power) and Maintenance (resets, configuration backup, post codes, NMI,
//! licence). Every read and change runs on a worker (`WebState`), so the
//! window keeps drawing while the board answers.

use crate::i18n::t;
use eframe::egui::{self, Color32, Rect, RichText, Stroke, Vec2};

use crate::model::System;
use crate::theme::{self, *};
use crate::web::{hex_num, parse_num, Done, WebState, Xml};
use crate::Session;

pub(crate) const NAV_W: f32 = 196.0;

// ---------------------------------------------------------------- shared UI

/// The left column of a page with sub-pages; returns the chosen index.
fn sub_nav(ui: &mut egui::Ui, w: &mut WebState, page: &'static str, items: &[(&str, &str)]) -> usize {
    let mut sel = *w.tab.get(page).unwrap_or(&0);
    if sel >= items.len() {
        sel = 0;
    }
    ui.vertical(|ui| {
        ui.set_width(NAV_W);
        for (i, (title, hint)) in items.iter().enumerate() {
            let on = i == sel;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(NAV_W, 40.0), egui::Sense::click());
            let fill = if on {
                ACCENT_SOFT()
            } else if resp.hovered() {
                HOVER()
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, egui::Rounding::same(8.0), fill);
            if on {
                let bar = Rect::from_min_size(rect.left_top() + Vec2::new(0.0, 9.0), Vec2::new(3.0, 22.0));
                ui.painter().rect_filled(bar, egui::Rounding::same(1.5), SELECT());
            }
            ui.painter().text(
                rect.left_top() + Vec2::new(14.0, 7.0),
                egui::Align2::LEFT_TOP,
                *title,
                egui::FontId::new(13.0, semibold()),
                if on { SELECT() } else { TEXT() },
            );
            ui.painter().text(
                rect.left_top() + Vec2::new(14.0, 23.0),
                egui::Align2::LEFT_TOP,
                *hint,
                egui::FontId::proportional(10.5),
                DIM(),
            );
            if resp.clicked() && sel != i {
                sel = i;
                // A message from the last section does not belong to the next.
                w.note = None;
            }
            ui.add_space(2.0);
        }
    });
    w.tab.insert(page, sel);
    sel
}

/// A page with a sub-page column on the left and the chosen sub-page on the right.
fn with_nav(
    ui: &mut egui::Ui,
    w: &mut WebState,
    page: &'static str,
    items: &[(&str, &str)],
    body: impl FnOnce(&mut egui::Ui, &mut WebState, usize),
) {
    nav_page(ui, w, |w| w, page, items, body)
}

/// `with_nav` for a page that needs more than the web state (`state`
/// holds it; `web` finds the web state inside).
pub(crate) fn nav_page<S>(
    ui: &mut egui::Ui,
    state: &mut S,
    web: impl Fn(&mut S) -> &mut WebState,
    page: &'static str,
    items: &[(&str, &str)],
    body: impl FnOnce(&mut egui::Ui, &mut S, usize),
) {
    // Fixed widths: the content column is what is left of the page after
    // the sub-page list, less room for the scroll bar.
    let total = ui.available_width();
    let content_w = (total - NAV_W - 14.0 - 14.0).max(320.0);
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        // A long list scrolls by itself.
        let sel = ui
            .allocate_ui_with_layout(Vec2::new(NAV_W, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("webnav", page))
                    .auto_shrink([true, false])
                    .show(ui, |ui| sub_nav(ui, web(state), page, items))
                    .inner
            })
            .inner;
        ui.add_space(14.0);
        ui.allocate_ui_with_layout(Vec2::new(content_w + 14.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("webpage", page, sel))
                .auto_shrink([false, false])
                .max_width(content_w + 14.0)
                .show(ui, |ui| {
                    ui.set_width(content_w);
                    body(ui, state, sel)
                });
        });
    });
}

pub(crate) fn heading(ui: &mut egui::Ui, title: &str, text: &str) {
    ui.label(RichText::new(title).size(19.0).family(semibold()).color(TEXT()));
    if !text.is_empty() {
        ui.add_space(2.0);
        ui.label(RichText::new(text).size(12.5).color(DIM()));
    }
    ui.add_space(12.0);
}

/// A rounded card filling the row.
pub(crate) fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    theme::card_frame()
        .inner_margin(egui::Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(RichText::new(title).size(13.5).family(semibold()).color(TEXT()));
                ui.add_space(8.0);
            }
            add(ui)
        })
        .inner
}

/// Label / value row in a card, with a fixed label column.
pub(crate) fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 20.0], egui::Label::new(RichText::new(label).color(DIM())).halign(egui::Align::LEFT));
        let v = if value.trim().is_empty() { "—" } else { value };
        ui.add(egui::Label::new(RichText::new(v).color(TEXT())).selectable(true).wrap());
    });
}

pub(crate) fn spinner_line(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new(text).color(DIM()));
    });
}

/// The read under `key`: sample data for a sample system, otherwise the
/// board's answer (asked for once). While waiting or on failure it draws a
/// line and returns `None`.
pub(crate) fn read(ui: &mut egui::Ui, sys: &System, w: &mut WebState, key: &str, op: &'static str, r: &'static str) -> Option<Xml> {
    if sys.demo {
        w.sample(key, sample(op));
    } else {
        w.ensure_read(key, op, r);
    }
    if let Some(x) = w.xml.get(key) {
        return Some(x.clone());
    }
    if let Some(e) = w.errors.get(key).cloned() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::tr!("Could not read from the board: {e}", e = e)).color(RED()));
            if ui.button(t("Try again")).clicked() {
                w.refresh(key, op, r);
            }
        });
    } else {
        spinner_line(ui, t("Reading from the board…"));
    }
    None
}

/// The last change's outcome, under the buttons.
pub(crate) fn note(ui: &mut egui::Ui, w: &WebState) {
    if let Some((ok, text)) = &w.note {
        ui.add_space(8.0);
        ui.label(RichText::new(text).color(if *ok { GREEN() } else { RED() }));
    }
}

pub(crate) fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(SELECT())
            .min_size(Vec2::new(104.0, 32.0)),
    )
    .clicked()
}

pub(crate) fn danger(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(RED())
            .min_size(Vec2::new(120.0, 32.0)),
    )
    .clicked()
}

pub(crate) fn secondary(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled(enabled, egui::Button::new(text).min_size(Vec2::new(96.0, 32.0))).clicked()
}

/// The OK / Cancel window for a question asked with `WebState::ask`.
pub fn confirm_window(ctx: &egui::Context, w: &mut WebState) {
    let Some((title, text, action)) = w.confirm.clone() else { return };
    let mut close = false;
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(text);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(t("OK")).strong().color(Color32::WHITE)).fill(SELECT()).min_size(Vec2::new(80.0, 28.0))).clicked() {
                    w.confirmed = Some(action.clone());
                    close = true;
                }
                if ui.add(egui::Button::new(t("Cancel")).min_size(Vec2::new(80.0, 28.0))).clicked() {
                    close = true;
                }
            });
        });
    if close {
        w.confirm = None;
    }
}

/// A small coloured pill: "ON", "OK", "Not present"…
pub(crate) fn pill(ui: &mut egui::Ui, text: &str, colour: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::new(11.5, semibold()), colour);
    let size = galley.size() + Vec2::new(16.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, egui::Rounding::same(size.y / 2.0), colour.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, colour);
}

/// Waits for the "upgrade in progress" guard the web pages check before a change.
pub(crate) use crate::websettings::not_upgrading;

// ---------------------------------------------------------------- System

pub fn system(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    let open_console = crate::kvm_view::live_texture(ui.ctx(), sess);
    grab_step(ui.ctx(), sess);
    let wants_grab = sess.web.tab.get("system").copied().unwrap_or(0) == 0
        && open_console.is_none()
        && !sys.demo
        && sess.client.is_some()
        && sess.preview_kvm.is_none()
        && sess.preview_tex.is_none()
        && sess.preview_err.is_none();
    if wants_grab {
        start_grab(sys, sess);
    }
    let pic = Picture {
        tex: open_console.clone().or_else(|| sess.preview_tex.as_ref().map(|t| t.0.clone())),
        console_open: open_console.is_some(),
        taken: sess.preview_tex.as_ref().map(|t| t.1),
        grabbing: sess.preview_kvm.as_ref().map(|k| {
            let st = k.0.shared().lock().map(|s| s.status.clone()).unwrap_or_default();
            if st.is_empty() { t("taking a picture…").to_string() } else { st }
        }),
        error: sess.preview_err.clone(),
    };
    let mut refresh = false;
    // With an IPMI session the power state is read every few seconds; the
    // web page's own reading is only taken now and then.
    let ipmi_on = (!sys.demo && crate::live::connected(sess)).then_some(sys.bmc.powered);
    let mut force_off = false;
    let w = &mut sess.web;
    confirm_window(ui.ctx(), w);
    let items = [
        (t("Summary"), t("Versions, addresses, power")),
        (t("Hardware"), t("Processors, memory, parts")),
        (t("Power Supplies"), t("Slots, input and output")),
        (t("Power Consumption"), t("Watts now and over time")),
    ];
    with_nav(ui, w, "system", &items, |ui, w, sel| match sel {
        0 => summary(ui, sys, w, &pic, &mut refresh, ipmi_on, &mut force_off),
        1 => hardware(ui, sys, w),
        2 => power_supplies(ui, sys, w),
        _ => power_consumption(ui, sys, w),
    });
    if force_off {
        crate::live::start_action(
            sys,
            sess,
            t("Force Off"),
            t("Force Off failed"),
            Box::new(|sys, sess| crate::live::power(sys, sess, crate::live::Power::Down)),
        );
    }
    if refresh && !sys.demo {
        sess.preview_err = None;
        start_grab(sys, sess);
    }
}

/// What the preview card shows.
struct Picture {
    /// A full-resolution frame: the open console's, or one taken for the preview.
    tex: Option<egui::TextureHandle>,
    console_open: bool,
    taken: Option<std::time::Instant>,
    /// Status of a frame being taken right now.
    grabbing: Option<String>,
    error: Option<String>,
}

/// Opens a short console connection for one sharp frame of the server's screen
/// (the board's own snapshot is too small to read).
fn start_grab(sys: &System, sess: &mut Session) {
    let port = sess
        .web
        .xml
        .get("GETPORTSINFO.XML")
        .and_then(|x| x.first("PORT_INFO").map(|p| parse_num(p.get("IKVM_PORT"))))
        .filter(|p| *p > 0 && *p < 65536)
        .map(|p| p as u16)
        .unwrap_or(crate::vnc::DEFAULT_PORT);
    let login = crate::vnc::Login::Auto {
        user: sess.login_id.trim().to_string(),
        password: sess.password.clone(),
        secure: crate::vnc::Secure { cert_dir: sess.kvm_cert_dir.trim().to_string(), ..Default::default() },
    };
    sess.preview_kvm = Some((crate::vnc::Kvm::connect_with(&sys.ip, port, login), std::time::Instant::now(), None));
}

/// Watches the frame being taken: once the screen has been drawn for a
/// moment it becomes the preview and the connection closes.
fn grab_step(ctx: &egui::Context, sess: &mut Session) {
    let Some((kvm, started, first)) = sess.preview_kvm.as_mut() else { return };
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    let sh = kvm.shared();
    let Ok(s) = sh.lock() else { return };
    let full = s.connected && s.width > 0 && s.rgba.len() == s.width * s.height * 4 && s.updates > 0;
    if s.no_signal && s.connected {
        drop(s);
        sess.preview_err = Some(t("The server's screen has no signal (it may be off or asleep).").into());
        sess.preview_kvm = None;
        return;
    }
    if full && first.is_none() {
        *first = Some(std::time::Instant::now());
    }
    // Give the board a moment to send the whole screen after the first update.
    if let Some(f) = *first {
        if f.elapsed().as_millis() >= 1500 {
            let image = egui::ColorImage::from_rgba_unmultiplied([s.width, s.height], &s.rgba);
            drop(s);
            let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            sess.preview_tex = Some((ctx.load_texture("console-preview", image, opts), std::time::Instant::now()));
            sess.preview_err = None;
            sess.preview_kvm = None;
            return;
        }
    }
    if started.elapsed().as_secs() > 25 {
        let why = s.status.clone();
        drop(s);
        sess.preview_err = Some(crate::tr!("Could not take a picture through the console: {why}", why = why));
        sess.preview_kvm = None;
    }
}

fn summary(ui: &mut egui::Ui, sys: &System, w: &mut WebState, pic: &Picture, refresh: &mut bool, ipmi_on: Option<bool>, force_off: &mut bool) {
    heading(ui, t("Summary"), t("The board's addresses, firmware versions and power, with a picture of the server's screen."));

    // Power + preview side by side, information underneath.
    let power = read(ui, sys, w, "POWER_INFO.XML", "POWER_INFO.XML", "(0,0)");
    let web_on = power
        .as_ref()
        .and_then(|x| x.first("POWER").map(|p| !p.get("STATUS").eq_ignore_ascii_case("OFF")));
    // Without IPMI, re-read the web state every 10 s so it never goes stale.
    if ipmi_on.is_none() && !sys.demo && !w.busy("POWER_INFO.XML") && !w.busy("power") {
        let old = w.when.get("POWER_INFO.XML").map(|t| t.elapsed().as_secs() >= 10).unwrap_or(false);
        if old {
            w.refresh("POWER_INFO.XML", "POWER_INFO.XML", "(0,0)");
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(10));
    }
    let on = if w.busy("power") { web_on } else { ipmi_on.or(web_on) };
    let half = ((ui.available_width() - 12.0) / 2.0).max(260.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(half);
            card(ui, t("Power"), |ui| {
                ui.horizontal(|ui| {
                    let (txt, col) = match on {
                        Some(true) => (t("Host is on"), GREEN()),
                        Some(false) => (t("Host is off"), RED()),
                        None => (t("Unknown"), DIM()),
                    };
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.0, col);
                    ui.painter().circle_filled(r.center(), 9.0, col.gamma_multiply(0.18));
                    ui.label(RichText::new(txt).size(17.0).family(semibold()).color(TEXT()));
                    if w.busy("power") {
                        ui.spinner();
                    }
                });
                ui.add_space(12.0);
                let busy = w.busy("power") || sys.demo;
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, t("Power On"), on == Some(false) && !busy) {
                        w.ask(t("Power On"), t("Turn the server on?"), "power:1");
                    }
                    if secondary(ui, t("Power Down"), on == Some(true) && !busy) {
                        w.ask(t("Power Down"), t("Ask the operating system to shut down (soft power off)?"), "power:5");
                    }
                    if secondary(ui, t("Reset"), on == Some(true) && !busy) {
                        w.ask(t("Reset"), t("Reset the server now? Unsaved work on it is lost."), "power:3");
                    }
                });
                if sys.demo {
                    ui.add_space(6.0);
                    ui.label(RichText::new(t("Power control needs a real board.")).color(DIM()).size(11.5));
                }
                // A soft power-off the host ignored: offer the hard one.
                let ignored = matches!(&w.note, Some((false, m)) if m.contains("did not shut down") || m == t("The host did not shut down; its operating system may have ignored the request."));
                if ignored && on == Some(true) {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if danger(ui, t("Force Off"), ipmi_on.is_some() && !busy) {
                            w.ask(t("Force Off"), t("Cut the server's power now, like holding its power button? Anything unsaved on it is lost."), "power:force");
                        }
                        if ipmi_on.is_none() {
                            ui.label(RichText::new(t("Force Off needs the IPMI connection (Login).")).color(DIM()).size(11.5));
                        }
                    });
                }
                if w.take_confirmed("power:force") {
                    w.note = None;
                    *force_off = true;
                }
                for (code, expect_on) in [("1", true), ("3", true), ("5", false)] {
                    if w.take_confirmed(&format!("power:{code}")) {
                        let r: &'static str = match code {
                            "1" => "(1,1)",
                            "3" => "(1,3)",
                            _ => "(1,5)",
                        };
                        w.action("power", &["POWER_INFO.XML"], move |web| {
                            not_upgrading(web)?;
                            let x = web.read("POWER_INFO.XML", r)?;
                            let is_on = |x: &Xml| x.first("POWER").map(|p| !p.get("STATUS").eq_ignore_ascii_case("OFF"));
                            if is_on(&x) == Some(expect_on) {
                                return Ok(t("Done").into());
                            }
                            for _ in 0..6 {
                                std::thread::sleep(std::time::Duration::from_secs(if expect_on { 10 } else { 8 }));
                                let x = web.read("POWER_INFO.XML", "(0,0)")?;
                                if is_on(&x) == Some(expect_on) {
                                    return Ok(if expect_on { t("The host is on").into() } else { t("The host is off").into() });
                                }
                            }
                            Err(if expect_on {
                                t("The power action did not take effect. Check the board's front-panel cables.").into()
                            } else {
                                t("The host did not shut down; its operating system may have ignored the request.").into()
                            })
                        });
                    }
                }
                note(ui, w);
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(half);
            preview_card(ui, sys, w, pic, refresh);
        });
    });
    ui.add_space(12.0);

    let generic = read(ui, sys, w, "GENERIC_INFO.XML", "GENERIC_INFO.XML", "(0,0)");
    let platform = read(ui, sys, w, "Get_PlatformInfo.XML", "Get_PlatformInfo.XML", "(0,0)");
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(half);
            card(ui, t("BMC"), |ui| {
                if let Some(g) = generic.as_ref().and_then(|x| x.first("GENERIC")) {
                    row(ui, t("IP address"), g.get("BMC_IP"));
                    row(ui, t("MAC address"), g.get("BMC_MAC"));
                    row(ui, t("Firmware revision"), &fw_version(g.get("IPMIFW_VERSION")));
                    row(ui, t("Firmware build time"), g.get("IPMIFW_BLDTIME"));
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(half);
            card(ui, t("Motherboard"), |ui| {
                if let Some(p) = platform.as_ref().and_then(|x| x.first("PLATFORM_INFO")) {
                    if p.get("BIOS_VERSION_EXIST") != "0" {
                        row(ui, t("BIOS version"), p.get("BIOS_VERSION"));
                    }
                    if p.get("BIOS_BUILD_DATE_EXIST") != "0" {
                        row(ui, t("BIOS build time"), p.get("BIOS_BUILD_DATE"));
                    }
                    if p.get("CPLD_REV_EXIST") == "1" {
                        row(ui, t("CPLD version"), p.get("CPLD_REV"));
                    }
                    let n = parse_num(p.get("MB_MAC_NUM")).clamp(0, 8);
                    for (lan, attr) in lan_mac_attrs(n as usize, |a| !p.get(a).trim().is_empty()) {
                        row(ui, &crate::tr!("LAN{lan} MAC address", lan = lan), p.get(&attr));
                    }
                }
            });
        });
    });
}

/// "0325" → "03.25", as the web page shows it.
pub(crate) fn fw_version(v: &str) -> String {
    if v.len() > 2 && v.is_ascii() {
        format!("{}.{}", &v[..2], &v[2..])
    } else {
        v.to_string()
    }
}

fn preview_card(ui: &mut egui::Ui, sys: &System, w: &mut WebState, pic: &Picture, refresh: &mut bool) {
    card(ui, t("Remote console preview"), |ui| {
        let width = ui.available_width();
        let size = Vec2::new(width, width * 0.75);
        let ports = read_quiet(sys, w, "GETPORTSINFO.XML", "GETPORTSINFO.XML", "(0,0)");
        let ikvm = ports
            .as_ref()
            .and_then(|x| x.first("PORT_INFO").map(|p| p.get("IKVM_SERVICE") == "1"))
            .unwrap_or(false);
        // When the console cannot give a frame, the board's small snapshot is
        // better than nothing.
        if pic.tex.is_none() && pic.error.is_some() && ikvm && !w.bytes.contains_key("snapshot") && !w.errors.contains_key("snapshot") {
            take_snapshot(w);
        }
        let small = pic.tex.is_none();
        let tex = pic.tex.clone().or_else(|| if small { snapshot_texture(ui.ctx(), w) } else { None });
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        ui.painter().rect_filled(rect, egui::Rounding::same(8.0), Color32::from_rgb(0x0E, 0x10, 0x13));
        match &tex {
            Some(t) => {
                let ts = t.size_vec2();
                let mut scale = (rect.width() / ts.x).min(rect.height() / ts.y);
                // Never stretch a small picture by an odd amount: that blurs text.
                let ppp = ui.ctx().pixels_per_point();
                if scale * ppp > 1.0 {
                    scale = (scale * ppp).floor() / ppp;
                }
                let r = Rect::from_center_size(rect.center(), ts * scale);
                let snap = |v: f32| (v * ppp).round() / ppp;
                let r = Rect::from_min_size(egui::pos2(snap(r.min.x), snap(r.min.y)), r.size());
                ui.painter().image(t.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                let msg = if sys.demo {
                    t("The screen picture comes from a real board.")
                } else if pic.grabbing.is_some() || w.busy("snapshot") {
                    t("Taking a picture of the screen…")
                } else if !ikvm && ports.is_some() {
                    t("The remote console service is off on this board.")
                } else if let Some(e) = pic.error.as_ref().or(w.errors.get("snapshot")) {
                    e.as_str()
                } else {
                    t("No picture yet.")
                };
                let galley = ui.painter().layout(msg.to_string(), egui::FontId::proportional(12.0), Color32::from_gray(170), rect.width() - 40.0);
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::from_gray(170));
            }
        }
        if pic.grabbing.is_some() && tex.is_some() {
            ui.painter().text(rect.right_bottom() - Vec2::new(10.0, 10.0), egui::Align2::RIGHT_BOTTOM, t("updating…"), egui::FontId::proportional(11.0), Color32::from_gray(190));
        }
        let _ = resp.on_hover_text(t("Open the KVM Console page for the live screen."));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if secondary(ui, t("Refresh picture"), ikvm && !sys.demo && pic.grabbing.is_none() && !pic.console_open) {
                *refresh = true;
            }
            let caption = if pic.console_open {
                t("live, from the open KVM console").to_string()
            } else if let Some(g) = &pic.grabbing {
                g.clone()
            } else if let Some(t) = pic.taken {
                crate::tr!("taken {time} ago", time = ago(t.elapsed().as_secs()))
            } else if small && tex.is_some() {
                crate::i18n::t("the board's small snapshot").to_string()
            } else {
                String::new()
            };
            ui.add(egui::Label::new(RichText::new(caption).color(DIM()).size(11.5)).truncate());
        });
    });
}

pub(crate) fn ago(s: u64) -> String {
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h", s / 3600),
    }
}

/// A read that draws nothing while waiting (for side information).
pub(crate) fn read_quiet(sys: &System, w: &mut WebState, key: &str, op: &'static str, r: &'static str) -> Option<Xml> {
    if sys.demo {
        w.sample(key, sample(op));
    } else {
        w.ensure_read(key, op, r);
    }
    w.xml.get(key).cloned()
}

fn take_snapshot(w: &mut WebState) {
    w.spawn("snapshot", &[], |web| {
        not_upgrading(web)?;
        let _ = web.op("sys_preview", &[]);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let reply = web.redirect("Snapshot", Some("img"))?;
        if reply.status != 200 || reply.body.len() < 64 {
            return Err(t("the board sent no picture").into());
        }
        Ok(Done::Bytes(reply.body))
    });
}

/// The preview picture as a texture, decoded again only when a new one arrives.
fn snapshot_texture(ctx: &egui::Context, w: &WebState) -> Option<egui::TextureHandle> {
    let bytes = w.bytes.get("snapshot")?;
    let id = egui::Id::new("snapshot-tex").with(w.web.as_ref().map(|x| x.host().to_string()));
    let stamp = bytes.len() as u64 ^ w.when.get("snapshot").map(|t| t.elapsed().as_secs() / 100_000).unwrap_or(0);
    let gen = bytes.iter().take(256).fold(stamp, |a, b| a.wrapping_mul(31).wrapping_add(*b as u64));
    if let Some((g, t)) = ctx.data(|d| d.get_temp::<(u64, egui::TextureHandle)>(id)) {
        if g == gen {
            return Some(t);
        }
    }
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    let opts = egui::TextureOptions {
        magnification: egui::TextureFilter::Nearest,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    };
    let tex = ctx.load_texture("bmc-snapshot", color, opts);
    ctx.data_mut(|d| d.insert_temp(id, (gen, tex.clone())));
    Some(tex)
}

fn hardware(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, t("Hardware"), t("What the BIOS reported about the parts in the server (SMBIOS)."));
    let Some(x) = read(ui, sys, w, "SMBIOS_INFO.XML", "SMBIOS_INFO.XML", "(0,0)") else { return };
    if ui.button(t("Read again")).clicked() && !sys.demo {
        w.refresh("SMBIOS_INFO.XML", "SMBIOS_INFO.XML", "(0,0)");
    }
    ui.add_space(8.0);
    let half = ((ui.available_width() - 12.0) / 2.0).max(260.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(half);
            card(ui, t("System"), |ui| {
                for s in x.all("SYSTEM") {
                    row(ui, t("Manufacturer"), s.get("MANUFACTURER"));
                    row(ui, t("Product"), s.get("PN"));
                    row(ui, t("Serial number"), s.get("SN"));
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width(half);
            card(ui, t("BIOS"), |ui| {
                for b in x.all("BIOS") {
                    row(ui, t("Vendor"), b.get("VENDOR"));
                    row(ui, t("Version"), b.get("VER"));
                    row(ui, t("Release date"), b.get("REL_DATE"));
                }
            });
        });
    });
    ui.add_space(12.0);

    let cpus = x.all("CPU");
    card(ui, &crate::tr!("Processors ({n})", n = cpus.len()), |ui| {
        if cpus.is_empty() {
            ui.label(RichText::new(t("The board reported no processors.")).color(DIM()));
        }
        for (i, c) in cpus.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            ui.label(RichText::new(c.get("SOCKET")).family(semibold()).color(TEXT()));
            row(ui, t("Processor"), c.get("VER"));
            row(ui, t("Speed"), c.get("SPEED"));
            row(ui, t("Cores (active)"), &format!("{} ({})", c.get("CORE"), c.get("CORE_ENABLED")));
            row(ui, t("Manufacturer"), c.get("MANUFACTURER"));
        }
    });
    ui.add_space(12.0);

    let dimms = x.all("DIMM");
    card(ui, &crate::tr!("Memory ({n} modules)", n = dimms.len()), |ui| {
        let cols = [t("Slot"), t("Size"), t("Speed"), t("Max speed"), t("Manufacturer"), t("Part number"), t("Serial")];
        egui::Grid::new("dimms").striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
            for c in cols {
                ui.label(RichText::new(c).color(DIM()).size(11.5));
            }
            ui.end_row();
            for d in &dimms {
                ui.label(RichText::new(d.get("LOCATION")).family(semibold()));
                ui.label(d.get("SIZE"));
                ui.label(d.get("CFG_SPEED"));
                ui.label(d.get("SPEED"));
                ui.label(d.get("MANUFACTURER"));
                ui.label(d.get("PN"));
                ui.label(d.get("SN"));
                ui.end_row();
            }
        });
    });

    let psus = x.all("PowerSupply");
    if !psus.is_empty() {
        ui.add_space(12.0);
        card(ui, &crate::tr!("Power supplies ({n})", n = psus.len()), |ui| {
            for (i, p) in psus.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.label(RichText::new(p.get("LOCATION")).family(semibold()));
                for (l, a) in [
                    (t("Device name"), "NAME"),
                    (t("Manufacturer"), "MANUFACTURER"),
                    (t("Part number"), "PN"),
                    (t("Serial number"), "SN"),
                    (t("Revision"), "REV"),
                    (t("Max power"), "MAXPOWER"),
                    (t("Status"), "STATUS"),
                    (t("Type"), "TYPE"),
                    (t("Hot replaceable"), "HOTREP"),
                    (t("Present"), "PRESENT"),
                ] {
                    if p.has(a) {
                        row(ui, l, p.get(a));
                    }
                }
            }
        });
    }
}

fn power_supplies(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, t("Power Supplies"), t("Each power supply slot: its state, input and output, temperatures and fans."));
    let Some(x) = read(ui, sys, w, "Get_PSInfoReadings.XML", "Get_PSInfoReadings.XML", "(0,0)") else { return };
    if ui.button(t("Read again")).clicked() && !sys.demo {
        w.refresh("Get_PSInfoReadings.XML", "Get_PSInfoReadings.XML", "(0,0)");
    }
    ui.add_space(8.0);
    let items = x.all("PSItem");
    let present: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, p)| !matches!(hex_num(p.get("a_b_PS_Status_I2C")), 0 | 0xFF))
        .collect();
    if present.is_empty() {
        card(ui, "", |ui| {
            ui.label(RichText::new(t("This board reports no power supply over its management bus (PMBus).")).color(DIM()));
            ui.label(RichText::new(t("Boards without PMBus power supplies cannot show their readings here.")).color(DIM()).size(11.5));
        });
        return;
    }
    let half = ((ui.available_width() - 12.0) / 2.0).max(260.0);
    for pair in present.chunks(2) {
        ui.horizontal_top(|ui| {
            for (i, p) in pair {
                ui.vertical(|ui| {
                    ui.set_width(half);
                    card(ui, "", |ui| {
                        let status = hex_num(p.get("a_b_PS_Status_I2C"));
                        let (txt, col) = match status {
                            1 => (t("OK"), GREEN()),
                            4 => (t("Battery OK"), GREEN()),
                            2 => (t("Battery failed"), RED()),
                            3 => (t("Power failed"), RED()),
                            0xB => (t("AC lost"), AMBER()),
                            _ => (t("Error"), RED()),
                        };
                        let bbp = hex_num(p.get("psType")) == 4;
                        ui.horizontal(|ui| {
                            let title = if bbp { crate::tr!("Slot {n} · Battery module", n = i + 1) } else { crate::tr!("Slot {n} · Power supply", n = i + 1) };
                            ui.label(RichText::new(title).size(13.5).family(semibold()));
                            pill(ui, txt, col);
                        });
                        ui.add_space(6.0);
                        if bbp {
                            row(ui, t("Module"), p.get("name"));
                            row(ui, t("Temperature"), &format!("{} °C", hex_num(p.get("temp"))));
                            row(ui, t("Remaining energy"), &format!("{} %", hex_num(p.get("remainEnergy"))));
                            row(ui, t("Voltage"), &format!("{:.3} V", hex_num(p.get("wVoltage")) as f64 / 1000.0));
                            let mut c = hex_num(p.get("wCurrent"));
                            if c & 0x8000 != 0 {
                                c -= 0x10000;
                            }
                            row(ui, t("Current"), &format!("{} mA", c * 10));
                            row(ui, t("Cycle count"), &format!("{}", hex_num(p.get("wCycleCount")) * 10));
                        } else {
                            let ac_w = hex_num(p.get("acInPower"));
                            let dc_w = hex_num(p.get("dcOutPower"));
                            ui.horizontal(|ui| {
                                big_number(ui, &format!("{ac_w}"), t("W in"));
                                ui.add_space(18.0);
                                big_number(ui, &format!("{dc_w}"), t("W out"));
                                if ac_w > 0 && dc_w > 0 {
                                    ui.add_space(18.0);
                                    big_number(ui, &format!("{:.0}", dc_w as f64 * 100.0 / ac_w as f64), t("% efficient"));
                                }
                            });
                            ui.add_space(6.0);
                            row(ui, t("Serial number"), p.get("name"));
                            row(ui, t("AC input"), &format!("{} V · {:.2} A", hex_num(p.get("acInVoltage")), hex_num(p.get("acInCurrent")) as f64 / 1000.0));
                            row(ui, t("DC 12 V output"), &format!("{:.1} V · {:.2} A", hex_num(p.get("dc12OutVoltage")) as f64 / 10.0, hex_num(p.get("dc12OutCurrent")) as f64 / 1000.0));
                            let t1 = hex_num(p.get("temp1"));
                            let t2 = hex_num(p.get("temp2"));
                            row(ui, t("Temperatures"), &format!("{t1} °C · {t2} °C"));
                            row(ui, t("Fans"), &format!("{} · {} RPM", hex_num(p.get("fan1")), hex_num(p.get("fan2"))));
                        }
                    });
                });
                ui.add_space(12.0);
            }
        });
        ui.add_space(12.0);
    }
}

fn big_number(ui: &mut egui::Ui, value: &str, unit: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(value).size(24.0).family(semibold()).color(TEXT()));
        ui.label(RichText::new(unit).size(11.0).color(DIM()));
    });
}

fn power_consumption(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, t("Power Consumption"), t("Power drawn by the whole server, as the board measures it. Updated every minute."));
    let key = "POWER_CONSUMPTION.XML";
    if !sys.demo && w.when.get(key).map(|t| t.elapsed().as_secs() >= 60).unwrap_or(false) && !w.busy(key) {
        w.refresh(key, key, "(0,0)");
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
    let Some(x) = read(ui, sys, w, key, key, "(0,0)") else { return };
    let watts = |v: &str| {
        let n = parse_num(v);
        if n == 65535 { 0 } else { n }
    };
    let p = x.first("POWER").cloned().unwrap_or_default();
    let peak = x.first("PEAK").cloned().unwrap_or_default();
    let now = watts(peak.get("Current"));
    if now == 0 && p.num("HAVERAGE") == 0 && x.all("FMINS0").is_empty() {
        card(ui, "", |ui| {
            ui.label(RichText::new(t("This board does not measure the server's power consumption.")).color(DIM()));
        });
        return;
    }
    ui.horizontal(|ui| {
        for (value, label) in [
            (now, t("W now")),
            (watts(p.get("HAVERAGE")), t("W average, last hour")),
            (watts(p.get("DAVERAGE")), t("W average, 24 h")),
            (watts(p.get("WAVERAGE")), t("W average, 7 days")),
        ] {
            card_small(ui, &value.to_string(), label);
            ui.add_space(10.0);
        }
    });
    ui.add_space(12.0);

    let range = *w.tab.get("pwc-range").unwrap_or(&0);
    card(ui, "", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("History")).size(13.5).family(semibold()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let items = [(t("Last hour"), true), (t("Last day"), true), (t("Last week"), true)];
                if let Some(i) = theme::segmented(ui, &items, range) {
                    w.tab.insert("pwc-range", i);
                }
            });
        });
        ui.add_space(8.0);
        let (prefix, n, step, unit) = match range {
            0 => ("FMINS", 12, 5.0, "min"),
            1 => ("HOUR", 24, 1.0, "h"),
            _ => ("DAY", 14, 12.0, "h"),
        };
        let mut pts: Vec<(f32, f32, f32, f32)> = Vec::new(); // (x, min, avg, max)
        if let Some(e) = x.first("NOW") {
            pts.push((0.0, watts(e.get("MIN")) as f32, watts(e.get("AVR")) as f32, watts(e.get("MAX")) as f32));
        }
        for i in 0..n {
            if let Some(e) = x.first(&format!("{prefix}{i}")) {
                pts.push((-(i as f32 + 1.0) * step, watts(e.get("MIN")) as f32, watts(e.get("AVR")) as f32, watts(e.get("MAX")) as f32));
            }
        }
        power_chart(ui, &pts, unit);
    });
    ui.add_space(12.0);
    card(ui, t("Minimum and maximum"), |ui| {
        egui::Grid::new("pwc").striped(true).spacing([24.0, 6.0]).show(ui, |ui| {
            for h in ["", t("Last hour"), t("Past 24 h"), t("Past 7 days")] {
                ui.label(RichText::new(h).color(DIM()).size(11.5));
            }
            ui.end_row();
            for (label, k, t) in [(t("Minimum"), "MINIMUM", "MINTIME"), (t("Maximum"), "MAXIMUM", "MAXTIME")] {
                ui.label(RichText::new(label).family(semibold()));
                for span in ["H", "D", "W"] {
                    let v = watts(p.get(&format!("{span}{k}")));
                    let when = p.get(&format!("{span}{t}"));
                    ui.label(format!("{v} W  {}", if when.is_empty() { String::new() } else { format!("· {when}") }));
                }
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        row(ui, t("Highest peak"), &format!("{} W  · {}", watts(peak.get("MAX")), peak.get("PMAXTIME")));
        row(ui, t("Lowest peak"), &format!("{} W  · {}", watts(peak.get("MIN")), peak.get("PMINTIME")));
        if let Some(b) = x.first("BBP") {
            let secs = b.num("TIMEOUT");
            let text = if secs != 0 {
                format!("{secs} s")
            } else if b.num("BBPSUPPORT") == 0 {
                t("no battery in the system").into()
            } else {
                "0 s".into()
            };
            row(ui, t("Battery run time"), &text);
        }
    });
}

fn card_small(ui: &mut egui::Ui, value: &str, label: &str) {
    theme::card_frame().inner_margin(egui::Margin::symmetric(18.0, 12.0)).show(ui, |ui| {
        ui.set_min_width(130.0);
        big_number(ui, value, label);
    });
}

/// Min–max band with the average as a line; x is time before now.
fn power_chart(ui: &mut egui::Ui, pts: &[(f32, f32, f32, f32)], unit: &str) {
    let h = 200.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), egui::Sense::hover());
    let p = ui.painter_at(rect);
    if pts.len() < 2 {
        p.text(rect.center(), egui::Align2::CENTER_CENTER, t("Not enough history yet"), egui::FontId::proportional(12.0), DIM());
        return;
    }
    let plot = Rect::from_min_max(rect.min + Vec2::new(44.0, 6.0), rect.max - Vec2::new(8.0, 22.0));
    let xmin = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min);
    let ymax = pts.iter().map(|p| p.3.max(p.2)).fold(0.0, f32::max).max(10.0) * 1.15;
    let to = |x: f32, y: f32| egui::pos2(plot.left() + (x - xmin) / (0.0 - xmin) * plot.width(), plot.bottom() - y / ymax * plot.height());
    let grid = if is_dark() { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(18) };
    for k in 0..=4 {
        let y = ymax * k as f32 / 4.0;
        let a = to(xmin, y);
        p.line_segment([a, egui::pos2(plot.right(), a.y)], Stroke::new(1.0, grid));
        p.text(egui::pos2(plot.left() - 6.0, a.y), egui::Align2::RIGHT_CENTER, format!("{:.0} W", y), egui::FontId::proportional(10.0), DIM());
    }
    let mut sorted = pts.to_vec();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for t in [xmin, xmin / 2.0, 0.0] {
        let a = to(t, 0.0);
        let label = if t == 0.0 { crate::i18n::t("now").to_string() } else { format!("{:.0} {unit}", t) };
        p.text(egui::pos2(a.x, plot.bottom() + 6.0), egui::Align2::CENTER_TOP, label, egui::FontId::proportional(10.0), DIM());
    }
    let accent = Color32::from_rgb(0x5A, 0x82, 0xC0);
    // band
    let mut band: Vec<egui::Pos2> = sorted.iter().map(|q| to(q.0, q.3)).collect();
    band.extend(sorted.iter().rev().map(|q| to(q.0, q.1)));
    for win in sorted.windows(2) {
        let quad = vec![to(win[0].0, win[0].3), to(win[1].0, win[1].3), to(win[1].0, win[1].1), to(win[0].0, win[0].1)];
        p.add(egui::Shape::convex_polygon(quad, accent.gamma_multiply(0.14), Stroke::NONE));
    }
    let avg: Vec<egui::Pos2> = sorted.iter().map(|q| to(q.0, q.2)).collect();
    p.add(egui::Shape::line(avg.clone(), Stroke::new(2.0, accent)));
    for a in avg {
        p.circle_filled(a, 2.5, accent);
    }
    let _ = band;
}

// ---------------------------------------------------------------- Maintenance

pub fn maintenance(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    confirm_window(ui.ctx(), &mut sess.web);
    let items = [
        (t("BMC Reset"), t("Restart the management controller")),
        (t("Remote Console Reset"), t("Restart KVM, mouse, virtual media")),
        (t("Configuration Backup"), t("Save or restore all BMC settings")),
        (t("Factory Default"), t("Put every BMC setting back")),
        (t("Post Snooping"), t("The code the server is booting at")),
        ("NMI", t("Send a diagnostic interrupt")),
        (t("License"), t("Activate a product key")),
        (t("Firmware Update"), t("Install new BMC firmware")),
        (t("BIOS Update"), t("Needs the board's licence")),
    ];
    let demo = sys.demo;
    let mut state = (sys, sess);
    nav_page(ui, &mut state, |s| &mut s.1.web, "maintenance", &items, |ui, (sys, sess), sel| {
        if demo && sel != 4 {
            ui.label(RichText::new(t("Sample system: these actions need a real board.")).color(DIM()).size(11.5));
            ui.add_space(6.0);
        }
        if sel == 7 {
            return crate::fwupdate::page(ui, sys, sess);
        }
        if sel == 8 {
            return crate::biosupdate::page(ui, sys, sess);
        }
        let sys: &System = sys;
        let w = &mut sess.web;
        match sel {
            0 => bmc_reset(ui, w, demo),
            1 => kvm_reset(ui, sys, w),
            2 => config_backup(ui, w, demo),
            3 => factory_default(ui, w, demo),
            4 => post_snooping(ui, sys, w),
            5 => nmi(ui, w, demo),
            _ => license(ui, sys, w, demo),
        }
    });
}

fn bmc_reset(ui: &mut egui::Ui, w: &mut WebState, demo: bool) {
    heading(ui, t("BMC Reset"), t("Restarts the management controller. The server itself keeps running."));
    card(ui, "", |ui| {
        ui.label(t("The controller is unreachable for about a minute while it restarts. Every session to it (this one, the web page, remote consoles) closes; connect again afterwards."));
        ui.add_space(12.0);
        if danger(ui, t("Restart BMC"), !demo && !w.busy("bmcreset")) {
            w.ask(t("Restart BMC"), t("Restart the management controller now? It will be unreachable for about a minute."), "bmcreset");
        }
        if w.take_confirmed("bmcreset") {
            w.action("bmcreset", &[], |web| {
                web.op("main_bmcreset", &[])?;
                Ok(t("The BMC is restarting. Wait about a minute, then Connect again.").into())
            });
        }
        if w.busy("bmcreset") {
            spinner_line(ui, t("Sending…"));
        }
        note(ui, w);
    });
}

fn kvm_reset(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, t("Remote Console Reset"), t("Restarts the remote console (KVM), its keyboard and mouse, and virtual media. Use it when the console picture freezes or the mouse stops."));
    let ports = read_quiet(sys, w, "GETPORTSINFO.XML", "GETPORTSINFO.XML", "(0,0)");
    let on = ports.as_ref().and_then(|x| x.first("PORT_INFO").map(|p| p.get("IKVM_SERVICE") == "1")).unwrap_or(false);
    card(ui, "", |ui| {
        if ports.is_some() && !on {
            ui.label(RichText::new(t("The remote console service is turned off on this board.")).color(DIM()));
            ui.add_space(8.0);
        }
        if primary(ui, t("Reset remote console"), on && !sys.demo && !w.busy("kvmreset")) {
            w.action("kvmreset", &[], |web| {
                web.op("main_resetkvm", &[])?;
                Ok(t("The remote console was reset. Open it again in a few seconds.").into())
            });
        }
        if w.busy("kvmreset") {
            spinner_line(ui, t("Resetting…"));
        }
        note(ui, w);
    });
}

fn factory_default(ui: &mut egui::Ui, w: &mut WebState, demo: bool) {
    heading(ui, t("Factory Default"), t("Puts every BMC setting back as it left the factory: network, users, alerts, everything."));
    card(ui, "", |ui| {
        ui.label(RichText::new(t("The BMC's IP address may change and its users and passwords are reset, so this app may lose the connection for good. Save a configuration backup first.")).color(AMBER()));
        ui.add_space(12.0);
        if danger(ui, t("Restore factory defaults"), !demo && !w.busy("factory")) {
            w.ask(
                t("Restore factory defaults"),
                t("This may change the BMC's IP address and resets its users and passwords; you may lose the connection. The BMC restarts afterwards. Continue?"),
                "factory",
            );
        }
        if w.take_confirmed("factory") {
            w.action("factory", &[], |web| {
                not_upgrading(web)?;
                web.op("main_factorydefault", &[])?;
                Ok(t("Factory defaults restored. The BMC restarts; wait about a minute and connect again (its address may have changed).").into())
            });
        }
        if w.busy("factory") {
            spinner_line(ui, t("Restoring…"));
        }
        note(ui, w);
    });
}

fn config_backup(ui: &mut egui::Ui, w: &mut WebState, demo: bool) {
    heading(ui, t("Configuration Backup"), t("Saves all BMC settings to a file on this computer, or loads them back from one."));
    card(ui, t("Save"), |ui| {
        ui.label(t("Downloads the BMC's settings as a .bin file."));
        ui.add_space(10.0);
        if primary(ui, t("Save to file…"), !demo && !w.busy("saveconf")) {
            w.spawn("saveconf", &[], |web| {
                web.op("main_saveipmi", &[])?;
                let r = web.redirect("save_config.bin", Some("file"))?;
                if r.status != 200 || r.body.is_empty() || r.content_type.contains("html") {
                    return Err(t("the board did not hand out its configuration file").into());
                }
                Ok(Done::Bytes(r.body))
            });
        }
        if w.busy("saveconf") {
            spinner_line(ui, t("Reading the configuration from the board…"));
        }
        if let Some(bytes) = w.bytes.remove("saveconf") {
            let host = w.web.as_ref().map(|x| x.host().replace([':', '.'], "-")).unwrap_or_default();
            let name = format!("bmc-config-{host}-{}.bin", chrono::Local::now().format("%Y%m%d-%H%M"));
            match rfd::FileDialog::new().set_file_name(&name).add_filter(t("BMC configuration"), &["bin"]).save_file() {
                Some(path) => match std::fs::write(&path, &bytes) {
                    Ok(()) => w.note = Some((true, crate::tr!("Saved {bytes} bytes to {path}", bytes = bytes.len(), path = path.display()))),
                    Err(e) => w.note = Some((false, crate::tr!("Could not write the file: {e}", e = e))),
                },
                None => w.note = Some((false, t("Not saved.").into())),
            }
        }
    });
    ui.add_space(12.0);
    card(ui, t("Restore"), |ui| {
        ui.label(t("Loads settings from a .bin file saved earlier. The BMC restarts afterwards and may come back on another address."));
        ui.add_space(10.0);
        if secondary(ui, t("Restore from file…"), !demo && !w.busy("reloadconf")) {
            if let Some(path) = rfd::FileDialog::new().add_filter(t("BMC configuration"), &["bin"]).pick_file() {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                match std::fs::read(&path) {
                    Ok(b) if b.len() > 1024 * 1024 => w.note = Some((false, t("The file is larger than 1 MB; it is not a BMC configuration.").into())),
                    Ok(_) if !name.ends_with(".bin") => w.note = Some((false, t("The configuration file must end with .bin").into())),
                    Ok(b) => {
                        w.form.insert("reload-path".into(), path.display().to_string());
                        w.bytes.insert("reload-file".into(), b);
                        w.ask(t("Restore configuration"), &crate::tr!("Load the settings from {name}? The BMC restarts and may come back on another address.", name = name), "reloadconf");
                    }
                    Err(e) => w.note = Some((false, crate::tr!("Could not read the file: {e}", e = e))),
                }
            }
        }
        if w.take_confirmed("reloadconf") {
            if let Some(data) = w.bytes.remove("reload-file") {
                let name = w.form.get("reload-path").cloned().unwrap_or_default();
                let fname = std::path::Path::new(&name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("config.bin".into());
                w.action("reloadconf", &[], move |web| {
                    not_upgrading(web)?;
                    let r = web.upload("/cgi/load_IPMI_preserve_config.cgi", &[], "form1", &fname, &data)?;
                    match r.cookie("RELOAD").as_deref() {
                        Some("0") => Err(t("The board refused the file: it says the configuration file is damaged.").into()),
                        _ if r.status >= 400 => Err(crate::tr!("The board refused the file (HTTP {status}).", status = r.status)),
                        _ => Ok(t("Configuration loaded. The BMC restarts; wait about a minute and connect again.").into()),
                    }
                });
            }
        }
        if w.busy("reloadconf") {
            spinner_line(ui, t("Uploading…"));
        }
    });
    note(ui, w);
}

fn post_snooping(ui: &mut egui::Ui, sys: &System, w: &mut WebState) {
    heading(ui, t("Post Snooping"), t("The last power-on self-test (POST) code the BIOS reported. A code that stays put while the server will not boot tells you where it is stuck."));
    let key = "SNOOPING.XML";
    let live = *w.tab.get("snoop-live").unwrap_or(&0) == 1;
    if live && !sys.demo && !w.busy(key) && w.when.get(key).map(|t| t.elapsed().as_millis() >= 2000).unwrap_or(true) {
        w.refresh(key, key, "(0,0)");
    }
    if live {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    let x = read(ui, sys, w, key, key, "(0,0)");
    card(ui, "", |ui| {
        let code = x
            .as_ref()
            .and_then(|x| x.first("POST").map(|p| p.get("CODE").to_string()))
            .unwrap_or_default();
        ui.vertical_centered(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(if code.is_empty() { "—" } else { &code }).size(54.0).family(semibold()).monospace().color(TEXT()));
            ui.label(RichText::new(t("POST code")).color(DIM()));
            ui.add_space(6.0);
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if secondary(ui, t("Refresh"), !sys.demo && !w.busy(key)) {
                w.refresh(key, key, "(0,0)");
            }
            let mut on = live;
            if ui.checkbox(&mut on, t("Follow live (every 2 s)")).changed() {
                w.tab.insert("snoop-live", on as usize);
            }
        });
    });
}

fn nmi(ui: &mut egui::Ui, w: &mut WebState, demo: bool) {
    heading(ui, t("NMI"), t("Sends a non-maskable interrupt to the server. Operating systems usually answer it with a crash dump; use it to diagnose a server that hangs."));
    card(ui, "", |ui| {
        ui.label(RichText::new(t("Most operating systems stop or restart on an NMI.")).color(AMBER()));
        ui.add_space(12.0);
        if danger(ui, t("Send NMI"), !demo && !w.busy("nmi")) {
            w.ask(t("Send NMI"), t("Send a non-maskable interrupt to the server now?"), "nmi");
        }
        if w.take_confirmed("nmi") {
            w.action("nmi", &[], |web| {
                web.op("misc_nmi", &[])?;
                Ok(t("NMI sent.").into())
            });
        }
        note(ui, w);
    });
}

/// The product key's 24 hexadecimal digits, found in whatever was typed or
/// pasted: a bare key, one with dashes or spaces, or a line such as
/// "Product key: 1A2B-…". Anything else keeps its letters and digits (so a
/// mistyped character is shown, not silently dropped), at most 24.
fn key_digits(raw: &str) -> String {
    let tokens: Vec<&str> = raw.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let hex = |t: &str| t.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(t) = tokens.iter().find(|t| t.len() == 24 && hex(t)) {
        return t.to_ascii_uppercase();
    }
    if let Some(win) = tokens.windows(6).find(|w| w.iter().all(|t| t.len() == 4 && hex(t))) {
        return win.concat().to_ascii_uppercase();
    }
    tokens.concat().to_ascii_uppercase().chars().take(24).collect()
}

/// `digits` in groups of four: `1A2B-3C4D-…`.
fn key_grouped(digits: &str) -> String {
    let c: Vec<char> = digits.chars().collect();
    c.chunks(4).map(|g| g.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// What the board said to the key: `Some(true)` accepted, `Some(false)`
/// refused, `None` when the answer carries no verdict. The board's own page
/// reads the `CHECK` attribute of `BIOS_LINCENSE` (sic).
fn license_verdict(x: &Xml) -> Option<bool> {
    let e = x.items.iter().find(|e| e.has("CHECK"))?;
    match e.get("CHECK").trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Whether the board's licence is active, from one of its own pages that
/// depend on it (`misc_license`, `main_bios_upload`): the board writes the
/// call `license_activated ()` or `license_unactivated ()` into the page's
/// `PageInit`. `None` when the page has neither.
pub(crate) fn license_active(page: &str) -> Option<bool> {
    let init = page.find("function PageInit").map(|i| &page[i..])?;
    // PageInit's body only: up to the next function.
    let body = init[17..].find("function ").map(|j| &init[..17 + j]).unwrap_or(init);
    if body.contains("license_unactivated") {
        Some(false)
    } else if body.contains("license_activated") {
        Some(true)
    } else {
        None
    }
}

/// Reads the licence state into the `lic-status` answer (`LICENSE@ACTIVE`
/// "1", "0" or "" when the page does not say).
pub(crate) fn read_license_status(w: &mut WebState, demo: bool) {
    let make = |v: Option<bool>| {
        let mut e = crate::web::Element { tag: "LICENSE".into(), ..Default::default() };
        e.attrs.insert("ACTIVE".into(), match v { Some(true) => "1", Some(false) => "0", None => "" }.into());
        Xml { items: vec![e] }
    };
    if demo {
        if !w.xml.contains_key("lic-status") {
            w.xml.insert("lic-status".into(), make(Some(false)));
        }
        return;
    }
    if w.xml.contains_key("lic-status") || w.busy("lic-status") || w.errors.contains_key("lic-status") {
        return;
    }
    w.spawn("lic-status", &[], move |web| {
        let page = web.redirect("misc_license", None)?;
        Ok(Done::Xml(make(license_active(&page.text()))))
    });
}

fn license(ui: &mut egui::Ui, sys: &System, w: &mut WebState, demo: bool) {
    heading(ui, t("License"), t("A Supermicro product key unlocks extra BMC features such as BIOS update from the web and RAID management."));
    read_license_status(w, demo);
    card(ui, t("This board"), |ui| {
        ui.label(RichText::new(t("Supermicro makes the key for one BMC MAC address: give them this one when you buy it.")).color(DIM()));
        ui.add_space(8.0);
        let Some(x) = read(ui, sys, w, "GENERIC_INFO.XML", "GENERIC_INFO.XML", "(0,0)") else { return };
        let mac = x.first("GENERIC").map(|g| g.get("BMC_MAC").trim().to_ascii_uppercase()).unwrap_or_default();
        // A row as tall as the button, so the text sits on its middle.
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let label = ui.label(RichText::new(t("BMC MAC address")).color(DIM()));
            ui.add_space((150.0 - label.rect.width()).max(12.0));
            if mac.is_empty() {
                ui.label(RichText::new(t("The board did not report it.")).color(AMBER()));
            } else {
                ui.add(egui::Label::new(RichText::new(&mac).monospace().size(15.0).color(TEXT())).selectable(true));
                ui.add_space(8.0);
                let copied_at = ui.ctx().data(|d| d.get_temp::<f64>(egui::Id::new("lic-mac-copied")));
                let now = ui.input(|i| i.time);
                let recently = copied_at.is_some_and(|t| now - t < 1.5);
                if ui.add(egui::Button::new(if recently { t("Copied") } else { t("Copy") }).min_size(Vec2::new(72.0, 32.0))).clicked() {
                    ui.ctx().copy_text(mac.clone());
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lic-mac-copied"), now));
                }
                if recently {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
        });
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let label = ui.label(RichText::new(t("Licence")).color(DIM()));
            ui.add_space((150.0 - label.rect.width()).max(12.0));
            match w.xml.get("lic-status").and_then(|x| x.first("LICENSE")).map(|e| e.get("ACTIVE").to_string()) {
                Some(a) if a == "1" => pill(ui, t("Activated"), GREEN()),
                Some(a) if a == "0" => pill(ui, t("Not activated"), DIM()),
                Some(_) => {
                    ui.label(RichText::new(t("The board's page does not say.")).color(AMBER()));
                }
                None if w.busy("lic-status") => {
                    ui.spinner();
                }
                None => {
                    let e = w.errors.get("lic-status").cloned().unwrap_or_default();
                    ui.label(RichText::new(crate::tr!("Could not read it: {e}", e = e)).color(RED()));
                    if ui.button(t("Try again")).clicked() {
                        w.errors.remove("lic-status");
                    }
                }
            }
        });
    });
    ui.add_space(12.0);
    let active = w.xml.get("lic-status").and_then(|x| x.first("LICENSE")).is_some_and(|e| e.get("ACTIVE") == "1");
    card(ui, t("Product key"), |ui| {
        if active {
            ui.label(RichText::new(t("This board is already licensed. Enter a key here only to add another licence.")).color(DIM()));
            ui.add_space(8.0);
        }
        let mut paste = false;
        let mut clear = false;
        let digits = {
            let f = w.field("lic", String::new);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // As tall as the buttons beside it, the placeholder faint so it
                // does not read as a filled-in key.
                let mut out = egui::TextEdit::singleline(f)
                    .hint_text(RichText::new(t("XXXX-XXXX-XXXX-XXXX-XXXX-XXXX")).monospace().size(15.0).color(DIM().gamma_multiply(0.6)))
                    .font(egui::FontId::monospace(15.0))
                    .desired_width(300.0)
                    .min_size(Vec2::new(300.0, 32.0))
                    .margin(Vec2::new(10.0, 6.0))
                    .vertical_align(egui::Align::Center)
                    .show(ui);
                if out.response.changed() {
                    // Regroup as typed or pasted, and keep the cursor at the end.
                    let tidy = key_grouped(&key_digits(f));
                    if tidy != *f {
                        *f = tidy;
                        let end = egui::text::CCursor::new(f.chars().count());
                        out.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                        out.state.store(ui.ctx(), out.response.id);
                    }
                }
                let small = |ui: &mut egui::Ui, text: &str, on: bool| ui.add_enabled(on, egui::Button::new(text).min_size(Vec2::new(72.0, 32.0))).clicked();
                paste = small(ui, t("Paste"), true);
                clear = small(ui, t("Clear"), !f.is_empty());
            });
            key_digits(f)
        };
        if paste {
            match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(t) => *w.field("lic", String::new) = key_grouped(&key_digits(&t)),
                Err(_) => w.note = Some((false, t("The clipboard has no text to paste.").into())),
            }
        }
        if clear {
            w.form.remove("lic");
            w.note = None;
        }

        let bad: Vec<char> = digits.chars().filter(|c| !c.is_ascii_hexdigit()).collect();
        let complete = digits.len() == 24 && bad.is_empty();
        ui.add_space(4.0);
        let hint = if !bad.is_empty() {
            let mut shown: Vec<char> = bad.clone();
            shown.dedup();
            let chars = shown.iter().map(|c| format!("“{c}”")).collect::<Vec<_>>().join(", ");
            Some((crate::tr!("A product key has only 0–9 and A–F; this one has {chars}.", chars = chars), RED()))
        } else if digits.is_empty() {
            Some((t("Type or paste the 24-character key; dashes and spaces are optional.").to_string(), DIM()))
        } else if digits.len() < 24 {
            Some((crate::tr!("{n} of 24 characters.", n = digits.len()), DIM()))
        } else {
            None
        };
        if let Some((text, color)) = hint {
            ui.label(RichText::new(text).color(color).size(11.5));
        }

        ui.add_space(10.0);
        if primary(ui, t("Activate"), complete && !demo && !w.busy("license")) {
            let groups: Vec<String> = digits.as_bytes().chunks(4).map(|g| String::from_utf8_lossy(g).into_owned()).collect();
            w.action("license", &["lic-status"], move |web| {
                let stamp = chrono::Local::now().format("%a %b %d %Y %H:%M:%S").to_string();
                let mut params = format!("op=BIOS_LINCENSE_ACTIVATE.XML&r=(0,0)&time_stamp={}", crate::web::url_encode(&stamp));
                for (i, k) in groups.iter().enumerate() {
                    params.push_str(&format!("&bioskey{i}={}", crate::web::url_encode(k)));
                }
                let x = web.ipmi_raw(&params)?;
                if x.is_empty() {
                    return Err(t("The board gave no answer to the key.").into());
                }
                match license_verdict(&x) {
                    Some(true) => Ok(t("Key accepted. The licensed features are now available.").into()),
                    Some(false) => Err(t("The board refused this key. Check that it was bought for this board's BMC MAC address and typed correctly.").into()),
                    None => Ok(t("Key sent, but the board's answer does not say whether it was accepted. The licensed features appear once it is.").into()),
                }
            });
        }
        match &w.note {
            // No verdict from the board is not a success: say so in amber.
            // The note shown when the answer does not say whether the key took.
            Some((true, t)) if t == crate::i18n::t("Key sent, but the board's answer does not say whether it was accepted. The licensed features appear once it is.") => {
                ui.add_space(8.0);
                ui.label(RichText::new(t).color(AMBER()));
            }
            _ => note(ui, w),
        }
    });
}

#[cfg(test)]
mod license_tests {
    use super::*;

    #[test]
    fn key_from_paste() {
        assert_eq!(key_digits("1a2b-3c4d-5e6f-7a8b-9c0d-1e2f"), "1A2B3C4D5E6F7A8B9C0D1E2F");
        assert_eq!(key_digits("Product key: 1A2B 3C4D 5E6F 7A8B 9C0D 1E2F\n"), "1A2B3C4D5E6F7A8B9C0D1E2F");
        assert_eq!(key_digits("key=1a2b3c4d5e6f7a8b9c0d1e2f"), "1A2B3C4D5E6F7A8B9C0D1E2F");
        assert_eq!(key_digits("sdsa-sada"), "SDSASADA");
        assert_eq!(key_grouped("1A2B3C4D5"), "1A2B-3C4D-5");
    }

    #[test]
    fn status_from_page() {
        let page = |call: &str| format!("<script>function PageInit() {{\n a = 1;\n {call}\n }}\n function license_activated() {{ x }}\n function license_unactivated() {{ y }}</script>");
        assert_eq!(license_active(&page("license_activated ()")), Some(true));
        assert_eq!(license_active(&page("license_unactivated ()")), Some(false));
        assert_eq!(license_active(&page("")), None);
        assert_eq!(license_active("<html>no script</html>"), None);
    }

    #[test]
    fn verdict() {
        assert_eq!(license_verdict(&Xml::parse(r#"<IPMI><BIOS_LINCENSE CHECK="1"/></IPMI>"#)), Some(true));
        assert_eq!(license_verdict(&Xml::parse(r#"<IPMI><BIOS_LINCENSE CHECK="0"/></IPMI>"#)), Some(false));
        assert_eq!(license_verdict(&Xml::parse("<IPMI/>")), None);
    }
}

// ---------------------------------------------------------------- samples

/// Answers for the sample systems (no board behind them).
pub(crate) fn sample(op: &str) -> &'static str {
    crate::web_samples::page(op)
}

/// (LAN number, attribute) of the board's LAN MAC addresses. The board's
/// own page numbers them from 1 (`MB_MAC_ADDR1` is LAN1, as firmware 01.8x
/// sends); some boards start at `MB_MAC_ADDR` for LAN1 instead.
fn lan_mac_attrs(n: usize, has: impl Fn(&str) -> bool) -> Vec<(usize, String)> {
    let from_one = n > 0 && has(&format!("MB_MAC_ADDR{n}"));
    (1..=n)
        .map(|lan| {
            let attr = match (from_one, lan) {
                (true, _) => format!("MB_MAC_ADDR{lan}"),
                (false, 1) => "MB_MAC_ADDR".to_string(),
                (false, _) => format!("MB_MAC_ADDR{}", lan - 1),
            };
            (lan, attr)
        })
        .collect()
}

#[cfg(test)]
mod lan_mac_tests {
    use super::lan_mac_attrs;

    #[test]
    fn lan_macs_follow_the_boards_numbering() {
        // Firmware 01.82: MB_MAC_ADDR1, MB_MAC_ADDR2.
        let new = |a: &str| a == "MB_MAC_ADDR1" || a == "MB_MAC_ADDR2";
        assert_eq!(lan_mac_attrs(2, new), vec![(1, "MB_MAC_ADDR1".into()), (2, "MB_MAC_ADDR2".into())]);
        // Boards that start at MB_MAC_ADDR.
        let old = |a: &str| a == "MB_MAC_ADDR" || a == "MB_MAC_ADDR1";
        assert_eq!(lan_mac_attrs(2, old), vec![(1, "MB_MAC_ADDR".into()), (2, "MB_MAC_ADDR1".into())]);
        assert!(lan_mac_attrs(0, new).is_empty());
    }
}
