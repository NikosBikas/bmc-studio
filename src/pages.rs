//! The pages of a session: Login, Event Log, Sensors, IPMI Device.

use crate::i18n::t;
use eframe::egui::{self, Rect, RichText, Stroke, Vec2};
use crate::model::{self, Kind, Status, System};
use crate::theme::{self, *};
use crate::Session;

pub fn login(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    if !sess.logged_in {
        connect_card(ui, sys, sess);
        return;
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(18.0);
        // One left-aligned form: system facts, then the sign-in fields, on a
        // shared 150-pixel label column.
        theme::kv(ui, t("System Name"), &sys.name);
        ui.add_space(4.0);
        theme::kv(ui, t("IP Address"), &sys.ip);
        ui.add_space(4.0);
        theme::kv(ui, t("Description"), &sys.description);
        ui.add_space(14.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                theme::form_label(ui, t("Login ID"));
                ui.add(
                    egui::TextEdit::singleline(&mut sess.login_id)
                        .desired_width(180.0)
                        .char_limit(16),
                );
            });
            ui.horizontal(|ui| {
                theme::form_label(ui, t("Password"));
                ui.add(
                    egui::TextEdit::singleline(&mut sess.password)
                        .password(true)
                        .desired_width(180.0)
                        .char_limit(20),
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(150.0);
                ui.checkbox(&mut sess.save_credentials, t("save ID and Password"));
            });
            ui.horizontal(|ui| {
                ui.add_space(150.0);
                ui.checkbox(&mut sess.use_rakp, t("use SMC RAKP"))
                    .on_hover_text(t(
                        "SMC RAKP should be enabled only if the BMC has SMC RAKP enabled, otherwise the connection will fail.",
                    ));
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(150.0);
                let login = ui.add_sized(
                    [96.0, 32.0],
                    egui::Button::new(RichText::new(t("Login")).strong().color(egui::Color32::WHITE)).fill(SELECT()),
                );
                let logout = ui.add_enabled(
                    sess.logged_in,
                    egui::Button::new(t("Logout")).min_size(Vec2::new(96.0, 32.0)),
                );
                if login.clicked() {
                    start_login(sys, sess);
                }
                if logout.clicked() {
                    sign_out(sess);
                }
            });
        });
        ui.add_space(18.0);
        if sess.logged_in {
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("CONNECTED")).color(GREEN()).strong());
                ui.label(crate::tr!("Privilege: {privilege}", privilege = crate::i18n::t_owned(&sess.privilege)));
            });
            theme::kv(ui, t("IPMI Version"), &sys.bmc.ipmi_rev);
            // The suite the original starts with: CipherSuite id 3
            // (RAKP-HMAC-SHA1, HMAC-SHA1-96, AES-CBC-128), from
            // IPMIInterfaceConfig.<init>.
            let suite = crate::mechanics::DEFAULT_CIPHER_SUITE;
            let line = crate::mechanics::cipher_suite(suite)
                .map(|s| s.line())
                .unwrap_or_else(|| suite.to_string());
            theme::kv(ui, t("Cipher Suite"), &line);
            theme::kv(
                ui,
                t("Session"),
                &crate::tr!(
                    "RMCP+ active, session header payload type {payload_type} (encrypted + authenticated)",
                    payload_type = format!("0x{:02X}", crate::mechanics::PAYLOAD_ENCRYPTED | crate::mechanics::PAYLOAD_AUTHENTICATED)
                ),
            );
            theme::kv(
                ui,
                t("BMC key (KG)"),
                &crate::tr!(
                    "default {bytes} bytes; privilege {level} = {name}",
                    bytes = crate::mechanics::DEFAULT_KG.len(),
                    level = crate::mechanics::DEFAULT_PRIVILEGE,
                    name = crate::i18n::t_owned(&crate::mechanics::privilege_name(crate::mechanics::DEFAULT_PRIVILEGE).to_string())
                ),
            );
            theme::kv(
                ui,
                t("RMCP Port"),
                &format!(
                    "UDP {}",
                    crate::ipmi::explicit_port(&sys.ip).map(|(_, p)| p).unwrap_or(crate::mechanics::DEFAULT_RMCP_PORT)
                ),
            );
            theme::kv(
                ui,
                t("Timeout / retry"),
                &crate::tr!(
                    "{secs} s, {retries} retries (Configure → Timeout)",
                    secs = crate::mechanics::timeout_secs(),
                    retries = crate::mechanics::retries()
                ),
            );
            theme::kv(ui, t("BMC Firmware"), &sys.bmc.fw_rev);
        } else {
            if sess.break_icon {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("BREAK")).color(RED()).strong());
                    ui.label(RichText::new(&sess.status).color(RED()));
                });
            }
            ui.label(
                RichText::new(t(
                    "Sample systems in this build accept LOGIN ID ADMIN and PASSWORD ADMIN.",
                ))
                .color(DIM())
                .size(11.5),
            );
        }
    });
}

/// "Reading from the board…" with a spinner while a background read runs.
fn reading_note(ui: &mut egui::Ui, sess: &Session) {
    if crate::pages2::reading(sess) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(t("Reading from the board…")).color(DIM()));
        });
    }
}

pub fn event_log(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    crate::pages2::load_live(sys, sess, "sel", false);
    let live = !sys.demo && (sess.client.is_some() || sess.live_job.is_some());
    reading_note(ui, sess);
    ui.horizontal(|ui| {
        if ui.button(t("Get")).clicked() {
            if live {
                crate::pages2::load_live(sys, sess, "sel", true);
            } else {
                sess.status = t("Get SEL Entry: 1 succeeded").into();
            }
        }
        if ui.button(t("Refresh")).clicked() {
            if live {
                crate::pages2::load_live(sys, sess, "sel", true);
            } else {
                model::jitter_now(&mut sys.bmc);
                sess.status = t("Get SEL Info succeeded").into();
            }
        }
        if ui.button(t("Save")).clicked() {
            match crate::export_sel(sys, sess) {
                Ok(path) => sess.status = crate::tr!("Event Log Export done: {path}", path = path),
                Err(e) => sess.status = crate::tr!("Can't save to file! {error}", error = e),
            }
        }
        if ui.button(t("Delete")).clicked() {
            if live {
                crate::live::start_action(sys, sess, t("Clearing the event log"), t("Unable to clear System Event Log"), Box::new(crate::live::clear_sel));
            } else if !sys.bmc.sel.is_empty() {
                sys.bmc.sel.clear();
                sys.bmc.sel_recent_erased = chrono::Local::now()
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string();
                sess.status = t("Clear System Event Log done").into();
            } else {
                sess.status = t("Unable to clear System Event Log").into();
            }
        }
        ui.separator();
        ui.label(RichText::new(t("Event Type")).color(DIM()));
        ui.radio_value(&mut sess.sel_maintenance, false, t("Health event"));
        ui.radio_value(&mut sess.sel_maintenance, true, t("Maintenance event"));
    });
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        cols[0].vertical(|ui| {
            ui.label(RichText::new(t("SEL Information")).color(DIM()).size(11.5));
            egui::Grid::new("selinfo")
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(t("SEL Version:")).color(DIM()));
                    ui.label(&sys.bmc.sel_version);
                    ui.end_row();
                    ui.label(RichText::new(t("Total Entries:")).color(DIM()));
                    ui.label(format!(
                        "{}  ",
                        sys.bmc.sel.iter().filter(|e| !e.maintenance).count()
                    ));
                    ui.end_row();
                    ui.label(RichText::new(t("Free Space:")).color(DIM()));
                    ui.label(crate::tr!("{bytes} bytes", bytes = sys.bmc.sel_free_space));
                    ui.end_row();
                });
        });
        cols[1].vertical(|ui| {
            ui.add_space(18.0);
            egui::Grid::new("selinfo2")
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(t("Recent Entry Added:")).color(DIM()));
                    ui.label(&sys.bmc.sel_recent_added);
                    ui.end_row();
                    ui.label(RichText::new(t("Recent Entry Erased:")).color(DIM()));
                    ui.label(&sys.bmc.sel_recent_erased);
                    ui.end_row();
                    ui.label(RichText::new(t("Current SEL Device Timestamp:")).color(DIM()));
                    ui.label(
                        chrono::Local::now()
                            .format("%Y/%m/%d %H:%M:%S %a")
                            .to_string(),
                    );
                    ui.end_row();
                });
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Parameter")).color(DIM()));
        ui.radio_value(&mut sess.sel_range, 0, t("All"));
        ui.radio_value(&mut sess.sel_range, 1, t("From"));
        ui.add(egui::TextEdit::singleline(&mut sess.sel_from).desired_width(40.0));
        ui.label(t("To"));
        ui.add(egui::TextEdit::singleline(&mut sess.sel_to).desired_width(40.0));
        ui.radio_value(&mut sess.sel_range, 2, t("Last"));
        ui.add(egui::TextEdit::singleline(&mut sess.sel_last).desired_width(40.0));
        ui.label(t("event(s)"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !sess.sel_search.is_empty() && ui.small_button("✕").on_hover_text(t("Clear the search")).clicked() {
                sess.sel_search.clear();
            }
            ui.add(
                egui::TextEdit::singleline(&mut sess.sel_search)
                    .hint_text(t("Search events"))
                    .desired_width(180.0),
            );
        });
    });
    ui.add_space(4.0);
    let rows: Vec<model::SelEntry> = sys
        .bmc
        .sel
        .iter()
        .filter(|e| e.maintenance == sess.sel_maintenance)
        .cloned()
        .collect();
    let rows = match sess.sel_range {
        1 => {
            let from = sess.sel_from.trim().parse::<u32>().unwrap_or(1);
            let to = sess.sel_to.trim().parse::<u32>().unwrap_or(u32::MAX);
            rows.into_iter().filter(|e| e.id >= from && e.id <= to).collect()
        }
        2 => {
            let n = sess.sel_last.trim().parse::<usize>().unwrap_or(10);
            let start = rows.len().saturating_sub(n);
            rows[start..].to_vec()
        }
        _ => rows,
    };
    // Search: every word must appear somewhere in the row (any column).
    let words: Vec<String> = sess.sel_search.split_whitespace().map(|w| w.to_lowercase()).collect();
    let total = rows.len();
    let rows: Vec<model::SelEntry> = if words.is_empty() {
        rows
    } else {
        rows.into_iter()
            .filter(|e| {
                let hay = format!("{} {} {} {} {}", e.id, e.severity.text(), e.time, e.sensor_type, e.desc).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    };
    if !words.is_empty() {
        ui.label(RichText::new(crate::tr!("{shown} of {total} events match", shown = rows.len(), total = total)).color(DIM()).size(11.5));
    }
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("seltable")
                .striped(true)
                .num_columns(6)
                .spacing([16.0, 3.0])
                .min_col_width(52.0)
                .show(ui, |ui| {
                    for h in [t("Event"), t("Severity"), t("Date/Time"), t("Sensor Type"), t("Description"), ""] {
                        ui.label(RichText::new(h).strong().size(12.0));
                    }
                    ui.end_row();
                    for e in &rows {
                        ui.label(e.id.to_string());
                        let c = match e.severity {
                            Status::Critical => RED(),
                            Status::Warning => AMBER(),
                            _ => TEXT(),
                        };
                        ui.label(RichText::new(t(e.severity.text())).color(c));
                        ui.label(&e.time);
                        ui.label(&e.sensor_type);
                        ui.label(&e.desc);
                        ui.label("");
                        ui.end_row();
                    }
                });
        });
}

pub fn sensors(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    crate::pages2::load_live(sys, sess, "sensors", false);
    let live = !sys.demo && (sess.client.is_some() || sess.live_job.is_some());
    // "Refresh every N seconds" on a real board: readings only, read in
    // the background so the window never waits on the network.
    if live {
        if sess.live_job.is_none()
            && sess.last_refresh.elapsed().as_secs() >= sess.refresh_secs.max(10)
        {
            sess.last_refresh = std::time::Instant::now();
            crate::live::start_job(sys, sess, "readings");
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    reading_note(ui, sess);
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Sensors")).color(DIM()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt("sensorview")
                .width(130.0)
                .selected_text(if sess.sensor_text { t("Text view") } else { t("Graphic view") })
                .show_ui(ui, |ui| {
                    crate::theme::menu_style(ui);
                    ui.selectable_value(&mut sess.sensor_text, false, t("Graphic view"));
                    ui.selectable_value(&mut sess.sensor_text, true, t("Text view"));
                });
        });
    });
    record_history(sys, sess);
    if sess.show_history {
        history_view(ui, sys, sess);
    } else if sess.sensor_text {
        text_view(ui, sys);
    } else {
        graphic_view(ui, sys, sess);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t("Refresh every"));
        egui::ComboBox::from_id_salt("refreshsecs")
            .width(64.0)
            .selected_text(format!("{}", sess.refresh_secs))
            .show_ui(ui, |ui| {
                crate::theme::menu_style(ui);
                for v in [10_u64, 20, 30, 45, 60, 90, 120] {
                    ui.selectable_value(&mut sess.refresh_secs, v, format!("{}", v));
                }
            });
        ui.label(t("seconds"));
        if ui.button(t("Refresh Now")).clicked() {
            if live {
                sess.last_refresh = std::time::Instant::now();
                // The sensor list is known: only the values are read again.
                if sys.bmc.sensors.is_empty() {
                    crate::pages2::load_live(sys, sess, "sensors", true);
                } else if sess.live_job.is_none() {
                    crate::live::start_job(sys, sess, "readings");
                    sess.status = t("Reading sensor values…").into();
                }
            } else {
                model::jitter_now(&mut sys.bmc);
                sess.status = t("Refreshing sensors' status completed").into();
            }
        }
        if ui.button(t("Save Layout")).clicked() {
            sess.status = t("Layout Configuration saved").into();
        }
        // Supermicro boards keep the intrusion warning until it is cleared.
        let intrusion = sys.bmc.sensors.iter().any(|s| s.name.to_ascii_lowercase().contains("intru"));
        if intrusion && ui.button(t("Clear Chassis Intrusion")).on_hover_text(t("Resets the warning the board keeps after the case was opened.")).clicked() {
            if live {
                crate::live::start_action(
                    sys,
                    sess,
                    t("Clearing chassis intrusion"),
                    t("Could not clear the chassis intrusion"),
                    Box::new(|sys, sess| {
                        let m = crate::live::clear_intrusion(sys, sess)?;
                        let _ = crate::live::refresh_readings(sys, sess);
                        Ok(m)
                    }),
                );
            } else {
                sess.status = t("Chassis intrusion cleared (sample system)").into();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.checkbox(&mut sess.hide_inactive, t("Hide inactive item"));
        ui.add_space(14.0);
        ui.checkbox(&mut sess.show_history, t("Show History"))
            .on_hover_text(t("Each sensor's readings since this session connected (up to a day)."));
    });
}

/// Keeps the current readings in the session's history: whenever they
/// change, and at least once a minute, for up to a day.
pub fn record_history(sys: &System, sess: &mut Session) {
    if sys.bmc.sensors.is_empty() {
        return;
    }
    let now = sess.hist_start.elapsed().as_secs_f64();
    let sig = sys.bmc.sensors.iter().fold(0u64, |a, s| a.wrapping_mul(1_000_003).wrapping_add(s.reading.to_bits() as u64));
    if let Some((t, last)) = sess.hist_last {
        if (last == sig && now - t < 60.0) || now - t < 2.0 {
            return;
        }
    }
    // A sample system has no past: make up the last two hours around its values.
    if sys.demo && sess.sensor_hist.is_empty() {
        for s in sys.bmc.sensors.iter().filter(|s| !s.na) {
            let span = (s.reading.abs() * 0.04).max(0.05);
            let seed = s.name.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32)) as f32;
            let pts = (0..120)
                .map(|i| {
                    let x = i as f32;
                    let v = s.reading + span * ((x / 9.0 + seed).sin() * 0.7 + (x / 3.1 + seed * 0.3).sin() * 0.3);
                    (now - (120 - i) as f64 * 60.0, v)
                })
                .collect();
            sess.sensor_hist.insert(s.name.clone(), pts);
        }
    }
    sess.hist_last = Some((now, sig));
    for s in sys.bmc.sensors.iter().filter(|s| !s.na) {
        let h = sess.sensor_hist.entry(s.name.clone()).or_default();
        h.push_back((now, s.reading));
        while h.len() > 2000 || h.front().map(|p| now - p.0 > 86_400.0).unwrap_or(false) {
            h.pop_front();
        }
    }
}

/// Show History: each sensor's readings over time, with its low and high.
fn history_view(ui: &mut egui::Ui, sys: &System, sess: &Session) {
    let list_h = (ui.available_height() - 68.0).max(120.0);
    let now = sess.hist_start.elapsed().as_secs_f64();
    egui::ScrollArea::vertical()
        .id_salt("history")
        .max_height(list_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let spark_w = (ui.available_width() - 530.0).clamp(160.0, 520.0);
            for kind in [Kind::Fan, Kind::Temp, Kind::Voltage, Kind::Current, Kind::Power, Kind::Other] {
                let group: Vec<&model::Sensor> = sys.bmc.sensors.iter().filter(|s| s.kind == kind && !s.na).collect();
                if group.is_empty() {
                    continue;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(t(kind.label())).strong().color(crate::theme::TEXT()));
                ui.add_space(2.0);
                egui::Grid::new(format!("hist{}", kind.label()))
                    .striped(true)
                    .num_columns(5)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        for (h, w) in [(t("Sensor"), 150.0), (t("Now"), 90.0), (t("Lowest"), 90.0), (t("Highest"), 90.0), (t("Since connected"), 0.0)] {
                            let t = RichText::new(h).size(11.5).color(crate::theme::DIM());
                            if w > 0.0 {
                                left_cell(ui, w, t);
                            } else {
                                ui.label(t);
                            }
                        }
                        ui.end_row();
                        for s in &group {
                            let pts: Vec<(f64, f32)> = sess.sensor_hist.get(&s.name).map(|h| h.iter().copied().collect()).unwrap_or_default();
                            let lo = pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
                            let hi = pts.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
                            let fmt = |v: f32| match (v.is_finite(), kind) {
                                (false, _) => "—".to_string(),
                                (true, Kind::Fan) => format!("{v:.0} {}", kind.unit()),
                                _ => format!("{} {}", trim_num(v), kind.unit()),
                            };
                            let cell = |ui: &mut egui::Ui, w: f32, t: RichText| left_cell(ui, w, t);
                            cell(ui, 150.0, RichText::new(&s.name));
                            cell(ui, 90.0, RichText::new(fmt(s.reading)).color(status_color(s.status())));
                            cell(ui, 90.0, RichText::new(fmt(lo)));
                            cell(ui, 90.0, RichText::new(fmt(hi)));
                            sparkline(ui, &pts, now, spark_w, kind, s);
                            ui.end_row();
                        }
                    });
            }
            if sess.sensor_hist.values().all(|h| h.len() < 2) {
                ui.add_space(8.0);
                ui.label(RichText::new(t("The history fills in as the readings refresh.")).color(crate::theme::DIM()));
            }
        });
}

/// A fixed-width, left-aligned table cell (so tables one under another line up).
fn left_cell(ui: &mut egui::Ui, w: f32, t: RichText) {
    ui.allocate_ui_with_layout(Vec2::new(w, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(t).truncate());
    });
}

fn trim_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.005 {
        format!("{v:.0}")
    } else if v.abs() < 20.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.1}")
    }
}

/// A small line chart of one sensor's history, with its warning limits.
fn sparkline(ui: &mut egui::Ui, pts: &[(f64, f32)], now: f64, width: f32, kind: Kind, s: &model::Sensor) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, egui::Rounding::same(4.0), crate::theme::HOVER().gamma_multiply(0.6));
    if pts.len() < 2 {
        return;
    }
    let t0 = pts.first().map(|p| p.0).unwrap_or(now).min(now - 60.0);
    let (mut lo, mut hi) = pts.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p.1), b.max(p.1)));
    let pad = ((hi - lo) * 0.15).max(lo.abs() * 0.01).max(0.01);
    lo -= pad;
    hi += pad;
    let x = |t: f64| rect.left() + 3.0 + ((t - t0) / (now - t0).max(1.0)) as f32 * (rect.width() - 6.0);
    let y = |v: f32| rect.bottom() - 3.0 - (v - lo) / (hi - lo) * (rect.height() - 6.0);
    let colour = crate::theme::kind_colour(kind);
    for limit in [s.high_warn, s.low_warn].into_iter().flatten() {
        if limit > lo && limit < hi {
            p.hline(rect.x_range(), y(limit), Stroke::new(1.0_f32, crate::theme::AMBER().gamma_multiply(0.5)));
        }
    }
    let line: Vec<egui::Pos2> = pts.iter().map(|q| egui::pos2(x(q.0), y(q.1))).collect();
    p.add(egui::Shape::line(line.clone(), Stroke::new(1.5_f32, colour)));
    if let Some(last) = line.last() {
        p.circle_filled(*last, 2.5, colour);
    }
    if let Some(hover) = resp.hover_pos() {
        if let Some(q) = pts.iter().min_by(|a, b| (x(a.0) - hover.x).abs().total_cmp(&(x(b.0) - hover.x).abs())) {
            let ago = (now - q.0).max(0.0) as u64;
            let when = if ago < 60 { crate::tr!("{secs} s ago", secs = ago) } else if ago < 3600 { crate::tr!("{mins} min ago", mins = ago / 60) } else { crate::tr!("{hours} h {mins} min ago", hours = ago / 3600, mins = ago % 3600 / 60) };
            resp.on_hover_text(format!("{} {} · {when}", trim_num(q.1), kind.unit()));
        }
    }
}

fn text_view(ui: &mut egui::Ui, sys: &mut System) {
    // Leave room under the list for the refresh row and the checkboxes,
    // as the graphic view does; otherwise the list pushes them off the window.
    let list_h = (ui.available_height() - 68.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(list_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for kind in [
                Kind::Fan,
                Kind::Temp,
                Kind::Voltage,
                Kind::Current,
                Kind::Power,
                Kind::Other,
            ] {
                let group: Vec<&model::Sensor> =
                    sys.bmc.sensors.iter().filter(|s| s.kind == kind).collect();
                if group.is_empty() {
                    continue;
                }
                egui::CollapsingHeader::new(
                    RichText::new(format!("{} ({})", t(kind.label()), group.len())).strong(),
                )
                .default_open(true)
                .id_salt(kind.label())
                .show(ui, |ui| {
                    egui::Grid::new(format!("txt{}", kind.label()))
                        .striped(true)
                        .num_columns(5)
                        .spacing([18.0, 2.0])
                        .show(ui, |ui| {
                            for h in [t("Sensor"), t("Reading"), t("Status"), t("Low Limit"), t("High Limit")] {
                                ui.label(RichText::new(h).size(11.5).strong());
                            }
                            ui.end_row();
                            for s in &group {
                                ui.label(&s.name);
                                if kind == Kind::Temp {
                                    ui.label(s.display());
                                } else {
                                    ui.label(format!("{} {}", s.display(), kind.unit()));
                                }
                                ui.label(
                                    RichText::new(t(s.status().text()))
                                        .color(status_color(s.status())),
                                );
                                ui.label(s.marks().0);
                                ui.label(s.marks().1);
                                ui.end_row();
                            }
                        });
                });
            }
        });
}

fn graphic_view(ui: &mut egui::Ui, sys: &mut System, sess: &Session) {
    let wide = ui.available_width() > 760.0;
    let avail_h = (ui.available_height() - 68.0).max(260.0);
    let fans: Vec<model::Sensor> = sys
        .bmc
        .sensors
        .iter()
        .filter(|s| s.kind == Kind::Fan && !(sess.hide_inactive && s.na))
        .cloned()
        .collect();
    let volts: Vec<model::Sensor> = sys
        .bmc
        .sensors
        .iter()
        .filter(|s| s.kind == Kind::Voltage)
        .cloned()
        .collect();
    let temps: Vec<model::Sensor> = sys
        .bmc
        .sensors
        .iter()
        .filter(|s| s.kind == Kind::Temp)
        .cloned()
        .collect();

    if wide {
        // Two rows of boxes on one grid: Fans | Voltages, then PSU |
        // Temperatures. Boxes in a row share a height, both rows share the
        // column split, and gauges sit in equal columns inside each box.
        let gap = 12.0;
        egui::ScrollArea::vertical()
            .id_salt("graphic")
            .max_height(avail_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let w = ui.available_width();
                let left_w = ((w - gap) * 0.36).clamp(240.0, 360.0);
                let right_w = w - gap - left_w;
                let row1 = box_height_for(fans.len(), left_w).max(box_height_for(volts.len(), right_w));
                let psu_need = BOX_TITLE_H + 2.0 * BOX_PAD + PSU_TABS_H + 7.0 * PSU_ROW_H;
                let row2 = box_height_for(temps.len(), right_w).max(psu_need);
                let (area, _) = ui.allocate_exact_size(Vec2::new(w, row1 + gap + row2), egui::Sense::hover());
                let left_x = area.left();
                let right_x = area.left() + left_w + gap;
                let top2 = area.top() + row1 + gap;
                sensor_box(ui, Rect::from_min_size(egui::pos2(left_x, area.top()), Vec2::new(left_w, row1)), t("Fans"), |ui| {
                    gauge_grid(ui, &fans)
                });
                sensor_box(ui, Rect::from_min_size(egui::pos2(right_x, area.top()), Vec2::new(right_w, row1)), t("Voltages"), |ui| {
                    gauge_grid(ui, &volts)
                });
                sensor_box(ui, Rect::from_min_size(egui::pos2(left_x, top2), Vec2::new(left_w, row2)), t("PSU"), |ui| {
                    psu_table(ui, &sys.bmc.psu, row2 - BOX_TITLE_H - 2.0 * BOX_PAD - PSU_TABS_H)
                });
                sensor_box(ui, Rect::from_min_size(egui::pos2(right_x, top2), Vec2::new(right_w, row2)), t("Temperatures"), |ui| {
                    gauge_grid(ui, &temps)
                });
            });
    } else {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::section(ui, t("Fans"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for s in &fans {
                            theme::gauge(ui, s, 84.0);
                        }
                    });
                });
                ui.add_space(6.0);
                theme::section(ui, t("Voltages"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for s in &volts {
                            theme::gauge(ui, s, 80.0);
                        }
                    });
                });
                ui.add_space(6.0);
                theme::section(ui, t("Temperatures"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for s in &temps {
                            theme::gauge(ui, s, 78.0);
                        }
                    });
                });
                ui.add_space(6.0);
                theme::section(ui, t("PSU"), |ui| psu_table(ui, &sys.bmc.psu, 260.0));
            });
    }
}

/// Size of one gauge cell in the Graphic view grid.
const GAUGE_DIAL: f32 = 84.0;
const GAUGE_CELL_W: f32 = 92.0;
/// PSU table: the PMBus/FRU/BBP line and one table row.
const PSU_TABS_H: f32 = 26.0;
const PSU_ROW_H: f32 = 24.0;
const GAUGE_CELL_H: f32 = 106.0;
/// Title line above a box, and the padding inside it.
const BOX_TITLE_H: f32 = 22.0;
const BOX_PAD: f32 = 10.0;

/// The height a box needs to show `n` gauges without scrolling at `width`.
fn box_height_for(n: usize, width: f32) -> f32 {
    let inner = width - 2.0 * BOX_PAD;
    let cols = ((inner / GAUGE_CELL_W).floor() as usize).max(1);
    let rows = n.div_ceil(cols).max(1);
    BOX_TITLE_H + 2.0 * BOX_PAD + rows as f32 * GAUGE_CELL_H
}

/// A titled box drawn at an exact rectangle, so neighbouring boxes line up.
fn sensor_box(ui: &mut egui::Ui, rect: Rect, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let outer_clip = ui.clip_rect();
    let p = ui.painter().clone();
    p.text(
        rect.min,
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::new(12.5, theme::semibold()),
        TEXT(),
    );
    let body = Rect::from_min_max(egui::pos2(rect.left(), rect.top() + BOX_TITLE_H), rect.max);
    p.rect(body, egui::Rounding::same(6.0), theme::GROUP_FILL(), egui::Stroke::new(1.0_f32, theme::GROUP_LINE()));
    let inner = body.shrink(BOX_PAD);
    ui.allocate_new_ui(
        egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.set_clip_rect(body.shrink(1.0).intersect(outer_clip));
            add(ui);
        },
    );
}

/// Gauges in equal columns that fill the box width (the box is made tall
/// enough for all of them by `box_height_for`).
fn gauge_grid(ui: &mut egui::Ui, sensors: &[model::Sensor]) {
    if sensors.is_empty() {
        ui.label(RichText::new(t("No sensors of this kind")).color(DIM()));
        return;
    }
    let w = ui.available_width();
    let cols = ((w / GAUGE_CELL_W).floor() as usize).max(1);
    let cell_w = w / cols as f32;
    let origin = ui.cursor().min;
    for (i, s) in sensors.iter().enumerate() {
        let cell = Rect::from_min_size(
            origin + Vec2::new((i % cols) as f32 * cell_w, (i / cols) as f32 * GAUGE_CELL_H),
            Vec2::new(cell_w, GAUGE_CELL_H),
        );
        let g = Rect::from_center_size(cell.center(), Vec2::new(GAUGE_DIAL, GAUGE_DIAL + 14.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(g), |ui| theme::gauge(ui, s, GAUGE_DIAL));
    }
}

fn psu_table(ui: &mut egui::Ui, rows: &[model::PsuRow], height: f32) {
    ui.horizontal(|ui| {
        for (i, t) in ["PMBus", "FRU", "BBP"].iter().enumerate() {
            let selected = i == 0;
            ui.label(
                {
                    let mut txt = RichText::new(*t)
                        .size(11.5)
                        .color(if selected { LINK_ON() } else { DIM() });
                    if selected {
                        txt = txt.underline();
                    }
                    txt
                },
            );
            ui.add_space(4.0);
        }
    });
    ui.add_space(2.0);
    egui::ScrollArea::vertical()
        .id_salt("psu")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("psugrid")
                .striped(true)
                .num_columns(3)
                .spacing([14.0, 2.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(t("Item")).size(11.0).strong());
                    ui.label(RichText::new(t("PS 1")).size(11.0).strong());
                    ui.label(RichText::new(t("PS 2")).size(11.0).strong());
                    ui.end_row();
                    for r in rows {
                        ui.label(RichText::new(&r.label).size(11.5));
                        ui.label(RichText::new(&r.ps1).size(11.5));
                        ui.label(RichText::new(&r.ps2).size(11.5));
                        ui.end_row();
                    }
                });
        });
}

pub fn ipmi_device(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    // The board model comes from the FRU on a real board.
    crate::pages2::load_live(sys, sess, "fru", false);
    ui.horizontal(|ui| {
        if ui.button(t("Refresh")).clicked() {
            sess.status = t("Get Device ID succeeded").into();
            if sess.client.is_some() {
                let mut sys_copy = sys.clone();
                if let Some(c) = sess.client.as_mut() {
                    match crate::ipmi_cmds::get_device_id(c) {
                        Ok(d) => {
                            sys_copy.bmc.ipmi_rev =
                                format!("{}.{}", d.ipmi_major, d.ipmi_minor);
                            sys_copy.bmc.fw_rev =
                                format!("{}.{:02}", d.firmware_major, d.firmware_minor);
                            sess.status = crate::tr!(
                                "Get Device ID: firmware {firmware}, IPMI {ipmi}",
                                firmware = sys_copy.bmc.fw_rev,
                                ipmi = format!("{}.{}", d.ipmi_major, d.ipmi_minor)
                            );
                        }
                        Err(e) => sess.status = crate::tr!("Get Device ID failed: {error}", error = e),
                    }
                    if let Ok(ch) = crate::ipmi_cmds::get_chassis_status(c) {
                        sys_copy.bmc.powered = ch.powered;
                        sys_copy.bmc.acpi = ch.state;
                    }
                }
                *sys = sys_copy;
            }
        }
        ui.label(
            RichText::new(if sys.bmc.powered {
                t("Chassis power is ON")
            } else {
                t("Chassis power is OFF")
            })
            .color(if sys.bmc.powered { GREEN() } else { DIM() }),
        );
    });
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            theme::section(ui, t("UID Control"), |ui| {
                ui.horizontal(|ui| {
                    let mut blink = sys.bmc.uid_blink;
                    let blink_label = if blink { t("ON") } else { t("OFF") };
                    if theme::toggle(ui, &mut blink, blink_label) {
                        sys.bmc.uid_blink = blink;
                        sess.status = if !sys.demo && crate::live::connected(sess) {
                            crate::live::start_action(sys, sess, t("Chassis Identify"), t("Chassis Identify failed"), Box::new(move |sys, sess| crate::live::identify(sys, sess, blink)));
                            sess.status.clone()
                        } else if blink {
                            t("blink the UID LED").into()
                        } else {
                            t("stop blinking UID LED").into()
                        };
                    }
                    ui.add_space(14.0);
                    ui.label(RichText::new(t("Blinking")).color(DIM()));
                });
            });
            ui.add_space(4.0);
            theme::section(ui, t("FAN Control"), |ui| {
                let live = !sys.demo && crate::live::connected(sess);
                if live && !sess.fan_read {
                    sess.fan_read = true;
                    crate::live::start_action(sys, sess, t("Reading the fan mode"), t("Could not read the fan mode"), Box::new(|sys, sess| {
                        crate::live::read_fan_mode(sys, sess).map(|_| crate::tr!("Fan mode: {mode}", mode = t(model::FAN_MODES[sys.bmc.fan_mode])))
                    }));
                }
                // The modes the board says it has (web: Get_PlatformCap), when known.
                let supported: Option<i64> = sess
                    .web
                    .xml
                    .get("Get_PlatformCap.XML")
                    .and_then(|x| x.first("Platform").map(|p| crate::web::hex_num(p.get("FanModeSupport")) & 0xFF));
                if live && sess.web.web.is_some() {
                    sess.web.ensure_read("Get_PlatformCap.XML", "Get_PlatformCap.XML", "(0,0)");
                }
                ui.horizontal(|ui| {
                    for column in [[0usize, 1, 2, 6], [3, 4, 5, 7]] {
                        ui.vertical(|ui| {
                            for i in column {
                                let code = model::FAN_MODE_CODES[i];
                                let ok = !live
                                    || match (code, supported) {
                                        (None, _) => false,
                                        (Some(c), Some(mask)) if mask != 0 => mask & (1 << c) != 0,
                                        _ => true,
                                    };
                                let r = ui.add_enabled(ok, egui::RadioButton::new(sys.bmc.fan_mode == i, t(model::FAN_MODES[i])));
                                if r.clicked() && sys.bmc.fan_mode != i {
                                    sess.status = if live {
                                        crate::live::start_action(sys, sess, t("Setting the fan mode"), t("Could not set the fan mode"), Box::new(move |sys, sess| crate::live::set_fan_mode(sys, sess, i)));
                                        sess.status.clone()
                                    } else {
                                        sys.bmc.fan_mode = i;
                                        crate::tr!("Fan mode set to {mode}", mode = t(model::FAN_MODES[i]))
                                    };
                                }
                            }
                        });
                        ui.add_space(40.0);
                    }
                });
            });
            ui.add_space(4.0);
            theme::section(ui, t("Boot Control"), |ui| {
                ui.horizontal(|ui| {
                    ui.label(t("Next Boot Option"));
                    egui::ComboBox::from_id_salt("bootopt")
                        .width(180.0)
                        .selected_text(t(model::BOOT_OPTIONS[sys.bmc.boot_option]))
                        .show_ui(ui, |ui| {
                            crate::theme::menu_style(ui);
                            for (i, o) in model::BOOT_OPTIONS.iter().enumerate() {
                                ui.selectable_value(&mut sys.bmc.boot_option, i, t(o));
                            }
                        });
                    if ui.button(t("Update")).clicked() {
                        sess.status = if sess.client.is_some() {
                            match crate::live::set_boot_option(sys, sess, sys.bmc.boot_option) {
                                Ok(m) => m,
                                Err(e) => crate::tr!("Set Boot Option failed: {error}", error = e),
                            }
                        } else {
                            t("Set Boot Option succeeded").into()
                        };
                    }
                });
                ui.label(
                    RichText::new(crate::tr!(
                        "Boot device for the next boot only: {device}",
                        device = t(model::BOOT_OPTIONS[sys.bmc.boot_option])
                    ))
                    .color(DIM())
                    .size(11.5),
                );
            });
            ui.add_space(4.0);
            theme::section(ui, t("Power Control"), |ui| {
                let actions: [(&str, &str); 7] = [
                    ("Power ON", "power-up"),
                    ("Power Cycle", "power-cycle"),
                    ("Force Shutdown", "power-down"),
                    ("Power Reset", "reset"),
                    ("Graceful Shutdown", "graceful shutdown"),
                    ("Warm Reset", "BMC warm reset"),
                    ("Cold Reset", "BMC cold reset"),
                ];
                let mut chosen: Option<usize> = None;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        for i in [0usize, 2, 4] {
                            if ui.radio(false, t(actions[i].0)).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                    ui.add_space(40.0);
                    ui.vertical(|ui| {
                        for i in [1usize, 3] {
                            if ui.radio(false, t(actions[i].0)).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                    ui.add_space(40.0);
                    ui.vertical(|ui| {
                        for i in [5usize, 6] {
                            if ui
                                .radio(false, RichText::new(t(actions[i].0)).color(RED()))
                                .clicked()
                            {
                                chosen = Some(i);
                            }
                        }
                    });
                });
                if let Some(i) = chosen {
                    let (label, verb) = actions[i];
                    sess.pending_power = Some(crate::PowerPrompt {
                        label: label.to_string(),
                        verb: verb.to_string(),
                        confirm: match i {
                            0 => t("Are you sure to power up the system?"),
                            1 => t("Are you sure that you want to reboot the system?"),
                            2 => t("Are you sure to power down the system?"),
                            3 => t("Are you sure to reset the system?"),
                            4 => t("Are you sure to shutdown the system?"),
                            5 => {
                                t("Are you sure that you want to warm reset the BMC? This session will be terminated.")
                            }
                            _ => {
                                t("Are you sure that you want to cold reset the BMC? This session will be terminated.")
                            }
                        }
                        .to_string(),
                    });
                }
            });
            ui.add_space(4.0);
            fill_from_web(sys, sess);
            theme::section(ui, t("Information"), |ui| {
                egui::Grid::new("devinfo")
                    .num_columns(4)
                    .spacing([18.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new(t("Board Model")).color(DIM()));
                        ui.label(&sys.bmc.board_model);
                        ui.label(RichText::new(t("Firmware Revision")).color(DIM()));
                        ui.label(&sys.bmc.fw_rev);
                        ui.end_row();
                        ui.label(RichText::new(t("IPMI Revision")).color(DIM()));
                        ui.label(&sys.bmc.ipmi_rev);
                        ui.label(RichText::new(t("BIOS Version")).color(DIM()));
                        ui.label(&sys.bmc.bios);
                        ui.end_row();
                        ui.label(RichText::new(t("CPLD Version")).color(DIM()));
                        ui.label(&sys.bmc.cpld);
                        ui.label(RichText::new(t("BMC Mode")).color(DIM()));
                        ui.label(&sys.bmc.bmc_mode);
                        ui.end_row();
                        ui.label(RichText::new(t("ACPI System Power State")).color(DIM()));
                        ui.label(&sys.bmc.acpi);
                        ui.label(RichText::new(t("UID LED")).color(DIM()));
                        ui.label(if sys.bmc.uid_blink { t("Blinking") } else { t("Off") });
                        ui.end_row();
                        ui.label(RichText::new(t("Power State")).color(DIM()));
                        ui.label(if sys.bmc.powered { t("ON") } else { t("OFF") });
                        ui.label(RichText::new(t("Fan Mode")).color(DIM()));
                        ui.label(t(model::FAN_MODES[sys.bmc.fan_mode]));
                        ui.end_row();
                    });
            });
            ui.add_space(8.0);
        });
}


/// Opens the session: sample boards answer at once, a real board is asked on a
/// worker thread so the window keeps drawing while the BMC answers.
pub fn start_login(sys: &mut System, sess: &mut Session) {
    if sess.login_id.trim().is_empty() {
        sess.status = t("The Login ID cannot be empty").into();
        sess.break_icon = true;
    } else if sess.password.is_empty() {
        sess.status = t("Enter the password to connect.").into();
        sess.break_icon = true;
    } else if sys.demo && sess.password == "ADMIN" {
        sess.logged_in = true;
        sess.privilege = if sess.login_id.eq_ignore_ascii_case("ADMIN") {
            "Administrator".into()
        } else {
            "Operator".into()
        };
        sess.status = t("Activate session successful").into();
        sess.break_icon = false;
    } else if sys.demo {
        sess.status =
            t("Unable to activate a session, please check ID and Password.").into();
        sess.break_icon = true;
    } else if sess.connect_rx.is_none() {
        // A real board: open the RMCP+ session on a worker so
        // the window keeps drawing while the BMC answers.
        let host = sys.ip.clone();
        let user = sess.login_id.trim().to_string();
        let password = sess.password.clone();
        let (tx, rx) =
            std::sync::mpsc::channel::<Result<crate::LiveWelcome, String>>();
        sess.connect_rx = Some(rx);
        sess.status = crate::tr!("Sending RMCP+ Open Session Request to {host}…", host = host);
        sess.break_icon = false;
        std::thread::Builder::new()
            .name("ipmi-session".into())
            .spawn(move || {
                let result = (|| {
                    let mut client = crate::ipmi::Client::open(
                        &host,
                        &user,
                        &password,
                        crate::mechanics::DEFAULT_CIPHER_SUITE,
                        crate::mechanics::timeout(),
                        crate::mechanics::retries(),
                    )?;
                    let device = crate::ipmi_cmds::get_device_id(&mut client)
                        .map_err(|e| {
                            crate::tr!("logged in, but the first command (Get Device ID) failed: {error}", error = e)
                        })?;
                    let chassis = crate::ipmi_cmds::get_chassis_status(&mut client).ok();
                    Ok(crate::LiveWelcome {
                        client,
                        device,
                        chassis,
                    })
                })();
                let _ = tx.send(result);
            })
            .ok();
    }
}

/// Closes the session and returns to the Connect screen.
pub fn sign_out(sess: &mut Session) {
    sess.web.clear();
    if let Some(mut c) = sess.client.take() {
        c.close();
    }
    sess.logged_in = false;
    sess.sol_running = false;
    sess.sol_conn = None;
    sess.kvm_conn = None;
    sess.live_loaded.clear();
    sess.kvm_launched = false;
    sess.privilege.clear();
    sess.page = crate::Page::Login;
    sess.status = t("Logout successful").into();
}

/// What a system shows until it is signed in: one centred card with the
/// board's name and address, the sign-in fields and a Connect button. Nothing
/// of the board (sensors, events, power) is shown before the BMC has answered.
fn connect_card(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    let busy = sess.connect_rx.is_some();
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            theme::card_frame()
                .inner_margin(egui::Margin::same(32.0))
                .show(ui, |ui| {
                    ui.set_width(420.0);
                    ui.vertical_centered(|ui| {
                        // the same server glyph as the welcome card, grey until connected
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(48.0), egui::Sense::hover());
                        let tint = if busy { AMBER() } else { theme::TRACK() };
                        ui.painter().rect_filled(r, egui::Rounding::same(12.0), tint);
                        for k in 0..3 {
                            let y = r.top() + 11.0 + k as f32 * 9.5;
                            let bar = Rect::from_min_size(egui::pos2(r.left() + 10.0, y), Vec2::new(28.0, 6.0));
                            ui.painter().rect_filled(bar, egui::Rounding::same(2.0), egui::Color32::from_white_alpha(235));
                        }
                        ui.add_space(12.0);
                        ui.label(RichText::new(&sys.name).size(22.0).strong().color(TEXT()));
                        let mut sub = sys.ip.clone();
                        if !sys.description.trim().is_empty() {
                            sub = format!("{sub}  ·  {}", sys.description.trim());
                        }
                        ui.label(RichText::new(sub).size(12.5).color(DIM()));
                        ui.add_space(4.0);
                        let state = if busy { t("Connecting…") } else { t("Not connected") };
                        ui.label(RichText::new(state).size(12.0).color(if busy { AMBER() } else { DIM() }));
                    });
                    ui.add_space(20.0);

                    let field_w = 260.0;
                    let pad = ((ui.available_width() - 90.0 - field_w) / 2.0).max(0.0);
                    let mut enter = false;
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(pad);
                            ui.add_sized([90.0, 20.0], egui::Label::new(RichText::new(t("Login ID")).color(DIM())));
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut sess.login_id)
                                    .desired_width(field_w)
                                    .char_limit(16),
                            );
                            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(pad);
                            ui.add_sized([90.0, 20.0], egui::Label::new(RichText::new(t("Password")).color(DIM())));
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut sess.password)
                                    .password(true)
                                    .desired_width(field_w)
                                    .char_limit(20),
                            );
                            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add_space(pad + 94.0);
                            ui.checkbox(&mut sess.save_credentials, t("Remember ID and password"));
                        });
                        ui.horizontal(|ui| {
                            ui.add_space(pad + 94.0);
                            ui.checkbox(&mut sess.use_rakp, t("Use SMC RAKP")).on_hover_text(t(
                                "Only if SMC RAKP is enabled on the BMC, otherwise the connection fails.",
                            ));
                        });
                    });
                    ui.add_space(18.0);
                    ui.vertical_centered(|ui| {
                        let label = if busy { t("Connecting…") } else { t("Connect") };
                        let button = egui::Button::new(RichText::new(label).strong().color(egui::Color32::WHITE))
                            .fill(SELECT())
                            .min_size(Vec2::new(field_w + 94.0, 36.0));
                        let clicked = ui.add_enabled(!busy, button).clicked();
                        if (clicked || enter) && !busy {
                            start_login(sys, sess);
                        }
                        if busy {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_space(((ui.available_width() - 220.0) / 2.0).max(0.0));
                                ui.spinner();
                                ui.label(RichText::new(t("Waiting for the BMC to answer…")).color(DIM()).size(12.0));
                            });
                        } else if sess.break_icon && !sess.status.is_empty() {
                            ui.add_space(10.0);
                            ui.label(RichText::new(&sess.status).color(RED()).size(12.5));
                        }
                        if sys.demo {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(t("Sample system: sign in with ADMIN / ADMIN."))
                                    .color(DIM())
                                    .size(11.5),
                            );
                        }
                    });
                });
        });
    });
}

/// False for the placeholders boards leave in unset fields.
pub fn meaningful(v: &str) -> bool {
    let t = v.trim().to_ascii_lowercase();
    !(t.is_empty()
        || t.contains("to be filled")
        || t.contains("default string")
        || t == "none"
        || t == "super server"
        || t.starts_with("not reported")
        || t == "n/a"
        || t.chars().all(|c| c == '0' || c == 'f' || c == ' '))
}

/// Board model, BIOS and CPLD versions from the board's web interface when
/// the IPMI records leave them empty (common on X10 boards).
fn fill_from_web(sys: &mut System, sess: &mut Session) {
    if sys.demo || sess.web.web.is_none() {
        return;
    }
    let need_board = sys.bmc.board_model.trim().is_empty() || (!meaningful(&sys.bmc.board_model) && !sys.bmc.board_model.starts_with("Not reported"));
    if need_board {
        sess.web.ensure_read("FRU_INFO.XML", "FRU_INFO.XML", "(0,0)");
    }
    if need_board || sys.bmc.bios.trim().is_empty() {
        sess.web.ensure_read("SMBIOS_INFO.XML", "SMBIOS_INFO.XML", "(0,0)");
    }
    // The board's own record, as the web interface reads it.
    if need_board {
        if let Some(x) = sess.web.xml.get("FRU_INFO.XML") {
            let pick = [("BOARD", "PROD_NAME"), ("BOARD", "PART_NUM"), ("PRODUCT", "PROD_NAME"), ("PRODUCT", "PART_NUM")]
                .iter()
                .filter_map(|(el, at)| x.first(el).map(|e| e.get(at).trim().to_string()))
                .find(|v| meaningful(v));
            if let Some(v) = pick {
                sys.bmc.board_model = v;
                return;
            }
        } else if !sess.web.errors.contains_key("FRU_INFO.XML") {
            return; // wait for it before falling back to SMBIOS
        }
    }
    if sys.bmc.bios.trim().is_empty() || sys.bmc.cpld.trim().is_empty() {
        sess.web.ensure_read("Get_PlatformInfo.XML", "Get_PlatformInfo.XML", "(0,0)");
    }
    if let Some(x) = sess.web.xml.get("SMBIOS_INFO.XML") {
        if need_board {
            sys.bmc.board_model = x
                .first("SYSTEM")
                .map(|e| e.get("PN").to_string())
                .filter(|v| meaningful(v))
                .unwrap_or_else(|| "Not reported by the board".into());
        }
        if sys.bmc.bios.trim().is_empty() {
            if let Some(b) = x.first("BIOS") {
                let v = b.get("VER");
                if meaningful(v) {
                    let d = b.get("REL_DATE");
                    sys.bmc.bios = if d.is_empty() { v.to_string() } else { format!("{v} ({d})") };
                }
            }
        }
    }
    if let Some(p) = sess.web.xml.get("Get_PlatformInfo.XML").and_then(|x| x.first("PLATFORM_INFO").cloned()) {
        if sys.bmc.bios.trim().is_empty() && p.get("BIOS_VERSION_EXIST") == "1" && meaningful(p.get("BIOS_VERSION")) {
            sys.bmc.bios = p.get("BIOS_VERSION").to_string();
        }
        if sys.bmc.cpld.trim().is_empty() && p.get("CPLD_REV_EXIST") == "1" && meaningful(p.get("CPLD_REV")) {
            sys.bmc.cpld = p.get("CPLD_REV").to_string();
        }
    }
}
