//! The KVM viewer: the server's screen with a desktop-virtualisation style
//! input model (click the picture to give it the keyboard and mouse, press
//! Ctrl+Alt — Ctrl+Option on a Mac — to take them back), clipboard paste,
//! screen copy, an on-screen keyboard, a key-combination menu and a status
//! strip with the frame rate and bandwidth.
//!
//! Key events go to the console as X11 keysyms; `aten::keysym_to_hid` turns
//! them into the USB keyboard codes the board expects and refuses anything
//! outside the ordinary keys and modifiers (no Power / Sleep / Wake).

use crate::i18n::t;
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, Color32, Rect, RichText, Stroke, Vec2};

use crate::icons::{self, Icon};
use crate::pages2::{
    char_key, close_console, combo_keysym, console_window_size, key_combo, release_mods,
    save_console_png, special_keysym, sync_mods, type_text, KEY_ALT, KEY_CTRL, KEY_SHIFT,
    KEY_SUPER,
};
use crate::theme::*;
use crate::Session;

/// Longest clipboard text typed in one go (the board takes about a few
/// hundred keys a second; this is minutes of typing).
const MAX_PASTE: usize = 20_000;

/// Name of the release combination on this computer.
pub fn release_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "Ctrl+Option"
    } else {
        "Ctrl+Alt"
    }
}

/// Key combinations offered in the "Send keys" menu (a Mac or a PC keeps
/// most of these for itself).
pub(crate) const COMBOS: [(&str, &[u32], u32); 15] = [
    ("Ctrl+Alt+Del", &[KEY_CTRL, KEY_ALT], 0xFFFF),
    ("Ctrl+Alt+Backspace", &[KEY_CTRL, KEY_ALT], 0xFF08),
    ("Alt+Tab", &[KEY_ALT], 0xFF09),
    ("Alt+F4", &[KEY_ALT], 0xFFC1),
    ("Windows key", &[], KEY_SUPER),
    ("Ctrl+Esc", &[KEY_CTRL], 0xFF1B),
    ("Print Screen", &[], 0xFF61),
    ("Ctrl+C", &[KEY_CTRL], 0x63),
    ("Ctrl+V", &[KEY_CTRL], 0x76),
    ("Ctrl+Alt+F1", &[KEY_CTRL, KEY_ALT], 0xFFBE),
    ("Ctrl+Alt+F2", &[KEY_CTRL, KEY_ALT], 0xFFBF),
    ("Ctrl+Alt+F3", &[KEY_CTRL, KEY_ALT], 0xFFC0),
    ("Ctrl+Alt+F4", &[KEY_CTRL, KEY_ALT], 0xFFC1),
    ("Ctrl+Alt+F6", &[KEY_CTRL, KEY_ALT], 0xFFC3),
    ("Ctrl+Alt+F7", &[KEY_CTRL, KEY_ALT], 0xFFC4),
];

/// Modifier bits forwarded from this keyboard: shift 1, ctrl 2, alt 4. The
/// Mac's Command key stays on the Mac (Cmd+V pastes, Cmd+Tab switches apps);
/// the server's Windows key is in the menu and on the on-screen keyboard.
fn forwarded_mods(m: egui::Modifiers) -> u8 {
    (m.shift as u8) | (m.ctrl as u8) << 1 | (m.alt as u8) << 2
}

fn screen_snapshot(sess: &Session) -> (Option<crate::vnc::Screen>, bool) {
    let Some(sh) = sess.kvm_conn.as_ref().map(|c| c.shared()) else {
        return (None, false);
    };
    let Ok(s) = sh.lock() else { return (None, false) };
    // Copy the picture only when it changed: a 1920×1080 copy on every
    // repaint would eat the frame budget for nothing.
    let stale = sess.kvm_tex.is_none()
        || sess.kvm_tex_gen != s.generation
        || sess.kvm_tex_size != (s.width, s.height);
    let fresh = stale && s.width > 0 && s.height > 0;
    let snap = if fresh {
        s.clone()
    } else {
        crate::vnc::Screen {
            width: s.width,
            height: s.height,
            generation: s.generation,
            name: s.name.clone(),
            connected: s.connected,
            status: s.status.clone(),
            updates: s.updates,
            bytes: s.bytes,
            dialect: s.dialect.clone(),
            video: s.video.clone(),
            no_signal: s.no_signal,
            users: s.users.clone(),
            quality: s.quality,
            rgba: Vec::new(),
        }
    };
    (Some(snap), fresh)
}

fn full_picture(sess: &Session) -> Option<crate::vnc::Screen> {
    let sh = sess.kvm_conn.as_ref()?.shared();
    let s = sh.lock().ok()?.clone();
    (s.width > 0 && s.rgba.len() == s.width * s.height * 4).then_some(s)
}

/// Stops sending input: modifiers up, focus back to this computer.
fn release(sess: &mut Session) {
    if let Some(c) = sess.kvm_conn.take() {
        release_on(&c, sess);
        sess.kvm_conn = Some(c);
    } else {
        sess.kvm_captured = false;
        sess.kvm_release_armed = false;
    }
}

fn release_on(conn: &crate::console::Console, sess: &mut Session) {
    release_mods(conn, &mut sess.kvm_mods);
    sess.kvm_captured = false;
    sess.kvm_release_armed = false;
}

fn paste_clipboard(sess: &mut Session) {
    let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
        Ok(t) => t,
        Err(_) => {
            sess.status = t("The clipboard has no text to paste").into();
            return;
        }
    };
    type_on_server(sess, &text);
}

fn type_on_server(sess: &mut Session, text: &str) {
    if let Some(c) = sess.kvm_conn.take() {
        type_with(&c, sess, text);
        sess.kvm_conn = Some(c);
    }
}

fn type_with(c: &crate::console::Console, sess: &mut Session, text: &str) {
    if sess.kvm_monitor_only {
        sess.status = t("View only is on — turn it off to type on the server").into();
        return;
    }
    let count = text.chars().count();
    if count > MAX_PASTE {
        sess.status = crate::tr!("That text is {count} characters; at most {max} can be typed at once", count = count, max = MAX_PASTE);
        return;
    }
    let skipped = text.chars().filter(|&ch| ch != '\r' && char_key(ch).is_none()).count();
    release_mods(c, &mut sess.kvm_mods);
    sess.kvm_keys_sent += type_text(c, text);
    sess.status = if skipped > 0 {
        crate::tr!("Typed {count} characters on the server ({skipped} not on a US keyboard were skipped)", count = count, skipped = skipped)
    } else {
        crate::tr!("Typed {count} characters on the server", count = count)
    };
}

fn copy_screen(sess: &mut Session) {
    let Some(s) = full_picture(sess) else {
        sess.status = t("No picture to copy yet").into();
        return;
    };
    let img = arboard::ImageData {
        width: s.width,
        height: s.height,
        bytes: std::borrow::Cow::Borrowed(&s.rgba),
    };
    sess.status = match arboard::Clipboard::new().and_then(|mut c| c.set_image(img)) {
        Ok(()) => crate::tr!("Screen copied to the clipboard ({width}×{height})", width = s.width, height = s.height),
        Err(e) => crate::tr!("Could not copy the screen: {e}", e = e),
    };
}

/// The console: toolbar, picture, optional on-screen keyboard, status strip.
pub fn console_view(ui: &mut egui::Ui, sess: &mut Session, in_window: bool) {
    let (snap, fresh) = screen_snapshot(sess);
    if snap.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
    // Like a VNC viewer: the window takes the server's screen size when the
    // console starts and whenever the server changes resolution.
    if in_window {
        if let Some(s) = snap.as_ref().filter(|s| s.connected && s.width > 0 && s.height > 0) {
            if sess.kvm_window_fit_for != (s.width, s.height) {
                sess.kvm_window_fit_for = (s.width, s.height);
                let monitor = ui.ctx().input(|i| i.viewport().monitor_size);
                let mut size = console_window_size(s.width, s.height, monitor);
                if sess.kvm_osk {
                    size.y += OSK_HEIGHT;
                }
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                sess.kvm_fit = true;
            }
        }
    }
    update_rates(sess, snap.as_ref());

    toolbar(ui, sess, in_window, snap.as_ref());
    ui.add_space(6.0);
    crate::kvm_extras::certificate_banner(ui, sess, snap.as_ref());

    // Picture area: everything left above the keyboard and the status strip.
    let osk_h = if sess.kvm_osk { OSK_HEIGHT } else { 0.0 };
    let h = (ui.available_height() - 26.0 - osk_h).max(160.0);
    let (area, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), h), egui::Sense::click_and_drag());
    picture(ui, sess, snap.as_ref(), fresh, area, &resp);

    if sess.kvm_osk {
        ui.add_space(6.0);
        on_screen_keyboard(ui, sess);
    }
    status_strip(ui, sess, snap.as_ref());

    if sess.kvm_type_open {
        type_dialog(ui.ctx(), sess);
    }
    crate::kvm_extras::dialogs(ui.ctx(), sess);
}

const OSK_HEIGHT: f32 = 206.0;

fn update_rates(sess: &mut Session, snap: Option<&crate::vnc::Screen>) {
    let Some(s) = snap else {
        sess.kvm_rate_mark = None;
        return;
    };
    let now = Instant::now();
    match sess.kvm_rate_mark {
        Some((t, u, b)) if now.duration_since(t) >= Duration::from_millis(1000) => {
            let dt = now.duration_since(t).as_secs_f32();
            sess.kvm_rate = (
                s.updates.saturating_sub(u) as f32 / dt,
                s.bytes.saturating_sub(b) as f32 / 1024.0 / dt,
            );
            sess.kvm_rate_mark = Some((now, s.updates, s.bytes));
        }
        Some(_) => {}
        None => sess.kvm_rate_mark = Some((now, s.updates, s.bytes)),
    }
}

fn toolbar(ui: &mut egui::Ui, sess: &mut Session, in_window: bool, snap: Option<&crate::vnc::Screen>) {
    let connected = sess.kvm_conn.is_some();
    let can_type = connected && !sess.kvm_monitor_only;
    egui::Frame::none()
        .fill(WHITE())
        .stroke(Stroke::new(1.0_f32, BORDER()))
        .rounding(egui::Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(6.0, 3.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                // Input
                if icons::button(ui, Icon::Keyboard, t("On-screen keyboard"), sess.kvm_osk, connected).clicked() {
                    sess.kvm_osk = !sess.kvm_osk;
                    if in_window {
                        let d = if sess.kvm_osk { OSK_HEIGHT } else { -OSK_HEIGHT };
                        let now = ui.ctx().input(|i| i.viewport().inner_rect.map(|r| r.size()));
                        if let Some(sz) = now {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(sz + Vec2::new(0.0, d)));
                        }
                    }
                }
                crate::kvm_extras::keys_menu(ui, sess, can_type);
                let clip = icons::button(ui, Icon::Clipboard, t("Clipboard"), false, connected);
                let clip_id = ui.make_persistent_id("kvm-clipboard-menu");
                if clip.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(clip_id));
                }
                egui::popup::popup_below_widget(
                    ui,
                    clip_id,
                    &clip,
                    egui::PopupCloseBehavior::CloseOnClick,
                    |ui| {
                        crate::theme::menu_style(ui);
                        ui.set_min_width(230.0);
                        let paste = ui.add_enabled(can_type, egui::Button::new(t("Paste clipboard text")));
                        let paste = paste.on_hover_text(if cfg!(target_os = "macos") {
                            t("Types the Mac's clipboard on the server as key presses. Cmd+V does the same while the console has the keyboard.")
                        } else {
                            t("Types this computer's clipboard on the server as key presses.")
                        });
                        if paste.clicked() {
                            paste_clipboard(sess);
                        }
                        if ui.add_enabled(can_type, egui::Button::new(t("Type text…"))).clicked() {
                            sess.kvm_type_open = true;
                        }
                        ui.separator();
                        if ui.add(egui::Button::new(t("Copy screen as picture"))).clicked() {
                            copy_screen(sess);
                        }
                    },
                );
                icons::separator(ui);

                // View
                if icons::button(ui, Icon::ZoomOut, t("Zoom out"), false, connected).clicked() {
                    sess.kvm_zoom = current_zoom(sess).saturating_sub(25).max(25);
                    sess.kvm_fit = false;
                }
                let fit_tip = t("Fit the picture to the window");
                if icons::button(ui, Icon::Fit, fit_tip, sess.kvm_fit, connected).clicked() {
                    sess.kvm_fit = true;
                }
                if icons::button(ui, Icon::ZoomIn, t("Zoom in"), false, connected).clicked() {
                    sess.kvm_zoom = (current_zoom(sess) + 25).min(300);
                    sess.kvm_fit = false;
                }
                let zoom_text = if sess.kvm_fit { t("Fit").to_string() } else { format!("{}%", sess.kvm_zoom) };
                let z = ui.add(
                    egui::Label::new(RichText::new(zoom_text).size(12.0).color(DIM())).sense(egui::Sense::click()),
                );
                if z.on_hover_text(t("Click for 100 %")).clicked() {
                    sess.kvm_fit = false;
                    sess.kvm_zoom = 100;
                }
                ui.add_space(4.0);
                let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
                if icons::button(ui, Icon::Fullscreen, t("Full screen (press again to leave)"), full, true).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                }
                let (icon, tip) = if in_window {
                    (Icon::Dock, t("Put the console back into the KVM Console tab"))
                } else {
                    (Icon::Window, t("Open the console in its own window"))
                };
                if icons::button(ui, icon, tip, false, true).clicked() {
                    release(sess);
                    sess.kvm_window = !in_window;
                    sess.kvm_window_fit_for = (0, 0);
                }
                icons::separator(ui);

                // Session
                crate::kvm_extras::record_button(ui, sess, connected);
                if icons::button(ui, Icon::Camera, t("Save a screenshot to Pictures"), false, connected).clicked() {
                    sess.status = match full_picture(sess) {
                        Some(s) => match save_console_png(&sess.kvm_host, &s) {
                            Ok(p) => crate::tr!("Screenshot saved to {p}", p = p),
                            Err(e) => crate::tr!("Screenshot failed: {e}", e = e),
                        },
                        None => t("No picture to save yet").into(),
                    };
                }
                if icons::button(ui, Icon::Refresh, t("Ask the board to redraw the whole screen"), false, connected).clicked() {
                    if let Some(c) = sess.kvm_conn.as_ref() {
                        c.refresh();
                    }
                }
                let (icon, tip) = if sess.kvm_paused {
                    (Icon::Play, t("Resume screen updates"))
                } else {
                    (Icon::Pause, t("Pause screen updates (the board stops sending video)"))
                };
                if icons::button(ui, icon, tip, sess.kvm_paused, connected).clicked() {
                    if let Some(c) = sess.kvm_conn.as_ref() {
                        if sess.kvm_paused {
                            c.resume();
                        } else {
                            c.pause();
                        }
                    }
                    sess.kvm_paused = !sess.kvm_paused;
                }
                icons::separator(ui);

                // Board: power, console options, who else is watching.
                crate::kvm_extras::power_menu(ui, sess);
                crate::kvm_extras::options_menu(ui, sess, snap);
                crate::kvm_extras::users_button(ui, snap, connected);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if in_window
                        && ui
                            .add_enabled(connected, egui::Button::new(RichText::new(t("Disconnect")).size(12.5)))
                            .clicked()
                    {
                        release(sess);
                        close_console(sess);
                    }
                    let tip = if sess.kvm_monitor_only {
                        t("View only is on: nothing you type or click reaches the server. Click to allow control.")
                    } else {
                        t("View only: watch the screen without sending any keyboard or mouse input")
                    };
                    if icons::button(ui, Icon::Eye, tip, sess.kvm_monitor_only, connected).clicked() {
                        sess.kvm_monitor_only = !sess.kvm_monitor_only;
                        if sess.kvm_monitor_only {
                            release(sess);
                            sess.status = t("View only: keyboard and mouse stay on this computer").into();
                        } else {
                            sess.status = t("Control allowed: click the screen to use it").into();
                        }
                    }
                });
            });
        });
}

fn current_zoom(sess: &Session) -> u32 {
    if sess.kvm_fit {
        (sess.kvm_fit_scale * 100.0).round().clamp(25.0, 300.0) as u32 / 25 * 25
    } else {
        sess.kvm_zoom
    }
}

fn upload(ctx: &egui::Context, sess: &mut Session, s: &crate::vnc::Screen) {
    if s.width == 0 || s.rgba.len() != s.width * s.height * 4 {
        return;
    }
    let size_changed = sess.kvm_tex_size != (s.width, s.height);
    let image = egui::ColorImage::from_rgba_unmultiplied([s.width, s.height], &s.rgba);
    // Mipmaps keep text readable when the picture is drawn smaller.
    let opts = egui::TextureOptions {
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..egui::TextureOptions::LINEAR
    };
    match sess.kvm_tex.as_mut() {
        Some(t) if !size_changed => t.set(image, opts),
        _ => sess.kvm_tex = Some(ctx.load_texture("kvm-frame", image, opts)),
    }
    sess.kvm_tex_gen = s.generation;
    sess.kvm_tex_size = (s.width, s.height);
}

/// The live remote-console picture when a console is connected in this
/// session (sharp, full resolution), brought up to date first.
pub fn live_texture(ctx: &egui::Context, sess: &mut Session) -> Option<egui::TextureHandle> {
    let (snap, fresh) = screen_snapshot(sess);
    let snap = snap.filter(|s| s.connected && s.width > 0 && !s.no_signal)?;
    if fresh {
        upload(ctx, sess, &snap);
    }
    ctx.request_repaint_after(Duration::from_millis(500));
    sess.kvm_tex.clone()
}

fn picture(
    ui: &mut egui::Ui,
    sess: &mut Session,
    snap: Option<&crate::vnc::Screen>,
    fresh: bool,
    area: Rect,
    resp: &egui::Response,
) {
    let painter = ui.painter_at(area);
    painter.rect_filled(area, egui::Rounding::same(4.0), Color32::from_rgb(0x10, 0x12, 0x16));

    // Upload a changed picture.
    if let Some(s) = snap {
        if fresh {
            upload(ui.ctx(), sess, s);
        }
    }

    let (Some(s), Some(tex)) = (snap.filter(|s| s.connected && s.width > 0), sess.kvm_tex.clone()) else {
        release(sess);
        let text = snap
            .map(|s| s.status.clone())
            .unwrap_or_else(|| t("The console is not open. Press Launch to see the server's screen.").into());
        icons::paint(
            &painter,
            Rect::from_center_size(area.center() - Vec2::new(0.0, 34.0), Vec2::splat(30.0)),
            Icon::Monitor,
            Color32::from_rgb(0x5B, 0x64, 0x72),
        );
        painter.text(
            area.center() + Vec2::new(0.0, 4.0),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(13.0),
            Color32::from_rgb(0xA0, 0xA8, 0xB4),
        );
        return;
    };

    let (w, hgt) = (s.width as f32, s.height as f32);
    let fit = (area.width() / w).min(area.height() / hgt);
    sess.kvm_fit_scale = fit;
    let mut scale = if sess.kvm_fit { fit } else { sess.kvm_zoom as f32 / 100.0 };
    if !scale.is_finite() || scale <= 0.0 {
        scale = 1.0;
    }
    // Snap to whole pixels so text stays crisp.
    let size = Vec2::new((w * scale).round(), (hgt * scale).round());
    let ppp = ui.ctx().pixels_per_point();
    let min = area.center() - size / 2.0;
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    let img = Rect::from_min_size(min, size);
    painter.image(tex.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

    let Some(conn) = sess.kvm_conn.take() else { return };
    input(ui, sess, &conn, s, img, scale, area, resp, &painter);
    sess.kvm_conn = Some(conn);
}

#[allow(clippy::too_many_arguments)]
fn input(
    ui: &mut egui::Ui,
    sess: &mut Session,
    conn: &crate::console::Console,
    s: &crate::vnc::Screen,
    img: Rect,
    scale: f32,
    area: Rect,
    resp: &egui::Response,
    painter: &egui::Painter,
) {
    let can_control = !sess.kvm_monitor_only;

    // Take the keyboard and mouse: one click on the picture.
    if can_control && !sess.kvm_captured && resp.clicked() && resp.hover_pos().is_some_and(|p| img.contains(p)) {
        sess.kvm_captured = true;
        sess.kvm_swallow = true;
        sess.kvm_capture_at = Some(Instant::now());
        sess.kvm_release_armed = false;
        resp.request_focus();
    }
    if sess.kvm_captured {
        let window_focused = ui.ctx().input(|i| i.focused);
        let clicked_elsewhere = ui.ctx().input(|i| i.pointer.any_pressed()) && !resp.hovered();
        if !can_control || !window_focused || clicked_elsewhere {
            release_on(conn, sess);
        } else if !resp.has_focus() {
            resp.request_focus();
        }
    }
    let captured = sess.kvm_captured;

    if captured {
        // Tab, arrows and Esc go to the server, not to this window.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
            )
        });
        let (events, mods_now) = ui.input(|i| (i.events.clone(), i.modifiers));
        // Release combination: Ctrl and Alt pressed together and let go
        // with no other key in between (Ctrl+Alt+Del still works).
        if mods_now.ctrl && mods_now.alt {
            sess.kvm_release_armed = true;
        }
        let mut other_key = false;
        sess.kvm_keys_sent += sync_mods(conn, &mut sess.kvm_mods, forwarded_mods(mods_now));
        for ev in events {
            match ev {
                egui::Event::Key { key, physical_key, pressed, modifiers, .. } => {
                    if modifiers.mac_cmd {
                        continue; // Command shortcuts stay on the Mac.
                    }
                    let k = physical_key.unwrap_or(key);
                    if let Some(ks) = special_keysym(k).or_else(|| combo_keysym(k)) {
                        conn.key(ks, pressed);
                        sess.kvm_keys_sent += 1;
                        other_key |= pressed;
                    }
                }
                egui::Event::Paste(t) if cfg!(target_os = "macos") => {
                    // ⌘V: type the Mac's clipboard on the server.
                    type_with(conn, sess, &t);
                    other_key = true;
                }
                _ => {}
            }
        }
        if other_key {
            sess.kvm_release_armed = false;
        }
        if sess.kvm_release_armed && !mods_now.ctrl && !mods_now.alt {
            release_on(conn, sess);
            sess.status = t("Keyboard and mouse are back on this computer").into();
        }
    } else if sess.kvm_mods != 0 {
        release_mods(conn, &mut sess.kvm_mods);
    }

    // Mouse: only while captured, and not while the board sends no picture.
    if sess.kvm_captured && !s.no_signal {
        let (b1, b2, b3, scroll) = ui.input(|i| {
            (
                i.pointer.button_down(egui::PointerButton::Primary),
                i.pointer.button_down(egui::PointerButton::Middle),
                i.pointer.button_down(egui::PointerButton::Secondary),
                i.raw_scroll_delta.y,
            )
        });
        let mut mask = (b1 as u8) | (b2 as u8) << 1 | (b3 as u8) << 2;
        if sess.kvm_swallow {
            // The click that took control stays on this side.
            if mask == 0 {
                sess.kvm_swallow = false;
            }
            mask = 0;
        }
        if let Some(pos) = resp.hover_pos().filter(|p| img.contains(*p)) {
            let x = (((pos.x - img.left()) / scale).floor() as i64).clamp(0, s.width as i64 - 1) as u16;
            let y = (((pos.y - img.top()) / scale).floor() as i64).clamp(0, s.height as i64 - 1) as u16;
            if sess.kvm_last_pointer != Some((mask, x, y)) {
                conn.pointer(mask, x, y);
                sess.kvm_last_pointer = Some((mask, x, y));
            }
            if scroll != 0.0 {
                let bit = if scroll > 0.0 { 8u8 } else { 16u8 };
                conn.pointer(mask | bit, x, y);
                conn.pointer(mask, x, y);
            }
        }
    }

    // Cues drawn on the picture.
    if sess.kvm_captured {
        painter.rect_stroke(area.shrink(0.5), egui::Rounding::same(4.0), Stroke::new(2.0_f32, SELECT()));
        let recent = sess.kvm_capture_at.is_some_and(|t| t.elapsed() < Duration::from_millis(2600));
        if recent {
            chip(painter, pos2(area.center().x, area.top() + 22.0), &crate::tr!("Press {keys} to release the keyboard and mouse", keys = release_keys()));
        }
    } else if can_control && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        chip(painter, pos2(area.center().x, area.bottom() - 26.0), t("Click to control this server"));
    }
}

/// A dark rounded caption centred on `at`.
fn chip(painter: &egui::Painter, at: egui::Pos2, text: &str) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(12.5), Color32::WHITE);
    let r = Rect::from_center_size(at, galley.size() + Vec2::new(24.0, 12.0));
    painter.rect_filled(r, egui::Rounding::same(r.height() / 2.0), Color32::from_black_alpha(190));
    painter.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

fn status_strip(ui: &mut egui::Ui, sess: &Session, snap: Option<&crate::vnc::Screen>) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let (colour, text) = match snap {
            Some(s) if s.connected => {
                let kind = if s.dialect.is_empty() { t("Console").to_string() } else { s.dialect.clone() };
                let pic = if s.no_signal { format!("  ·  {}", t("no signal")) } else { String::new() };
                (GREEN(), format!("{kind}  ·  {}×{}{pic}", s.width, s.height))
            }
            Some(s) => (AMBER(), s.status.clone()),
            None => (DIM(), t("Not connected").to_string()),
        };
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.5, colour);
        ui.label(RichText::new(text).size(11.5).color(DIM()));
        if snap.is_some_and(|s| s.connected) {
            ui.label(
                RichText::new(crate::tr!("{fps} fps  ·  {rate} KB/s  ·  {keys} keys", fps = format!("{:.0}", sess.kvm_rate.0), rate = format!("{:.0}", sess.kvm_rate.1), keys = sess.kvm_keys_sent))
                    .size(11.5)
                    .color(DIM()),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (txt, col) = if !snap.is_some_and(|s| s.connected) {
                (String::new(), DIM())
            } else if sess.kvm_monitor_only {
                (t("View only").to_string(), DIM())
            } else if sess.kvm_captured {
                (crate::tr!("Controlling the server  ·  {keys} releases", keys = release_keys()), SELECT())
            } else {
                (t("Click the screen to control it").to_string(), DIM())
            };
            ui.label(RichText::new(txt).size(11.5).color(col));
        });
    });
}

fn type_dialog(ctx: &egui::Context, sess: &mut Session) {
    let mut open = true;
    let mut send = false;
    egui::Window::new(t("Type text on the server"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(t("The text is typed as key presses on a US keyboard layout, so it also works in a BIOS, an installer or a login prompt."))
                    .size(12.0)
                    .color(DIM()),
            );
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::multiline(&mut sess.kvm_type_text)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .hint_text(t("Paste or write a command, a password…")),
            );
            ui.horizontal(|ui| {
                ui.checkbox(&mut sess.kvm_type_enter, t("Press Enter at the end"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = egui::Button::new(RichText::new(t("Type it")).color(Color32::WHITE)).fill(SELECT());
                    if ui.add_enabled(!sess.kvm_type_text.is_empty(), b).clicked() {
                        send = true;
                    }
                });
            });
        });
    if send {
        let mut text = std::mem::take(&mut sess.kvm_type_text);
        if sess.kvm_type_enter {
            text.push('\n');
        }
        type_on_server(sess, &text);
        open = false;
    }
    sess.kvm_type_open = open;
}

// ------------------------------------------------------- on-screen keyboard

/// A key: label, keysym, width in key units. Keysym 0 is an empty gap.
type K = (&'static str, u32, f32);

const MAIN_ROWS: [&[K]; 6] = [
    &[
        ("Esc", 0xFF1B, 1.5), ("F1", 0xFFBE, 1.0), ("F2", 0xFFBF, 1.0), ("F3", 0xFFC0, 1.0), ("F4", 0xFFC1, 1.0),
        ("F5", 0xFFC2, 1.0), ("F6", 0xFFC3, 1.0), ("F7", 0xFFC4, 1.0), ("F8", 0xFFC5, 1.0), ("F9", 0xFFC6, 1.0),
        ("F10", 0xFFC7, 1.0), ("F11", 0xFFC8, 1.0), ("F12", 0xFFC9, 1.0), ("", 0, 1.5),
    ],
    &[
        ("`", 0x60, 1.0), ("1", 0x31, 1.0), ("2", 0x32, 1.0), ("3", 0x33, 1.0), ("4", 0x34, 1.0), ("5", 0x35, 1.0),
        ("6", 0x36, 1.0), ("7", 0x37, 1.0), ("8", 0x38, 1.0), ("9", 0x39, 1.0), ("0", 0x30, 1.0), ("-", 0x2D, 1.0),
        ("=", 0x3D, 1.0), ("Backspace", 0xFF08, 2.0),
    ],
    &[
        ("Tab", 0xFF09, 1.5), ("Q", 0x71, 1.0), ("W", 0x77, 1.0), ("E", 0x65, 1.0), ("R", 0x72, 1.0), ("T", 0x74, 1.0),
        ("Y", 0x79, 1.0), ("U", 0x75, 1.0), ("I", 0x69, 1.0), ("O", 0x6F, 1.0), ("P", 0x70, 1.0), ("[", 0x5B, 1.0),
        ("]", 0x5D, 1.0), ("\\", 0x5C, 1.5),
    ],
    &[
        ("Caps", 0xFFE5, 1.75), ("A", 0x61, 1.0), ("S", 0x73, 1.0), ("D", 0x64, 1.0), ("F", 0x66, 1.0), ("G", 0x67, 1.0),
        ("H", 0x68, 1.0), ("J", 0x6A, 1.0), ("K", 0x6B, 1.0), ("L", 0x6C, 1.0), (";", 0x3B, 1.0), ("'", 0x27, 1.0),
        ("Enter", 0xFF0D, 2.25),
    ],
    &[
        ("Shift", KEY_SHIFT, 2.25), ("Z", 0x7A, 1.0), ("X", 0x78, 1.0), ("C", 0x63, 1.0), ("V", 0x76, 1.0), ("B", 0x62, 1.0),
        ("N", 0x6E, 1.0), ("M", 0x6D, 1.0), (",", 0x2C, 1.0), (".", 0x2E, 1.0), ("/", 0x2F, 1.0), ("Shift", KEY_SHIFT, 2.75),
    ],
    &[
        ("Ctrl", KEY_CTRL, 1.5), ("Win", KEY_SUPER, 1.25), ("Alt", KEY_ALT, 1.25), ("", 0x20, 5.75),
        ("Alt", KEY_ALT, 1.25), ("Win", KEY_SUPER, 1.25), ("Menu", 0xFF67, 1.25), ("Ctrl", KEY_CTRL, 1.5),
    ],
];

const NAV_ROWS: [&[K]; 6] = [
    &[("PrtSc", 0xFF61, 1.0), ("ScrLk", 0xFF14, 1.0), ("Pause", 0xFF13, 1.0)],
    &[("Ins", 0xFF63, 1.0), ("Home", 0xFF50, 1.0), ("PgUp", 0xFF55, 1.0)],
    &[("Del", 0xFFFF, 1.0), ("End", 0xFF57, 1.0), ("PgDn", 0xFF56, 1.0)],
    &[],
    &[("", 0, 1.0), ("Up", 0xFF52, 1.0)],
    &[("Left", 0xFF51, 1.0), ("Down", 0xFF54, 1.0), ("Right", 0xFF53, 1.0)],
];

fn mod_bit(ks: u32) -> u8 {
    match ks {
        KEY_SHIFT => 1,
        KEY_CTRL => 2,
        KEY_ALT => 4,
        KEY_SUPER => 8,
        _ => 0,
    }
}

fn on_screen_keyboard(ui: &mut egui::Ui, sess: &mut Session) {
    let enabled = sess.kvm_conn.is_some() && !sess.kvm_monitor_only;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, OSK_HEIGHT - 6.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, egui::Rounding::same(6.0), NAV_BG());
    let gap = 4.0;
    let units = 15.0 + 0.6 + 3.0;
    let inner = rect.shrink(8.0);
    let unit = ((inner.width() - 17.0 * gap) / units).min(52.0);
    let key_h = (inner.height() - 5.0 * gap) / 6.0;
    let total_w = unit * units + 17.0 * gap;
    let left = inner.center().x - total_w / 2.0;
    let mut pressed: Option<u32> = None;

    let mut draw_row = |ui: &mut egui::Ui, row: &[K], x0: f32, y: f32, sess: &Session| {
        let mut x = x0;
        for (i, &(label, ks, w)) in row.iter().enumerate() {
            let kw = unit * w + gap * (w - 1.0).max(0.0);
            if ks != 0 || !label.is_empty() {
                let r = Rect::from_min_size(pos2(x, y), Vec2::new(kw, key_h));
                let id = ui.id().with(("osk", label, ks, i, y as i32));
                let resp = ui.interact(r, id, if enabled { egui::Sense::click() } else { egui::Sense::hover() });
                let sticky = mod_bit(ks) != 0 && sess.kvm_osk_mods & mod_bit(ks) != 0;
                let fill = if sticky {
                    SELECT()
                } else if resp.is_pointer_button_down_on() {
                    PRESSED()
                } else if resp.hovered() && enabled {
                    HOVER()
                } else {
                    WHITE()
                };
                let p = ui.painter();
                p.rect_filled(r.translate(Vec2::new(0.0, 1.0)), egui::Rounding::same(4.0), CONTROL_BORDER_STRONG());
                p.rect_filled(r, egui::Rounding::same(4.0), fill);
                let shift = sess.kvm_osk_mods & 1 != 0;
                let shown = if shift && label.len() == 1 { shifted(label) } else { label };
                let col = if sticky { Color32::WHITE } else if enabled { TEXT() } else { DISABLED() };
                let size = if shown.chars().count() > 3 { 10.5 } else { 12.5 };
                let arrow = match ks {
                    0xFF52 => Some(-90.0_f32),
                    0xFF54 => Some(90.0),
                    0xFF51 => Some(180.0),
                    0xFF53 => Some(0.0),
                    _ => None,
                };
                if let Some(deg) = arrow {
                    // Drawn, not typed: the interface font has no arrow glyphs.
                    let a = deg.to_radians();
                    let dir = Vec2::new(a.cos(), a.sin());
                    let side = Vec2::new(-dir.y, dir.x);
                    let c = r.center();
                    let pts = vec![c + dir * 5.0, c - dir * 3.5 + side * 5.0, c - dir * 3.5 - side * 5.0];
                    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
                } else {
                    p.text(r.center(), egui::Align2::CENTER_CENTER, shown, egui::FontId::proportional(size), col);
                }
                if resp.clicked() {
                    pressed = Some(ks);
                }
            }
            x += kw + gap;
        }
    };
    for (row_i, row) in MAIN_ROWS.iter().enumerate() {
        let y = inner.top() + row_i as f32 * (key_h + gap);
        draw_row(ui, row, left, y, sess);
        let nav_x = left + unit * 15.6 + gap * 15.0;
        draw_row(ui, NAV_ROWS[row_i], nav_x, y, sess);
    }

    if let Some(ks) = pressed {
        let bit = mod_bit(ks);
        if bit != 0 {
            // Modifiers latch until the next key, like a phone keyboard.
            sess.kvm_osk_mods ^= bit;
        } else if let Some(c) = sess.kvm_conn.as_ref() {
            let mods: Vec<u32> = [(1u8, KEY_SHIFT), (2, KEY_CTRL), (4, KEY_ALT), (8, KEY_SUPER)]
                .iter()
                .filter(|(b, _)| sess.kvm_osk_mods & b != 0)
                .map(|(_, k)| *k)
                .collect();
            sess.kvm_keys_sent += key_combo(c, &mods, ks);
            sess.kvm_osk_mods = 0;
        }
    }
}

fn shifted(label: &'static str) -> &'static str {
    match label {
        "`" => "~", "1" => "!", "2" => "@", "3" => "#", "4" => "$", "5" => "%", "6" => "^", "7" => "&",
        "8" => "*", "9" => "(", "0" => ")", "-" => "_", "=" => "+", "[" => "{", "]" => "}", "\\" => "|",
        ";" => ":", "'" => "\"", "," => "<", "." => ">", "/" => "?",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_screen_keys_are_all_sendable_and_rows_line_up() {
        for row in MAIN_ROWS.iter().chain(NAV_ROWS.iter()) {
            for &(label, ks, _) in row.iter() {
                if ks == 0 {
                    continue;
                }
                let usage = crate::aten::keysym_to_hid(ks)
                    .unwrap_or_else(|| panic!("on-screen key {label:?} has no USB code"));
                assert!(crate::aten::is_safe_hid(usage), "{label}");
            }
        }
        // Every main row is 15 key units wide, so the board looks even.
        for row in MAIN_ROWS {
            let w: f32 = row.iter().map(|k| k.2).sum();
            assert!((w - 15.0).abs() < 0.01, "row {:?} is {w}", row.first().map(|k| k.0));
        }
        for (_, _, key) in COMBOS {
            assert!(crate::aten::keysym_to_hid(key).is_some());
        }
    }

    #[test]
    fn command_key_is_not_forwarded() {
        let m = egui::Modifiers { mac_cmd: true, command: true, ..Default::default() };
        assert_eq!(forwarded_mods(m), 0);
        let m = egui::Modifiers { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(forwarded_mods(m), 2 | 4);
    }
}
