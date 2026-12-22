//! BMC Studio - a cross-platform BMC management window rebuilt in Rust + egui.
//! Layout follows the classic Java IPMI-over-LAN viewer: menu bar, icon toolbar,
//! system tree + group list on the left, one tab per opened system on the right
//! and a page bar along the bottom (Login ... Virtual Media).
// Release builds on Windows open no console window next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ast2100;
mod ast2100_tables;
mod aten;
mod avica;
mod console;
mod i18n;
mod selfcert;
mod update;
mod crypto;
mod des;
mod discover;
mod event_text;
mod hermon;
mod icons;
mod ipmi;
mod ipmi_cmds;
mod ivtp;
mod kvm_view;
mod live;
#[cfg(target_os = "macos")]
mod native_menu;
mod mechanics;
mod model;
mod pages;
mod pages2;
mod readings;
mod record;
mod web_samples;
mod websettings;
mod kvm_extras;
mod pilot3;
mod sol;
mod store;
mod theme;
mod tls;
mod traps;
mod vmedia;
mod vnc;
mod web;
mod biosupdate;
mod fwupdate;
mod webconfig;
mod webpages;
mod yarkon;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use eframe::egui::{self, Color32, Rect, RichText, Stroke, Vec2};
use i18n::t;
use model::{Group, System};
use theme::*;

pub const APP_NAME: &str = "BMC Studio";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_AUTHOR: &str = "Nikolaos Bikas";
pub const APP_MAKER: &str = "The Creators Digital Agency";
pub const APP_MAKER_URL: &str = "https://thecreators.gr";
pub const APP_REPO: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Login,
    System,
    EventLog,
    Sensors,
    IpmiDevice,
    BmcSetting,
    Users,
    TextConsole,
    KvmConsole,
    VirtualMedia,
    Maintenance,
}

impl Page {
    pub fn all() -> [Page; 11] {
        [
            Page::Login,
            Page::System,
            Page::EventLog,
            Page::Sensors,
            Page::IpmiDevice,
            Page::BmcSetting,
            Page::Users,
            Page::TextConsole,
            Page::KvmConsole,
            Page::VirtualMedia,
            Page::Maintenance,
        ]
    }
    pub fn name(&self) -> &'static str {
        match self {
            Page::Login => t("Login"),
            Page::System => t("System"),
            Page::Maintenance => t("Maintenance"),
            Page::EventLog => t("Event Log"),
            Page::Sensors => t("Sensors"),
            Page::IpmiDevice => t("IPMI Device"),
            Page::BmcSetting => t("BMC Setting"),
            Page::Users => t("Users"),
            Page::TextConsole => t("Text Console"),
            Page::KvmConsole => t("KVM Console"),
            Page::VirtualMedia => t("Virtual Media"),
        }
    }
}

#[derive(Clone)]
pub struct PowerPrompt {
    pub label: String,
    pub verb: String,
    pub confirm: String,
}

/// What a freshly opened session brings back from the board.
pub struct LiveWelcome {
    pub client: crate::ipmi::Client,
    pub device: crate::ipmi_cmds::DeviceId,
    pub chassis: Option<crate::ipmi_cmds::ChassisStatus>,
}

pub struct Session {
    /// A real BMC session, opened by the Login page on a system that is not
    /// one of the samples. `None` means the pages show the sample data.
    pub client: Option<crate::ipmi::Client>,
    /// A session being opened on a worker thread.
    pub connect_rx: Option<Receiver<Result<LiveWelcome, String>>>,
    /// The board's web interface (dashboard, inventory, alerts, maintenance…).
    pub web: crate::web::WebState,
    pub logged_in: bool,
    pub privilege: String,
    pub login_id: String,
    pub password: String,
    pub save_credentials: bool,
    pub use_rakp: bool,
    pub page: Page,
    pub status: String,
    pub break_icon: bool,
    pub sensor_text: bool,
    pub refresh_secs: u64,
    pub hide_inactive: bool,
    pub show_history: bool,
    /// A firmware update in progress (or just finished) on this board.
    pub flash: Option<std::sync::Arc<std::sync::Mutex<crate::fwupdate::Flash>>>,
    /// The chosen firmware image: name, bytes, version, kind.
    pub flash_file: Option<(String, Vec<u8>, String, &'static str)>,
    pub flash_keep: bool,
    /// A BIOS update in progress (or just finished) on this board.
    pub bios_flash: Option<std::sync::Arc<std::sync::Mutex<crate::fwupdate::Flash>>>,
    /// The fan mode has been read from the board this session.
    pub fan_read: bool,
    /// System → Summary preview: a short console connection taking one
    /// full-resolution frame (started when it was opened, first frame seen).
    pub preview_kvm: Option<(crate::vnc::Kvm, std::time::Instant, Option<std::time::Instant>)>,
    /// The last frame it took, and when.
    pub preview_tex: Option<(egui::TextureHandle, std::time::Instant)>,
    pub preview_err: Option<String>,
    /// Event Log search text (matches any column).
    pub sel_search: String,
    /// Sensor readings over time (by sensor name): seconds since
    /// `hist_start` and the reading. Kept while the session is open.
    pub sensor_hist: std::collections::HashMap<String, std::collections::VecDeque<(f64, f32)>>,
    pub hist_start: std::time::Instant,
    /// When the last row was kept, and a fingerprint of its readings.
    pub hist_last: Option<(f64, u64)>,
    pub sel_maintenance: bool,
    pub sel_range: usize,
    pub sel_from: String,
    pub sel_to: String,
    pub sel_last: String,
    pub bmc_tab: usize,
    pub users_tab: usize,
    pub users_advanced: bool,
    pub new_user_open: bool,
    /// A user the Delete button asked about: (slot, name), until answered.
    pub delete_user_ask: Option<(u8, String)>,
    pub new_user_name: String,
    pub new_user_password: String,
    pub new_user_confirm: String,
    pub new_user_priv: usize,
    pub new_user_sol: bool,
    pub lockout_threshold: String,
    pub lockout_reset: String,
    pub lockout_duration: String,
    pub sol_running: bool,
    pub sol_baud: String,
    pub sol_encoding: String,
    pub sol_encrypt: bool,
    pub sol_log: Vec<String>,
    pub sol_lines: usize,
    pub sol_next: std::time::Instant,
    /// The live SOL session on a real board (`sol.rs`), and its screen.
    pub sol_conn: Option<crate::sol::Sol>,
    pub sol_term: crate::sol::Terminal,
    /// Send the Linux console's function keys instead of the BIOS ones.
    pub sol_linux_keys: bool,
    pub kvm_launched: bool,
    pub kvm_iface: usize,
    pub kvm_zoom: u32,
    pub kvm_monitor_only: bool,
    /// "Pause Redirection": the board stops sending screen updates.
    pub kvm_paused: bool,
    pub kvm_conn: Option<crate::console::Console>,
    pub kvm_host: String,
    pub kvm_port: String,
    pub kvm_user: String,
    pub kvm_tls: usize,
    pub kvm_cert_dir: String,
    /// Which pages already read a real board this session ("lan", "users", "fru").
    pub live_loaded: Vec<&'static str>,
    /// Network Save asks once before writing the board.
    pub lan_confirm: bool,
    /// A board read running in the background (`live::start_job`).
    pub live_job: Option<crate::live::LiveJob>,
    /// An action clicked while `live_job` ran; starts when it is back.
    pub pending: Option<crate::live::Pending>,
    pub kvm_password: String,
    /// Console token for the IVTP console; empty means "ask the board over IPMI".
    pub kvm_token: String,
    /// Set while a console is being opened in the background.
    pub kvm_pending: Option<std::sync::mpsc::Receiver<Result<crate::ivtp::Console, String>>>,
    pub kvm_fit: bool,
    pub kvm_fullscreen: bool,
    pub kvm_tex: Option<egui::TextureHandle>,
    pub kvm_tex_gen: u64,
    pub kvm_tex_size: (usize, usize),
    pub kvm_last_pointer: Option<(u8, u16, u16)>,
    /// Modifier keys currently held down on the board (bits: shift, ctrl,
    /// alt, super), so they are released when the console loses focus.
    pub kvm_mods: u8,
    /// The "Type text" box on the KVM page.
    pub kvm_type_text: String,
    /// Key events sent this console session (shown, to see keys go out).
    pub kvm_keys_sent: u32,
    /// The console shows in its own window instead of the KVM tab.
    pub kvm_window: bool,
    /// The server screen size the console window was last sized for.
    pub kvm_window_fit_for: (usize, usize),
    /// Raise the console window on the next frame.
    pub kvm_focus_window: bool,
    /// The console has the keyboard and mouse (click to take, Ctrl+Alt to give back).
    pub kvm_captured: bool,
    /// Ctrl and Alt are down with nothing else: letting go releases.
    pub kvm_release_armed: bool,
    /// The click that took control is not passed on.
    pub kvm_swallow: bool,
    pub kvm_capture_at: Option<std::time::Instant>,
    /// On-screen keyboard shown, and its latched modifiers.
    pub kvm_osk: bool,
    pub kvm_osk_mods: u8,
    /// Frames per second and KB/s, and the sample they were measured from.
    pub kvm_rate: (f32, f32),
    pub kvm_rate_mark: Option<(std::time::Instant, u64, u64)>,
    /// The scale "Fit" works out to, for zooming from it.
    pub kvm_fit_scale: f32,
    pub kvm_type_open: bool,
    pub kvm_type_enter: bool,
    /// Keys held down from the Keys menu, your macros (loaded on first
    /// use) and the macro editor's text while it is open.
    pub kvm_held: Vec<u32>,
    pub kvm_macros: Option<Vec<String>>,
    pub kvm_macro_edit: Option<String>,
    /// Console power menu: (label, verb, question) waiting for OK, and the
    /// confirmed verb for the main loop.
    pub kvm_power_ask: Option<(String, String, String)>,
    pub power_go: Option<String>,
    pub kvm_rec: Option<crate::record::Recorder>,
    pub kvm_quality_pick: u8,
    pub vm_user: String,
    pub vm_password: String,
    pub vm_floppy: String,
    /// A virtual media job running on a worker thread.
    pub vm_pending: Option<std::sync::mpsc::Receiver<crate::vmedia::Outcome>>,
    /// Device status bytes last read from a real board.
    pub vm_devices: Option<Vec<u8>>,
    pub pending_power: Option<PowerPrompt>,
    pub last_refresh: std::time::Instant,
}

impl Session {
    fn new(page: Page, logged_in: bool) -> Self {
        Self {
            client: None,
            connect_rx: None,
            web: crate::web::WebState::default(),
            logged_in,
            privilege: if logged_in { "Administrator".into() } else { String::new() },
            login_id: "ADMIN".into(),
            password: if logged_in { "ADMIN".into() } else { String::new() },
            save_credentials: true,
            use_rakp: false,
            page,
            status: String::new(),
            break_icon: false,
            sensor_text: false,
            refresh_secs: 60,
            hide_inactive: false,
            show_history: false,
            flash: None,
            bios_flash: None,
            flash_file: None,
            flash_keep: true,
            fan_read: false,
            preview_kvm: None,
            preview_tex: None,
            preview_err: None,
            sel_search: String::new(),
            sensor_hist: Default::default(),
            hist_start: std::time::Instant::now(),
            hist_last: None,
            sel_maintenance: false,
            sel_range: 0,
            sel_from: String::new(),
            sel_to: String::new(),
            sel_last: "10".into(),
            bmc_tab: 0,
            users_tab: 0,
            users_advanced: false,
            new_user_open: false,
            delete_user_ask: None,
            new_user_name: String::new(),
            new_user_password: String::new(),
            new_user_confirm: String::new(),
            new_user_priv: 0,
            new_user_sol: true,
            lockout_threshold: "3".into(),
            lockout_reset: "5".into(),
            lockout_duration: "10".into(),
            sol_running: false,
            sol_baud: "115200".into(),
            sol_encoding: "UTF-8".into(),
            sol_encrypt: false,
            sol_log: Vec::new(),
            sol_lines: 0,
            sol_next: std::time::Instant::now(),
            sol_conn: None,
            sol_term: crate::sol::Terminal::default(),
            sol_linux_keys: false,
            kvm_launched: false,
            kvm_iface: 0,
            kvm_zoom: 100,
            kvm_monitor_only: false,
            kvm_paused: false,
            kvm_conn: None,
            kvm_host: String::new(),
            kvm_port: crate::vnc::DEFAULT_PORT.to_string(),
            kvm_user: String::new(),
            kvm_tls: 0,
            kvm_cert_dir: String::new(),
            live_loaded: Vec::new(),
            lan_confirm: false,
            live_job: None,
            pending: None,
            kvm_password: String::new(),
            kvm_token: String::new(),
            kvm_pending: None,
            kvm_fit: true,
            kvm_fullscreen: false,
            kvm_tex: None,
            kvm_tex_gen: 0,
            kvm_tex_size: (0, 0),
            kvm_last_pointer: None,
            kvm_mods: 0,
            kvm_type_text: String::new(),
            kvm_keys_sent: 0,
            kvm_window: true,
            kvm_window_fit_for: (0, 0),
            kvm_focus_window: false,
            kvm_captured: false,
            kvm_release_armed: false,
            kvm_swallow: false,
            kvm_capture_at: None,
            kvm_osk: false,
            kvm_osk_mods: 0,
            kvm_rate: (0.0, 0.0),
            kvm_rate_mark: None,
            kvm_fit_scale: 1.0,
            kvm_type_open: false,
            kvm_type_enter: false,
            kvm_held: Vec::new(),
            kvm_macros: None,
            kvm_macro_edit: None,
            kvm_power_ask: None,
            power_go: None,
            kvm_rec: None,
            kvm_quality_pick: 0,
            vm_user: String::new(),
            vm_password: String::new(),
            vm_floppy: String::new(),
            vm_pending: None,
            vm_devices: None,
            pending_power: None,
            last_refresh: std::time::Instant::now(),
        }
    }
}

/// The application menus: (id, label, shortcut). "-" is a separator and
/// "join" the Join Group submenu. Shortcut letters use ⌘ on macOS, Ctrl
/// elsewhere.
type MenuItemDef = (&'static str, &'static str, Option<char>);
const MENUS: &[(&str, &[MenuItemDef])] = &[
    (
        "File",
        &[
            ("new-system", "New System…", Some('N')),
            ("new-group", "New Group…", None),
            ("-", "", None),
            ("discover", "Discover IPMI Devices…", None),
            ("traps", "Trap Receiver…", None),
            ("-", "", None),
            ("reload", "Reload Configuration", None),
            ("save", "Save Configuration", Some('S')),
        ],
    ),
    (
        "Edit",
        &[
            ("modify-system", "Modify System…", None),
            ("modify-group", "Modify Group…", None),
            ("delete-system", "Delete System", None),
            ("delete-group", "Delete Group", None),
            ("-", "", None),
            ("join", "Join Group", None),
            ("disjoin", "Remove from Group", None),
            ("-", "", None),
            ("refresh", "Refresh", Some('R')),
            ("-", "", None),
            ("security", "IPMI Security…", None),
            ("timeout", "Timeout…", None),
        ],
    ),
    (
        "Session",
        &[
            ("close-session", "Close Session", None),
            ("session-props", "Session Properties", None),
        ],
    ),
    (
        "Manage",
        &[
            ("group-mgmt", "Server / Group Management", Some('G')),
            ("settings", "Settings…", None),
        ],
    ),
    (
        "View",
        &[
            ("appearance-system", "Use System Appearance", None),
            ("appearance-light", "Light Appearance", None),
            ("appearance-dark", "Dark Appearance", None),
            ("-", "", None),
            ("lang-en", "English", None),
            ("lang-ja", "日本語", None),
            ("lang-zh-Hans", "简体中文", None),
            ("lang-el", "Ελληνικά", None),
        ],
    ),
    (
        "Help",
        &[
            ("help", "BMC Studio Help", None),
            ("docs", "Documentation", None),
            ("issues", "Report a Problem…", None),
            ("check-updates", "Check for Updates…", None),
            ("-", "", None),
            ("about", "About BMC Studio", None),
        ],
    ),
];

/// The app icon as a texture, decoded once.
/// A link in the accent colour, so it reads as one.
fn link(ui: &mut egui::Ui, text: &str, url: impl ToString) {
    ui.add(egui::Hyperlink::from_label_and_url(RichText::new(text).color(SELECT()), url));
}

fn app_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::new("app-icon-texture");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let img = image::load_from_memory(include_bytes!("../assets/icon-256.png")).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    let tex = ctx.load_texture("app-icon", color, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// The About window (Windows and Linux; a Mac shows its own About panel).
fn about_contents(ui: &mut egui::Ui) {
    ui.set_width(340.0);
    ui.vertical_centered(|ui| {
        ui.add_space(4.0);
        if let Some(tex) = app_icon_texture(ui.ctx()) {
            ui.add(egui::Image::new(&tex).fit_to_exact_size(Vec2::splat(72.0)));
        }
        ui.add_space(6.0);
        ui.label(RichText::new(APP_NAME).size(18.0).strong());
        ui.label(RichText::new(tr!("Version {version}", version = APP_VERSION)).color(DIM()));
        ui.add_space(8.0);
        ui.label(t("Manage Supermicro server BMCs: power, sensors, event log, remote console, virtual media, settings and firmware."));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            // centre the "Made by … · agency" line
            let text = format!("{}{APP_MAKER}", tr!("Made by {author} · ", author = APP_AUTHOR));
            let w = ui.fonts(|f| f.layout_no_wrap(text, egui::FontId::proportional(14.0), Color32::WHITE).size().x);
            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(tr!("Made by {author} · ", author = APP_AUTHOR));
            link(ui, APP_MAKER, APP_MAKER_URL);
        });
        ui.label(RichText::new(tr!("© 2026 {author}. Released under the MIT License.", author = APP_AUTHOR)).color(DIM()).size(11.5));
        ui.add_space(6.0);
        link(ui, t("Source code and documentation"), APP_REPO);
        ui.add_space(4.0);
        ui.label(
            RichText::new(t("Not affiliated with or endorsed by Super Micro Computer, Inc."))
                .color(DIM())
                .size(11.0),
        );
    });
}

/// Help → BMC Studio Help: the first steps, and where to read more.
fn help_contents(ui: &mut egui::Ui) {
    ui.set_width(420.0);
    ui.label(RichText::new(t("Getting started")).size(15.0).strong());
    ui.add_space(4.0);
    for (n, text) in [
        t("Add a system with + (or File → New System…), or use Discover devices to find BMCs on your network."),
        t("Double-click the system in the sidebar and sign in with the BMC's user name and password."),
        t("Pick a page at the top: sensors, event log, remote console, maintenance and more."),
        t("Group systems in the sidebar to watch many servers at once."),
    ]
    .iter()
    .enumerate()
    {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{}.", n + 1)).strong());
            ui.label(*text);
        });
    }
    ui.add_space(8.0);
    ui.label(RichText::new(t("Good to know")).size(15.0).strong());
    ui.add_space(4.0);
    ui.label(t("• Passwords are kept in the system keychain, never in plain files."));
    ui.label(t("• The BMC needs UDP port 623 (IPMI) and HTTPS (443) reachable from this computer."));
    ui.label(t("• BIOS updates over the network need Supermicro's SFT-OOB-LIC licence (Maintenance → License)."));
    ui.label(t("• The bmcstudio command-line tool does the same jobs from a terminal: bmcstudio --help."));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        link(ui, t("Documentation"), format!("{APP_REPO}#readme"));
        ui.label(RichText::new("·").color(DIM()));
        link(ui, t("Report a problem"), format!("{APP_REPO}/issues"));
    });
}

/// Group management's power buttons, shown in the chosen language.
fn power_label(label: &str) -> &'static str {
    match label {
        "Power ON" => t("Power ON"),
        "Power Off" => t("Power Off"),
        "Reset" => t("Reset"),
        _ => t("Power Cycle"),
    }
}

/// A menu item's text in the chosen language. Languages are listed in
/// their own names, with a tick on the one in use.
pub fn menu_label(id: &str, label: &'static str) -> String {
    match id.strip_prefix("lang-").and_then(i18n::Lang::from_code) {
        Some(lang) if lang == i18n::current() => format!("✓ {label}"),
        Some(_) => label.to_string(),
        None => t(label).to_string(),
    }
}

fn key_label(key: Option<char>) -> String {
    match key {
        Some(c) if cfg!(target_os = "macos") => format!("Cmd+{c}"),
        Some(c) => format!("Ctrl+{c}"),
        None => String::new(),
    }
}

/// Dragging `rect` moves the window; double-clicking it zooms, as a Mac
/// title bar does. Added before the controls on top of it, so they still
/// get their clicks.
fn window_drag_area(ui: &mut egui::Ui, rect: Rect, id: &str) {
    let r = ui.interact(rect, egui::Id::new(id), egui::Sense::click_and_drag());
    if r.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if r.double_clicked() {
        let zoomed = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!zoomed));
    }
}

fn icon_button(ui: &mut egui::Ui, kind: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 30.0), egui::Sense::click());
    if resp.hovered() {
        let fill = if resp.is_pointer_button_down_on() { theme::PRESSED() } else { theme::HOVER() };
        ui.painter().rect_filled(rect, egui::Rounding::same(4.0), fill);
    }
    let p = ui.painter();
    let c = rect.center();
    let st = Stroke::new(1.4_f32, TEXT());
    match kind {
        Icon::New => {
            p.rect_stroke(
                egui::Rect::from_center_size(c + Vec2::new(-2.0, 0.0), Vec2::new(12.0, 16.0)),
                egui::Rounding::same(1.0),
                st,
            );
            p.line_segment([c + Vec2::new(6.0, 3.0), c + Vec2::new(11.0, 8.0)], st);
            p.line_segment([c + Vec2::new(7.0, -5.0), c + Vec2::new(7.0, 1.0)], Stroke::new(1.6_f32, GREEN()));
            p.line_segment([c + Vec2::new(4.0, -2.0), c + Vec2::new(10.0, -2.0)], Stroke::new(1.6_f32, GREEN()));
        }
        Icon::Save => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, Vec2::new(15.0, 16.0)),
                egui::Rounding::same(1.0),
                st,
            );
            p.rect_filled(
                egui::Rect::from_center_size(c + Vec2::new(0.0, -4.0), Vec2::new(8.0, 6.0)),
                egui::Rounding::same(0.0),
                TEXT(),
            );
        }
        Icon::Discover => {
            p.circle_stroke(c + Vec2::new(-2.0, -2.0), 5.5, st);
            p.line_segment([c + Vec2::new(2.0, 2.0), c + Vec2::new(8.0, 8.0)], Stroke::new(2.0_f32, TEXT()));
        }
        Icon::Groups => {
            p.rect_stroke(
                egui::Rect::from_center_size(c + Vec2::new(-3.0, -3.0), Vec2::new(11.0, 9.0)),
                egui::Rounding::same(1.0),
                st,
            );
            p.rect_stroke(
                egui::Rect::from_center_size(c + Vec2::new(3.0, 4.0), Vec2::new(11.0, 9.0)),
                egui::Rounding::same(1.0),
                st,
            );
        }
        Icon::Close => {
            p.line_segment([c + Vec2::new(-5.0, -5.0), c + Vec2::new(5.0, 5.0)], Stroke::new(2.0_f32, RED()));
            p.line_segment([c + Vec2::new(5.0, -5.0), c + Vec2::new(-5.0, 5.0)], Stroke::new(2.0_f32, RED()));
        }
        Icon::Help => {
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(17.0),
                theme::SELECT(),
            );
        }
        Icon::About => {
            p.circle_stroke(c, 7.5, Stroke::new(1.4_f32, theme::SELECT()));
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                "i",
                egui::FontId::proportional(12.0),
                theme::SELECT(),
            );
        }
    }
    resp.on_hover_text(tip)
}

#[derive(Clone, Copy)]
enum Icon {
    New,
    Save,
    Discover,
    Groups,
    Close,
    Help,
    About,
}

pub struct App {
    systems: Vec<System>,
    groups: Vec<Group>,
    sessions: HashMap<u32, Session>,
    open: Vec<u32>,
    active: Option<u32>,
    selected: Option<u32>,
    selected_group: Option<usize>,
    filter: String,
    status: String,
    // dialogs
    new_system_open: bool,
    ns_name: String,
    ns_ip: String,
    ns_desc: String,
    new_group_open: bool,
    /// Which group the group dialog edits (None: it adds a new one).
    ng_edit: Option<usize>,
    /// The group asked about in the Delete Group window.
    group_delete_confirm: Option<usize>,
    /// The groups as last saved, to save again only when they change.
    groups_saved: String,
    ng_name: String,
    ng_desc: String,
    timeout_open: bool,
    /// Updates (see `update.rs`).
    upd: UpdateState,
    /// Configure → Timeout, being edited (applied on Save).
    timeout_secs: u32,
    retries: u32,
    security_open: bool,
    auto_detect: bool,
    protocol_idx: usize,
    encrypt: bool,
    about_open: bool,
    help_open: bool,
    // discovery
    discover_open: bool,
    disc_from: String,
    disc_to: String,
    disc_results: Vec<discover::Found>,
    disc_running: bool,
    /// Addresses asked, out of how many, and the last one asked.
    disc_progress: (usize, usize, String),
    disc_rx: Option<Receiver<discover::Msg>>,
    disc_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// How long the last scan took (shown when it ends).
    disc_took: Option<std::time::Duration>,
    disc_error: String,
    disc_started: Option<std::time::Instant>,
    /// The last scan was stopped by hand (after this many addresses).
    disc_stopped: Option<usize>,
    // group management
    show_group_management: bool,
    gm_tab: usize,
    /// The group Group Management was opened for (shown in its title).
    gm_group: String,
    gm_selected: Vec<u32>,
    gm_status: String,
    gm_updated: String,
    gm_refresh: u64,
    /// A Group Management power button waiting for "OK" (label, verb).
    gm_power_confirm: Option<(&'static str, &'static str)>,
    // screenshot mode
    shot_path: Option<PathBuf>,
    frames: u32,
    shot_requested: bool,
    /// The macOS menu bar.
    #[cfg(target_os = "macos")]
    native_menu: Option<native_menu::NativeMenu>,
    exit_note: String,
    // Trap Receiver window
    trap_open: bool,
    trap_port: String,
    trap_rx: Option<crate::traps::Receiver>,
    /// The system waiting for "Delete System" to be confirmed.
    delete_confirm: Option<u32>,
    /// Names of built-in sample systems the person deleted, so they stay
    /// gone after a restart or Reload.
    removed_samples: Vec<String>,
    /// View → Appearance: 0 follows the computer, 1 light, 2 dark.
    appearance: u8,
}

/// Reads the list of deleted sample systems (one name per line).
fn load_removed_samples() -> Vec<String> {
    crate::store::load_cache("removed-samples")
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod delete_tests {
    #[test]
    fn deleted_samples_stay_out_of_the_list_and_groups() {
        let mut systems = crate::model::sample_systems();
        let mut groups = crate::model::sample_groups(&systems);
        let victim = systems.iter().find(|s| s.demo).expect("a sample system").clone();
        super::drop_removed(&mut systems, &mut groups, &[victim.name.clone()]);
        assert!(systems.iter().all(|s| s.id != victim.id));
        assert!(groups.iter().all(|g| !g.members.contains(&victim.id)));
    }
}

/// Drops the deleted sample systems from a fresh list and from its groups.
/// Whether the built-in sample boards are shown: only for screenshots and
/// when `IPMI_DEMO=1` is set, so a release starts with an empty list.
fn demo_enabled(shooting: bool) -> bool {
    match std::env::var("IPMI_DEMO").ok().as_deref() {
        Some("0") => false,
        Some(_) => true,
        None => shooting,
    }
}

/// The systems and groups to start from, before the saved ones are added.
fn starting_systems(demo: bool, removed: &[String]) -> (Vec<System>, Vec<model::Group>) {
    if !demo {
        let all = model::Group {
            name: "IPMI Domain".into(),
            description: "All managed systems".into(),
            members: Vec::new(),
        };
        return (Vec::new(), vec![all]);
    }
    let mut systems = model::sample_systems();
    let mut groups = model::sample_groups(&systems);
    drop_removed(&mut systems, &mut groups, removed);
    (systems, groups)
}

fn drop_removed(systems: &mut Vec<System>, groups: &mut [model::Group], removed: &[String]) {
    let gone: Vec<u32> = systems
        .iter()
        .filter(|s| s.demo && removed.contains(&s.name))
        .map(|s| s.id)
        .collect();
    systems.retain(|s| !gone.contains(&s.id));
    for g in groups.iter_mut() {
        g.members.retain(|m| !gone.contains(m));
    }
}

/// Replaces the user groups with the saved ones (the first group, every
/// system, stays). Members are found by system name.
fn apply_saved_groups(systems: &[System], groups: &mut Vec<model::Group>) {
    let Some(saved) = crate::store::load_groups() else { return };
    groups.truncate(1);
    for g in saved {
        let members = g
            .members
            .iter()
            .filter_map(|n| systems.iter().find(|s| &s.name == n).map(|s| s.id))
            .collect();
        groups.push(model::Group { name: g.name, description: g.description, members });
    }
}

/// The user groups (all but the first) as they are written to disk.
fn groups_to_save(systems: &[System], groups: &[model::Group]) -> Vec<crate::store::SavedGroup> {
    groups
        .iter()
        .skip(1)
        .map(|g| crate::store::SavedGroup {
            name: g.name.clone(),
            description: g.description.clone(),
            members: g
                .members
                .iter()
                .filter_map(|id| systems.iter().find(|s| s.id == *id).map(|s| s.name.clone()))
                .collect(),
        })
        .collect()
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, shot_path: Option<PathBuf>) -> Self {
        let shooting = shot_path.is_some();
        // The interface language: IPMI_LANG (en, ja, zh-Hans) if set, else
        // the one chosen in View, else the computer's (English for screenshots).
        let lang = std::env::var("IPMI_LANG")
            .ok()
            .and_then(|c| i18n::Lang::from_code(&c))
            .or_else(|| if shooting { Some(i18n::Lang::English) } else { None })
            .or_else(|| crate::store::load_cache("language").and_then(|c| i18n::Lang::from_code(&c)))
            .unwrap_or_else(i18n::Lang::from_system);
        i18n::set(lang);
        theme::install(&cc.egui_ctx);
        // A heartbeat: open sessions are kept alive and their power state
        // read when a frame runs, and macOS does not always deliver the
        // window's own timed wake-ups while nothing happens on screen.
        {
            let ctx = cc.egui_ctx.clone();
            let _ = std::thread::Builder::new().name("heartbeat".into()).spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                ctx.request_repaint();
            });
        }
        // Systems added in earlier runs (not in screenshot mode, so that
        // picture stays the same on every computer).
        let removed_samples = if shot_path.is_none() { load_removed_samples() } else { Vec::new() };
        // Configure → Timeout, as saved last time.
        if shot_path.is_none() {
            if let Some((t, r)) = crate::store::load_cache("timeout").and_then(|v| {
                let mut w = v.split_whitespace().map(|x| x.parse::<u32>());
                Some((w.next()?.ok()?, w.next()?.ok()?))
            }) {
                crate::mechanics::set_timeout(t, r);
            }
        }
        let (mut systems, mut groups) = starting_systems(demo_enabled(shooting), &removed_samples);
        if shot_path.is_none() {
            for s in crate::store::load() {
                if systems.iter().any(|x| x.name == s.name) {
                    continue;
                }
                let id = systems.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                systems.push(model::live_system(id, &s.name, &s.ip, &s.description, &s.user));
                if let Some(all) = groups.get_mut(0) {
                    all.members.push(id);
                }
            }
            apply_saved_groups(&systems, &mut groups);
        }
        let groups_saved = crate::store::encode_groups(&groups_to_save(&systems, &groups));
        // The sample board opens on start, signed in, unless it was deleted.
        // Only a sample: a real board that took id 1 after the samples were
        // removed must not open as "Connected" before it has been signed in.
        let first = systems.iter().any(|s| s.id == 1 && s.demo).then_some(1u32);
        let mut sessions = HashMap::new();
        if first.is_some() {
            sessions.insert(1, Session::new(Page::Sensors, true));
        }
        let status = "Ready".to_string();
        Self {
            systems,
            groups,
            sessions,
            open: first.into_iter().collect(),
            active: first,
            selected: first,
            selected_group: Some(0),
            filter: String::new(),
            status,
            new_system_open: false,
            ns_name: String::new(),
            ns_ip: String::new(),
            ns_desc: String::new(),
            new_group_open: false,
            ng_name: String::new(),
            ng_desc: String::new(),
            timeout_open: false,
            upd: UpdateState::new(shot_path.is_some()),
            timeout_secs: crate::mechanics::timeout_secs(),
            retries: crate::mechanics::retries(),
            security_open: false,
            auto_detect: true,
            protocol_idx: 2,
            encrypt: true,
            about_open: false,
            help_open: false,
            discover_open: false,
            disc_from: String::new(),
            disc_to: String::new(),
            disc_results: Vec::new(),
            disc_running: false,
            disc_progress: (0, 0, String::new()),
            disc_rx: None,
            disc_stop: Default::default(),
            disc_took: None,
            disc_error: String::new(),
            disc_started: None,
            disc_stopped: None,
            show_group_management: false,
            gm_tab: 0,
            gm_group: String::new(),
            gm_selected: vec![1, 2],
            gm_status: String::new(),
            gm_updated: chrono::Local::now().format("%Y/%m/%d %H:%M:%S").to_string(),
            gm_refresh: 60,
            gm_power_confirm: None,
            shot_path,
            frames: 0,
            shot_requested: false,
            #[cfg(target_os = "macos")]
            native_menu: None,
            exit_note: String::new(),
            trap_open: false,
            trap_port: crate::traps::DEFAULT_PORT.to_string(),
            trap_rx: None,
            delete_confirm: None,
            ng_edit: None,
            group_delete_confirm: None,
            groups_saved,
            removed_samples,
            appearance: if shooting {
                // Screenshots are light unless IPMI_DARK is set.
                if std::env::var_os("IPMI_DARK").is_some() { 2 } else { 1 }
            } else {
                match crate::store::load_cache("appearance").as_deref().map(str::trim) {
                    Some("light") => 1,
                    Some("dark") => 2,
                    _ => 0,
                }
            },
        }
    }

    /// Asks GitHub for a newer version; `asked`: from the menu (shows the
    /// answer even when there is nothing new).
    fn check_for_updates(&mut self, ctx: &egui::Context, asked: bool) {
        if asked {
            self.upd.open = true;
            self.upd.message = None;
        }
        if self.upd.checking.is_none() && self.upd.job.is_none() {
            self.upd.asked = asked;
            self.upd.checking = Some(update::check_in_background(ctx.clone()));
        }
    }

    fn poll_updates(&mut self, ctx: &egui::Context) {
        if self.upd.start_check {
            self.upd.start_check = false;
            self.check_for_updates(ctx, false);
        }
        let found = self.upd.checking.as_ref().and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
        if let Some(found) = found {
            self.upd.checking = None;
            match found {
                update::Found::Newer(r) => {
                    crate::store::save_cache("update-last-check", &update::now_secs().to_string());
                    let skipped = crate::store::load_cache("update-skip").as_deref() == Some(r.version.as_str());
                    if self.upd.asked || !skipped {
                        if !self.upd.asked {
                            update::notify(
                                &tr!("BMC Studio {version} is available", version = r.version),
                                t("Open BMC Studio and choose Update to install it."),
                            );
                            self.status = tr!("BMC Studio {version} is available", version = r.version);
                        }
                        self.upd.found = Some(r);
                    }
                }
                update::Found::UpToDate(v) => {
                    crate::store::save_cache("update-last-check", &update::now_secs().to_string());
                    self.upd.found = None;
                    self.upd.message = Some((false, tr!("You have the newest version ({version}).", version = v)));
                }
                update::Found::Failed(e) => self.upd.message = Some((true, e)),
            }
        }
        let outcome = self.upd.job.as_ref().and_then(|(_, r)| r.lock().ok().and_then(|mut g| g.take()));
        match outcome {
            Some(Ok(relaunch)) => {
                if let Some(cmd) = relaunch {
                    update::relaunch_after_exit(cmd);
                }
                self.upd.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Err(e)) => {
                self.upd.job = None;
                self.upd.message = Some((true, e));
            }
            None => {}
        }
        if self.upd.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }

    /// Why an update can't start now (a firmware or BIOS write is running).
    fn update_blocked(&self) -> Option<String> {
        self.sessions.values().find_map(crate::fwupdate::lock_reason)
    }

    fn update_window(&mut self, ctx: &egui::Context) {
        if !self.upd.open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new(t("Software Update"))
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .open(&mut open)
            .show(ctx, |ui| {
                use crate::webpages::{primary, secondary};
                ui.set_width(460.0);
                ui.add_space(4.0);
                let found = self.upd.found.clone();
                // The app icon beside the title, as in the About window.
                let header = |ui: &mut egui::Ui, title: &str, sub: &str| {
                    ui.horizontal(|ui| {
                        if let Some(tex) = app_icon_texture(ui.ctx()) {
                            ui.add(egui::Image::new((tex.id(), Vec2::splat(52.0))));
                        }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.add_space(4.0);
                            ui.label(RichText::new(title).size(17.0).strong());
                            if !sub.is_empty() {
                                ui.add_space(2.0);
                                ui.label(RichText::new(sub).size(12.0).color(DIM()));
                            }
                        });
                    });
                };

                if let Some((progress, _)) = &self.upd.job {
                    use std::sync::atomic::Ordering::Relaxed;
                    let version = found.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                    let step = progress.step.lock().map(|s| s.clone()).unwrap_or_default();
                    header(ui, &tr!("Updating to BMC Studio {version}", version = version), &step);
                    ui.add_space(16.0);
                    let done = progress.done.load(Relaxed);
                    let total = progress.total.load(Relaxed).max(1);
                    let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
                    // A thicker bar than egui's, in the accent colour.
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 5.0, theme::CHROME());
                    let mut fill = bar;
                    fill.set_width((bar.width() * frac).max(10.0));
                    ui.painter().rect_filled(fill, 5.0, theme::SELECT());
                    ui.add_space(6.0);
                    let mb = |b: u64| b as f64 / 1_048_576.0;
                    let secs = progress
                        .started
                        .lock()
                        .ok()
                        .and_then(|s| s.map(|t| t.elapsed().as_secs_f64()))
                        .unwrap_or(0.0);
                    let speed = if secs > 0.5 { mb(done) / secs } else { 0.0 };
                    ui.horizontal(|ui| {
                        let mut detail = tr!("{done} of {total} MB", done = format!("{:.1}", mb(done)), total = format!("{:.1}", mb(total)));
                        if speed > 0.0 && frac < 1.0 {
                            detail.push_str(&format!("  ·  {speed:.1} MB/s"));
                        }
                        ui.label(RichText::new(detail).size(12.0).color(DIM()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("{:.0}%", frac * 100.0)).size(12.0).strong());
                        });
                    });
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("BMC Studio restarts when the update is installed.")).size(11.5).color(DIM()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let downloading = frac < 1.0;
                            if secondary(ui, t("Cancel"), downloading) {
                                progress.cancel.store(true, Relaxed);
                            }
                        });
                    });
                    return;
                }

                if self.upd.checking.is_some() {
                    header(ui, t("Checking for updates…"), "");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t("Asking GitHub for the newest release…")).color(DIM()));
                    });
                } else if let Some(r) = found {
                    let mut sub = tr!("You have {version}.", version = APP_VERSION);
                    if !r.published.is_empty() {
                        sub = format!("{sub}  ·  {}", tr!("Released {date}", date = r.published));
                    }
                    header(ui, &tr!("BMC Studio {version} is available", version = r.version), &sub);
                    ui.add_space(10.0);
                    // "0.1.0 → 0.2.0" as a chip.
                    ui.horizontal(|ui| {
                        ui.add_space(64.0);
                        egui::Frame::none()
                            .fill(theme::ACCENT_SOFT())
                            .rounding(10.0)
                            .inner_margin(egui::Margin::symmetric(10.0, 3.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("{APP_VERSION}  →  {}", r.version))
                                        .size(12.0)
                                        .strong()
                                        .color(theme::LINK()),
                                );
                            });
                    });
                    let lines = update::note_lines(&r.notes);
                    if !lines.is_empty() {
                        ui.add_space(14.0);
                        ui.label(RichText::new(t("What's new")).size(12.0).strong().color(DIM()));
                        ui.add_space(4.0);
                        egui::Frame::none()
                            .fill(theme::CHROME())
                            .stroke(egui::Stroke::new(1.0, theme::BORDER()))
                            .rounding(8.0)
                            .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    release_notes(ui, &lines);
                                });
                            });
                    }
                    ui.add_space(14.0);
                    let blocked = self.update_blocked();
                    if let Some(why) = &blocked {
                        ui.label(RichText::new(why).size(11.5).color(RED()));
                        ui.add_space(8.0);
                    }
                    let how = self.upd.install.clone();
                    let can_install = how.automatic() && how.asset(&r).is_some();
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if can_install {
                                if primary(ui, t("Update and Restart"), blocked.is_none()) {
                                    self.upd.message = None;
                                    self.upd.job = Some(update::update_in_background(ctx.clone(), r.clone(), how));
                                }
                            } else if primary(ui, t("Open Download Page"), true) {
                                ctx.open_url(egui::OpenUrl::new_tab(&r.page));
                                close = true;
                            }
                            if secondary(ui, t("Later"), true) {
                                close = true;
                            }
                            // In the room left of the buttons, wrapping if long.
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                                if ui
                                    .add(egui::Button::new(RichText::new(t("Skip This Version")).color(DIM())).frame(false).wrap())
                                    .clicked()
                                {
                                    crate::store::save_cache("update-skip", &r.version);
                                    self.upd.found = None;
                                    close = true;
                                }
                            });
                        });
                    });
                } else {
                    let (error, text) = self.upd.message.clone().unwrap_or((false, String::new()));
                    let title = if error { t("Could not check for updates") } else { t("BMC Studio is up to date") };
                    header(ui, title, &tr!("You have {version}.", version = APP_VERSION));
                    if error && !text.is_empty() {
                        ui.add_space(10.0);
                        ui.label(RichText::new(text).color(RED()));
                    }
                }
                if let (Some((true, text)), true) = (&self.upd.message, self.upd.found.is_some()) {
                    ui.add_space(8.0);
                    ui.label(RichText::new(text).color(RED()));
                }
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let mut auto = self.upd.auto;
                    if ui.checkbox(&mut auto, t("Check for updates automatically")).changed() {
                        self.upd.auto = auto;
                        crate::store::save_cache("update-auto", if auto { "on" } else { "off" });
                    }
                    if self.upd.found.is_none() && self.upd.checking.is_none() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary(ui, t("Check Now"), true) {
                                self.upd.message = None;
                                self.upd.asked = true;
                                self.upd.checking = Some(update::check_in_background(ctx.clone()));
                            }
                        });
                    }
                });
            });
        if (!open || close) && self.upd.job.is_none() {
            self.upd.open = false;
        }
    }

    /// Light or dark, from View → Appearance (System asks the computer).
    fn apply_appearance(&self, ctx: &egui::Context) {
        let dark = match self.appearance {
            1 => false,
            2 => true,
            _ => ctx.system_theme() == Some(egui::Theme::Dark),
        };
        if theme::set_dark(ctx, dark) {
            ctx.request_repaint();
        }
    }

    /// Takes a system off the list: closes its session, drops it from every
    /// group and saves the list. Deleted sample systems are remembered so
    /// they don't come back on the next start.
    fn delete_system(&mut self, id: u32) {
        let Some(sys) = self.system(id).cloned() else {
            return;
        };
        if self.open.contains(&id) {
            self.close_session(id);
        }
        self.systems.retain(|s| s.id != id);
        for g in self.groups.iter_mut() {
            g.members.retain(|m| *m != id);
        }
        if self.selected == Some(id) {
            self.selected = self.active;
        }
        if sys.demo && !self.removed_samples.contains(&sys.name) {
            self.removed_samples.push(sys.name.clone());
            if self.shot_path.is_none() {
                crate::store::save_cache("removed-samples", &self.removed_samples.join("\n"));
            }
        }
        if !sys.demo && !sys.user.is_empty() && self.shot_path.is_none() {
            crate::store::forget_password(&sys.ip, &sys.user);
        }
        self.save_systems();
        self.status = tr!("{name} was deleted", name = sys.name);
    }

    /// Writes the hand-added systems to the settings folder.
    fn save_systems(&mut self) {
        if self.shot_path.is_some() {
            return;
        }
        let list: Vec<crate::store::Saved> = self
            .systems
            .iter()
            .filter(|s| !s.demo)
            .map(|s| crate::store::Saved {
                name: s.name.clone(),
                ip: s.ip.clone(),
                description: s.description.clone(),
                user: s.user.clone(),
            })
            .collect();
        if let Err(e) = crate::store::save(&list) {
            self.status = tr!("Could not save the system list: {e}", e = e);
        }
    }

    /// Opens Group Management with the members of group `g` ticked (all
    /// systems for the first group, "IPMI Domain").
    fn open_group_management(&mut self, g: Option<usize>) {
        let g = g.unwrap_or(0);
        self.gm_selected = if g == 0 {
            self.systems.iter().map(|s| s.id).collect()
        } else {
            self.groups.get(g).map(|x| x.members.clone()).unwrap_or_default()
        };
        self.gm_group = self.groups.get(g).map(|x| x.name.clone()).unwrap_or_default();
        self.gm_status = tr!("{count} system(s) selected", count = self.gm_selected.len());
        self.show_group_management = true;
    }

    fn system(&self, id: u32) -> Option<&System> {
        self.systems.iter().find(|s| s.id == id)
    }

    fn open_session(&mut self, id: u32) {
        if !self.open.contains(&id) {
            if self.open.len() >= 20 {
                self.status = t("Too many sessions opened!").into();
                return;
            }
            self.open.push(id);
            let mut sess = Session::new(Page::Login, false);
            if let Some(sys) = self.system(id).filter(|s| !s.demo && !s.user.is_empty()) {
                sess.login_id = sys.user.clone();
                // "save ID and Password": fill the password back in.
                if self.shot_path.is_none() {
                    if let Some(pw) = crate::store::load_password(&sys.ip, &sys.user) {
                        sess.password = pw;
                        sess.save_credentials = true;
                    }
                }
            }
            self.sessions.insert(id, sess);
        }
        self.active = Some(id);
        self.selected = Some(id);
        // A system was asked for: leave the group page to show it.
        self.show_group_management = false;
    }

    fn close_session(&mut self, id: u32) {
        self.open.retain(|x| *x != id);
        if let Some(mut s) = self.sessions.remove(&id) {
            s.web.clear();
        }
        if self.active == Some(id) {
            self.active = self.open.last().copied();
        }
        if let Some(sys) = self.system(id) {
            self.status = tr!("Session for {name} was closed", name = sys.name);
        }
    }

    fn apply_power(&mut self, id: u32, verb: &str) {
        let Some(idx) = self.systems.iter().position(|s| s.id == id) else {
            return;
        };
        // A real board: send the chassis command instead of changing the
        // picture. The model is moved out and back so the session and the
        // system can be borrowed together.
        let live = self
            .sessions
            .get(&id)
            .map(crate::live::connected)
            .unwrap_or(false);
        if live {
            let action = match verb {
                "power-up" => Some(crate::live::Power::Up),
                "power-down" => Some(crate::live::Power::Down),
                "power-cycle" => Some(crate::live::Power::Cycle),
                "reset" => Some(crate::live::Power::Reset),
                "graceful shutdown" => Some(crate::live::Power::Graceful),
                _ => None,
            };
            if let Some(action) = action {
                // Sent in the background: a slow BMC never freezes the window.
                if let Some(sess) = self.sessions.get_mut(&id) {
                    crate::live::start_action(
                        &self.systems[idx],
                        sess,
                        t("Chassis Control"),
                        t("Chassis Control failed"),
                        Box::new(move |sys, sess| crate::live::power(sys, sess, action)),
                    );
                    self.status = sess.status.clone();
                }
                return;
            }
        }
        let sys = &mut self.systems[idx];
        match verb {
            "power-up" => {
                sys.bmc.powered = true;
                sys.bmc.acpi = "S0/G0: working".into();
            }
            "power-down" | "graceful shutdown" => {
                sys.bmc.powered = false;
                sys.bmc.acpi = "S5/G2: soft-off".into();
            }
            "reset" | "power-cycle" => {
                sys.bmc.powered = true;
                sys.bmc.acpi = "S0/G0: working".into();
            }
            _ => {}
        }
        let msg = match verb {
            "power-up" => t("power-up command was sent"),
            "power-cycle" => t("power-cycle command was sent"),
            "power-down" => t("power-down command was sent"),
            "reset" => t("reset command was sent"),
            "graceful shutdown" => t("graceful shutdown command was sent"),
            "BMC warm reset" => t("BMC warm reset requested, session will be terminated"),
            _ => t("BMC cold reset requested, session will be terminated"),
        };
        if let Some(sess) = self.sessions.get_mut(&id) {
            sess.status = msg.to_string();
            if verb.starts_with("BMC") {
                sess.logged_in = false;
            }
        }
        self.status = msg.to_string();
    }

    /// Runs a menu command. The macOS menu bar (`native_menu`), the in-window
    /// menu bar on Windows/Linux and the toolbar all come through here.
    fn run_action(&mut self, id: &str, ctx: &egui::Context) {
        match id {
            "new-system" => {
                self.new_system_open = true;
                self.ns_name.clear();
                self.ns_ip.clear();
                self.ns_desc.clear();
            }
            "new-group" => {
                self.new_group_open = true;
                self.ng_edit = None;
                self.ng_name.clear();
                self.ng_desc.clear();
            }
            "discover" => self.open_discovery(),
            "traps" => self.trap_open = true,
            "reload" => {
                let (mut systems, mut groups) =
                    starting_systems(demo_enabled(self.shot_path.is_some()), &self.removed_samples);
                for s in crate::store::load() {
                    if systems.iter().any(|x| x.name == s.name) {
                        continue;
                    }
                    let id = systems.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                    systems.push(model::live_system(id, &s.name, &s.ip, &s.description, &s.user));
                    if let Some(all) = groups.get_mut(0) {
                        all.members.push(id);
                    }
                }
                apply_saved_groups(&systems, &mut groups);
                self.groups = groups;
                self.systems = systems;
                self.status = t("Reload configuration done").into();
            }
            "save" => {
                self.status = t("Save configuration successfully").into();
                self.save_systems();
            }
            "modify-system" => {
                if let Some(id) = self.selected {
                    let fields = self
                        .system(id)
                        .map(|s| (s.name.clone(), s.ip.clone(), s.description.clone()));
                    if let Some((name, ip, desc)) = fields {
                        self.ns_name = name;
                        self.ns_ip = ip;
                        self.ns_desc = desc;
                    }
                    self.new_system_open = true;
                } else {
                    self.status = t("Select a system in the sidebar first").into();
                }
            }
            "modify-group" => match self.selected_group.filter(|g| *g > 0 && *g < self.groups.len()) {
                Some(g) => {
                    self.ng_name = self.groups[g].name.clone();
                    self.ng_desc = self.groups[g].description.clone();
                    self.ng_edit = Some(g);
                    self.new_group_open = true;
                }
                None => self.status = t("Select one of your groups first (IPMI Domain holds every system and can't be changed)").into(),
            },
            "delete-system" => {
                if let Some(id) = self.selected.or(self.active) {
                    self.delete_confirm = Some(id);
                } else {
                    self.status = t("Select a system in the list first").into();
                }
            }
            "delete-group" => match self.selected_group.filter(|g| *g > 0 && *g < self.groups.len()) {
                Some(g) => self.group_delete_confirm = Some(g),
                None => self.status = t("Select one of your groups first (IPMI Domain holds every system and can't be deleted)").into(),
            },
            "disjoin" => {
                if let (Some(g), Some(id)) = (self.selected_group, self.selected) {
                    if g > 0 {
                        self.groups[g].members.retain(|m| *m != id);
                        self.status = t("System removed from the group").into();
                    }
                }
            }
            "refresh" => {
                if let Some(id) = self.active {
                    if let Some(idx) = self.systems.iter().position(|s| s.id == id) {
                        model::jitter_now(&mut self.systems[idx].bmc);
                    }
                }
                self.status = t("Refresh done").into();
            }
            "security" => self.security_open = true,
            "timeout" | "settings" => self.open_timeout(),
            "close-session" => {
                if let Some(id) = self.active {
                    self.close_session(id);
                }
            }
            "session-props" | "about" => self.about_open = true,
            "appearance-system" | "appearance-light" | "appearance-dark" | "appearance-toggle" => {
                self.appearance = match id {
                    "appearance-light" => 1,
                    "appearance-dark" => 2,
                    "appearance-toggle" => if theme::is_dark() { 1 } else { 2 },
                    _ => 0,
                };
                if self.shot_path.is_none() {
                    let word = ["system", "light", "dark"][self.appearance as usize];
                    crate::store::save_cache("appearance", word);
                }
                self.apply_appearance(ctx);
            }
            "group-mgmt" => self.open_group_management(self.selected_group),
            "help" => self.help_open = true,
            "docs" => ctx.open_url(egui::OpenUrl::new_tab(format!("{APP_REPO}#readme"))),
            "issues" => ctx.open_url(egui::OpenUrl::new_tab(format!("{APP_REPO}/issues"))),
            "check-updates" => self.check_for_updates(ctx, true),
            "quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            other if other.starts_with("lang-") => {
                if let Some(lang) = i18n::Lang::from_code(&other["lang-".len()..]) {
                    i18n::set(lang);
                    if self.shot_path.is_none() {
                        crate::store::save_cache("language", lang.code());
                    }
                    theme::install_fonts(ctx);
                    #[cfg(target_os = "macos")]
                    if self.native_menu.is_some() {
                        self.native_menu = native_menu::NativeMenu::install(ctx, MENUS, APP_VERSION, APP_AUTHOR, APP_MAKER);
                    }
                    self.status = t("Language changed").to_string();
                }
            }
            other => {
                if let Some(g) = other.strip_prefix("join-").and_then(|n| n.parse::<usize>().ok()) {
                    self.join_group(g);
                }
            }
        }
    }

    fn join_group(&mut self, g: usize) {
        if g >= self.groups.len() {
            return;
        }
        match self.selected {
            Some(id) if self.groups[g].members.contains(&id) => {
                self.status = t("That system is already in the group").into();
            }
            Some(id) => {
                self.groups[g].members.push(id);
                self.status = tr!("System joined {group}", group = self.groups[g].name);
            }
            None => self.status = t("Select a system in the sidebar first").into(),
        }
    }

    /// The in-window menu bar (Windows and Linux; macOS uses the system
    /// menu bar at the top of the screen).
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut action: Option<String> = None;
        let groups: Vec<(usize, String)> =
            self.groups.iter().enumerate().skip(1).map(|(i, g)| (i, g.name.clone())).collect();
        egui::menu::bar(ui, |ui| {
            ui.spacing_mut().button_padding = Vec2::new(8.0, 3.0);
            for (title, items) in MENUS {
                ui.menu_button(t(title), |ui| {
                    crate::theme::menu_style(ui);
                    for &(id, label, key) in items.iter() {
                        if id == "-" {
                            ui.separator();
                            continue;
                        }
                        if id == "join" {
                            ui.menu_button(t(label), |ui| {
                                crate::theme::menu_style(ui);
                                if groups.is_empty() {
                                    ui.label(RichText::new(t("No groups yet")).color(DIM()));
                                }
                                for (g, name) in &groups {
                                    if ui.button(name).clicked() {
                                        action = Some(format!("join-{g}"));
                                        ui.close_menu();
                                    }
                                }
                            });
                            continue;
                        }
                        let b = egui::Button::new(menu_label(id, label)).shortcut_text(key_label(key));
                        if ui.add(b).clicked() {
                            action = Some(id.to_string());
                            ui.close_menu();
                        }
                    }
                });
            }
        });
        if let Some(a) = action {
            let ctx = ui.ctx().clone();
            self.run_action(&a, &ctx);
        }
    }

    /// Title block at the left of the toolbar: what the window shows, and
    /// its state underneath in small grey text.
    fn window_title(&mut self, ui: &mut egui::Ui) {
        let (title, sub, dot): (String, String, Option<Color32>) = if self.show_group_management {
            (t("Group Management").into(), self.gm_group.clone(), None)
        } else if let Some(id) = self.active {
            let s = self.sessions.get(&id);
            let logged = s.map(|s| s.logged_in).unwrap_or(false);
            let busy = s.map(|s| s.connect_rx.is_some() || s.live_job.is_some()).unwrap_or(false);
            match self.system(id) {
                Some(sys) => {
                    let (state, colour) = if logged {
                        if sys.bmc.powered {
                            (t("Connected · power on"), GREEN())
                        } else {
                            (t("Connected · power off"), RED())
                        }
                    } else if busy {
                        (t("Connecting…"), AMBER())
                    } else {
                        (t("Not signed in"), theme::TRACK())
                    };
                    let demo = if sys.demo { tr!(" · {what}", what = t("sample data")) } else { String::new() };
                    (sys.name.clone(), format!("{}  ·  {state}{demo}", sys.ip), Some(colour))
                }
                None => (APP_NAME.to_string(), String::new(), None),
            }
        } else {
            (APP_NAME.to_string(), t("No system open").into(), None)
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new(title).size(13.5).family(theme::semibold()).color(TEXT()));
            if !sub.is_empty() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if let Some(c) = dot {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(6.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 2.8, c);
                    }
                    ui.label(RichText::new(sub).size(11.0).color(DIM()));
                });
            }
        });
    }

    /// The toolbar: line icons, with the open system's name and state on
    /// the left like a document window's title.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        use crate::icons::{button, separator, Icon as I};
        let mut action: Option<&str> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if self.show_group_management {
                if ui.button(t("Done")).on_hover_text(t("Back to the system")).clicked() {
                    self.show_group_management = false;
                }
                separator(ui);
            }
            if button(ui, I::Plus, t("Add a system"), false, true).clicked() {
                action = Some("new-system");
            }
            if button(ui, I::Search, t("Discover IPMI devices on the network"), false, true).clicked() {
                action = Some("discover");
            }
            if button(ui, I::List, t("Server / group management"), self.show_group_management, true).clicked() {
                action = Some("group-mgmt");
            }
            separator(ui);
            if button(ui, I::Refresh, t("Refresh"), false, self.active.is_some()).clicked() {
                action = Some("refresh");
            }
            if button(ui, I::Close, t("Close this session"), false, self.active.is_some()).clicked() {
                action = Some("close-session");
            }
            separator(ui);
            if button(ui, I::Info, t("About BMC Studio"), false, true).clicked() {
                action = Some("about");
            }
            let tip = if theme::is_dark() { t("Switch to light appearance") } else { t("Switch to dark appearance") };
            if button(ui, I::Appearance, tip, false, true).clicked() {
                action = Some("appearance-toggle");
            }
        });
        if let Some(a) = action {
            let ctx = ui.ctx().clone();
            self.run_action(a, &ctx);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        // The sidebar is a light grey rail; its widgets sit on white.
        {
            let v = &mut ui.style_mut().visuals;
            v.override_text_color = Some(theme::NAV_TEXT());
            v.extreme_bg_color = WHITE();
            v.widgets.inactive.bg_fill = WHITE();
            v.widgets.inactive.weak_bg_fill = WHITE();
            v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xD3, 0xD7, 0xDD));
            v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, theme::NAV_TEXT());
            v.widgets.hovered.bg_fill = theme::NAV_ITEM();
            v.widgets.hovered.weak_bg_fill = theme::NAV_ITEM();
            v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, theme::NAV_STRONG());
            v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xC4, 0xC9, 0xD0));
            v.widgets.active.bg_fill = theme::NAV_ITEM();
            v.widgets.active.weak_bg_fill = theme::NAV_ITEM();
            v.widgets.active.fg_stroke = Stroke::new(1.0_f32, theme::NAV_STRONG());
            v.selection.bg_fill = theme::SELECTION();
            v.selection.stroke = Stroke::new(1.0_f32, theme::LINK_ON());
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, theme::NAV_TEXT());
        }

        // Search box.
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text(RichText::new(t("Search systems")).color(theme::NAV_DIM()))
                .desired_width(ui.available_width())
                .margin(egui::Margin::symmetric(10.0, 6.0))
                .font(egui::FontId::proportional(12.5)),
        );
        ui.add_space(12.0);

        let heading = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).size(11.5).family(theme::semibold()).color(theme::NAV_DIM()));
        };
        ui.horizontal(|ui| {
            heading(ui, t("Systems"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::icons::button(ui, crate::icons::Icon::Plus, t("Add a system"), false, true).clicked()
                {
                    self.new_system_open = true;
                    self.ns_name.clear();
                    self.ns_ip.clear();
                    self.ns_desc.clear();
                }
                let can_delete = self.selected.is_some_and(|id| self.system(id).is_some());
                if crate::icons::button(ui, crate::icons::Icon::Minus, t("Delete the selected system"), false, can_delete)
                    .clicked()
                {
                    self.delete_confirm = self.selected;
                }
                if crate::icons::button(ui, crate::icons::Icon::Refresh, t("Refresh"), false, true).clicked()
                {
                    self.status = t("Refresh done").into();
                }
            });
        });
        ui.add_space(2.0);
        let narrowed = self
            .selected_group
            .filter(|g| *g != 0)
            .and_then(|g| self.groups.get(g).map(|x| (x.name.clone(), x.members.len())));
        if let Some((name, count)) = narrowed {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr!("In group {name} ({count})", name = name, count = count))
                        .size(11.5)
                        .color(theme::NAV_DIM()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::ghost_button(ui, RichText::new(t("Show all")).size(11.5).color(theme::NAV_TEXT())).clicked()
                    {
                        self.selected_group = Some(0);
                    }
                });
            });
            if count == 0 {
                ui.label(
                    RichText::new(t("No systems in this group yet. Select one under Show all, then Edit → Join Group."))
                        .size(11.5)
                        .color(theme::NAV_DIM()),
                );
            }
        }

        let height = (ui.available_height() * 0.62).max(140.0);
        egui::ScrollArea::vertical()
            .id_salt("syslist")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let filter = self.filter.to_lowercase();
                // A group other than the first ("IPMI Domain", everything)
                // narrows the list to its members.
                let members: Option<Vec<u32>> = self
                    .selected_group
                    .filter(|g| *g != 0)
                    .and_then(|g| self.groups.get(g))
                    .map(|g| g.members.clone());
                let rows: Vec<(u32, String, String, bool)> = self
                    .systems
                    .iter()
                    .filter(|s| members.as_ref().map(|m| m.contains(&s.id)).unwrap_or(true))
                    .filter(|s| {
                        filter.is_empty()
                            || s.name.to_lowercase().contains(&filter)
                            || s.ip.contains(&filter)
                    })
                    .map(|s| (s.id, s.name.clone(), s.ip.clone(), s.demo))
                    .collect();
                for (id, name, ip, demo) in rows {
                    let selected = self.selected == Some(id);
                    let active = self.active == Some(id);
                    let connected = self.sessions.get(&id).map(|s| s.logged_in).unwrap_or(false);
                    let opened = self.open.contains(&id);
                    // The name already starts with the address on most rows.
                    let title = name.clone();
                    let sub = if demo {
                        "sample data".to_string()
                    } else if name.contains(&ip) {
                        "server".to_string()
                    } else {
                        ip.clone()
                    };
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), egui::Sense::click());
                    let p = ui.painter();
                    if selected || active {
                        p.rect_filled(rect, egui::Rounding::same(5.0), theme::NAV_ITEM());
                    }
                    let dot = if connected {
                        GREEN()
                    } else if opened {
                        AMBER()
                    } else {
                        Color32::from_rgb(0x9A, 0xA0, 0xA8)
                    };
                    p.circle_filled(egui::pos2(rect.left() + 16.0, rect.center().y), 4.0, dot);
                    let text_x = rect.left() + 30.0;
                    let max_w = rect.width() - 36.0;
                    let g = p.layout(
                        title,
                        egui::FontId::proportional(13.0),
                        if selected || active { theme::NAV_STRONG() } else { theme::NAV_TEXT() },
                        max_w,
                    );
                    let row = g.rows.first().map(|r| r.rect.height()).unwrap_or(16.0);
                    p.with_clip_rect(rect).galley(
                        egui::pos2(text_x, rect.top() + 5.0),
                        g,
                        TEXT(),
                    );
                    p.text(
                        egui::pos2(text_x, rect.top() + 7.0 + row),
                        egui::Align2::LEFT_TOP,
                        sub,
                        egui::FontId::proportional(11.0),
                        theme::NAV_DIM(),
                    );
                    let resp = resp.on_hover_text(t("Double-click to open · right-click for more"));
                    if resp.clicked() || resp.secondary_clicked() {
                        self.selected = Some(id);
                    }
                    // A click shows the system when its session is open, or
                    // when the group page is in front (back from the group).
                    if resp.double_clicked()
                        || (resp.clicked() && (self.open.contains(&id) || self.show_group_management))
                    {
                        self.open_session(id);
                    }
                    resp.context_menu(|ui| {
                        theme::menu_style(ui);
                        if ui.button(if opened { "Show Session" } else { "Open Session" }).clicked() {
                            self.open_session(id);
                            ui.close_menu();
                        }
                        if opened && ui.button(t("Close Session")).clicked() {
                            self.close_session(id);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(t("Modify System…")).clicked() {
                            self.selected = Some(id);
                            ui.close_menu();
                            self.run_action("modify-system", ui.ctx());
                        }
                        let in_group = self
                            .selected_group
                            .filter(|g| *g > 0)
                            .and_then(|g| self.groups.get(g).map(|x| x.name.clone()));
                        if let Some(gname) = in_group {
                            if ui.button(tr!("Remove from {gname}", gname = gname)).clicked() {
                                self.selected = Some(id);
                                ui.close_menu();
                                self.run_action("disjoin", ui.ctx());
                            }
                        }
                        ui.separator();
                        if ui.button(t("Delete System…")).clicked() {
                            self.selected = Some(id);
                            self.delete_confirm = Some(id);
                            ui.close_menu();
                        }
                    });
                    ui.add_space(2.0);
                }
            });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            heading(ui, t("Groups"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::icons::button(ui, crate::icons::Icon::Plus, t("New group"), false, true).clicked()
                {
                    self.new_group_open = true;
                    self.ng_edit = None;
                    self.ng_name.clear();
                    self.ng_desc.clear();
                }
            });
        });
        ui.add_space(2.0);
        egui::ScrollArea::vertical()
            .id_salt("grouplist")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let items: Vec<(usize, String, usize)> = self
                    .groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| (i, g.name.clone(), g.members.len()))
                    .collect();
                for (i, name, count) in items {
                    let selected = self.selected_group == Some(i);
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), egui::Sense::click());
                    let p = ui.painter();
                    if selected {
                        p.rect_filled(rect, egui::Rounding::same(5.0), theme::NAV_ITEM());
                    }
                    {
                        let c = egui::pos2(rect.left() + 17.0, rect.center().y);
                        for (dx, dy) in [(-3.0, -3.0), (3.0, -3.0), (-3.0, 3.0), (3.0, 3.0)] {
                            p.rect_filled(
                                Rect::from_center_size(c + Vec2::new(dx, dy), Vec2::splat(4.5)),
                                egui::Rounding::same(1.0),
                                if selected { theme::SELECT() } else { theme::NAV_DIM() },
                            );
                        }
                    }
                    p.text(
                        egui::pos2(rect.left() + 30.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(13.0),
                        if selected { theme::NAV_STRONG() } else { theme::NAV_TEXT() },
                    );
                    p.text(
                        egui::pos2(rect.right() - 10.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{count}"),
                        egui::FontId::proportional(11.5),
                        theme::NAV_DIM(),
                    );
                    let resp = resp.on_hover_text(t("Double-click for Group Management · right-click for more"));
                    // Only a left click selects: selecting filters the list
                    // above, the row moves, and a right-click menu opened in
                    // the same frame would lose its row and not show.
                    if resp.clicked() {
                        self.selected_group = Some(i);
                    }
                    if resp.double_clicked() {
                        self.open_group_management(Some(i));
                    }
                    resp.context_menu(|ui| {
                        theme::menu_style(ui);
                        if ui.button(t("Group Management…")).clicked() {
                            ui.close_menu();
                            self.open_group_management(Some(i));
                        }
                        if i > 0 {
                            ui.separator();
                            if ui.button(t("Edit Group…")).clicked() {
                                self.selected_group = Some(i);
                                ui.close_menu();
                                self.run_action("modify-group", ui.ctx());
                            }
                            if ui.button(t("Delete Group…")).clicked() {
                                self.selected_group = Some(i);
                                self.group_delete_confirm = Some(i);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.add_space(2.0);
                }
            });
    }

    /// Writes the groups to the settings folder whenever they changed
    /// (added, renamed, deleted, systems joined or removed).
    fn save_groups_if_changed(&mut self) {
        if self.shot_path.is_some() {
            return;
        }
        let list = groups_to_save(&self.systems, &self.groups);
        let text = crate::store::encode_groups(&list);
        if text != self.groups_saved {
            match crate::store::save_groups(&list) {
                Ok(()) => self.groups_saved = text,
                Err(e) => {
                    self.status = tr!("Could not save the groups: {e}", e = e);
                    self.groups_saved = text;
                }
            }
        }
    }

    /// The strip of open sessions. The close button is registered after
    /// the tab itself so it sits on top and gets its own clicks; a middle
    /// click on a tab closes it too.
    fn session_tabs(&mut self, ui: &mut egui::Ui) {
        let tabs: Vec<(u32, String, bool)> = self
            .open
            .iter()
            .filter_map(|id| {
                self.system(*id).map(|s| {
                    let on = self.sessions.get(id).map(|x| x.logged_in).unwrap_or(false);
                    (*id, s.name.clone(), on)
                })
            })
            .collect();
        let full = ui.available_width();
        let h = 30.0;
        let (strip, _) = ui.allocate_exact_size(Vec2::new(full, h), egui::Sense::hover());
        ui.painter().rect_filled(strip, egui::Rounding::same(6.0), theme::BG());
        let n = tabs.len().max(1) as f32;
        let tab_w = ((full - 4.0) / n).min(240.0);
        let mut close: Option<u32> = None;
        let mut close_others: Option<u32> = None;
        let active_idx = tabs.iter().position(|t| self.active == Some(t.0));
        for (i, (id, name, on)) in tabs.iter().enumerate() {
            let (id, on) = (*id, *on);
            let rect = Rect::from_min_size(
                egui::pos2(strip.left() + 2.0 + i as f32 * tab_w, strip.top() + 2.0),
                Vec2::new(tab_w, h - 4.0),
            );
            let selected = active_idx == Some(i);
            let resp = ui.interact(rect, ui.id().with(("session-tab", id)), egui::Sense::click());
            let x_rect = Rect::from_center_size(
                egui::pos2(rect.right() - 13.0, rect.center().y),
                Vec2::splat(18.0),
            );
            let x = ui
                .interact(x_rect, ui.id().with(("session-tab-close", id)), egui::Sense::click())
                .on_hover_text(t("Close session"));
            let hovered = ui.rect_contains_pointer(rect);
            let p = ui.painter();
            if selected {
                p.rect(rect, egui::Rounding::same(5.0), WHITE(), Stroke::new(1.0_f32, BORDER()));
            } else if hovered {
                p.rect_filled(rect, egui::Rounding::same(5.0), theme::PRESSED());
            } else if i > 0 && active_idx != Some(i - 1) {
                // A thin divider between two plain tabs.
                let xd = rect.left();
                p.line_segment(
                    [egui::pos2(xd, rect.top() + 6.0), egui::pos2(xd, rect.bottom() - 6.0)],
                    Stroke::new(1.0_f32, theme::HAIRLINE()),
                );
            }
            p.circle_filled(
                egui::pos2(rect.left() + 12.0, rect.center().y),
                3.5,
                if on { GREEN() } else { theme::TRACK() },
            );
            let text_w = (x_rect.left() - 4.0 - (rect.left() + 22.0)).max(10.0);
            let mut job = egui::text::LayoutJob::simple_singleline(
                name.clone(),
                egui::FontId::proportional(12.5),
                if selected { TEXT() } else { DIM() },
            );
            job.wrap = egui::text::TextWrapping {
                max_width: text_w,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('\u{2026}'),
            };
            let galley = p.layout_job(job);
            let gy = rect.center().y - galley.size().y / 2.0;
            p.galley(egui::pos2(rect.left() + 22.0, gy), galley, TEXT());
            if x.hovered() {
                p.rect_filled(x_rect, egui::Rounding::same(4.0), theme::TRACK());
            }
            crate::icons::paint(
                p,
                x_rect.shrink(3.0),
                crate::icons::Icon::Close,
                if x.hovered() { TEXT() } else if selected || hovered { DIM() } else { theme::DISABLED() },
            );
            let resp = resp.on_hover_text(name.as_str());
            if x.clicked() || resp.clicked_by(egui::PointerButton::Middle) {
                close = Some(id);
            } else if resp.clicked() {
                self.active = Some(id);
                self.selected = Some(id);
                self.show_group_management = false;
            }
            resp.context_menu(|ui| {
                theme::menu_style(ui);
                if ui.button(t("Close Session")).clicked() {
                    close = Some(id);
                    ui.close_menu();
                }
                if tabs.len() > 1 && ui.button(t("Close Other Sessions")).clicked() {
                    close_others = Some(id);
                    ui.close_menu();
                }
            });
        }
        if let Some(id) = close {
            self.close_session(id);
        }
        if let Some(keep) = close_others {
            let others: Vec<u32> = self.open.iter().copied().filter(|x| *x != keep).collect();
            for o in others {
                self.close_session(o);
            }
            self.active = Some(keep);
            self.selected = Some(keep);
        }
    }

    fn session_area(&mut self, ui: &mut egui::Ui) {
        // Session tabs, like a browser's tab bar. Every open system gets a
        // tab with a close button, even when only one is open.
        if !self.open.is_empty() {
            self.session_tabs(ui);
            ui.add_space(10.0);
        }

        let Some(id) = self.active else {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(50.0);
                ui.vertical_centered(|ui| {
                    theme::card_frame()
                        .inner_margin(egui::Margin::same(36.0))
                        .show(ui, |ui| {
                            ui.set_max_width(520.0);
                            ui.vertical_centered(|ui| {
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(56.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, egui::Rounding::same(14.0), SELECT());
                                for k in 0..3 {
                                    let y = r.top() + 13.0 + k as f32 * 11.0;
                                    let bar = Rect::from_min_size(egui::pos2(r.left() + 12.0, y), Vec2::new(32.0, 7.0));
                                    ui.painter().rect_filled(bar, egui::Rounding::same(2.0), Color32::from_white_alpha(235));
                                    ui.painter().circle_filled(egui::pos2(bar.right() - 5.0, bar.center().y), 1.8, SELECT());
                                }
                                ui.add_space(14.0);
                                ui.label(RichText::new(APP_NAME).size(28.0).strong().color(TEXT()));
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(t("Monitor and control your servers over IPMI 2.0 / 1.5 LAN"))
                                        .size(14.0)
                                        .color(DIM()),
                                );
                                ui.add_space(22.0);
                                ui.horizontal(|ui| {
                                    let w = 330.0;
                                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                                    if ui
                                        .add(
                                            egui::Button::new(RichText::new(t("+  Add a system")).color(Color32::WHITE).strong())
                                                .fill(SELECT())
                                                .min_size(Vec2::new(150.0, 34.0)),
                                        )
                                        .clicked()
                                    {
                                        self.new_system_open = true;
                                        self.ns_name.clear();
                                        self.ns_ip.clear();
                                        self.ns_desc.clear();
                                    }
                                    if ui
                                        .add(egui::Button::new(t("Discover devices")).min_size(Vec2::new(150.0, 34.0)))
                                        .clicked()
                                    {
                                        self.open_discovery();
                                    }
                                });
                                ui.add_space(18.0);
                                ui.label(
                                    RichText::new(if self.systems.is_empty() {
                                        "Add one by its address, or let Discover find the BMCs on your network."
                                    } else {
                                        "Or double-click a system in the sidebar to open it."
                                    })
                                        .color(DIM())
                                        .size(12.5),
                                );
                            });
                        });
                });
            });
            return;
        };
        let Some(idx) = self.systems.iter().position(|s| s.id == id) else {
            return;
        };
        let page = self.sessions.get(&id).map(|s| s.page).unwrap_or(Page::Login);
        let logged = self.sessions.get(&id).map(|s| s.logged_in).unwrap_or(false);
        let busy = self
            .sessions
            .get(&id)
            .map(|s| s.connect_rx.is_some() || s.live_job.is_some())
            .unwrap_or(false);
        let mut new_page = page;

        // Until the board is signed in there is nothing to page through: the
        // Login page shows only the Connect card.
        if !logged {
            if page != Page::Login {
                if let Some(sess) = self.sessions.get_mut(&id) {
                    sess.page = Page::Login;
                }
            }
            let sys = &mut self.systems[idx];
            let sess = self.sessions.entry(id).or_insert_with(|| Session::new(Page::Login, false));
            pages::login(ui, sys, sess);
            return;
        }

        // Pages: a segmented control, centred, as in a Mac settings window.
        let items: Vec<(&str, bool)> = Page::all()
            .iter()
            .map(|p| (p.name(), logged || matches!(p, Page::Login)))
            .collect();
        let current = Page::all().iter().position(|p| *p == page).unwrap_or(0);
        if let Some(i) = theme::segmented(ui, &items, current) {
            new_page = Page::all()[i];
        }
        ui.add_space(12.0);
        if new_page != page {
            if let Some(sess) = self.sessions.get_mut(&id) {
                sess.page = new_page;
            }
        }
        egui::Frame::none()
            .show(ui, |ui| {
                ui.set_min_height(ui.available_height());
                ui.set_width(ui.available_width());
                let sys = &mut self.systems[idx];
                let sess = self.sessions.entry(id).or_insert_with(|| Session::new(Page::Login, false));
                // On every page while firmware is written: what is locked and why.
                if sess.web.locked.is_some() {
                    egui::Frame::none()
                        .fill(theme::AMBER().gamma_multiply(0.16))
                        .rounding(8.0)
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new(t("⚠  BMC firmware is being written. Power, resets and settings are locked until it has finished. Do not power off the server or unplug it."))
                                    .color(theme::AMBER()),
                            );
                        });
                    ui.add_space(8.0);
                }
                match sess.page {
                    Page::Login => pages::login(ui, sys, sess),
                    Page::System => webpages::system(ui, sys, sess),
                    Page::Maintenance => webpages::maintenance(ui, sys, sess),
                    Page::EventLog => pages::event_log(ui, sys, sess),
                    Page::Sensors => pages::sensors(ui, sys, sess),
                    Page::IpmiDevice => pages::ipmi_device(ui, sys, sess),
                    Page::BmcSetting => webconfig::bmc_setting(ui, sys, sess),
                    Page::Users => pages2::users(ui, sys, sess),
                    Page::TextConsole => pages2::text_console(ui, sys, sess),
                    Page::KvmConsole => pages2::kvm(ui, sys, sess),
                    // Virtual Media is a long form: it scrolls as one page.
                    Page::VirtualMedia => {
                        egui::ScrollArea::vertical()
                            .id_salt("vm-page")
                            .auto_shrink([false, false])
                            .show(ui, |ui| pages2::virtual_media(ui, sys, sess));
                    }
                }
            });
        // power confirmation
        let mut prompt_done: Option<(String, bool)> = None;
        if let Some(sess) = self.sessions.get_mut(&id) {
            if let Some(p) = sess.pending_power.clone() {
                egui::Window::new(t("Request Confirmation"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ui.ctx().screen_rect().center())
                    .show(ui.ctx(), |ui| {
                        ui.label(&p.confirm);
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(t("OK")).clicked() {
                                prompt_done = Some((p.verb.clone(), true));
                            }
                            if ui.button(t("Cancel")).clicked() {
                                prompt_done = Some((String::new(), false));
                            }
                        });
                    });
                if prompt_done.is_none() {
                    ui.ctx().request_repaint();
                }
            }
        }
        if let Some((verb, ok)) = prompt_done {
            if ok {
                self.apply_power(id, &verb);
            }
            if let Some(sess) = self.sessions.get_mut(&id) {
                sess.pending_power = None;
            }
        }
        // new user dialog
        let mut close_user = false;
        let mut save_user = false;
        if let Some(sess) = self.sessions.get_mut(&id) {
            if sess.new_user_open {
                egui::Window::new(t("User Account"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ui.ctx().screen_rect().center())
                    .show(ui.ctx(), |ui| {
                        ui.add_sized(
                            [150.0, 18.0],
                            egui::Label::new(RichText::new(t("User Name")).color(DIM())),
                        );
                        ui.add(egui::TextEdit::singleline(&mut sess.new_user_name).desired_width(200.0));
                        ui.add_sized(
                            [150.0, 18.0],
                            egui::Label::new(RichText::new(t("New Password")).color(DIM())),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut sess.new_user_password)
                                .password(true)
                                .desired_width(200.0),
                        );
                        ui.add_sized(
                            [150.0, 18.0],
                            egui::Label::new(RichText::new(t("Password Confirm")).color(DIM())),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut sess.new_user_confirm)
                                .password(true)
                                .desired_width(200.0),
                        );
                        ui.add_sized(
                            [150.0, 18.0],
                            egui::Label::new(RichText::new(t("New Privilege")).color(DIM())),
                        );
                        egui::ComboBox::from_id_salt("newpriv")
                            .width(150.0)
                            .selected_text(model::PRIVILEGES[sess.new_user_priv])
                            .show_ui(ui, |ui| {
                                crate::theme::menu_style(ui);
                                for (i, p) in model::PRIVILEGES.iter().enumerate() {
                                    ui.selectable_value(&mut sess.new_user_priv, i, *p);
                                }
                            });
                        ui.checkbox(&mut sess.new_user_sol, t("SOL Enable/Disable"));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(t("OK")).clicked() {
                                save_user = true;
                            }
                            if ui.button(t("Cancel")).clicked() {
                                close_user = true;
                            }
                        });
                    });
            }
        }
        if save_user {
            let mut err = None;
            if let Some(sess) = self.sessions.get(&id) {
                if sess.new_user_name.trim().is_empty() {
                    err = Some("The user name cannot be empty");
                } else if sess.new_user_password != sess.new_user_confirm {
                    err = Some("Two passwords mismatch!");
                }
            }
            if let Some(msg) = err {
                if let Some(sess) = self.sessions.get_mut(&id) {
                    sess.status = msg.to_string();
                }
            } else if let Some(sess) = self.sessions.get_mut(&id) {
                let name = sess.new_user_name.trim().to_string();
                let priv_text = model::PRIVILEGES[sess.new_user_priv].to_string();
                let sol = sess.new_user_sol;
                let sys = &mut self.systems[idx];
                if !sys.demo && sess.client.is_some() {
                    // A real board: write the user, then re-read the list.
                    let id = sys.bmc.users.iter().find(|u| u.name == name).map(|u| u.id);
                    let password = sess.new_user_password.clone();
                    match crate::live::save_user(sys, sess, id, &name, &password, &priv_text, sol) {
                        Ok(msg) => {
                            sess.new_user_open = false;
                            sess.new_user_password.clear();
                            sess.new_user_confirm.clear();
                            sess.status = msg;
                        }
                        Err(e) => sess.status = tr!("Could not save the user: {e}", e = e),
                    }
                } else if let Some(existing) = sys.bmc.users.iter_mut().find(|u| u.name == name) {
                    existing.privilege = priv_text;
                    existing.sol = sol;
                } else {
                    let next = sys.bmc.users.iter().map(|u| u.id).max().unwrap_or(0) + 1;
                    sys.bmc.users.push(model::UserAccount {
                        id: next,
                        name,
                        privilege: priv_text,
                        net: true,
                        sol,
                        enabled: true,
                    });
                    sess.new_user_open = false;
                    sess.status = t("User account updated").into();
                }
                if sys.demo || sess.client.is_none() {
                    sess.new_user_open = false;
                    sess.status = t("User account updated").into();
                }
            }
        }
        if close_user {
            if let Some(sess) = self.sessions.get_mut(&id) {
                sess.new_user_open = false;
            }
        }
    }

    fn group_view(&mut self, ui: &mut egui::Ui) {
        egui::TopBottomPanel::bottom("gmfooter")
            .exact_height(26.0)
            .frame(
                egui::Frame::none()
                    .fill(BG())
                    .inner_margin(egui::Margin::symmetric(4.0_f32, 3.0_f32)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(t("Refresh every"));
                    egui::ComboBox::from_id_salt("gmrefresh")
                        .width(60.0)
                        .selected_text(format!("{}", self.gm_refresh))
                        .show_ui(ui, |ui| {
                            crate::theme::menu_style(ui);
                            for v in [10_u64, 20, 30, 45, 60, 90, 120] {
                                ui.selectable_value(&mut self.gm_refresh, v, format!("{}", v));
                            }
                        });
                    ui.label(t("seconds"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(tr!(
                                "last updated: {time} ({count})",
                                time = self.gm_updated,
                                count = self.gm_selected.len()
                            ))
                            .color(DIM())
                            .size(11.0),
                        );
                    });
                });
            });
        {
            let labels = [
                t("Fan"),
                t("Temperature"),
                t("Voltage"),
                t("Sensors"),
                t("Event Log"),
                "ACPI",
                t("Power"),
                t("LAN Config"),
                "FRU",
                t("Text Console"),
                t("General Info"),
            ];
            let items: Vec<(&str, bool)> = labels.iter().map(|l| (*l, true)).collect();
            if let Some(i) = theme::segmented(ui, &items, self.gm_tab) {
                self.gm_tab = i;
            }
        }
        ui.add_space(8.0);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(t("Query")).clicked() {
                for idx in 0..self.systems.len() {
                    let id = self.systems[idx].id;
                    if !self.gm_selected.contains(&id) {
                        continue;
                    }
                    let live_sess = self
                        .sessions
                        .get_mut(&id)
                        .filter(|s| s.client.is_some() && !self.systems[idx].demo);
                    match live_sess {
                        // A real board with an open session: power state and
                        // sensor readings straight from it.
                        Some(sess) => {
                            let sys = &mut self.systems[idx];
                            // The power state comes back with the reading.
                            // Sensors are read in the background.
                            let what = if sys.bmc.sensors.is_empty() { "sensors" } else { "readings" };
                            crate::live::start_job(sys, sess, what);
                        }
                        None if self.systems[idx].demo => model::jitter_now(&mut self.systems[idx].bmc),
                        // A real board nobody is logged in to has nothing to show.
                        None => {}
                    }
                }
                self.gm_updated = chrono::Local::now().format("%Y/%m/%d %H:%M:%S").to_string();
                self.gm_status = tr!("Query done ({count} systems)", count = self.gm_selected.len());
            }
            if ui.button(t("Clear")).clicked() {
                self.gm_status = "Table cleared".into();
            }
            if ui.button(t("Save")).clicked() {
                self.gm_status = "Group table saved".into();
            }
            ui.label(RichText::new(&self.gm_status).color(DIM()).size(11.5));
        });
        ui.add_space(4.0);
        let body_h = ui.available_height().max(120.0);
        let total_w = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.allocate_ui(Vec2::new(190.0, body_h), |ui| {
                egui::Frame::none()
                    .fill(WHITE())
                    .stroke(Stroke::new(1.0_f32, BORDER()))
                    .inner_margin(egui::Margin::same(4.0_f32))
                    .show(ui, |ui| {
                        ui.set_width(182.0);
                        ui.set_min_height(body_h - 2.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(t("Hosts")).size(11.5).strong());
                            let ids: Vec<(u32, String)> = self
                                .systems
                                .iter()
                                .map(|s| (s.id, s.name.clone()))
                                .collect();
                            for (id, name) in ids {
                                let mut on = self.gm_selected.contains(&id);
                                if ui
                                    .checkbox(&mut on, RichText::new(name).size(11.5))
                                    .changed()
                                {
                                    if on {
                                        self.gm_selected.push(id);
                                    } else {
                                        self.gm_selected.retain(|x| *x != id);
                                    }
                                }
                            }
                        });
                    });
            });
            ui.add_space(6.0);
            ui.allocate_ui(Vec2::new((total_w - 200.0).max(200.0), body_h), |ui| {
                egui::Frame::none()
                    .fill(WHITE())
                    .stroke(Stroke::new(1.0_f32, BORDER()))
                    .inner_margin(egui::Margin::same(4.0_f32))
                    .show(ui, |ui| {
                        ui.set_min_height(body_h - 2.0);
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.gm_table(ui);
                            });
                    });
            });
        });
    }

    fn gm_table(&mut self, ui: &mut egui::Ui) {
        let tab = self.gm_tab;
        let mut rows: Vec<[String; 6]> = Vec::new();
        let selected: Vec<u32> = self.gm_selected.clone();
        for sys in self.systems.iter() {
            if !selected.contains(&sys.id) {
                continue;
            }
            match tab {
                0 | 1 | 2 => {
                    let kind = match tab {
                        0 => model::Kind::Fan,
                        1 => model::Kind::Temp,
                        _ => model::Kind::Voltage,
                    };
                    for s in sys.bmc.sensors.iter().filter(|s| s.kind == kind) {
                        rows.push([
                            sys.name.clone(),
                            sys.ip.clone(),
                            s.name.clone(),
                            s.display(),
                            kind.unit().to_string(),
                            s.marks().0,
                        ]);
                    }
                }
                3 => {
                    rows.push([
                        sys.name.clone(),
                        sys.ip.clone(),
                        t("Chassis Power").into(),
                        if sys.bmc.powered { "ON" } else { "OFF" }.into(),
                        String::new(),
                        sys.bmc.acpi.clone(),
                    ]);
                    rows.push([
                        sys.name.clone(),
                        sys.ip.clone(),
                        "PSU 1".into(),
                        if sys.bmc.powered { "on" } else { "off" }.into(),
                        String::new(),
                        t("Power Supply").into(),
                    ]);
                }
                4 => {
                    for e in sys.bmc.sel.iter().take(20) {
                        rows.push([
                            sys.name.clone(),
                            sys.ip.clone(),
                            e.time.clone(),
                            e.sensor_type.clone(),
                            e.severity.text().to_string(),
                            e.desc.clone(),
                        ]);
                    }
                }
                5 => {
                    rows.push([
                        sys.name.clone(),
                        sys.ip.clone(),
                        t("ACPI Power State").into(),
                        sys.bmc.acpi.clone(),
                        String::new(),
                        String::new(),
                    ]);
                }
                6 => {
                    rows.push([
                        sys.name.clone(),
                        sys.ip.clone(),
                        t("Power State").into(),
                        if sys.bmc.powered { "ON" } else { "OFF" }.into(),
                        String::new(),
                        String::new(),
                    ]);
                }
                7 => {
                    for (k, v) in [
                        (t("IP Address"), sys.bmc.lan.ip.clone()),
                        (t("Subnet Mask"), sys.bmc.lan.mask.clone()),
                        (t("Gateway IP"), sys.bmc.lan.gateway.clone()),
                        ("LAN MAC", sys.bmc.lan.mac.clone()),
                        (t("RMCP Port"), sys.bmc.lan.rmcp_port.clone()),
                        (t("Hostname"), sys.bmc.lan.hostname.clone()),
                    ] {
                        rows.push([
                            sys.name.clone(),
                            sys.ip.clone(),
                            k.to_string(),
                            v,
                            String::new(),
                            String::new(),
                        ]);
                    }
                }
                8 => {
                    for g in &sys.bmc.fru {
                        for (k, v) in &g.rows {
                            rows.push([
                                sys.name.clone(),
                                sys.ip.clone(),
                                format!("{} / {}", g.title, k),
                                v.clone(),
                                String::new(),
                                String::new(),
                            ]);
                        }
                    }
                }
                10 => {
                    for (k, v) in [
                        (t("Board Model"), sys.bmc.board_model.clone()),
                        (t("Firmware Revision"), sys.bmc.fw_rev.clone()),
                        (t("IPMI Revision"), sys.bmc.ipmi_rev.clone()),
                        (t("BIOS Version"), sys.bmc.bios.clone()),
                        (t("BMC Mode"), sys.bmc.bmc_mode.clone()),
                    ] {
                        rows.push([
                            sys.name.clone(),
                            sys.ip.clone(),
                            k.to_string(),
                            v,
                            String::new(),
                            String::new(),
                        ]);
                    }
                }
                _ => {}
            }
        }
        if tab == 6 {
            ui.horizontal(|ui| {
                for label in ["Power ON", "Power Off", "Reset", "Power Cycle"] {
                    if ui.button(power_label(label)).clicked() {
                        let verb = match label {
                            "Power ON" => "power-up",
                            "Power Off" => "power-down",
                            "Reset" => "reset",
                            _ => "power-cycle",
                        };
                        // Never switch servers off on a single click.
                        self.gm_power_confirm = Some((label, verb));
                    }
                }
            });
            if let Some((label, verb)) = self.gm_power_confirm {
                let names: Vec<String> = self
                    .systems
                    .iter()
                    .filter(|s| self.gm_selected.contains(&s.id))
                    .map(|s| format!("{} ({})", s.name, s.ip))
                    .collect();
                let mut answer: Option<bool> = None;
                egui::Window::new(t("Confirm"))
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ui.ctx().screen_rect().center())
                    .show(ui.ctx(), |ui| {
                        ui.label(tr!(
                            "Are you sure you want to send \"{label}\" to these {count} system(s)?",
                            label = power_label(label),
                            count = names.len()
                        ));
                        for n in &names {
                            ui.label(RichText::new(n).strong());
                        }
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
                match answer {
                    Some(true) => {
                        self.gm_power_confirm = None;
                        let ids = self.gm_selected.clone();
                        for id in ids {
                            self.apply_power(id, verb);
                        }
                        self.gm_status = tr!("{action} sent to {count} systems", action = label, count = names.len());
                    }
                    Some(false) => self.gm_power_confirm = None,
                    None => {}
                }
            }
        }
        if tab == 9 {
            ui.label(
                RichText::new(
                    "Text Console opens per system: pick a system on the left, open its session and use the Text Console page.",
                )
                .color(DIM()),
            );
            return;
        }
        let headers = if tab == 4 {
            [t("System Name"), "IP", t("Date/Time"), t("Sensor Type"), t("Severity"), t("Description")]
        } else {
            [t("System Name"), "IP", t("Item"), t("Reading"), t("Unit"), t("Low Limit")]
        };
        egui::Grid::new(format!("gmtable{}", tab))
            .striped(true)
            .num_columns(6)
            .spacing([18.0, 2.0])
            .min_col_width(70.0)
            .show(ui, |ui| {
                for h in headers {
                    ui.label(RichText::new(h).size(11.5).strong());
                }
                ui.end_row();
                for r in &rows {
                    for (i, c) in r.iter().enumerate() {
                        let mut t = RichText::new(c).size(11.5);
                        if tab == 4 && i == 4 {
                            t = t.color(if c == "Critical" {
                                RED()
                            } else if c == "Warning" {
                                Color32::from_rgb(0x20, 0x30, 0xA0)
                            } else {
                                TEXT()
                            });
                        }
                        ui.label(t);
                    }
                    ui.end_row();
                }
            });
    }

    fn trap_window(&mut self, ctx: &egui::Context) {
        if !self.trap_open {
            return;
        }
        let mut open = true;
        egui::Window::new(t("Trap Receiver"))
            .open(&mut open)
            .default_size([720.0, 360.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(t("UDP port"));
                    ui.add_enabled(
                        self.trap_rx.is_none(),
                        egui::TextEdit::singleline(&mut self.trap_port).desired_width(60.0),
                    );
                    if self.trap_rx.is_none() {
                        if ui.button(t("Start")).clicked() {
                            let port = self.trap_port.trim().parse().unwrap_or(crate::traps::DEFAULT_PORT);
                            match crate::traps::Receiver::start(port) {
                                Ok(r) => {
                                    self.status = tr!("Trap Receiver listening on UDP {port}", port = port);
                                    self.trap_rx = Some(r);
                                }
                                Err(e) => self.status = e,
                            }
                        }
                    } else {
                        if ui.button(t("Stop")).clicked() {
                            self.trap_rx = None;
                            self.status = t("Trap Receiver stopped").into();
                        }
                        if ui.button(t("Clear")).clicked() {
                            if let Some(Ok(mut v)) = self.trap_rx.as_ref().map(|r| r.list.lock()) {
                                v.clear();
                            }
                        }
                        ui.label(
                            RichText::new(tr!("listening on UDP {port}", port = self.trap_rx.as_ref().map(|r| r.port).unwrap_or(0)))
                                .color(GREEN()),
                        );
                    }
                });
                ui.label(
                    RichText::new(
                        "Set this computer's address as an alert destination on the BMC (Configuration → Alerts) to receive its platform event traps here.",
                    )
                    .color(DIM())
                    .size(11.0),
                );
                ui.separator();
                let rows: Vec<crate::traps::Received> = self
                    .trap_rx
                    .as_ref()
                    .and_then(|r| r.list.lock().ok().map(|v| v.clone()))
                    .unwrap_or_default();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Grid::new("traps_rx").striped(true).num_columns(4).spacing([14.0, 4.0]).show(ui, |ui| {
                        for h in [t("Time"), t("From"), t("Severity"), t("Event")] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for r in &rows {
                            ui.label(&r.time);
                            ui.label(&r.from);
                            ui.label(&r.severity);
                            ui.label(&r.text);
                            ui.end_row();
                        }
                    });
                });
                if self.trap_rx.is_some() {
                    ctx.request_repaint_after(std::time::Duration::from_millis(500));
                }
            });
        if !open {
            self.trap_open = false;
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        self.trap_window(ctx);
        if let Some(id) = self.delete_confirm {
            match self.system(id).map(|s| (s.name.clone(), s.ip.clone(), s.demo)) {
                None => self.delete_confirm = None,
                Some((name, ip, demo)) => {
                    let mut answer: Option<bool> = None;
                    egui::Window::new(t("Delete System"))
                        .collapsible(false)
                        .resizable(false)
                        .default_width(340.0)
                        .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
                        .show(ctx, |ui| {
                            ui.set_max_width(340.0);
                            ui.label(
                                RichText::new(tr!("Delete “{name}” from the list?", name = name))
                                    .family(theme::semibold())
                                    .size(13.5),
                            );
                            ui.add_space(4.0);
                            let what = if demo {
                                "This sample system will not come back when the app starts again.".to_string()
                            } else if name.contains(&ip) {
                                "Its open session is closed and its saved password is forgotten. Nothing changes on the server itself.".to_string()
                            } else {
                                tr!("{ip}: its open session is closed and its saved password is forgotten. Nothing changes on the server itself.", ip = ip)
                            };
                            ui.label(RichText::new(what).color(DIM()));
                            ui.add_space(12.0);
                            let row = Vec2::new(ui.available_width(), 26.0);
                            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let del = ui.add(
                                    egui::Button::new(RichText::new(t("Delete")).color(Color32::WHITE))
                                        .fill(theme::RED())
                                        .stroke(Stroke::NONE),
                                );
                                if del.clicked() {
                                    answer = Some(true);
                                }
                                if ui.button(t("Cancel")).clicked() {
                                    answer = Some(false);
                                }
                            });
                        });
                    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                    match answer {
                        Some(true) => {
                            self.delete_confirm = None;
                            self.delete_system(id);
                        }
                        Some(false) => self.delete_confirm = None,
                        None => {}
                    }
                }
            }
        }
        if self.new_system_open {
            let mut open = true;
            let mut ok = false;
            let mut cancel = false;
            egui::Window::new(t("Add a new system..."))
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, |ui| {
                    theme::field(ui, t("System Name"), &mut self.ns_name, 240.0);
                    theme::field(ui, t("IP Address"), &mut self.ns_ip, 240.0);
                    theme::field(ui, t("Description"), &mut self.ns_desc, 240.0);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(t("OK")).clicked() {
                            ok = true;
                        }
                        if ui.button(t("Cancel")).clicked() {
                            cancel = true;
                        }
                    });
                });
            if ok {
                let name = self.ns_name.trim().to_string();
                let ip = self.ns_ip.trim().to_string();
                if name.is_empty() || ip.is_empty() {
                    self.status = t("System name and IP address are required").into();
                } else if self.systems.iter().any(|s| s.name == name) {
                    self.status = t("Duplicated System name!").into();
                } else {
                    let id = self.systems.iter().map(|s| s.id).max().unwrap_or(0) + 1;
                    let sys = model::live_system(id, &name, &ip, &self.ns_desc, "");
                    self.systems.push(sys);
                    if !self.groups.is_empty() && !self.groups[0].members.contains(&id) {
                        self.groups[0].members.push(id);
                    }
                    self.status = t("System added").into();
                    self.new_system_open = false;
                    self.save_systems();
                }
            }
            if cancel || !open {
                self.new_system_open = false;
            }
        }
        if self.new_group_open {
            let mut open = true;
            let mut ok = false;
            egui::Window::new(if self.ng_edit.is_some() { "Edit group" } else { "Add a new group" })
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, |ui| {
                    theme::field(ui, t("Group Name"), &mut self.ng_name, 220.0);
                    theme::field(ui, t("Description"), &mut self.ng_desc, 220.0);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(t("OK")).clicked() {
                            ok = true;
                        }
                        if ui.button(t("Cancel")).clicked() {
                            self.new_group_open = false;
                        }
                    });
                });
            if ok {
                let name = self.ng_name.trim().to_string();
                let editing = self.ng_edit.filter(|g| *g > 0 && *g < self.groups.len());
                if name.is_empty() {
                    self.status = t("Enter a group name").into();
                } else if self.groups.iter().enumerate().any(|(i, g)| g.name == name && Some(i) != editing) {
                    self.status = t("Duplicated Group name!").into();
                } else if let Some(g) = editing {
                    self.groups[g].name = name;
                    self.groups[g].description = self.ng_desc.trim().to_string();
                    self.status = t("Group saved").into();
                    self.new_group_open = false;
                    self.ng_edit = None;
                } else {
                    self.groups.push(Group {
                        name,
                        description: self.ng_desc.trim().to_string(),
                        members: Vec::new(),
                    });
                    self.status = t("Group added").into();
                    self.new_group_open = false;
                }
            }
            if !open {
                self.new_group_open = false;
            }
        }
        if let Some(g) = self.group_delete_confirm {
            match self.groups.get(g).filter(|_| g > 0).map(|x| (x.name.clone(), x.members.len())) {
                None => self.group_delete_confirm = None,
                Some((name, count)) => {
                    let mut answer: Option<bool> = None;
                    egui::Window::new(t("Delete Group"))
                        .collapsible(false)
                        .resizable(false)
                        .default_width(340.0)
                        .pivot(egui::Align2::CENTER_CENTER)
                        .default_pos(ctx.screen_rect().center())
                        .show(ctx, |ui| {
                            ui.set_max_width(340.0);
                            ui.label(RichText::new(tr!("Delete the group “{name}”?", name = name)).family(theme::semibold()).size(13.5));
                            ui.add_space(4.0);
                            let what = match count {
                                0 => "It has no systems.".to_string(),
                                1 => "Its system stays in BMC Studio; only the group goes.".to_string(),
                                n => tr!("Its {n} systems stay in BMC Studio; only the group goes.", n = n),
                            };
                            ui.label(RichText::new(what).color(DIM()));
                            ui.add_space(12.0);
                            let row = Vec2::new(ui.available_width(), 26.0);
                            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let del = ui.add(egui::Button::new(RichText::new(t("Delete")).color(Color32::WHITE)).fill(theme::RED()).stroke(Stroke::NONE));
                                if del.clicked() {
                                    answer = Some(true);
                                }
                                if ui.button(t("Cancel")).clicked() {
                                    answer = Some(false);
                                }
                            });
                        });
                    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                    match answer {
                        Some(true) => {
                            self.groups.remove(g);
                            self.selected_group = Some(0);
                            self.group_delete_confirm = None;
                            self.status = tr!("Group {name} deleted", name = name);
                        }
                        Some(false) => self.group_delete_confirm = None,
                        None => {}
                    }
                }
            }
        }
        self.update_window(ctx);
        if self.timeout_open {
            let mut open = true;
            let mut close = false;
            egui::Window::new(t("Connection Timeout"))
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, |ui| {
                    use crate::webpages::{primary, secondary};
                    ui.set_width(360.0);
                    ui.label(
                        RichText::new(t("How long BMC Studio waits for a board to answer, and how often it asks again."))
                            .color(DIM()),
                    );
                    ui.add_space(14.0);
                    egui::Grid::new("timeout-grid").num_columns(2).striped(false).spacing([12.0, 12.0]).show(ui, |ui| {
                        let spin = |ui: &mut egui::Ui, v: &mut u32, range: std::ops::RangeInclusive<u32>, unit: &str| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 28.0;
                                if ui.add_enabled(*v > *range.start(), egui::Button::new("−").min_size(Vec2::splat(28.0))).clicked() {
                                    *v -= 1;
                                }
                                ui.add_sized(
                                    [56.0, 28.0],
                                    egui::DragValue::new(v).range(range.clone()).speed(0.1),
                                );
                                if ui.add_enabled(*v < *range.end(), egui::Button::new("+").min_size(Vec2::splat(28.0))).clicked() {
                                    *v += 1;
                                }
                                ui.label(RichText::new(unit).color(DIM()));
                            });
                        };
                        // As wide as the longer label in this language.
                        let label_w = [t("Wait for an answer"), t("Ask again")]
                            .iter()
                            .map(|s| ui.painter().layout_no_wrap(s.to_string(), egui::TextStyle::Body.resolve(ui.style()), TEXT()).size().x)
                            .fold(130.0_f32, f32::max);
                        let name = |ui: &mut egui::Ui, t: &str| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(label_w, 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_size(Vec2::new(label_w, 28.0));
                                    ui.label(t);
                                },
                            );
                        };
                        name(ui, t("Wait for an answer"));
                        spin(ui, &mut self.timeout_secs, crate::mechanics::TIMEOUT_RANGE, t("seconds"));
                        ui.end_row();
                        name(ui, t("Ask again"));
                        let unit = if self.retries == 1 { t("time") } else { t("times") };
                        spin(ui, &mut self.retries, crate::mechanics::RETRY_RANGE, unit);
                        ui.end_row();
                    });
                    ui.add_space(8.0);
                    let worst = self.timeout_secs * (self.retries + 1);
                    ui.label(
                        RichText::new(tr!("A board that stays silent is given up on after about {worst} s.", worst = worst))
                            .size(11.5)
                            .color(DIM()),
                    );
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        let default = (crate::mechanics::SHIPPED_TIMEOUT_S, crate::mechanics::DEFAULT_RETRY);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary(ui, t("Save"), true) {
                                crate::mechanics::set_timeout(self.timeout_secs, self.retries);
                                if self.shot_path.is_none() {
                                    crate::store::save_cache("timeout", &format!("{} {}", self.timeout_secs, self.retries));
                                }
                                self.status = tr!(
                                    "Timeout set to {secs} s, {retries} retries (used from the next connection)",
                                    secs = self.timeout_secs,
                                    retries = self.retries
                                );
                                close = true;
                            }
                            if secondary(ui, t("Cancel"), true) {
                                close = true;
                            }
                            // In the room left of the buttons, wrapping if a
                            // language makes it long.
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                                if ui
                                    .add_enabled(
                                        (self.timeout_secs, self.retries) != default,
                                        egui::Button::new(t("Restore defaults")).frame(false).wrap(),
                                    )
                                    .clicked()
                                {
                                    (self.timeout_secs, self.retries) = default;
                                }
                            });
                        });
                    });
                });
            if !open || close {
                self.timeout_open = false;
            }
        }
        if self.security_open {
            let mut open = true;
            egui::Window::new(t("IPMI Security"))
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
            // Opens in the middle; drag the title bar to move it.
            .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(RichText::new(t("IPMI Protocol for")).strong());
                    ui.checkbox(&mut self.auto_detect, t("Auto Detection"));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t("For Advanced User. Select Following Protocols based on HW and FW"))
                            .size(11.0)
                            .color(DIM()),
                    );
                    ui.add_enabled_ui(!self.auto_detect, |ui| {
                        ui.radio_value(&mut self.protocol_idx, 0, t("HW : BMCB,  FW : IPMI 1.5"));
                        ui.radio_value(&mut self.protocol_idx, 1, t("HW : BMC2,  FW : IPMI 2.0 non-RMCP+"));
                        ui.radio_value(&mut self.protocol_idx, 2, t("HW : BMC2,  FW : IPMI 2.0 Standard RMCP+"));
                        ui.checkbox(&mut self.encrypt, t("Encryption"));
                    });
                    ui.add_space(6.0);
                    if ui.button(t("OK")).clicked() {
                        self.security_open = false;
                        self.status = t("IPMI security settings updated").into();
                    }
                });
            if !open {
                self.security_open = false;
            }
        }
        if self.about_open {
            let mut open = true;
            egui::Window::new(t("About BMC Studio"))
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, about_contents);
            if !open {
                self.about_open = false;
            }
        }
        if self.help_open {
            let mut open = true;
            egui::Window::new(t("BMC Studio Help"))
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, help_contents);
            if !open {
                self.help_open = false;
            }
        }
        if self.discover_open {
            let mut open = true;
            let mut add: Option<discover::Found> = None;
            egui::Window::new(t("Discover IPMI Devices"))
                .collapsible(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.screen_rect().center())
                .open(&mut open)
                .show(ctx, |ui| add = self.discovery_contents(ui));
            if !open {
                self.disc_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.discover_open = false;
            }
            if let Some(f) = add {
                // The usual Add-a-system window, filled in from the scan.
                self.new_system_open = true;
                self.ns_name = f.ip.clone();
                self.ns_ip = f.ip.clone();
                self.ns_desc = [f.vendor.as_str(), f.version.as_str()]
                    .iter()
                    .filter(|t| !t.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" · ");
            }
        }
    }

    /// Opens Configure → Timeout on the values in use (Cancel keeps them).
    fn open_timeout(&mut self) {
        self.timeout_secs = crate::mechanics::timeout_secs();
        self.retries = crate::mechanics::retries();
        self.timeout_open = true;
    }

    fn open_discovery(&mut self) {
        self.discover_open = true;
        if self.disc_from.is_empty() {
            // The range scanned last time, else this computer's network.
            let saved = crate::store::load_cache("discover-range")
                .and_then(|t| t.split_once(' ').map(|(a, b)| (a.to_string(), b.trim().to_string())));
            if let Some((a, b)) = saved.or_else(discover::local_range) {
                self.disc_from = a;
                self.disc_to = b;
            }
        }
    }

    fn start_discovery(&mut self) {
        self.disc_error.clear();
        let (Some(a), Some(b)) = (discover::parse_ip(&self.disc_from), discover::parse_ip(&self.disc_to)) else {
            self.disc_error = "Write both addresses like 192.168.1.1.".into();
            return;
        };
        let count = u32::from_be_bytes(a).abs_diff(u32::from_be_bytes(b)) + 1;
        if count > 4096 {
            self.disc_error = tr!("That is {count} addresses; scan at most 4096 (a /20) at a time.", count = count);
            return;
        }
        if self.shot_path.is_none() {
            crate::store::save_cache("discover-range", &format!("{} {}", self.disc_from.trim(), self.disc_to.trim()));
        }
        let (tx, rx) = channel();
        self.disc_stop = Default::default();
        discover::start(a, b, tx, self.disc_stop.clone());
        self.disc_rx = Some(rx);
        self.disc_results.clear();
        self.disc_running = true;
        self.disc_took = None;
        self.disc_started = Some(std::time::Instant::now());
        self.disc_stopped = None;
        self.disc_progress = (0, count as usize, String::new());
        self.status = t("Looking for IPMI devices…").into();
    }

    /// The Discover window's body. Returns a board to add, when asked.
    fn discovery_contents(&mut self, ui: &mut egui::Ui) -> Option<discover::Found> {
        use crate::webpages::{pill, primary, secondary};
        let mut add = None;
        ui.set_width(560.0);
        ui.label(
            RichText::new(t("Finds server management controllers (BMCs) that answer IPMI on UDP port 623."))
                .color(DIM()),
        );
        ui.add_space(10.0);

        // Range
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let edit = |ui: &mut egui::Ui, v: &mut String, hint: &str, on: bool| {
                ui.add_enabled(
                    on,
                    egui::TextEdit::singleline(v)
                        .hint_text(hint)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(150.0)
                        .margin(Vec2::new(8.0, 6.0)),
                )
            };
            let idle = !self.disc_running;
            ui.label(t("From"));
            edit(ui, &mut self.disc_from, "192.168.1.1", idle);
            ui.label(t("to"));
            edit(ui, &mut self.disc_to, "192.168.1.254", idle);
            if ui
                .add_enabled(idle, egui::Button::new(t("This network")).min_size(Vec2::new(0.0, 28.0)))
                .on_hover_text(t("Fill in the network this computer is on"))
                .clicked()
            {
                match discover::local_range() {
                    Some((a, b)) => {
                        self.disc_from = a;
                        self.disc_to = b;
                    }
                    None => self.disc_error = "Could not tell which network this computer is on.".into(),
                }
            }
        });
        ui.add_space(10.0);

        // Start / Stop and progress
        ui.horizontal(|ui| {
            if self.disc_running {
                if secondary(ui, t("Stop"), true) {
                    // Ends at once here; the scan thread stops on its own.
                    self.disc_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.disc_stopped = Some(self.disc_progress.0);
                    self.finish_discovery(self.disc_took_so_far(), None);
                }
            } else if primary(ui, if self.disc_took.is_some() { "Scan again" } else { "Start scan" }, true) {
                self.start_discovery();
            }
            ui.add_space(8.0);
            let (done, total, last) = &self.disc_progress;
            let found = self.disc_results.len();
            if self.disc_running {
                let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                let text = if *done >= *total && *total > 0 {
                    tr!("Waiting for the last answers…  ·  {found} found", found = found)
                } else {
                    tr!("{last}  ·  {done} of {total}  ·  {found} found", last = last, done = done, total = total, found = found)
                };
                ui.visuals_mut().extreme_bg_color = TRACK(); // the unfilled part
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(ui.available_width())
                        .desired_height(28.0)
                        .rounding(egui::Rounding::same(6.0))
                        .fill(SELECT())
                        .text(RichText::new(text).color(Color32::WHITE))
                        .animate(true),
                );
            } else if let Some(took) = self.disc_took {
                let word = if found == 1 { t("device") } else { t("devices") };
                let text = match self.disc_stopped {
                    Some(asked) => tr!("Stopped after {asked} of {total} addresses  ·  {found} {word} found", asked = asked, total = total, found = found, word = word),
                    None => tr!("{found} {word} found in {total} addresses  ·  {secs} s", found = found, word = word, total = total, secs = format!("{:.1}", took.as_secs_f32())),
                };
                ui.label(RichText::new(text).color(if found > 0 { GREEN() } else { DIM() }));
            }
        });
        if !self.disc_error.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(&self.disc_error).color(RED()));
        }
        ui.add_space(12.0);

        // Results
        theme::card_frame().inner_margin(egui::Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.disc_results.is_empty() {
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    let text = if self.disc_running {
                        "Listening for answers…"
                    } else if self.disc_took.is_some() {
                        "No BMC answered. Check the range, and that UDP port 623 is not blocked between here and the servers."
                    } else {
                        "Press Start scan to look for BMCs in this range."
                    };
                    ui.label(RichText::new(text).color(DIM()));
                });
                ui.add_space(14.0);
                return;
            }
            let known: Vec<String> = self.systems.iter().map(|s| s.ip.clone()).collect();
            egui::Grid::new("disc-results")
                .num_columns(5)
                .spacing([18.0, 10.0])
                .min_col_width(0.0)
                .show(ui, |ui| {
                    for h in ["Address", "Protocol", "MAC address", "Maker", ""] {
                        ui.label(RichText::new(h).size(11.5).color(DIM()));
                    }
                    ui.end_row();
                    let mut rows = self.disc_results.clone();
                    rows.sort_by_key(|f| discover::parse_ip(&f.ip).map(u32::from_be_bytes).unwrap_or(0));
                    for f in rows {
                        ui.label(RichText::new(&f.ip).monospace().strong());
                        pill(ui, &f.version, SELECT());
                        if f.mac.is_empty() {
                            ui.label(RichText::new("—").color(DIM())).on_hover_text(
                                "Only known for devices on this computer's own network, \
                                 not ones reached through a router or VPN.",
                            );
                        } else {
                            ui.label(RichText::new(&f.mac).monospace());
                        }
                        ui.label(if f.vendor.is_empty() { RichText::new("—").color(DIM()) } else { RichText::new(&f.vendor) });
                        if known.contains(&f.ip) {
                            ui.label(RichText::new(t("✔ Added")).color(GREEN()));
                        } else if ui.add(egui::Button::new(t("Add…")).min_size(Vec2::new(64.0, 26.0))).clicked() {
                            add = Some(f.clone());
                        }
                        ui.end_row();
                    }
                });
        });
        add
    }

    fn poll_discovery(&mut self, ctx: &egui::Context) {
        let mut done = None;
        if let Some(rx) = &self.disc_rx {
            loop {
                match rx.try_recv() {
                    Ok(discover::Msg::Hit(f)) => match self.disc_results.iter_mut().find(|x| x.ip == f.ip) {
                        Some(x) => *x = f,
                        None => self.disc_results.push(f),
                    },
                    Ok(discover::Msg::Progress(i, total, last)) => self.disc_progress = (i, total, last),
                    Ok(discover::Msg::Done(took, why)) => {
                        done = Some((took, why));
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    // The scan thread is gone without a word: don't wait forever.
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        done = Some((Default::default(), Some("The scan stopped unexpectedly.".into())));
                        break;
                    }
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if let Some((took, why)) = done {
            self.finish_discovery(took, why);
        }
    }

    fn disc_took_so_far(&self) -> std::time::Duration {
        self.disc_started.map(|t| t.elapsed()).unwrap_or_default()
    }

    fn finish_discovery(&mut self, took: std::time::Duration, why: Option<String>) {
        self.disc_running = false;
        self.disc_rx = None;
        self.disc_took = Some(if took.is_zero() { self.disc_took_so_far() } else { took });
        self.disc_progress.0 = self.disc_progress.1;
        if let Some(why) = why {
            self.disc_error = why;
        }
        self.status = tr!("Discovery finished: {count} found", count = self.disc_results.len());
    }

    /// Takes back finished background board reads (`live::start_job`).
    fn poll_live_jobs(&mut self, ctx: &egui::Context) {
        let ids: Vec<u32> = self.sessions.keys().copied().collect();
        for id in ids {
            let Some(sess) = self.sessions.get_mut(&id) else { continue };
            if sess.live_job.is_none() {
                // Keep an idle session open: boards close it after about a
                // minute, and the next click would wait for a new login.
                let idle = sess
                    .client
                    .as_ref()
                    .map(|c| c.last_answer.elapsed().as_secs() >= 10)
                    .unwrap_or(false);
                if idle {
                    if let Some(sys) = self.systems.iter().find(|s| s.id == id) {
                        if !sys.demo {
                            crate::live::start_job(sys, sess, "ping");
                        }
                    }
                }
                if sess.client.is_some() {
                    ctx.request_repaint_after(std::time::Duration::from_secs(5));
                }
                continue;
            }
            let Some(sys) = self.systems.iter_mut().find(|s| s.id == id) else {
                sess.live_job = None;
                continue;
            };
            if !crate::live::poll_job(sys, sess) {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                crate::pages::record_history(sys, sess);
            }
        }
    }

    /// Collects finished web requests of every session.
    fn poll_web(&mut self, ctx: &egui::Context) {
        let mut waiting = false;
        let mut recording = false;
        let mut power: Vec<(u32, String)> = Vec::new();
        for (id, sess) in self.sessions.iter_mut() {
            recording |= crate::kvm_extras::record_tick(sess);
            if let Some(verb) = sess.power_go.take() {
                power.push((*id, verb));
            }
            sess.web.locked = crate::fwupdate::lock_reason(sess);
            if sess.web.poll() {
                ctx.request_repaint();
            }
            waiting |= sess.web.any_busy();
            // An automatic re-read after the board was unreachable (dropped
            // a minute after it was due, when its page is not open).
            sess.web.retry_at.retain(|_, t| t.elapsed() < std::time::Duration::from_secs(60));
            if let Some(t) = sess.web.retry_at.values().min() {
                let wait = t.saturating_duration_since(std::time::Instant::now()).max(std::time::Duration::from_secs(1));
                ctx.request_repaint_after(wait);
            }
        }
        if waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        if recording {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000 / crate::record::FPS as u64));
        }
        // Power chosen in the console window (confirmed there).
        for (id, verb) in power {
            self.apply_power(id, &verb);
        }
    }

    /// Applies the result of a session the Login page started on a worker.
    fn poll_connects(&mut self, ctx: &egui::Context) {
        let ids: Vec<u32> = self.sessions.keys().copied().collect();
        for id in ids {
            let Some(sess) = self.sessions.get_mut(&id) else {
                continue;
            };
            let Some(rx) = sess.connect_rx.as_ref() else {
                continue;
            };
            match rx.try_recv() {
                Ok(Ok(welcome)) => {
                    sess.connect_rx = None;
                    sess.client = Some(welcome.client);
                    // The web side signs in on first use, with the same ID.
                    if let Some(sys) = self.systems.iter().find(|s| s.id == id) {
                        sess.web.clear();
                        sess.web.web = crate::web::Web::new(&sys.ip, sess.login_id.trim(), &sess.password).ok();
                    }
                    sess.logged_in = true;
                    let login_user = sess.login_id.trim().to_string();
                    let mut remember = false;
                    sess.live_loaded.clear();
                    sess.break_icon = false;
                    sess.privilege = crate::mechanics::privilege_name(
                        sess.client.as_ref().map(|c| c.privilege).unwrap_or(4),
                    )
                    .to_string();
                    let ipmi = format!(
                        "{}.{}",
                        welcome.device.ipmi_major, welcome.device.ipmi_minor
                    );
                    let fw = format!(
                        "{}.{:02}",
                        welcome.device.firmware_major, welcome.device.firmware_minor
                    );
                    let product = format!("0x{:04X}", welcome.device.product);
                    if let Some(idx) = self.systems.iter().position(|s| s.id == id) {
                        let sys = &mut self.systems[idx];
                        sys.bmc.ipmi_rev = ipmi;
                        sys.bmc.fw_rev = fw;
                        if !product.is_empty() {
                            sys.bmc.bmc_mode = format!(
                                "device id 0x{:02X}, product {}, manufacturer 0x{:06X}",
                                welcome.device.device_id,
                                product,
                                welcome.device.manufacturer
                            );
                        }
                        if let Some(ch) = welcome.chassis {
                            sys.bmc.powered = ch.powered;
                            sys.bmc.acpi = ch.state.clone();
                        }
                        // "save ID and Password": remember both for next
                        // time, or forget them when the box is unticked.
                        let mut note = String::new();
                        if !sys.demo && self.shot_path.is_none() {
                            let save = sess.save_credentials;
                            let wanted_user = if save { login_user.clone() } else { String::new() };
                            if !sys.user.is_empty() && (!save || sys.user != login_user) {
                                crate::store::forget_password(&sys.ip, &sys.user);
                            }
                            if save {
                                if let Err(e) =
                                    crate::store::save_password(&sys.ip, &login_user, &sess.password)
                                {
                                    note = tr!(" (the password could not be saved: {e})", e = e);
                                }
                            }
                            if sys.user != wanted_user {
                                sys.user = wanted_user;
                                remember = true;
                            }
                        }
                        sess.status = tr!("Activate session successful{note}", note = note);
                    }
                    if remember {
                        self.save_systems();
                    }
                }
                Ok(Err(e)) => {
                    if let Some(sess) = self.sessions.get_mut(&id) {
                        sess.connect_rx = None;
                        sess.break_icon = true;
                        sess.status = e;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(120));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(sess) = self.sessions.get_mut(&id) {
                        sess.connect_rx = None;
                        sess.break_icon = true;
                        sess.status = t("the session attempt stopped").into();
                    }
                }
            }
        }
    }

    fn screenshot_tick(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot_path.clone() else {
            return;
        };
        self.frames += 1;
        ctx.request_repaint();
        let wait = std::env::var("IPMI_SHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        if self.frames >= wait && !self.shot_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            self.shot_requested = true;
        }
        let img = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some((**image).clone()),
                _ => None,
            })
        });
        if let Some(ci) = img {
            let [w, h] = ci.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for p in &ci.pixels {
                bytes.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
            }
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match buf.save(&path) {
                    Ok(()) => self.exit_note = format!("saved {}", path.display()),
                    Err(e) => self.exit_note = format!("screenshot failed: {e}"),
                }
            }
            println!("{}", self.exit_note);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Screenshot mode: say once which graphics adapter draws the window
        // (start-up checks on machines without a GPU read this).
        if self.shot_path.is_some() && self.frames == 0 {
            #[cfg(windows)]
            if let Some(rs) = _frame.wgpu_render_state() {
                let info = rs.adapter.get_info();
                println!("drawing with {} ({:?}, {:?})", info.name, info.backend, info.device_type);
            }
            println!("first frame drawn");
        }
        self.apply_appearance(ctx);
        self.poll_discovery(ctx);
        self.poll_updates(ctx);
        self.poll_connects(ctx);
        self.poll_live_jobs(ctx);
        self.poll_web(ctx);
        self.screenshot_tick(ctx);
        self.save_groups_if_changed();

        let mac = cfg!(target_os = "macos");
        #[cfg(target_os = "macos")]
        {
            let names: Vec<(usize, String)> =
                self.groups.iter().enumerate().skip(1).map(|(i, g)| (i, g.name.clone())).collect();
            let chosen = match self.native_menu.as_mut() {
                Some(menu) => {
                    menu.sync_groups(&names);
                    menu.take()
                }
                None => Vec::new(),
            };
            for a in chosen {
                self.run_action(&a, ctx);
            }
        }

        // Windows and Linux: the menu bar under the title bar, full width.
        if !mac {
            egui::TopBottomPanel::top("menubar")
                .frame(
                    egui::Frame::none()
                        .fill(theme::CHROME())
                        .inner_margin(egui::Margin::symmetric(6.0_f32, 2.0_f32)),
                )
                .show(ctx, |ui| self.menu_bar(ui));
        }

        // Source list on the left, full height.
        egui::SidePanel::left("side")
            .resizable(true)
            .default_width(236.0)
            .width_range(200.0..=340.0)
            .frame(
                egui::Frame::none()
                    .fill(theme::NAV_BG())
                    .inner_margin(egui::Margin { left: 10.0, right: 10.0, top: if mac { 44.0 } else { 10.0 }, bottom: 10.0 }),
            )
            .show(ctx, |ui| {
                if mac {
                    // The strip under the window buttons moves the window.
                    let strip = Rect::from_min_size(ui.max_rect().min - Vec2::new(10.0, 44.0), Vec2::new(ui.max_rect().width() + 20.0, 40.0));
                    window_drag_area(ui, strip, "side-drag");
                }
                self.sidebar(ui);
                let r = ui.max_rect();
                ui.painter().vline(r.right() + 10.0, (r.top() - 60.0)..=(r.bottom() + 20.0), Stroke::new(1.0_f32, theme::HAIRLINE()));
            });

        // Toolbar: the open system's name and state, and the tool icons. On
        // macOS this is the title bar too.
        egui::TopBottomPanel::top("toolbar")
            .exact_height(if mac { 52.0 } else { 44.0 })
            .frame(egui::Frame::none().fill(theme::CHROME()).inner_margin(egui::Margin::symmetric(14.0_f32, 0.0_f32)))
            .show(ctx, |ui| {
                let full = ui.max_rect().expand2(Vec2::new(14.0, 0.0));
                if mac {
                    window_drag_area(ui, full, "toolbar-drag");
                }
                let bar_h = full.height();
                // Title on the left, tools on the right, both centred on the bar.
                let title_rect = Rect::from_min_size(
                    egui::pos2(full.left() + 14.0, full.top() + (bar_h - 30.0) / 2.0),
                    Vec2::new(full.width() * 0.55, 30.0),
                );
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(title_rect), |ui| self.window_title(ui));
                let tools_rect = Rect::from_min_max(
                    egui::pos2(full.center().x, full.top() + (bar_h - 28.0) / 2.0),
                    egui::pos2(full.right() - 12.0, full.top() + (bar_h + 28.0) / 2.0),
                );
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(tools_rect)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| self.toolbar(ui),
                );
                ui.painter().hline(full.x_range(), full.bottom() - 1.0, Stroke::new(1.0_f32, theme::HAIRLINE()));
            });

        egui::TopBottomPanel::bottom("status")
            .exact_height(24.0)
            .frame(egui::Frame::none().fill(theme::CHROME()).inner_margin(egui::Margin::symmetric(12.0_f32, 0.0_f32)))
            .show(ctx, |ui| {
                let full = ui.max_rect().expand2(Vec2::new(12.0, 0.0));
                ui.painter().hline(full.x_range(), full.top() + 0.5, Stroke::new(1.0_f32, theme::HAIRLINE()));
                ui.horizontal_centered(|ui| {
                    let msg = self
                        .active
                        .and_then(|id| self.sessions.get(&id))
                        .map(|s| s.status.clone())
                        .unwrap_or_else(|| self.status.clone());
                    let failed = {
                        let m = msg.to_lowercase();
                        // English, Japanese and Chinese words for "failed / could not".
                        ["fail", "unable", "could not", "cannot", "失敗", "できません", "できなかった", "エラー", "失败", "无法", "不能", "错误", "απέτυχε", "αποτυχία", "δεν ήταν δυνατ", "δεν είναι δυνατ", "δεν μπορ", "σφάλμα"]
                            .iter()
                            .any(|w| m.contains(w))
                    };
                    if !msg.is_empty() {
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.5, if failed { RED() } else { GREEN() });
                    }
                    ui.label(RichText::new(msg).size(11.5).color(if failed { RED() } else { DIM() }));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} {}", APP_NAME, APP_VERSION)).size(11.5).color(DIM()));
                        if let Some(r) = &self.upd.found {
                            // A small rounded badge: "↑ Update to 0.2.0".
                            let text = format!("↑  {}", tr!("Update to {version}", version = r.version));
                            let badge = egui::Button::new(RichText::new(text).size(11.5).strong().color(theme::LINK()))
                                .fill(theme::ACCENT_SOFT())
                                .stroke(egui::Stroke::NONE)
                                .rounding(9.0)
                                .min_size(Vec2::new(0.0, 18.0));
                            if ui.add(badge).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.upd.open = true;
                            }
                            ui.add_space(4.0);
                        }
                        if self
                            .active
                            .and_then(|id| self.system(id))
                            .map(|s| s.demo)
                            .unwrap_or(false)
                        {
                            ui.label(RichText::new(t("demo data  ·")).size(11.5).color(DIM()));
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::PANEL())
                    .inner_margin(egui::Margin { left: 16.0, right: 16.0, top: 12.0, bottom: 10.0 }),
            )
            .show(ctx, |ui| {
                if self.show_group_management {
                    self.group_view(ui);
                } else {
                    self.session_area(ui);
                }
            });

        self.dialogs(ctx);
        self.console_windows(ctx);
    }
}

impl App {
    /// One window per open KVM console that is set to "own window". Shown
    /// whatever page or system is selected, so switching tabs keeps it open;
    /// closing the window closes the console, as the original viewer does.
    fn console_windows(&mut self, ctx: &egui::Context) {
        // A screenshot run must not open (or focus) other windows: the
        // console stays in its tab there.
        if self.shot_path.is_some() {
            for s in self.sessions.values_mut() {
                s.kvm_window = false;
            }
            return;
        }
        let open: Vec<(u32, String)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.kvm_window && s.kvm_conn.is_some())
            .map(|(id, _)| {
                let title = self
                    .system(*id)
                    .map(|s| format!("KVM Console — {} ({})", s.name, s.ip))
                    .unwrap_or_else(|| "KVM Console".to_string());
                (*id, title)
            })
            .collect();
        if open.is_empty() {
            return;
        }
        // The console windows are drawn with the main one: keep it ticking.
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
        for (id, title) in open {
            let Some(sess) = self.sessions.get_mut(&id) else { continue };
            let vid = egui::ViewportId::from_hash_of(("kvm-console", id));
            if std::mem::take(&mut sess.kvm_focus_window) {
                ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::Focus);
            }
            let builder = egui::ViewportBuilder::default()
                .with_title(title.clone())
                .with_inner_size([1100.0, 760.0])
                .with_min_inner_size([480.0, 320.0]);
            ctx.show_viewport_immediate(vid, builder, |ctx, class| {
                let frame = egui::Frame::none()
                    .fill(BG())
                    .inner_margin(egui::Margin::same(8.0_f32));
                if class == egui::ViewportClass::Embedded {
                    // No second window on this system: a floating panel.
                    let mut keep = true;
                    egui::Window::new(title.as_str())
                        .open(&mut keep)
                        .default_size([900.0, 620.0])
                        .resizable(true)
                        .show(ctx, |ui| pages2::console_view(ui, sess, true));
                    if !keep {
                        pages2::close_console(sess);
                    }
                    return;
                }
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ctx, |ui| pages2::console_view(ui, sess, true));
                if ctx.input(|i| i.viewport().close_requested()) {
                    pages2::close_console(sess);
                }
            });
        }
    }
}

/// Release notes from GitHub, drawn with headings, bullets, bold and code.
fn release_notes(ui: &mut egui::Ui, lines: &[update::NoteLine]) {
    use update::{NoteLine, Span};
    let width = ui.available_width();
    let job = |spans: &[Span], size: f32, strong: bool| {
        let mut job = egui::text::LayoutJob::default();
        for span in spans {
            let (text, bold, code) = match span {
                Span::Plain(t) => (t.as_str(), strong, false),
                Span::Bold(t) => (t.as_str(), true, false),
                Span::Code(t) => (t.as_str(), strong, true),
            };
            let mut fmt = egui::TextFormat {
                font_id: if code { egui::FontId::monospace(size - 1.0) } else { egui::FontId::proportional(size) },
                color: TEXT(),
                ..Default::default()
            };
            if code {
                fmt.background = theme::BORDER();
            }
            if bold && !code {
                fmt.font_id = egui::FontId::new(size, egui::FontFamily::Name("semibold".into()));
            }
            job.append(text, 0.0, fmt);
        }
        job.wrap.max_width = width - 16.0;
        job
    };
    for (i, line) in lines.iter().enumerate() {
        match line {
            NoteLine::Heading(s) => {
                if i > 0 {
                    ui.add_space(4.0);
                }
                ui.label(job(s, 13.0, true));
                ui.add_space(2.0);
            }
            NoteLine::Bullet(s) => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new("•").color(DIM()));
                    ui.label(job(s, 12.5, false));
                });
            }
            NoteLine::Text(s) => {
                ui.label(job(s, 12.5, false));
            }
            NoteLine::Gap => ui.add_space(6.0),
        }
    }
}

/// The update check and download (see `update.rs`).
struct UpdateState {
    install: update::Install,
    /// Check for updates once a day (Software Update ▸ the tick box).
    auto: bool,
    /// Start the daily check on the first frame.
    start_check: bool,
    checking: Option<std::sync::Arc<std::sync::Mutex<Option<update::Found>>>>,
    /// The check was asked for from the menu.
    asked: bool,
    /// A newer release.
    found: Option<update::Release>,
    /// The last answer or error shown in the window (true: an error).
    message: Option<(bool, String)>,
    job: Option<(
        std::sync::Arc<update::Progress>,
        std::sync::Arc<std::sync::Mutex<Option<Result<Option<std::process::Command>, String>>>>,
    )>,
    open: bool,
    quitting: bool,
}

impl UpdateState {
    fn new(shooting: bool) -> Self {
        let auto = crate::store::load_cache("update-auto").as_deref() != Some("off");
        let last = crate::store::load_cache("update-last-check").and_then(|s| s.trim().parse().ok());
        let off = shooting || std::env::var_os("BMC_NO_UPDATE_CHECK").is_some();
        if !shooting {
            update::tidy_up();
        }
        UpdateState {
            install: update::Install::detect(),
            auto,
            start_check: auto && !off && update::due(last, update::now_secs()),
            checking: None,
            asked: false,
            found: None,
            message: None,
            job: None,
            open: false,
            quitting: false,
        }
    }
}

pub fn export_sel(sys: &System, _sess: &Session) -> Result<String, String> {
    let mut out = String::from("Event,Severity,Date/Time,Sensor Type,Description\n");
    for e in &sys.bmc.sel {
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            e.id,
            e.severity.text(),
            e.time,
            e.sensor_type,
            e.desc.replace(',', ";")
        ));
    }
    let dir = std::env::current_dir().map_err(|e| e.to_string())?;
    let path = dir.join(format!("sel_{}.csv", sys.ip));
    std::fs::write(&path, out).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

fn parse_page_arg() -> Option<Page> {
    let args: Vec<String> = std::env::args().collect();
    let mut val: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--page" && i + 1 < args.len() {
            val = Some(args[i + 1].to_lowercase());
        } else if let Some(rest) = args[i].strip_prefix("--page=") {
            val = Some(rest.to_lowercase());
        } else if args[i] == "--group-view" {
            val = Some("group".into());
        }
        i += 1;
    }
    val.map(|v| match v.as_str() {
        "login" => Page::Login,
        "system" => Page::System,
        "maintenance" | "maint" => Page::Maintenance,
        "event log" | "eventlog" | "event_log" => Page::EventLog,
        "sensors" => Page::Sensors,
        "ipmi device" | "device" => Page::IpmiDevice,
        "bmc setting" | "bmc" => Page::BmcSetting,
        "users" => Page::Users,
        "text console" | "sol" => Page::TextConsole,
        "kvm" => Page::KvmConsole,
        "virtual media" | "vm" => Page::VirtualMedia,
        _ => Page::Sensors,
    })
}

/// `--kvm host[:port]` opens a console at start-up, for scripted checks and for
/// pointing the window straight at a board from a shortcut.
fn parse_kvm_arg() -> Option<(String, u16)> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        let mut value: Option<&str> = None;
        if args[i] == "--kvm" && i + 1 < args.len() {
            value = Some(&args[i + 1]);
            i += 1;
        } else if let Some(rest) = args[i].strip_prefix("--kvm=") {
            value = Some(rest);
        }
        if let Some(v) = value {
            let (host, port) = match v.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().unwrap_or(crate::vnc::DEFAULT_PORT)),
                None => (v.to_string(), crate::vnc::DEFAULT_PORT),
            };
            return Some((host, port));
        }
        i += 1;
    }
    None
}

/// `--ivtp host[:port]` opens the board's own console (the one the bundled
/// Java viewer uses) at start-up. The session token comes from
/// `IPMI_KVM_TOKEN`, or from the board over IPMI when `IPMI_KVM_USER` and
/// `IPMI_KVM_PASSWORD` are set.
fn parse_ivtp_arg() -> Option<(String, u16)> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        let mut value: Option<&str> = None;
        if args[i] == "--ivtp" && i + 1 < args.len() {
            value = Some(&args[i + 1]);
            i += 1;
        } else if let Some(rest) = args[i].strip_prefix("--ivtp=") {
            value = Some(rest);
        }
        if let Some(v) = value {
            let (host, port) = match v.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().unwrap_or(crate::ivtp::IVTP_PORT)),
                None => (v.to_string(), crate::ivtp::IVTP_PORT),
            };
            return Some((host, port));
        }
        i += 1;
    }
    None
}

fn parse_screenshot_arg() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" && i + 1 < args.len() {
            return Some(PathBuf::from(&args[i + 1]));
        }
        if let Some(rest) = args[i].strip_prefix("--screenshot=") {
            return Some(PathBuf::from(rest));
        }
        i += 1;
    }
    None
}

fn main() -> eframe::Result<()> {
    store::migrate_old_name();
    let shot = parse_screenshot_arg();
    let shot_mode = shot.is_some();
    let kvm_target = parse_kvm_arg();
    let ivtp_target = parse_ivtp_arg();
    let start_page = parse_page_arg();
    let group_view = std::env::args().any(|a| a == "--group-view");
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1140.0, 800.0])
        .with_min_inner_size([900.0, 620.0])
        // Plain name: macOS shows the window title as the app menu's name.
        .with_title(APP_NAME);
    // The app's own icon (also in the Dock while it runs).
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    #[cfg(target_os = "macos")]
    {
        // A Mac window: the sidebar and toolbar run under the title bar,
        // with the window buttons over the sidebar (like Finder or Mail).
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    if shot.is_some() {
        // never take the focus from whatever the person is doing
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    if shot.is_some() {
        // Do not activate the application when the window is only being photographed.
        #[cfg(target_os = "macos")]
        {
            options.event_loop_builder = Some(Box::new(
                |builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>| {
                    use winit::platform::macos::EventLoopBuilderExtMacOS;
                    builder.with_activate_ignoring_other_apps(false);
                },
            ));
        }
    }
    // Windows: Direct3D through wgpu, which works without a graphics driver
    // (Windows Server, virtual machines, remote desktop).
    #[cfg(windows)]
    {
        options.renderer = eframe::Renderer::Wgpu;
    }
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, shot);
            #[cfg(target_os = "macos")]
            if app.shot_path.is_none() {
                app.native_menu = native_menu::NativeMenu::install(&cc.egui_ctx, MENUS, APP_VERSION, APP_AUTHOR, APP_MAKER);
            }
            // `IPMI_OPEN=about|help`: open that window (for screenshots).
            match std::env::var("IPMI_OPEN").as_deref() {
                Ok("about") => app.about_open = true,
                Ok("help") => app.help_open = true,
                Ok("timeout") => app.open_timeout(),
                Ok("update") => {
                    app.upd.open = true;
                    app.upd.asked = true;
                    app.upd.checking = Some(update::check_in_background(cc.egui_ctx.clone()));
                }
                Ok("update-progress") => {
                    // A download two-fifths done, to see the window.
                    let p = std::sync::Arc::new(update::Progress::default());
                    p.done.store(6_500_000, std::sync::atomic::Ordering::Relaxed);
                    p.total.store(15_600_000, std::sync::atomic::Ordering::Relaxed);
                    *p.started.lock().unwrap() = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
                    *p.step.lock().unwrap() = t("Downloading…").to_string();
                    app.upd.open = true;
                    app.upd.found = update::parse_release(r#"{"tag_name":"v0.2.0","assets":[]}"#).ok();
                    app.upd.job = Some((p, std::sync::Arc::new(std::sync::Mutex::new(None))));
                }
                Ok("discover") => {
                    app.open_discovery();
                    app.start_discovery();
                }
                _ => {}
            }
            // `IPMI_TAB=N`: which sub-page the System / Maintenance pages open on.
            if let Some(n) = std::env::var("IPMI_TAB").ok().and_then(|v| v.parse::<usize>().ok()) {
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.web.tab.insert("system", n);
                    sess.web.tab.insert("maintenance", n);
                    sess.web.tab.insert("bmc", n);
                }
            }
            // `--signed-out`: the sample board opens on its Connect card.
            if std::env::args().any(|a| a == "--signed-out") {
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.logged_in = false;
                    sess.password.clear();
                    sess.privilege.clear();
                }
            }
            if std::env::args().any(|a| a == "--history") {
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.show_history = true;
                }
            }
            if std::env::args().any(|a| a == "--text-view") {
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.sensor_text = true;
                }
            }
            // `--group N`: start with group N selected in the sidebar.
            let args: Vec<String> = std::env::args().collect();
            if let Some(n) = args
                .iter()
                .position(|a| a == "--group")
                .and_then(|i| args.get(i + 1))
                .and_then(|v| v.parse::<usize>().ok())
            {
                if n < app.groups.len() {
                    app.selected_group = Some(n);
                }
            }
            if let Some(p) = start_page {
                app.show_group_management = group_view;
                if group_view {
                    let g = app.selected_group;
                    app.open_group_management(g);
                }
                if !group_view {
                    if let Some(sess) = app.sessions.get_mut(&1) {
                        sess.page = p;
                    }
                }
            }
            if let Some((host, port)) = ivtp_target {
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.page = Page::KvmConsole;
                    sess.kvm_iface = 3;
                    sess.kvm_host = host.clone();
                    sess.kvm_port = port.to_string();
                    sess.kvm_user =
                        std::env::var("IPMI_KVM_USER").unwrap_or_else(|_| "ADMIN".into());
                    sess.kvm_password = std::env::var("IPMI_KVM_PASSWORD").unwrap_or_default();
                    sess.kvm_token = std::env::var("IPMI_KVM_TOKEN").unwrap_or_default();
                    sess.kvm_pending = Some(console::open_ivtp_in_background(
                        host,
                        port,
                        sess.kvm_user.clone(),
                        sess.kvm_password.clone(),
                        sess.kvm_token.clone(),
                    ));
                    sess.kvm_launched = true;
                }
            }
            if let Some((host, port)) = kvm_target {
                let password = std::env::var("IPMI_KVM_PASSWORD").unwrap_or_default();
                let user = std::env::var("IPMI_KVM_USER").unwrap_or_else(|_| "ADMIN".into());
                if let Some(sess) = app.sessions.get_mut(&1) {
                    sess.page = Page::KvmConsole;
                    sess.kvm_host = host.clone();
                    sess.kvm_port = port.to_string();
                    sess.kvm_user = user.clone();
                    sess.kvm_password = password.clone();
                    sess.kvm_osk = std::env::var_os("IPMI_KVM_OSK").is_some();
                    sess.kvm_conn = Some(console::Console::Vnc(vnc::Kvm::connect_with(
                        &host,
                        port,
                        vnc::Login::Auto { user, password, secure: vnc::Secure::default() },
                    )));
                    sess.kvm_launched = true;
                }
            }
            // Screenshot helpers: a few more sessions open (tab strip) and
            // the delete confirmation shown.
            if std::env::var_os("IPMI_SHOT_TABS").is_some() {
                for id in [2, 3] {
                    if app.system(id).is_some() {
                        app.open_session(id);
                    }
                }
                app.active = Some(1);
                app.selected = Some(1);
            }
            if std::env::var_os("IPMI_SHOT_DELETE").is_some() {
                app.delete_confirm = app.selected;
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = &result {
        eprintln!("BMC Studio could not start: {e}");
    }
    if let (Err(e), false) = (&result, shot_mode) {
        // A windowed app has no console: say what went wrong in a dialog.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("BMC Studio could not start")
            .set_description(format!(
                "The window could not be opened: {e}\n\nThis usually means the graphics driver is missing \
                 or too old. Install the computer's graphics driver, or run BMC Studio on another computer."
            ))
            .show();
    }
    result
}
