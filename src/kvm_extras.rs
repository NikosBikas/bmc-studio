//! The console window's menus that match the board's HTML5 viewer
//! (firmware 01.8x): Keys (macros, hold keys, your own macros), Power,
//! Options (picture quality, keyboard/mouse re-plug), Users and Record.
//!
//! Power goes through the app's IPMI power commands with a confirmation,
//! never through the console's own power message (see
//! `aten::MSG_POWER_CONTROL`), and is refused while firmware is written.

use crate::i18n::t;
use eframe::egui::{self, RichText};

use crate::icons::{self, Icon};
use crate::pages2::{char_key, KEY_ALT, KEY_CTRL, KEY_SHIFT, KEY_SUPER};
use crate::theme::*;
use crate::Session;

const KEY_ALT_R: u32 = 0xFFEA;
const KEY_SUPER_R: u32 = 0xFFEC;

/// The HTML5 viewer's macro list, in its order.
pub const MACROS: [(&str, &[u32], u32); 13] = [
    ("Ctrl+Alt+Del", &[KEY_CTRL, KEY_ALT], 0xFFFF),
    ("Alt+Tab", &[KEY_ALT], 0xFF09),
    ("Alt+Esc", &[KEY_ALT], 0xFF1B),
    ("Ctrl+Tab", &[KEY_CTRL], 0xFF09),
    ("Alt+Space", &[KEY_ALT], 0x20),
    ("Alt+Enter", &[KEY_ALT], 0xFF0D),
    ("Alt+Hyphen", &[KEY_ALT], 0x2D),
    ("Alt+F4", &[KEY_ALT], 0xFFC1),
    ("Alt+Print Screen", &[KEY_ALT], 0xFF61),
    ("Print Screen", &[], 0xFF61),
    ("F1", &[], 0xFFBE),
    ("Alt+F1", &[KEY_ALT], 0xFFBE),
    ("Pause", &[], 0xFF13),
];

/// Keys that can be held down from the menu (HTML5: "Hold Right Alt Key" …).
pub const HOLDABLE: [(&str, u32); 4] = [
    ("Left Alt", KEY_ALT),
    ("Right Alt (AltGr)", KEY_ALT_R),
    ("Left Windows key", KEY_SUPER),
    ("Right Windows key", KEY_SUPER_R),
];

/// A key or combination name from `MACROS`, `HOLDABLE` or the console's
/// `COMBOS` as the menu shows it (the plain key names stay as they are).
pub fn shown_key(label: &'static str) -> &'static str {
    match label {
        "Alt+Space" => t("Alt+Space"),
        "Alt+Enter" => t("Alt+Enter"),
        "Alt+Hyphen" => t("Alt+Hyphen"),
        "Alt+Print Screen" => t("Alt+Print Screen"),
        "Print Screen" => t("Print Screen"),
        "Windows key" => t("Windows key"),
        "Left Alt" => t("Left Alt"),
        "Right Alt (AltGr)" => t("Right Alt (AltGr)"),
        "Left Windows key" => t("Left Windows key"),
        "Right Windows key" => t("Right Windows key"),
        other => other,
    }
}

/// The keysym of one key name in a macro such as "Ctrl+Shift+F5", and
/// whether Shift is needed to type it.
fn key_named(name: &str) -> Option<(u32, bool)> {
    let n = name.trim().to_ascii_lowercase();
    let ks = match n.as_str() {
        "ctrl" | "control" => KEY_CTRL,
        "shift" => KEY_SHIFT,
        "alt" | "option" => KEY_ALT,
        "altgr" | "ralt" | "rightalt" => KEY_ALT_R,
        "win" | "windows" | "super" | "meta" | "cmd" | "command" => KEY_SUPER,
        "rwin" | "rightwin" => KEY_SUPER_R,
        "esc" | "escape" => 0xFF1B,
        "tab" => 0xFF09,
        "enter" | "return" => 0xFF0D,
        "space" => 0x20,
        "backspace" | "bksp" => 0xFF08,
        "del" | "delete" => 0xFFFF,
        "ins" | "insert" => 0xFF63,
        "home" => 0xFF50,
        "end" => 0xFF57,
        "pgup" | "pageup" => 0xFF55,
        "pgdn" | "pagedown" => 0xFF56,
        "up" => 0xFF52,
        "down" => 0xFF54,
        "left" => 0xFF51,
        "right" => 0xFF53,
        "prtsc" | "printscreen" | "print" | "prntscrn" | "sysrq" => 0xFF61,
        "pause" | "break" => 0xFF13,
        "menu" | "apps" => 0xFF67,
        "hyphen" | "minus" => 0x2D,
        "plus" => return Some((0x3D, true)),
        _ => {
            if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
                return (1..=12).contains(&f).then_some((0xFFBE + f - 1, false));
            }
            let mut chars = n.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            return char_key(c);
        }
    };
    Some((ks, false))
}

/// Keys of a macro in press order (modifiers first, the key last), or why
/// it cannot be sent.
pub fn parse_macro(text: &str) -> Result<Vec<u32>, String> {
    let parts: Vec<&str> = text.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Err(t("type a key combination, for example Ctrl+Shift+F5").into());
    }
    if parts.len() > 6 {
        return Err(t("at most 6 keys at once").into());
    }
    let mut keys = Vec::new();
    for p in &parts {
        let (ks, shift) = key_named(p).ok_or_else(|| crate::tr!("\"{p}\" is not a key this console knows", p = p))?;
        if shift && !keys.contains(&KEY_SHIFT) {
            keys.insert(0, KEY_SHIFT);
        }
        if !keys.contains(&ks) {
            keys.push(ks);
        }
    }
    Ok(keys)
}

/// Presses the keys in order and lets go in reverse (HTML5 `sendMacro`).
fn send_keys(c: &crate::console::Console, keys: &[u32]) -> u32 {
    for k in keys {
        c.key(*k, true);
    }
    for k in keys.iter().rev() {
        c.key(*k, false);
    }
    2 * keys.len() as u32
}

fn macros_file() -> Option<std::path::PathBuf> {
    crate::store::folder().map(|d| d.join("kvm-macros.txt"))
}

fn load_macros() -> Vec<String> {
    macros_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

fn save_macros(list: &[String]) -> Result<(), String> {
    let p = macros_file().ok_or(t("no settings folder"))?;
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&p, list.join("\n") + "\n").map_err(|e| crate::tr!("cannot save the macros: {e}", e = e))
}

/// The Keys menu: board macros, hold keys, your macros.
pub fn keys_menu(ui: &mut egui::Ui, sess: &mut Session, can_type: bool) {
    ui.add_enabled_ui(can_type, |ui| {
        ui.menu_button(RichText::new(t("Keys")).size(12.5), |ui| {
            crate::theme::menu_style(ui);
            ui.set_min_width(210.0);
            let mut sent: Option<(String, u32)> = None;
            if let Some(c) = sess.kvm_conn.as_ref() {
                for (label, mods, key) in MACROS {
                    if ui.button(shown_key(label)).clicked() {
                        sent = Some((shown_key(label).to_string(), crate::pages2::key_combo(c, mods, key)));
                        ui.close_menu();
                    }
                }
                ui.menu_button(t("More combinations"), |ui| {
                    crate::theme::menu_style(ui);
                    for (label, mods, key) in crate::kvm_view::COMBOS {
                        if MACROS.iter().any(|m| m.0 == label) {
                            continue;
                        }
                        if ui.button(shown_key(label)).clicked() {
                            sent = Some((shown_key(label).to_string(), crate::pages2::key_combo(c, mods, key)));
                            ui.close_menu();
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new(t("Hold down")).size(11.5).color(DIM()));
                for (label, ks) in HOLDABLE {
                    let mut held = sess.kvm_held.contains(&ks);
                    if ui.checkbox(&mut held, shown_key(label)).clicked() {
                        c.key(ks, held);
                        if held {
                            sess.kvm_held.push(ks);
                            sess.status = crate::tr!("{key} is held down on the server until you untick it", key = shown_key(label));
                        } else {
                            sess.kvm_held.retain(|k| *k != ks);
                            sess.status = crate::tr!("{key} released", key = shown_key(label));
                        }
                    }
                }
                ui.separator();
                ui.label(RichText::new(t("Your macros")).size(11.5).color(DIM()));
                let list = sess.kvm_macros.get_or_insert_with(load_macros).clone();
                if list.is_empty() {
                    ui.label(RichText::new(t("None yet")).size(12.0).color(DIM()));
                }
                for m in &list {
                    if ui.button(m).clicked() {
                        if let Ok(keys) = parse_macro(m) {
                            sent = Some((m.clone(), send_keys(c, &keys)));
                        }
                        ui.close_menu();
                    }
                }
                if ui.button(t("Edit macros…")).clicked() {
                    sess.kvm_macro_edit = Some(String::new());
                    ui.close_menu();
                }
            }
            if let Some((label, n)) = sent {
                sess.kvm_keys_sent += n;
                sess.status = crate::tr!("Sent {keys}", keys = label);
            }
        });
    });
}

/// Power menu: asks first, then the app's IPMI power command runs.
pub fn power_menu(ui: &mut egui::Ui, sess: &mut Session) {
    let r = icons::button(ui, Icon::Power, t("Power control"), false, true);
    let id = ui.make_persistent_id("kvm-power-menu");
    if r.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup::popup_below_widget(ui, id, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        crate::theme::menu_style(ui);
        ui.set_min_width(190.0);
        let items: [(&str, &str, &str); 4] = [
            (t("Power on"), "power-up", t("Switch the server on?")),
            (t("Power off (immediate)"), "power-down", t("Switch the server off immediately? Unsaved work on it is lost, like pulling the plug.")),
            (t("Software shutdown"), "graceful shutdown", t("Ask the operating system to shut down?")),
            (t("Reset"), "reset", t("Restart the server immediately? Unsaved work on it is lost.")),
        ];
        for (label, verb, ask) in items {
            if ui.button(label).clicked() {
                sess.kvm_power_ask = Some((label.to_string(), verb.to_string(), ask.to_string()));
            }
        }
    });
}

/// Options: picture quality and keyboard/mouse re-plug (Supermicro iKVM).
pub fn options_menu(ui: &mut egui::Ui, sess: &mut Session, snap: Option<&crate::vnc::Screen>) {
    let extras = sess.kvm_conn.as_ref().is_some_and(|c| c.aten_extras());
    let tip = if extras { t("Console options") } else { t("Console options (this board's console has none)") };
    let r = icons::button(ui, Icon::Settings, tip, false, extras);
    let id = ui.make_persistent_id("kvm-options-menu");
    if r.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
        sess.kvm_quality_pick = snap.map(|s| s.quality).filter(|q| *q > 0).unwrap_or(sess.kvm_quality_pick.max(1));
    }
    egui::popup::popup_below_widget(ui, id, &r, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        crate::theme::menu_style(ui);
        ui.set_min_width(260.0);
        ui.label(RichText::new(t("Picture quality")).strong());
        let now = snap.map(|s| s.quality).unwrap_or(0);
        let word = |q: u8| match q {
            1..=3 => t("Low"),
            4..=7 => t("Medium"),
            _ => t("High"),
        };
        let mut q = sess.kvm_quality_pick.clamp(1, 11);
        let shown = word(q);
        let changed = ui
            .add(egui::Slider::new(&mut q, 1..=11).step_by(2.0).show_value(false).text(shown))
            .on_hover_text(t("Lower quality needs less bandwidth on slow links"))
            .drag_stopped();
        sess.kvm_quality_pick = q;
        if changed && q != now {
            if let Some(c) = sess.kvm_conn.as_ref() {
                c.send_aten(crate::aten::video_quality(q));
                c.refresh();
                sess.status = crate::tr!("Asked the board for {quality} picture quality", quality = word(q).to_lowercase());
            }
        }
        if now > 0 {
            ui.label(RichText::new(crate::tr!("The board sends: {quality} ({now})", quality = word(now), now = now)).size(11.5).color(DIM()));
        }
        ui.separator();
        if ui
            .button(t("Re-plug keyboard and mouse"))
            .on_hover_text(t("Unplugs and plugs back the board's virtual USB keyboard and mouse. Use it when the server stops reacting to them."))
            .clicked()
        {
            if let Some(c) = sess.kvm_conn.as_ref() {
                c.send_aten(crate::aten::km_hotplug());
                sess.status = t("Re-plugged the virtual keyboard and mouse").into();
            }
            ui.close_menu();
        }
    });
}

/// Who has this board's console open.
pub fn users_button(ui: &mut egui::Ui, snap: Option<&crate::vnc::Screen>, connected: bool) {
    let users = snap.map(|s| s.users.clone()).unwrap_or_default();
    let tip = match users.len() {
        0 => t("Console users").to_string(),
        1 => t("1 console user").to_string(),
        n => crate::tr!("{n} console users", n = n),
    };
    let r = icons::button(ui, Icon::Users, &tip, users.len() > 1, connected);
    let id = ui.make_persistent_id("kvm-users");
    if r.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup::popup_below_widget(ui, id, &r, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        crate::theme::menu_style(ui);
        ui.set_min_width(300.0);
        ui.label(RichText::new(t("Console users")).strong());
        if users.is_empty() {
            ui.label(RichText::new(t("The board has not reported any (older firmware does not).")).size(12.0).color(DIM()));
            return;
        }
        egui::Grid::new("kvm-users-grid").num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["ID", t("User"), t("Address")] {
                ui.label(RichText::new(h).size(11.5).color(DIM()));
            }
            ui.end_row();
            for (id, user, ip) in &users {
                ui.label(id);
                ui.label(user);
                ui.label(ip);
                ui.end_row();
            }
        });
    });
}

/// Record button and the running time while recording.
pub fn record_button(ui: &mut egui::Ui, sess: &mut Session, connected: bool) {
    let on = sess.kvm_rec.as_ref().is_some_and(|r| !r.stopping());
    let tip = if on { t("Stop recording") } else { t("Record the screen to a movie (Movies folder)") };
    let r = icons::button(ui, Icon::Record, tip, on, connected || on);
    if on {
        ui.painter().circle_filled(r.rect.center(), 4.0, RED());
    }
    if r.clicked() {
        if on {
            if let Some(rec) = sess.kvm_rec.as_mut() {
                rec.stop();
            }
            sess.status = t("Finishing the recording…").into();
        } else {
            match crate::record::Recorder::start(&sess.kvm_host) {
                Ok(rec) => {
                    sess.status = crate::tr!("Recording to {path}", path = rec.path.display());
                    sess.kvm_rec = Some(rec);
                }
                Err(e) => sess.status = crate::tr!("Could not record: {e}", e = e),
            }
        }
    }
    if let Some(rec) = sess.kvm_rec.as_ref().filter(|r| !r.stopping()) {
        let s = rec.started.elapsed().as_secs();
        ui.label(RichText::new(format!("REC {:02}:{:02}", s / 60, s % 60)).size(12.0).color(RED()));
    }
}

/// Called every frame for every session: feeds the recorder, stops it
/// when the console closes or a limit is reached, and reports the file.
pub fn record_tick(sess: &mut Session) -> bool {
    let Some(rec) = sess.kvm_rec.as_mut() else { return false };
    match sess.kvm_conn.as_ref() {
        Some(c) if !rec.stopping() => {
            let shared = c.shared();
            let generation = shared.lock().map(|s| s.generation).unwrap_or(0);
            rec.offer(generation, || {
                let s = shared.lock().ok()?;
                (s.width > 0 && s.rgba.len() == s.width * s.height * 4).then(|| (s.width, s.height, s.rgba.clone()))
            });
            if rec.over_limit() {
                rec.stop();
            }
        }
        _ => rec.stop(),
    }
    let finished = rec.progress.lock().ok().and_then(|p| p.finished.clone());
    if let Some(result) = finished {
        sess.status = match result {
            Ok(path) => crate::tr!("Recording saved to {path}", path = path),
            Err(e) => crate::tr!("Recording not saved: {e}", e = e),
        };
        sess.kvm_rec = None;
    }
    true
}

/// Dialogs of the console window: power confirmation and the macro editor.
pub fn dialogs(ctx: &egui::Context, sess: &mut Session) {
    if let Some((label, verb, ask)) = sess.kvm_power_ask.clone() {
        let mut close = false;
        egui::Window::new(label.as_str())
            .id(egui::Id::new("kvm-power-confirm"))
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.label(ask.as_str());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(label.as_str()).clicked() {
                        sess.power_go = Some(verb.clone());
                        close = true;
                    }
                    if ui.button(t("Cancel")).clicked() {
                        close = true;
                    }
                });
            });
        if close {
            sess.kvm_power_ask = None;
        }
    }

    if sess.kvm_macro_edit.is_some() {
        let mut open = true;
        let mut list = sess.kvm_macros.get_or_insert_with(load_macros).clone();
        let mut text = sess.kvm_macro_edit.clone().unwrap_or_default();
        let mut changed = false;
        egui::Window::new(t("Your macros"))
            .id(egui::Id::new("kvm-macros"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.label(t("Key combinations you send often, for the Keys menu."));
                ui.label(RichText::new(t("Examples: Ctrl+Shift+Esc, Ctrl+Alt+F2, Win+R, Alt+SysRq+B")).size(12.0).color(DIM()));
                ui.add_space(6.0);
                let parsed = parse_macro(&text);
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(t("Ctrl+Shift+F5")).desired_width(220.0));
                    let ok = parsed.is_ok() && !list.iter().any(|m| m.eq_ignore_ascii_case(text.trim()));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.add_enabled(ok, egui::Button::new(t("Add"))).clicked() || (ok && enter) {
                        list.push(text.trim().to_string());
                        text.clear();
                        changed = true;
                    }
                });
                if let (Err(e), false) = (&parsed, text.trim().is_empty()) {
                    ui.label(RichText::new(e).size(12.0).color(RED()));
                }
                ui.add_space(6.0);
                let mut remove = None;
                for (i, m) in list.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(m);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(t("Remove")).clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                }
                if let Some(i) = remove {
                    list.remove(i);
                    changed = true;
                }
            });
        if changed {
            if let Err(e) = save_macros(&list) {
                sess.status = e;
            }
            sess.kvm_macros = Some(list);
        }
        sess.kvm_macro_edit = open.then_some(text);
    }
}

/// Lets go of keys held from the menu (when the console closes).
pub fn release_held(sess: &mut Session) {
    if let Some(c) = sess.kvm_conn.as_ref() {
        for k in sess.kvm_held.drain(..) {
            c.key(k, false);
        }
    } else {
        sess.kvm_held.clear();
    }
}

/// Supermicro's page for IPMIView (free download).
pub const IPMIVIEW_URL: &str = "https://www.supermicro.com/en/solutions/management-software/ipmi-utilities";

/// Lets the user pick an IPMIView folder (or IPMIView.app) and keeps its
/// console certificates in the app's folder.
pub fn choose_ipmiview(sess: &mut Session) {
    let Some(dir) = rfd::FileDialog::new().set_title(t("Choose your IPMIView folder")).pick_folder() else { return };
    match crate::tls::adopt_ipmiview(&dir) {
        Ok(msg) => {
            sess.kvm_cert_dir = dir.display().to_string();
            sess.status = crate::tr!("{msg}. Connect the console again.", msg = msg);
        }
        Err(e) => sess.status = e,
    }
}

/// Above the picture when the board wants IPMIView's certificate.
pub fn certificate_banner(ui: &mut egui::Ui, sess: &mut Session, snap: Option<&crate::vnc::Screen>) {
    let needs = snap.is_some_and(|s| !s.connected && s.status.contains(t(crate::tls::NEEDS_CERT)));
    if !needs {
        return;
    }
    egui::Frame::none()
        .fill(AMBER().gamma_multiply(0.14))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("This board's console needs a certificate from Supermicro's IPMIView")).strong());
            ui.label(t("Only the remote console of some older boards asks for it; everything else works without it. \
                 If you have IPMIView 2.25 or later, choose its folder once and BMC Studio keeps a copy."));
            ui.horizontal(|ui| {
                if ui.button(t("Choose IPMIView folder…")).clicked() {
                    choose_ipmiview(sess);
                }
                ui.hyperlink_to(t("Get IPMIView (free, from Supermicro)"), IPMIVIEW_URL);
            });
        });
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macros_parse_like_the_board_writes_them() {
        assert_eq!(parse_macro("Ctrl+Shift+F5"), Ok(vec![KEY_CTRL, KEY_SHIFT, 0xFFC2]));
        assert_eq!(parse_macro("ctrl + alt + del"), Ok(vec![KEY_CTRL, KEY_ALT, 0xFFFF]));
        assert_eq!(parse_macro("Win+R"), Ok(vec![KEY_SUPER, 0x72]));
        assert_eq!(parse_macro("Alt+SysRq+B"), Ok(vec![KEY_ALT, 0xFF61, 0x62]));
        // Capitals and symbols bring their Shift.
        assert_eq!(parse_macro("Ctrl+!"), Ok(vec![KEY_SHIFT, KEY_CTRL, 0x31]));
        assert!(parse_macro("Ctrl+Banana").is_err());
        assert!(parse_macro("").is_err());
        assert!(parse_macro("F13").is_err());
    }

    #[test]
    fn every_board_macro_has_safe_usb_keys() {
        for (label, mods, key) in MACROS {
            for k in mods.iter().chain(std::iter::once(&key)) {
                let hid = crate::aten::keysym_to_hid(*k).unwrap_or_else(|| panic!("{label}: 0x{k:x} has no USB code"));
                let ev = crate::aten::key_event(hid, true).unwrap_or_else(|| panic!("{label}: no key event"));
                assert!(crate::aten::input_is_safe(&ev), "{label}");
            }
        }
        for (label, k) in HOLDABLE {
            assert!(crate::aten::keysym_to_hid(k).is_some(), "{label}");
        }
    }

    #[test]
    fn console_notices_name_the_user() {
        assert_eq!(crate::aten::notice_code(u32::from_be_bytes([0, 0, 0, 2])), 2);
        let mut t = b"3 ADMIN 192.168.20.5".to_vec();
        t.resize(256, 0);
        assert_eq!(crate::aten::notice_user(&t), Some(("3".into(), "ADMIN".into(), "192.168.20.5".into())));
        assert_eq!(crate::aten::notice_user(&[0u8; 256]), None);
    }
}
