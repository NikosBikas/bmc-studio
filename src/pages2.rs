//! Remaining session pages: BMC Setting, Users + FRU, Text Console (SOL),
//! KVM Console launcher and Virtual Media.

use crate::i18n::t;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use crate::model::{self, System};
use crate::theme::{self, *};
use crate::Session;

/// True when the page talks to an actual board (not a sample system).
fn is_live(sys: &System, sess: &Session) -> bool {
    !sys.demo && (sess.client.is_some() || sess.live_job.is_some())
}

/// Starts reading one part of a real board in the background; `force`
/// re-reads it. The window keeps drawing while the board answers.
pub(crate) fn load_live(sys: &mut System, sess: &mut Session, what: &'static str, force: bool) {
    if !is_live(sys, sess) || (!force && sess.live_loaded.contains(&what)) {
        return;
    }
    if sess.live_job.is_some() {
        // Another read is running; try again on a later frame.
        return;
    }
    if crate::live::start_job(sys, sess, what) {
        if !sess.live_loaded.contains(&what) {
            sess.live_loaded.push(what);
        }
    }
}

/// True while a background read is running (pages show a note).
pub(crate) fn reading(sess: &Session) -> bool {
    sess.live_job.as_ref().map(|j| j.what != "readings").unwrap_or(false)
}

/// The IPMI sections of BMC Setting (Network, SNMP, SMC RAKP, Date & Time);
/// `sess.bmc_tab` picks one. The page around it is `webpages::bmc_setting`.
pub fn bmc_setting_ipmi(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    load_live(sys, sess, "lan", false);
    ui.horizontal(|ui| {
        if ui.button(t("Refresh")).clicked() {
            if is_live(sys, sess) {
                load_live(sys, sess, "lan", true);
            } else {
                sess.status = t("Loading BMC Setting Information done").into();
            }
        }
        let save_text = if sess.lan_confirm { t("Confirm Save") } else { t("Save") };
        if ui.button(save_text).clicked() {
            if !is_live(sys, sess) {
                sess.status = t("Save configuration successfully").into();
            } else if !sess.lan_confirm {
                sess.lan_confirm = true;
                sess.status = t("Saving writes the network settings to the board; a new address or DHCP can end this session. Press Confirm Save to go ahead.").into();
            } else {
                sess.lan_confirm = false;
                sess.status = match crate::live::save_lan(sys, sess, crate::live::LAN_CHANNEL) {
                    Ok(m) => m,
                    Err(e) => crate::tr!("Could not save the network settings: {error}", error = e),
                };
            }
        }
        ui.label(
            RichText::new(t("Administrator only"))
                .color(DIM())
                .size(11.0),
        );
    });
    ui.add_space(4.0);
    match sess.bmc_tab {
        0 => network_tab(ui, sys),
        1 => snmp_tab(ui, sys),
        _ => rakp_tab(ui, sys, sess),
    }
}

/// Width of a text field in the settings forms.
const FIELD_W: f32 = 200.0;

fn network_tab(ui: &mut egui::Ui, sys: &mut System) {
    let lan = &mut sys.bmc.lan;
    // IPv4 | IPv6: one height, titles on one line, the same label column.
    theme::section_pair(
        ui,
        "ip",
        "IPv4",
        |ui| {
            let mut on = !lan.dhcp;
            let on_label = if on { t("ON") } else { t("OFF") };
            ui.horizontal(|ui| {
                if theme::toggle(ui, &mut on, on_label) {
                    lan.dhcp = !on;
                }
            });
            ui.add_space(4.0);
            if ui.radio(lan.dhcp, t("Obtain an IP address automatically (use DHCP)")).clicked() {
                lan.dhcp = true;
            }
            if ui.radio(!lan.dhcp, t("Use the following IP address")).clicked() {
                lan.dhcp = false;
            }
            ui.add_space(6.0);
            if lan.dhcp {
                theme::read_only(ui, t("IP Address"), &lan.ip, FIELD_W);
                theme::read_only(ui, t("Subnet Mask"), &lan.mask, FIELD_W);
                theme::read_only(ui, t("Gateway"), &lan.gateway, FIELD_W);
            } else {
                theme::field(ui, t("IP Address"), &mut lan.ip, FIELD_W);
                theme::field(ui, t("Subnet Mask"), &mut lan.mask, FIELD_W);
                theme::field(ui, t("Gateway"), &mut lan.gateway, FIELD_W);
            }
        },
        "IPv6",
        |ui| {
            let mut on6 = lan.ipv6_on;
            let on6_label = if on6 { t("ON") } else { t("OFF") };
            ui.horizontal(|ui| {
                if theme::toggle(ui, &mut on6, on6_label) {
                    lan.ipv6_on = on6;
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                theme::form_label(ui, "DHCP");
                ui.radio_value(&mut lan.ipv6_dhcp, 0, t("DHCPv6 Disabled"));
            });
            ui.horizontal(|ui| {
                theme::form_indent(ui);
                ui.radio_value(&mut lan.ipv6_dhcp, 1, t("DHCPv6 Stateless"));
            });
            ui.horizontal(|ui| {
                theme::form_indent(ui);
                ui.radio_value(&mut lan.ipv6_dhcp, 2, t("DHCPv6 Stateful"));
            });
            ui.add_space(6.0);
            theme::read_only(ui, t("IPv6 Address"), &lan.ipv6_addr, FIELD_W);
        },
    );
    ui.add_space(6.0);
    theme::section(ui, t("General"), |ui| {
        theme::field(ui, t("Hostname"), &mut sys.bmc.lan.hostname, FIELD_W);
        theme::read_only(ui, t("MAC Address"), &sys.bmc.lan.mac, FIELD_W);
        ui.horizontal(|ui| {
            theme::form_label(ui, "VLAN");
            let mut vlan = sys.bmc.lan.vlan;
            let vlan_label = if vlan { t("ON") } else { t("OFF") };
            if theme::toggle(ui, &mut vlan, vlan_label) {
                sys.bmc.lan.vlan = vlan;
            }
        });
        if sys.bmc.lan.vlan {
            theme::field(ui, t("VLAN ID"), &mut sys.bmc.lan.vlan_id, 120.0);
        }
        ui.horizontal(|ui| {
            theme::form_label(ui, t("LAN Interface"));
            ui.radio_value(&mut sys.bmc.lan.iface, 0, t("Dedicated"));
            ui.radio_value(&mut sys.bmc.lan.iface, 1, t("Share"));
            ui.radio_value(&mut sys.bmc.lan.iface, 2, t("Failover"));
        });
        theme::read_only(ui, t("RMCP Port"), &sys.bmc.lan.rmcp_port, 120.0);
        theme::read_only(ui, t("Active Interface"), &sys.bmc.lan.active_iface, 200.0);
        theme::read_only(ui, t("Link"), &sys.bmc.lan.link, 200.0);
    });
    ui.add_space(6.0);
}

fn snmp_tab(ui: &mut egui::Ui, sys: &mut System) {
    theme::section(ui, "SNMP", |ui| {
        theme::field(ui, t("Community"), &mut sys.bmc.lan.snmp_community, 180.0);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            theme::form_label(ui, t("SNMP Trap Receivers"));
            egui::Grid::new("traps")
                .striped(true)
                .num_columns(2)
                .spacing([16.0, 2.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(t("IP Address")).size(11.5).strong());
                    ui.label(RichText::new(t("MAC Address")).size(11.5).strong());
                    ui.end_row();
                    for t in sys.bmc.lan.traps.iter_mut() {
                        ui.add(
                            egui::TextEdit::singleline(&mut t.ip)
                                .desired_width(130.0)
                                .font(egui::FontId::proportional(11.5)),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut t.mac)
                                .desired_width(150.0)
                                .font(egui::FontId::proportional(11.5)),
                        );
                        ui.end_row();
                    }
                });
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(t(
                "To remove a receiver set both IP and MAC to 0.0.0.0 and 00:00:00:00:00:00, then Save.",
            ))
            .color(DIM())
            .size(11.0),
        );
    });
}

fn rakp_tab(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    theme::section(ui, "SMC RAKP", |ui| {
        let mut rakp = sys.bmc.lan.rakp;
        let rakp_label = if rakp { t("Enabled") } else { t("Disabled") };
        ui.horizontal(|ui| {
            if theme::toggle(ui, &mut rakp, rakp_label) {
                sys.bmc.lan.rakp = rakp;
                sess.status = if rakp {
                    t("SMC RAKP enabled. The session will be terminated.").into()
                } else {
                    t("SMC RAKP disabled. The session will be terminated.").into()
                };
            }
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(t(
                "SMC RAKP (RMCP+ Authenticated Key-Exchange Protocol) should be enabled in the viewer \
                 only if the BMC has already enabled SMC RAKP, otherwise the connection will fail.",
            ))
            .color(DIM())
            .size(11.5),
        );
    });
}

pub fn users(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    load_live(sys, sess, if sess.users_tab == 0 { "users" } else { "fru" }, false);
    let live = is_live(sys, sess);
    ui.horizontal(|ui| {
        if ui.button(t("Refresh")).clicked() {
            if live {
                load_live(sys, sess, if sess.users_tab == 0 { "users" } else { "fru" }, true);
            } else {
                sess.status = t("Reading FRU data done").into();
            }
        }
        if ui.button(t("Save")).clicked() {
            sess.status = if live {
                t("Changes to users are written to the board as you make them").into()
            } else {
                t("Save configuration successfully").into()
            };
        }
        if sess.users_tab == 0 && ui.button(t("Add User")).clicked() {
            sess.new_user_open = true;
            sess.new_user_name.clear();
            sess.new_user_password.clear();
            sess.new_user_confirm.clear();
            sess.new_user_priv = 0;
            sess.new_user_sol = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt("userstab")
                .width(110.0)
                .selected_text(if sess.users_tab == 0 { t("Users") } else { t("FRU") })
                .show_ui(ui, |ui| {
                    crate::theme::menu_style(ui);
                    ui.selectable_value(&mut sess.users_tab, 0, t("Users"));
                    ui.selectable_value(&mut sess.users_tab, 1, t("FRU"));
                });
        });
    });
    ui.add_space(4.0);
    if sess.users_tab == 1 {
        fru_page(ui, sys);
        return;
    }
    ui.horizontal(|ui| {
        let arrow = if sess.users_advanced { "-" } else { "+" };
        if theme::ghost_button(ui, RichText::new(format!("{}   {}", arrow, t("Advanced Settings"))).size(12.5)).clicked()
        {
            sess.users_advanced = !sess.users_advanced;
        }
    });
    if sess.users_advanced {
        egui::Frame::none()
            .fill(PANEL())
            .stroke(Stroke::new(1.0_f32, BORDER()))
            .inner_margin(egui::Margin::same(10.0_f32))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Failed login attempt lockout threshold")).color(DIM()));
                    ui.add(egui::TextEdit::singleline(&mut sess.lockout_threshold).desired_width(50.0));
                    ui.label(RichText::new(t("attempts")).color(DIM()));
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Failed login counter reset")).color(DIM()));
                    ui.add(egui::TextEdit::singleline(&mut sess.lockout_reset).desired_width(50.0));
                    ui.label(RichText::new(t("minutes")).color(DIM()));
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Account lockout duration")).color(DIM()));
                    ui.add(egui::TextEdit::singleline(&mut sess.lockout_duration).desired_width(50.0));
                    ui.label(RichText::new(t("minutes")).color(DIM()));
                });
            });
    }
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("userstable")
                .striped(true)
                .num_columns(7)
                .spacing([26.0, 6.0])
                .min_col_width(48.0)
                .show(ui, |ui| {
                    for h in [
                        "",
                        t("User ID"),
                        t("User Name"),
                        t("Network Privileges"),
                        t("SOL Privileges"),
                        "",
                        "",
                    ] {
                        ui.label(RichText::new(h).strong().size(12.0));
                    }
                    ui.end_row();
                    let mut remove: Option<u8> = None;
                    // Deleting an account cannot be undone: ask first.
                    if let Some((id, name)) = sess.delete_user_ask.clone() {
                        let mut answer = None;
                        egui::Window::new(t("Request Confirmation"))
                            .collapsible(false)
                            .resizable(false)
                            .pivot(egui::Align2::CENTER_CENTER)
                            .default_pos(ui.ctx().screen_rect().center())
                            .show(ui.ctx(), |ui| {
                                ui.label(crate::tr!("Are you sure you want to delete user {name} (ID {id})?", name = name, id = id));
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if ui.button(t("OK")).clicked() {
                                        answer = Some(true);
                                    }
                                    if ui.button(t("Cancel")).clicked() {
                                        answer = Some(false);
                                    }
                                });
                            });
                        if let Some(yes) = answer {
                            sess.delete_user_ask = None;
                            if yes {
                                remove = Some(id);
                            }
                        }
                    }
                    let mut toggle: Option<(u8, bool)> = None;
                    let mut sol_toggle: Option<(u8, bool)> = None;
                    for u in sys.bmc.users.iter_mut() {
                        if live && (u.name.is_empty() || u.name == "(empty)") && u.id >= 2 {
                            // Free slots on a real board are not listed.
                            continue;
                        }
                        let status = if u.enabled {
                            crate::model::Status::Ok
                        } else {
                            crate::model::Status::Na
                        };
                        if theme::mark(ui, status).clicked() {
                            if live {
                                toggle = Some((u.id, !u.enabled));
                            } else {
                                u.enabled = !u.enabled;
                            }
                        }
                        ui.label(u.id.to_string());
                        ui.label(&u.name);
                        ui.label(crate::i18n::t_owned(&u.privilege));
                        let net = if u.net {
                            crate::model::Status::Ok
                        } else {
                            crate::model::Status::Critical
                        };
                        if theme::mark(ui, net)
                            .on_hover_text(t("Network privileges"))
                            .clicked()
                        {
                            u.net = !u.net;
                        }
                        let sol = if u.sol {
                            crate::model::Status::Ok
                        } else {
                            crate::model::Status::Critical
                        };
                        if theme::mark(ui, sol)
                            .on_hover_text(t("SOL privileges"))
                            .clicked()
                        {
                            if live {
                                sol_toggle = Some((u.id, !u.sol));
                            } else {
                                u.sol = !u.sol;
                            }
                        }
                        if theme::ghost_button(ui, RichText::new(t("Edit")).size(12.5).color(LINK())).clicked()
                        {
                            sess.new_user_open = true;
                            sess.new_user_name = u.name.clone();
                            sess.new_user_password.clear();
                            sess.new_user_confirm.clear();
                            sess.new_user_sol = u.sol;
                            sess.new_user_priv = model::PRIVILEGES
                                .iter()
                                .position(|p| *p == u.privilege)
                                .unwrap_or(0);
                        }
                        if theme::ghost_button(ui, RichText::new(t("Delete")).size(12.5).color(RED())).clicked()
                        {
                            sess.delete_user_ask = Some((u.id, u.name.clone()));
                        }
                        ui.end_row();
                    }
                    if live {
                        let result = if let Some(id) = remove {
                            Some(crate::live::delete_user(sys, sess, id))
                        } else if let Some((id, on)) = toggle {
                            Some(crate::live::set_user_enabled(sys, sess, id, on))
                        } else if let Some((id, on)) = sol_toggle {
                            Some(
                                sess.client
                                    .as_mut()
                                    .ok_or_else(|| t("not connected").to_string())
                                    .and_then(|c| {
                                        crate::ipmi_cmds::set_user_sol(c, crate::live::LAN_CHANNEL, id, on)
                                    })
                                    .and_then(|_| crate::live::load_users(sys, sess, crate::live::LAN_CHANNEL))
                                    .map(|_| if on { crate::tr!("SOL enabled for user {id}", id = id) } else { crate::tr!("SOL disabled for user {id}", id = id) }),
                            )
                        } else {
                            None
                        };
                        if let Some(r) = result {
                            sess.status = r.unwrap_or_else(|e| crate::tr!("The board refused: {error}", error = e));
                        }
                    } else if let Some(id) = remove {
                        sys.bmc.users.retain(|u| u.id != id);
                        sess.status = t("User deleted").into();
                    }
                });
        });
}

fn fru_page(ui: &mut egui::Ui, sys: &mut System) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for group in &sys.bmc.fru {
                theme::section(ui, &group.title, |ui| {
                    egui::Grid::new(format!("fru{}", group.title))
                        .num_columns(2)
                        .spacing([18.0, 3.0])
                        .show(ui, |ui| {
                            for (k, v) in &group.rows {
                                ui.label(RichText::new(k).color(DIM()));
                                ui.label(v);
                                ui.end_row();
                            }
                        });
                });
                ui.add_space(4.0);
            }
            ui.label(
                RichText::new(t(
                    "Update FRU writes the board and product information back to the BMC. \
                     On systems that keep FRU data in flash this can take a while.",
                ))
                .color(DIM())
                .size(11.5),
            );
        });
}

const SOL_LINES: [&str; 17] = [
    "BMC SOL session opened (115200 8N1)",
    "",
    "POST: CPU0 initialized",
    "POST: CPU1 initialized",
    "POST: memory training 64GB @ 2666 MT/s",
    "POST: PCIe slot 1 - x16 link up",
    "POST: PCIe slot 3 - x8 link up",
    "POST: USB controller initialized",
    "POST: network option ROM PXE 2.1",
    "Booting from Hard Disk",
    "GRUB loading...",
    "Linux version 6.8.0 (console ttyS1)",
    "systemd[1]: Reached target Local File Systems",
    "systemd[1]: Started Network Manager",
    "systemd[1]: Reached target Multi-User System",
    "",
    "login: ",
];

pub fn text_console(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Power Status: ")).color(DIM()));
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
        ui.painter().circle_filled(
            rect.center(),
            5.0,
            if sys.bmc.powered { GREEN() } else { DIM() },
        );
        ui.label(if sys.bmc.powered { t("On") } else { t("Off") });
        ui.add_space(10.0);
        if theme::ghost_button(ui, RichText::new(t("Refresh")).size(12.5).color(LINK())).clicked()
        {
            sess.status = t("Get Chassis Power state succeeded").into();
        }
    });
    ui.add_space(4.0);
    // A real board: the SOL session from `sol.rs`. Sample systems keep the
    // scripted demo below.
    let live = !sys.demo;
    let term_id = egui::Id::new(("sol_term", sys.ip.clone()));
    let mut focus_now = false;
    if live {
        if !sess.logged_in && sess.sol_conn.is_some() {
            // Logged out while the console ran: stop it (deactivates).
            sess.sol_conn = None;
            sess.sol_running = false;
        }
        let mut ended = None;
        if let Some(conn) = sess.sol_conn.as_ref() {
            let out = conn.take_output();
            if !out.is_empty() {
                sess.sol_term
                    .feed(&out, crate::sol::Charset::from_name(&sess.sol_encoding));
            }
            if !sess.sol_term.replies.is_empty() {
                conn.send(&std::mem::take(&mut sess.sol_term.replies));
            }
            let state = conn.state();
            let shown_key = term_id.with("shown");
            let text = match &state {
                crate::sol::SolState::Connecting(s)
                | crate::sol::SolState::Active(s)
                | crate::sol::SolState::Closed(s)
                | crate::sol::SolState::Failed(s) => s.clone(),
            };
            let before = ui.data(|d| d.get_temp::<String>(shown_key));
            if before.as_deref() != Some(text.as_str()) {
                // Only on a change, so the page's other messages stay put.
                sess.status = text.clone();
                ui.data_mut(|d| d.insert_temp(shown_key, text));
                if matches!(state, crate::sol::SolState::Active(_)) {
                    focus_now = true;
                }
            }
            match state {
                crate::sol::SolState::Closed(_) | crate::sol::SolState::Failed(_) => ended = Some(()),
                _ => {}
            }
        }
        if ended.is_some() {
            sess.sol_conn = None;
            sess.sol_running = false;
            sess.break_icon = ["lost", "failed", "切断", "失敗", "断开", "失败", "χάθηκε", "απέτυχε"].iter().any(|w| sess.status.contains(w));
        }
        if sess.sol_conn.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }
    let term_h = (ui.available_height() - 60.0).max(200.0);
    egui::Frame::none()
        .fill(crate::theme::TERMINAL_BG())
        .stroke(Stroke::new(1.0_f32, BORDER()))
        .inner_margin(egui::Margin::same(4.0_f32))
        .show(ui, |ui| {
            ui.set_min_height(term_h);
            if live {
                let charset = crate::sol::Charset::from_name(&sess.sol_encoding);
                crate::sol::screen_ui(
                    ui,
                    &mut sess.sol_term,
                    sess.sol_conn.as_ref(),
                    sess.sol_linux_keys,
                    charset,
                    term_id,
                    term_h - 8.0,
                    focus_now,
                );
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("solterm")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .max_height(term_h - 8.0)
                .show(ui, |ui| {
                    if sess.sol_log.is_empty() {
                        ui.label(
                            RichText::new(t("Console redirection is stopped. Press Start to open the text console."))
                                .color(DIM())
                                .size(12.0),
                        );
                    }
                    for line in &sess.sol_log {
                        ui.label(RichText::new(line).monospace().color(TEXT()));
                    }
                });
        });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_start = !sess.sol_running && (!live || sess.logged_in);
            let start = ui
                .add_enabled(can_start, egui::Button::new(t("Start")).min_size(Vec2::new(64.0, 22.0)));
            let start = if live && !sess.logged_in {
                start.on_disabled_hover_text(t("Log in on the Login page first."))
            } else {
                start
            };
            if start.clicked() {
                sess.sol_running = true;
                if live {
                    sess.sol_term.clear();
                    ui.data_mut(|d| d.remove::<String>(term_id.with("shown")));
                    sess.sol_conn = Some(crate::sol::Sol::open(
                        &sys.ip,
                        sess.login_id.trim(),
                        &sess.password,
                        sess.sol_encrypt,
                    ));
                    sess.status = crate::tr!("Opening the text console on {host}…", host = sys.ip);
                } else {
                    sess.sol_log.clear();
                    sess.sol_lines = 0;
                    sess.sol_next = std::time::Instant::now();
                    sess.status = t("SOL Successful").into();
                }
            }
            if ui
                .add_enabled(sess.sol_running, egui::Button::new(t("Stop")).min_size(Vec2::new(64.0, 22.0)))
                .clicked()
            {
                sess.sol_running = false;
                // Dropping the session deactivates the payload and closes
                // the RMCP+ session on its own thread.
                if let Some(conn) = sess.sol_conn.take() {
                    conn.close();
                }
                sess.status = t("stop console redirection succeeded").into();
            }
            ui.add_enabled(
                !sess.sol_running,
                egui::Checkbox::new(&mut sess.sol_encrypt, t("RMCP+ Encryption")),
            );
            if live {
                ui.checkbox(&mut sess.sol_linux_keys, t("Linux function keys"))
                    .on_hover_text(t(
                        "Off: F1-F12, Home, End, Insert, Delete and the page keys send the \
                         VT100+ codes a BIOS expects. On: the Linux console's ESC [ n ~ codes.",
                    ));
            }
            egui::ComboBox::from_id_salt("utf8")
                .width(90.0)
                .selected_text(sess.sol_encoding.clone())
                .show_ui(ui, |ui| {
                    crate::theme::menu_style(ui);
                    for e in ["UTF-8", "ISO-8859-1", "ASCII"] {
                        ui.selectable_value(&mut sess.sol_encoding, e.to_string(), e);
                    }
                });
            egui::ComboBox::from_id_salt("baud")
                .width(100.0)
                .selected_text(sess.sol_baud.clone())
                .show_ui(ui, |ui| {
                    crate::theme::menu_style(ui);
                    for b in ["9600", "19200", "38400", "57600", "115200"] {
                        ui.selectable_value(&mut sess.sol_baud, b.to_string(), b);
                    }
                });
            ui.label(RichText::new(t("Baud Rate (bps)")).color(DIM()));
        });
    });
    if live {
        return;
    }
    // simulated console stream
    if sess.sol_running && std::time::Instant::now() >= sess.sol_next {
        if sess.sol_lines < SOL_LINES.len() {
            sess.sol_log.push(SOL_LINES[sess.sol_lines].to_string());
            sess.sol_lines += 1;
            sess.sol_next = std::time::Instant::now() + std::time::Duration::from_millis(500);
        }
    }
    if sess.sol_running {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        ui.label(
            RichText::new(t("Console output above is sample text from the demo BMC data."))
                .color(DIM())
                .size(11.0),
        );
    }
}

/// X11 keysyms for the keys that do not produce text (RFC 6143 §7.5.4).
pub(crate) fn special_keysym(key: egui::Key) -> Option<u32> {
    use egui::Key::*;
    Some(match key {
        ArrowDown => 0xFF54,
        ArrowLeft => 0xFF51,
        ArrowRight => 0xFF53,
        ArrowUp => 0xFF52,
        Escape => 0xFF1B,
        Tab => 0xFF09,
        Backspace => 0xFF08,
        Enter => 0xFF0D,
        Space => 0x20,
        Insert => 0xFF63,
        Delete => 0xFFFF,
        Home => 0xFF50,
        End => 0xFF57,
        PageUp => 0xFF55,
        PageDown => 0xFF56,
        F1 => 0xFFBE,
        F2 => 0xFFBF,
        F3 => 0xFFC0,
        F4 => 0xFFC1,
        F5 => 0xFFC2,
        F6 => 0xFFC3,
        F7 => 0xFFC4,
        F8 => 0xFFC5,
        F9 => 0xFFC6,
        F10 => 0xFFC7,
        F11 => 0xFFC8,
        F12 => 0xFFC9,
        _ => return None,
    })
}

/// Keysyms for keys held with Ctrl or Alt, where the platform sends no text.
pub(crate) fn combo_keysym(key: egui::Key) -> Option<u32> {
    use egui::Key::*;
    let k = match key {
        A => 'a', B => 'b', C => 'c', D => 'd', E => 'e', F => 'f', G => 'g', H => 'h',
        I => 'i', J => 'j', K => 'k', L => 'l', M => 'm', N => 'n', O => 'o', P => 'p',
        Q => 'q', R => 'r', S => 's', T => 't', U => 'u', V => 'v', W => 'w', X => 'x',
        Y => 'y', Z => 'z',
        Num0 => '0', Num1 => '1', Num2 => '2', Num3 => '3', Num4 => '4',
        Num5 => '5', Num6 => '6', Num7 => '7', Num8 => '8', Num9 => '9',
        Minus => '-', Equals => '=', Comma => ',', Period => '.', Slash => '/',
        Semicolon => ';', Quote => '\'', OpenBracket => '[', CloseBracket => ']',
        Backslash => '\\', Backtick => '`',
        _ => return None,
    };
    Some(k as u32)
}

pub(crate) const KEY_CTRL: u32 = 0xFFE3;
pub(crate) const KEY_SHIFT: u32 = 0xFFE1;
pub(crate) const KEY_ALT: u32 = 0xFFE9;
pub(crate) const KEY_SUPER: u32 = 0xFFEB;

pub(crate) const MOD_KEYS: [(u8, u32); 4] = [(1, KEY_SHIFT), (2, KEY_CTRL), (4, KEY_ALT), (8, KEY_SUPER)];

/// Held modifiers as bits (shift 1, ctrl 2, alt/option 4, Mac command →
/// the server's Windows/Super key 8).
pub(crate) fn mods_bits(m: egui::Modifiers) -> u8 {
    (m.shift as u8) | (m.ctrl as u8) << 1 | (m.alt as u8) << 2 | (m.mac_cmd as u8) << 3
}

/// Presses or releases modifier keys on the server so they match `want`.
/// Returns the number of key events sent.
pub(crate) fn sync_mods(conn: &crate::console::Console, held: &mut u8, want: u8) -> u32 {
    let mut n = 0;
    for (bit, ks) in MOD_KEYS {
        let had = *held & bit != 0;
        let has = want & bit != 0;
        if had != has {
            conn.key(ks, has);
            n += 1;
        }
    }
    *held = want;
    n
}

pub(crate) fn release_mods(conn: &crate::console::Console, held: &mut u8) {
    sync_mods(conn, held, 0);
}

/// Holds `mods`, taps `key`, lets go in reverse order.
pub(crate) fn key_combo(conn: &crate::console::Console, mods: &[u32], key: u32) -> u32 {
    for m in mods {
        conn.key(*m, true);
    }
    conn.tap(key);
    for m in mods.iter().rev() {
        conn.key(*m, false);
    }
    2 + 2 * mods.len() as u32
}

/// The US-layout key that types `ch`: its unshifted keysym and whether Shift
/// must be held (a KVM sends keys, not characters).
pub(crate) fn char_key(ch: char) -> Option<(u32, bool)> {
    let base = |c: char| Some((c as u32, true));
    match ch {
        'a'..='z' | '0'..='9' => Some((ch as u32, false)),
        'A'..='Z' => Some((ch.to_ascii_lowercase() as u32, true)),
        ' ' => Some((0x20, false)),
        '\n' => Some((0xFF0D, false)),
        '\t' => Some((0xFF09, false)),
        '-' | '=' | '[' | ']' | '\\' | ';' | '\'' | ',' | '.' | '/' | '`' => Some((ch as u32, false)),
        '!' => base('1'),
        '@' => base('2'),
        '#' => base('3'),
        '$' => base('4'),
        '%' => base('5'),
        '^' => base('6'),
        '&' => base('7'),
        '*' => base('8'),
        '(' => base('9'),
        ')' => base('0'),
        '_' => base('-'),
        '+' => base('='),
        '{' => base('['),
        '}' => base(']'),
        '|' => base('\\'),
        ':' => base(';'),
        '"' => base('\''),
        '<' => base(','),
        '>' => base('.'),
        '?' => base('/'),
        '~' => base('`'),
        _ => None,
    }
}

/// Types `text` on the server as key presses. Characters outside the US
/// keyboard go as Unicode keysyms (the board may ignore those). Returns the
/// number of key events sent.
pub(crate) fn type_text(conn: &crate::console::Console, text: &str) -> u32 {
    let mut n = 0;
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        match char_key(ch) {
            Some((ks, shift)) => {
                if shift {
                    conn.key(KEY_SHIFT, true);
                }
                conn.tap(ks);
                if shift {
                    conn.key(KEY_SHIFT, false);
                }
                n += if shift { 4 } else { 2 };
            }
            None => {
                let cp = ch as u32;
                conn.tap(if cp <= 0xFF { cp } else { 0x0100_0000 + cp });
                n += 2;
            }
        }
    }
    n
}

/// Escapes text for an HTML attribute value.
fn html_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The one-time page that signs in to the board's web interface: it posts
/// user and password to the board's own login form (`/cgi/login.cgi`,
/// fields `name` and `pwd`, the same request the console launch uses) and
/// the board answers with its main menu and a session cookie.
fn web_login_page(host: &str, user: &str, password: &str) -> String {
    let host_url = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Signing in…</title></head>\
         <body style=\"font:14px -apple-system,Segoe UI,sans-serif;color:#555;margin:40px\">\
         Signing in to {shown}…\
         <form id=\"f\" method=\"post\" action=\"https://{action}/cgi/login.cgi\">\
         <input type=\"hidden\" name=\"name\" value=\"{user}\">\
         <input type=\"hidden\" name=\"pwd\" value=\"{password}\"></form>\
         <script>document.getElementById('f').submit();</script></body></html>",
        shown = html_attr(host),
        action = html_attr(&host_url),
        user = html_attr(user),
        password = html_attr(password),
    )
}

/// Opens the board's web page in the browser already signed in. Without a
/// saved user and password it just opens the login page. The sign-in page
/// is written to a private temporary folder (readable by this user only)
/// and removed again after 30 seconds, so the password does not stay on
/// disk.
fn open_web_signed_in(host: &str, user: &str, password: &str) -> Result<String, String> {
    if host.is_empty() {
        return Err(t("no board address").into());
    }
    let plain = {
        let (h, port) = crate::ipmi::web_endpoint(host);
        let h = if h.contains(':') { format!("[{h}]") } else { h };
        if port == 443 { format!("https://{h}/") } else { format!("https://{h}:{port}/") }
    };
    if user.is_empty() || password.is_empty() {
        open_url(&plain)?;
        return Ok(crate::tr!("Opened {url} in the browser (no saved password, so sign in there)", url = plain));
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("bmc-studio-web-{}-{nonce}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("sign-in.html");
    std::fs::write(&file, web_login_page(host, user, password)).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
    let url = format!("file://{}", file.display());
    let opened = open_url(&url);
    let cleanup = (file.clone(), dir.clone());
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let _ = std::fs::remove_file(&cleanup.0);
        let _ = std::fs::remove_dir(&cleanup.1);
    });
    opened?;
    Ok(crate::tr!("Opened the web interface of {host}, signing in as {user}", host = host, user = user))
}

fn open_url(url: &str) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut command;
    #[cfg(target_os = "macos")]
    {
        command = std::process::Command::new("open");
    }
    #[cfg(target_os = "windows")]
    {
        command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        command = std::process::Command::new("xdg-open");
    }
    command
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(crate) fn save_console_png(host: &str, s: &crate::vnc::Screen) -> Result<String, String> {
    if s.width == 0 || s.height == 0 {
        return Err(t("no console picture yet").into());
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    // Into the Pictures folder (the working folder of an app started from
    // the Finder is "/", where nothing can be written).
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = [home.join("Pictures"), home.join("Desktop"), home.clone()]
        .into_iter()
        .find(|d| d.is_dir())
        .unwrap_or(home);
    let name = dir
        .join(format!("kvm_{}_{}.png", host.replace(['.', ':'], "-"), stamp))
        .to_string_lossy()
        .to_string();
    image::save_buffer(
        &name,
        &s.rgba,
        s.width as u32,
        s.height as u32,
        image::ColorType::Rgba8,
    )
    .map_err(|e| e.to_string())?;
    Ok(name)
}

pub fn kvm(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    if sess.kvm_host.is_empty() {
        sess.kvm_host = sys.ip.clone();
    }
    // The original viewer logs in to the console with the same IPMI user and
    // password the system was opened with (KVMATENPanel → iKVMLunchar).
    if sess.kvm_user.is_empty() && !sess.login_id.is_empty() {
        sess.kvm_user = sess.login_id.clone();
    }
    if sess.kvm_password.is_empty() && !sess.password.is_empty() {
        sess.kvm_password = sess.password.clone();
    }
    let mut connect = false;
    let mut disconnect = false;

    if sess.kvm_iface == 1 {
        sess.kvm_iface = 0;
    }
    let running = sess.kvm_conn.is_some() || sess.kvm_pending.is_some();
    ui.horizontal(|ui| {
        let (label, fill, text_col) = if running {
            (t("Disconnect"), WHITE(), TEXT())
        } else {
            (t("Launch KVM Console"), SELECT(), Color32::WHITE)
        };
        let b = egui::Button::new(RichText::new(label).color(text_col).strong())
            .fill(fill)
            .min_size(Vec2::new(150.0, 30.0));
        if ui.add(b).clicked() {
            if running {
                disconnect = true;
            } else {
                connect = true;
            }
        }
        ui.checkbox(&mut sess.kvm_window, t("Open in its own window")).on_hover_text(t(
            "Show the server's screen in a separate window that you can move, resize \
             or make full screen; the picture always fills it.",
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::icons::label_button(ui, crate::icons::Icon::Monitor, t("Open web interface"))
                .on_hover_text(t("Open the board's own web page in the browser, already signed in"))
                .clicked()
            {
                // Signed in with the console's user, or the session's.
                let (user, password) = if !sess.kvm_user.trim().is_empty() && !sess.kvm_password.is_empty() {
                    (sess.kvm_user.trim().to_string(), sess.kvm_password.clone())
                } else {
                    (sess.login_id.trim().to_string(), sess.password.clone())
                };
                sess.status = match open_web_signed_in(sess.kvm_host.trim(), &user, &password) {
                    Ok(m) => m,
                    Err(e) => crate::tr!("Could not open a browser: {error}", error = e),
                };
            }
        });
    });
    let kind = match sess.kvm_iface {
        3 => "Supermicro iKVM (IVTP)",
        2 => "VNC",
        _ => "Supermicro iKVM",
    };
    // A lab board on its own port keeps its console elsewhere: show where
    // the console really goes, not "host:port:5900".
    let (shown_host, shown_port) = match sess.kvm_port.trim().parse::<u16>() {
        Ok(p) if crate::ipmi::explicit_port(&sess.kvm_host).is_some() => {
            let (h, p) = crate::ipmi::console_endpoint(&sess.kvm_host, p);
            (h, p.to_string())
        }
        _ => (sess.kvm_host.trim().to_string(), sess.kvm_port.trim().to_string()),
    };
    ui.add_space(2.0);
    ui.label(
        RichText::new(crate::tr!(
            "{kind} at {host}:{port}  ·  signs in as {user}",
            kind = kind,
            host = shown_host,
            port = shown_port,
            user = if sess.kvm_user.trim().is_empty() { "—" } else { sess.kvm_user.trim() }
        ))
        .color(DIM())
        .size(12.0),
    );
    ui.add_space(4.0);
    egui::CollapsingHeader::new(RichText::new(t("Connection settings")).size(13.0))
        .id_salt("kvm-settings")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("kvm-settings-grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(t("Console type")).color(DIM()));
                    ui.horizontal(|ui| {
                        if ui.radio_value(&mut sess.kvm_iface, 0, t("Supermicro iKVM")).clicked() {
                            sess.kvm_port = crate::vnc::DEFAULT_PORT.to_string();
                        }
                        if ui.radio_value(&mut sess.kvm_iface, 3, t("Supermicro iKVM (IVTP)")).clicked() {
                            // The board's own console lives on 7578; the RFB consoles use 5900.
                            sess.kvm_port = crate::ivtp::IVTP_PORT.to_string();
                        }
                        if ui.radio_value(&mut sess.kvm_iface, 2, t("Standard VNC")).clicked() {
                            sess.kvm_port = crate::vnc::DEFAULT_PORT.to_string();
                        }
                    });
                    ui.end_row();
                    ui.label(RichText::new(t("Address")).color(DIM()));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut sess.kvm_host).desired_width(160.0));
                        ui.label(RichText::new(t("port")).color(DIM()));
                        ui.add(egui::TextEdit::singleline(&mut sess.kvm_port).desired_width(56.0));
                    });
                    ui.end_row();
                    if sess.kvm_iface != 2 {
                        ui.label(RichText::new(t("User")).color(DIM()));
                        ui.add(egui::TextEdit::singleline(&mut sess.kvm_user).desired_width(160.0));
                        ui.end_row();
                    }
                    ui.label(RichText::new(t("Password")).color(DIM()));
                    ui.add(egui::TextEdit::singleline(&mut sess.kvm_password).password(true).desired_width(160.0));
                    ui.end_row();
                    if sess.kvm_iface == 3 {
                        // The IVTP console will not open without a token. The board hands one
                        // out over IPMI, so an empty box means "ask it with the login above".
                        ui.label(RichText::new(t("Session token")).color(DIM())).on_hover_text(t(
                            "16 characters from the board (IPMI netfn 0xC0, command 0x70, byte 0x48). \
                             Leave empty to fetch it with the login and password above.",
                        ));
                        ui.add(
                            egui::TextEdit::singleline(&mut sess.kvm_token)
                                .hint_text(t("ask the board"))
                                .desired_width(240.0),
                        );
                        ui.end_row();
                    }
                    if sess.kvm_iface == 0 {
                        ui.label(RichText::new(t("Encryption")).color(DIM()));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut sess.kvm_tls, 0, t("Automatic"));
                            ui.radio_value(&mut sess.kvm_tls, 1, t("Off"));
                            ui.radio_value(&mut sess.kvm_tls, 2, t("On"));
                        });
                        ui.end_row();
                        ui.label(RichText::new(t("IPMIView folder")).color(DIM())).on_hover_text(t(
                            "The encrypted console of some older Supermicro boards accepts only the client \
                             certificate that comes with Supermicro's IPMIView. Newer firmware and every other \
                             page work without it. Leave empty to look in the usual places.",
                        ));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut sess.kvm_cert_dir)
                                    .hint_text(t("only some older boards need it"))
                                    .desired_width(240.0),
                            );
                            if ui.button(t("Choose…")).clicked() {
                                crate::kvm_extras::choose_ipmiview(sess);
                            }
                        });
                        ui.end_row();
                    }
                });
        });
    ui.add_space(6.0);

    if connect {
        let host = sess.kvm_host.trim().to_string();
        let password = sess.kvm_password.clone();
        if sess.kvm_iface == 3 {
            let port = sess
                .kvm_port
                .trim()
                .parse::<u16>()
                .unwrap_or(crate::ivtp::IVTP_PORT);
            sess.kvm_pending = Some(crate::console::open_ivtp_in_background(
                host.clone(),
                port,
                sess.kvm_user.trim().to_string(),
                password,
                sess.kvm_token.clone(),
            ));
            sess.status = crate::tr!("Asking {host} for a console token…", host = host);
        } else {
            let port = sess
                .kvm_port
                .trim()
                .parse::<u16>()
                .unwrap_or(crate::vnc::DEFAULT_PORT);
            let login = if sess.kvm_iface == 2 {
                crate::vnc::Login::Vnc { password }
            } else {
                crate::vnc::Login::Aten {
                    user: sess.kvm_user.trim().to_string(),
                    password,
                    secure: crate::vnc::Secure {
                        tls: match sess.kvm_tls {
                            1 => crate::tls::TlsMode::Off,
                            2 => crate::tls::TlsMode::On,
                            _ => crate::tls::TlsMode::Auto,
                        },
                        cert_dir: sess.kvm_cert_dir.trim().to_string(),
                    },
                }
            };
            sess.kvm_conn = Some(crate::console::Console::Vnc(crate::vnc::Kvm::connect_with(
                &host, port, login,
            )));
            sess.kvm_launched = true;
            sess.kvm_tex = None;
            sess.kvm_tex_gen = 0;
            sess.kvm_tex_size = (0, 0);
            sess.kvm_last_pointer = None;
            let (h, p) = if crate::ipmi::explicit_port(&host).is_some() {
                crate::ipmi::console_endpoint(&host, port)
            } else {
                (host.clone(), port)
            };
            sess.status = crate::tr!("Opening the console on {host}:{port}…", host = h, port = p);
        }
    }

    // A console that is still being opened in the background lands here.
    if let Some(rx) = sess.kvm_pending.take() {
        match rx.try_recv() {
            Ok(Ok(c)) => {
                sess.kvm_conn = Some(crate::console::Console::Ivtp(c));
                sess.kvm_launched = true;
                sess.kvm_tex = None;
                sess.kvm_tex_gen = 0;
                sess.kvm_tex_size = (0, 0);
                sess.kvm_last_pointer = None;
                sess.status = t("Console open").into();
            }
            Ok(Err(e)) if e.starts_with(crate::console::NO_IVTP) || e.contains("(completion code c1h)") => {
                // The board's console is the RFB/ATEN one: switch to it.
                let host = sess.kvm_host.trim().to_string();
                sess.kvm_iface = 0;
                sess.kvm_port = crate::vnc::DEFAULT_PORT.to_string();
                let login = crate::vnc::Login::Aten {
                    user: sess.kvm_user.trim().to_string(),
                    password: sess.kvm_password.clone(),
                    secure: crate::vnc::Secure::default(),
                };
                sess.kvm_conn = Some(crate::console::Console::Vnc(crate::vnc::Kvm::connect_with(
                    &host,
                    crate::vnc::DEFAULT_PORT,
                    login,
                )));
                sess.kvm_launched = true;
                sess.kvm_tex = None;
                sess.kvm_tex_gen = 0;
                sess.kvm_tex_size = (0, 0);
                sess.kvm_last_pointer = None;
                sess.status = crate::tr!(
                    "{host} has no IVTP console; opening its Supermicro iKVM console on port 5900…",
                    host = host
                );
            }
            Ok(Err(e)) => {
                sess.status = crate::tr!("Could not open the console: {error}", error = e);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                sess.kvm_pending = Some(rx);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(120));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }
    if disconnect {
        sess.kvm_conn = None;
        sess.kvm_launched = false;
        sess.kvm_tex = None;
        sess.kvm_tex_size = (0, 0);
        sess.status = t("KVM console closed").into();
    }

    if sess.kvm_window && sess.kvm_conn.is_some() {
        window_placeholder(ui, sess);
        return;
    }
    console_view(ui, sess, false);
}

/// Shown on the KVM page while the console lives in its own window.
fn window_placeholder(ui: &mut egui::Ui, sess: &mut Session) {
    ui.add_space(10.0);
    theme::section(ui, t("Console window"), |ui| {
        ui.label(t(
            "The server's screen is open in its own window. Resize it or make it full screen; \
             the picture always fills the window.",
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(t("Bring the console window to the front")).clicked() {
                sess.kvm_focus_window = true;
            }
            if ui.button(t("Show it in this tab instead")).clicked() {
                sess.kvm_window = false;
            }
        });
    });
}

/// Stops the console and forgets its picture.
pub fn close_console(sess: &mut Session) {
    crate::kvm_extras::release_held(sess);
    if let Some(c) = sess.kvm_conn.as_ref() {
        release_mods(c, &mut sess.kvm_mods);
    }
    sess.kvm_conn = None;
    sess.kvm_launched = false;
    sess.kvm_tex = None;
    sess.kvm_tex_size = (0, 0);
    sess.kvm_window_fit_for = (0, 0);
    sess.status = t("KVM console closed").into();
}

/// The window size that shows a `w`×`h` server screen at 100 % plus the
/// toolbar rows, shrunk (keeping the shape) to 90 % of the monitor.
pub fn console_window_size(w: usize, h: usize, monitor: Option<Vec2>) -> Vec2 {
    const CHROME_W: f32 = 24.0;
    const CHROME_H: f32 = 118.0;
    let (w, h) = (w.max(320) as f32, h.max(200) as f32);
    let mut scale = 1.0_f32;
    if let Some(m) = monitor.filter(|m| m.x > 0.0 && m.y > 0.0) {
        let room = Vec2::new(m.x * 0.9 - CHROME_W, m.y * 0.9 - CHROME_H);
        scale = (room.x / w).min(room.y / h).min(1.0).max(0.25);
    }
    Vec2::new((w * scale + CHROME_W).max(760.0), h * scale + CHROME_H)
}

/// The console itself: toolbar, "Type text" row, the picture and a status
/// line. Drawn on the KVM page, or alone in the console window.
pub fn console_view(ui: &mut egui::Ui, sess: &mut Session, in_window: bool) {
    crate::kvm_view::console_view(ui, sess, in_window)
}

pub fn virtual_media(ui: &mut egui::Ui, sys: &mut System, sess: &mut Session) {
    use crate::vmedia::Job;
    let live = is_live(sys, sess);
    vm_poll(ui, sys, sess);
    let busy = sess.vm_pending.is_some();
    let mut job: Option<Job> = None;
    // First visit on a real board: read the device status once.
    if live && !busy && !sess.live_loaded.contains(&"vmedia") {
        sess.live_loaded.push("vmedia");
        job = Some(Job::Refresh);
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new(t("Refresh"))).clicked() {
            if live {
                job = Some(Job::Refresh);
            } else {
                sess.status = t("Refresh virtual media status").into();
            }
        }
        if busy {
            ui.spinner();
        }
        ui.label(
            RichText::new(t("Requires SFT-OOB-LIC or SFT-DCMS-Single on the target device"))
                .color(DIM())
                .size(11.0),
        );
    });
    ui.add_space(4.0);
    theme::section(ui, t("Virtual Media Status"), |ui| {
        egui::Grid::new("vmstatus").striped(false)
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                if live {
                    // The board's own answer: one status byte per device.
                    match &sess.vm_devices {
                        Some(devs) if !devs.is_empty() => {
                            for (i, b) in devs.iter().take(3).enumerate() {
                                theme::form_label(ui, &crate::tr!("Device {number}", number = i + 1));
                                ui.label(crate::vmedia::device_text(*b));
                                ui.end_row();
                            }
                        }
                        _ => {
                            theme::form_label(ui, t("Devices"));
                            ui.label(if busy { t("Reading…") } else { t("Not read yet (press Refresh)") });
                            ui.end_row();
                        }
                    }
                    return;
                }
                theme::form_label(ui, t("Device 1"));
                ui.label(if sys.bmc.vm_mounted {
                    t("Virtual CD-ROM mounted")
                } else {
                    t("No media")
                });
                ui.end_row();
                theme::form_label(ui, t("Device 2"));
                ui.label(t("No media"));
                ui.end_row();
                theme::form_label(ui, t("Interface"));
                ui.label(t("SIM (WA) module"));
                ui.end_row();
            });
    });
    ui.add_space(6.0);
    theme::section(ui, t("Virtual CD-ROM"), |ui| {
        ui.horizontal(|ui| {
            theme::field(ui, t("Share Host"), &mut sys.bmc.vm_share, 200.0);
        });
        ui.horizontal(|ui| {
            theme::field(ui, t("Path to Image"), &mut sys.bmc.vm_path, 200.0);
        });
        ui.horizontal(|ui| {
            theme::form_label(ui, t("User / Password"));
            ui.add(
                egui::TextEdit::singleline(&mut sess.vm_user)
                    .desired_width(95.0)
                    .hint_text(t("user")),
            );
            ui.add(
                egui::TextEdit::singleline(&mut sess.vm_password)
                    .password(true)
                    .desired_width(95.0)
                    .hint_text(t("password")),
            );
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if live {
                let share = || {
                    crate::vmedia::Share::trimmed(
                        &sys.bmc.vm_share,
                        &sys.bmc.vm_path,
                        &sess.vm_user,
                        &sess.vm_password,
                    )
                };
                let mut chosen: Option<Job> = None;
                if ui.add_enabled(!busy, egui::Button::new(t("Mount"))).clicked() {
                    chosen = Some(Job::Mount(share()));
                }
                if ui.add_enabled(!busy, egui::Button::new(t("Unmount"))).clicked() {
                    chosen = Some(Job::Unmount);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new(t("Save")))
                    .on_hover_text(t("Store share host, path, user and password on the board without mounting"))
                    .clicked()
                {
                    chosen = Some(Job::Save(share()));
                }
                if ui.add_enabled(!busy, egui::Button::new(t("Refresh"))).clicked() {
                    chosen = Some(Job::Refresh);
                }
                // Same field checks the original makes before it talks to the board.
                match chosen {
                    Some(Job::Mount(s)) | Some(Job::Save(s)) if s.check().is_err() => {
                        sess.status = s.check().unwrap_err();
                    }
                    Some(j) => job = Some(j),
                    None => {}
                }
                return;
            }
            if ui.button(t("Mount")).clicked() {
                sys.bmc.vm_mounted = true;
                // The original's URL tag: 12 characters, the first one the
                // device index + 1 (_MtMethod_UploadIMA).
                let mut seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.subsec_nanos())
                    .unwrap_or(1);
                let tag = crate::mechanics::vm_tag(0, &mut |_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    (seed >> 16) as u8
                });
                sess.status = crate::tr!("Virtual media mounted: POST {tag}", tag = tag);
            }
            if ui.button(t("Unmount")).clicked() {
                sys.bmc.vm_mounted = false;
                sess.status = t("Virtual media unmounted").into();
            }
            if ui.button(t("Refresh")).clicked() {
                sess.status = t("Refresh virtual media status").into();
            }
        });
    });
    if let (Some(job), true) = (job, live) {
        sess.status = match &job {
            Job::Refresh => t("Reading virtual media status…").to_string(),
            Job::Save(_) => t("Storing the share settings on the board…").to_string(),
            Job::Mount(s) => crate::tr!("Mounting {share} (up to {secs} s)…", share = format!("\\\\{}{}", s.host, s.path), secs = crate::vmedia::MOUNT_POLLS),
            Job::Unmount => t("Unmounting the ISO image…").to_string(),
        };
        sess.vm_pending = Some(crate::vmedia::run_in_background(
            sys.ip.clone(),
            sess.login_id.trim().to_string(),
            sess.password.clone(),
            job,
        ));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    ui.add_space(6.0);
    theme::section(ui, t("Floppy Image Upload / Drive Redirection"), |ui| {
        theme::field(ui, t("Floppy image"), &mut sess.vm_floppy, 260.0);
        ui.horizontal(|ui| {
            theme::form_indent(ui);
            if ui.button(t("Open File")).clicked() {
                sess.status = t("Select a floppy image (max 1.44MB)").into();
            }
            if ui.button(t("Upload")).clicked() {
                sess.status = inspect_image(&sess.vm_floppy);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            theme::form_label(ui, t("Drive redirection"));
            if ui.button(t("Connect Drive")).clicked() {
                sess.status = t("Local drive connected for redirection").into();
            }
            if ui.button(t("Connect ISO")).clicked() {
                sess.status = inspect_iso(&sys.bmc.vm_path).unwrap_or_else(|e| e);
            }
            if ui.button(t("Stop Drive 1")).clicked() {
                sys.bmc.vm_mounted = false;
                sess.status = t("Drive 1 stopped").into();
            }
        });
    });
    ui.add_space(6.0);
    // What the shipped native library does with the image, from
    // libSharedLibrary64.jnilib.
    theme::section(ui, t("Media Limits (from the original)"), |ui| {
        egui::Grid::new("vmlimits").striped(false)
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                let rows = [
                    (
                        t("ISO 9660 block"),
                        crate::tr!(
                            "{bytes} bytes; the size comes from byte 80 of sector 16 (file offset {offset})",
                            bytes = crate::mechanics::ISO_BLOCK_SIZE,
                            offset = format!("0x{:X}", crate::mechanics::ISO_VOLUME_SPACE_OFFSET)
                        ),
                    ),
                    (
                        t("IMA / floppy limit"),
                        crate::tr!(
                            "{bytes} bytes ({hex}) = 1.44 MB, 2880 sectors of 512",
                            bytes = crate::mechanics::IMA_UPLOAD_LIMIT,
                            hex = format!("0x{:X}", crate::mechanics::IMA_UPLOAD_LIMIT)
                        ),
                    ),
                    (
                        t("Mount request"),
                        format!("POST {}", crate::mechanics::VM_ISO_IN),
                    ),
                    (
                        t("Eject request"),
                        format!("GET {}", crate::mechanics::VM_ISO_OUT),
                    ),
                    (
                        t("Floppy request"),
                        format!(
                            "POST {} / GET {}",
                            crate::mechanics::VM_FLOPPY_IN,
                            crate::mechanics::VM_FLOPPY_OUT
                        ),
                    ),
                    (
                        t("Media classes"),
                        crate::tr!(
                            "0x20-0x3F drive, 0x40-0x5F optical, {slots} slots each; anything else is refused",
                            slots = crate::mechanics::VM_SLOTS
                        ),
                    ),
                    (
                        t("Slot routing"),
                        crate::tr!(
                            "media type {media_type} -> {engine} engine, slot {slot}",
                            media_type = format!("0x{:02X}", 0x21),
                            engine = crate::mechanics::vm_engine(0x21).map(|e| e.0).unwrap_or("no"),
                            slot = crate::mechanics::vm_engine(0x21).map(|e| e.1).unwrap_or(0)
                        ),
                    ),
                    (
                        t("Upload envelope"),
                        crate::tr!(
                            "User-Agent {agent}, SID cookie, Content-Length = size + {overhead}",
                            agent = crate::mechanics::VM_USER_AGENT,
                            overhead = crate::mechanics::VM_HTTP_OVERHEAD
                        ),
                    ),
                    (
                        t("Wire encryption"),
                        crate::tr!(
                            "every media packet is RC4 with one fixed {bytes}-byte key",
                            bytes = crate::mechanics::VM_RC4_KEY.len()
                        ),
                    ),
                    (
                        t("Device identity"),
                        crate::mechanics::VM_DEVICE_IDS[0].trim_end().to_string(),
                    ),
                ];
                for (k, v) in rows {
                    theme::form_label(ui, k);
                    ui.label(RichText::new(v).color(DIM()));
                    ui.end_row();
                }
            });
    });
}

/// Picks up the answer of a virtual media job running in the background.
fn vm_poll(ui: &egui::Ui, sys: &mut System, sess: &mut Session) {
    let Some(rx) = sess.vm_pending.take() else {
        return;
    };
    match rx.try_recv() {
        Ok(out) => {
            if let Some(devs) = out.devices {
                sys.bmc.vm_mounted = crate::vmedia::any_iso_mounted(&devs);
                sess.vm_devices = Some(devs);
            }
            sess.status = out.message;
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            sess.vm_pending = Some(rx);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            sess.status = t("The virtual media job stopped without an answer").into();
        }
    }
}

/// Read the image the way the native library does and say what it found.
/// `_CalculateISOFileBlockNum` (0xb9a0) for ISOs,
/// `_CalculateImgFileBlockNum` (0xf170) plus the 0x168000 limit
/// (`_MtMethod_UploadIMA`, 0x39a0) for floppy and hard-disk images.
fn inspect_image(path: &str) -> String {
    let p = path.trim();
    if p.is_empty() {
        return t("No floppy image selected").into();
    }
    let lower = p.to_ascii_lowercase();
    let is_iso = lower.ends_with(".iso") || lower.ends_with(".cdr");
    match read_head(p, crate::mechanics::ISO_VOLUME_SPACE_OFFSET + 8) {
        Err(e) => format!("{}: {}", p, e),
        Ok((head, len)) => {
            if is_iso {
                match crate::mechanics::iso_total_blocks(&head) {
                    Some(blocks) => crate::tr!(
                        "ISO {path} queued for {target}: {blocks} blocks of {block_size} bytes, {mb} MB, Content-Length {length}",
                        path = p,
                        target = crate::mechanics::VM_ISO_IN,
                        blocks = blocks,
                        block_size = crate::mechanics::ISO_BLOCK_SIZE,
                        mb = blocks * crate::mechanics::ISO_BLOCK_SIZE / 1_000_000,
                        length = crate::mechanics::vm_content_length(len as usize)
                    ),
                    None => crate::tr!("{path}: shorter than an ISO volume descriptor", path = p),
                }
            } else if len > crate::mechanics::IMA_UPLOAD_LIMIT as u64 {
                crate::tr!(
                    "{path}: {bytes} bytes, the original refuses anything over {limit} bytes (1.44 MB)",
                    path = p,
                    bytes = len,
                    limit = crate::mechanics::IMA_UPLOAD_LIMIT
                )
            } else {
                match crate::mechanics::img_total_sectors(&head) {
                    Some(sectors) => crate::tr!(
                        "IMA {path} queued for {target}: {sectors} sectors, {bytes} bytes, Content-Length {length}",
                        path = p,
                        target = crate::mechanics::VM_FLOPPY_IN,
                        sectors = sectors,
                        bytes = sectors as usize * 512,
                        length = crate::mechanics::vm_content_length(len as usize)
                    ),
                    None => crate::tr!("{path}: shorter than a boot sector", path = p),
                }
            }
        }
    }
}

fn inspect_iso(path: &str) -> Result<String, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err(t("No ISO image selected").into());
    }
    match read_head(p, crate::mechanics::ISO_VOLUME_SPACE_OFFSET + 8) {
        Err(e) => Err(format!("{}: {}", p, e)),
        Ok((head, _)) => match crate::mechanics::iso_total_blocks(&head) {
            Some(blocks) => Ok(crate::tr!(
                "ISO {path} mounted through {target} ({blocks} blocks of {block_size} bytes)",
                path = p,
                target = crate::mechanics::VM_ISO_IN,
                blocks = blocks,
                block_size = crate::mechanics::ISO_BLOCK_SIZE
            )),
            None => Err(crate::tr!("{path}: not an ISO 9660 image", path = p)),
        },
    }
}

fn read_head(path: &str, want: usize) -> Result<(Vec<u8>, u64), std::io::Error> {
    use std::io::Read;
    let meta = std::fs::metadata(path)?;
    let mut f = std::fs::File::open(path)?;
    let mut head = vec![0u8; want];
    let mut got = 0;
    while got < want {
        match f.read(&mut head[got..])? {
            0 => break,
            n => got += n,
        }
    }
    head.truncate(got);
    Ok((head, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_sign_in_page_posts_the_login_form() {
        let page = web_login_page("192.168.1.5", "ADMIN", "p\"w<&>");
        assert!(page.contains("action=\"https://192.168.1.5/cgi/login.cgi\""));
        assert!(page.contains("name=\"name\" value=\"ADMIN\""));
        assert!(page.contains("name=\"pwd\" value=\"p&quot;w&lt;&amp;&gt;\""));
        assert!(web_login_page("fe80::1", "a", "b").contains("https://[fe80::1]/cgi/login.cgi"));
    }

    #[test]
    fn console_window_takes_the_server_screen_size() {
        // Fits at 100 % on a big monitor: picture size plus the toolbars.
        let s = console_window_size(1024, 768, Some(Vec2::new(1920.0, 1080.0)));
        assert_eq!((s.x, s.y), (1048.0, 886.0));
        // Too big for a laptop screen: shrunk, same shape, inside 90 %.
        let s = console_window_size(1920, 1080, Some(Vec2::new(1440.0, 900.0)));
        assert!(s.x <= 1440.0 * 0.9 + 1.0 && s.y <= 900.0 * 0.9 + 1.0, "{s:?}");
        let pic = Vec2::new(s.x - 24.0, s.y - 118.0);
        assert!((pic.x / pic.y - 1920.0 / 1080.0).abs() < 0.01, "{pic:?}");
        // Unknown monitor: the real size.
        let s = console_window_size(800, 600, None);
        assert_eq!((s.x, s.y), (824.0, 718.0));
    }

    #[test]
    fn typed_text_uses_us_keys_with_shift() {
        assert_eq!(char_key('a'), Some((0x61, false)));
        assert_eq!(char_key('A'), Some((0x61, true)));
        assert_eq!(char_key('!'), Some(('1' as u32, true)));
        assert_eq!(char_key('?'), Some(('/' as u32, true)));
        assert_eq!(char_key('\n'), Some((0xFF0D, false)));
        assert_eq!(char_key('é'), None);
        let m = egui::Modifiers { shift: true, alt: true, ..Default::default() };
        assert_eq!(mods_bits(m), 1 | 4);
        // Every printable character reaches the board as an ordinary USB key
        // (never Power), and passes the writer's last check.
        for ch in (0x20u8..0x7f).map(|b| b as char) {
            let (ks, _) = char_key(ch).expect("printable ASCII is on the US keyboard");
            let usage = crate::aten::keysym_to_hid(ks).unwrap_or_else(|| panic!("no USB key for {ch:?}"));
            assert_ne!(usage, crate::aten::HID_POWER, "{ch:?}");
            let ev = crate::aten::key_event(usage, true).unwrap();
            assert!(crate::aten::input_is_safe(&ev), "{ch:?}");
        }
    }

    #[test]
    fn console_keys_map_to_x11_keysyms() {
        // RFC 6143 §7.5.4 names these exact values.
        assert_eq!(special_keysym(egui::Key::Enter), Some(0xFF0D));
        assert_eq!(special_keysym(egui::Key::Backspace), Some(0xFF08));
        assert_eq!(special_keysym(egui::Key::ArrowLeft), Some(0xFF51));
        assert_eq!(special_keysym(egui::Key::F5), Some(0xFFC2));
        assert_eq!(special_keysym(egui::Key::A), None);
        // Letters only travel as keysyms when held with Ctrl or Alt.
        assert_eq!(combo_keysym(egui::Key::C), Some(0x63));
        assert_eq!(combo_keysym(egui::Key::Num1), Some(0x31));
        assert_eq!(combo_keysym(egui::Key::Escape), None);
    }

    fn sample(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("bmc-studio-vm-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn upload_reads_an_iso_volume_descriptor() {
        let mut img = vec![0u8; crate::mechanics::ISO_VOLUME_SPACE_OFFSET + 8];
        img[crate::mechanics::ISO_VOLUME_SPACE_OFFSET..].copy_from_slice(&1234u64.to_be_bytes());
        let path = sample("disk.iso", &img);
        let msg = inspect_image(path.to_str().unwrap());
        assert!(msg.contains("1234 blocks of 2048 bytes"), "{msg}");
        assert!(msg.contains(crate::mechanics::VM_ISO_IN), "{msg}");
        let mounted = inspect_iso(path.to_str().unwrap()).unwrap();
        assert!(mounted.contains("1234 blocks"), "{mounted}");
    }

    #[test]
    fn upload_measures_a_floppy_and_refuses_an_oversized_one() {
        let mut ima = vec![0u8; 4096];
        ima[crate::mechanics::IMG_TOTAL_SECTORS_OFFSET
            ..crate::mechanics::IMG_TOTAL_SECTORS_OFFSET + 4]
            .copy_from_slice(&2880u32.to_le_bytes());
        let path = sample("floppy.ima", &ima);
        let msg = inspect_image(path.to_str().unwrap());
        assert!(msg.contains("2880 sectors"), "{msg}");
        assert!(msg.contains(crate::mechanics::VM_FLOPPY_IN), "{msg}");

        let big = vec![0u8; crate::mechanics::IMA_UPLOAD_LIMIT + 1];
        let path = sample("huge.ima", &big);
        let msg = inspect_image(path.to_str().unwrap());
        assert!(msg.contains("1.44 MB"), "{msg}");
    }

    #[test]
    fn upload_says_when_the_file_is_missing() {
        let msg = inspect_image("/nonexistent/image.iso");
        assert!(msg.contains("/nonexistent/image.iso"), "{msg}");
    }
}
