//! Look and feel: a quiet, neutral desktop-tool style (light content on a soft
//! grey-blue page, white rounded cards, a dark navigation sidebar) plus the
//! small drawing helpers the pages share (cards, key/value rows, ring gauges,
//! status marks, switches, pills).

use crate::i18n::t;
use eframe::egui::{self, Color32, FontId, Rect, Response, RichText, Stroke, Ui, Vec2};
use crate::model::{Sensor, Status};

/// Light or dark: chosen in View → Appearance (System follows the
/// computer's setting). Every colour above reads it.
static DARK_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn is_dark() -> bool {
    DARK_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

#[inline]
fn pick(light: Color32, dark: Color32) -> Color32 {
    if is_dark() { dark } else { light }
}

/// Switches the palette and rebuilds the widget look; returns true when
/// it changed.
pub fn set_dark(ctx: &egui::Context, dark: bool) -> bool {
    if is_dark() == dark {
        return false;
    }
    DARK_MODE.store(dark, std::sync::atomic::Ordering::Relaxed);
    apply_visuals(ctx);
    true
}

/// The page behind the cards.
#[allow(non_snake_case)]
#[inline]
pub fn BG() -> Color32 {
    pick(Color32::from_rgb(0xF4, 0xF5, 0xF7), Color32::from_rgb(0x1C, 0x1D, 0x20))
}
/// Card surface.
#[allow(non_snake_case)]
#[inline]
pub fn PANEL() -> Color32 {
    pick(Color32::from_rgb(0xFF, 0xFF, 0xFF), Color32::from_rgb(0x23, 0x24, 0x27))
}
#[allow(non_snake_case)]
#[inline]
pub fn WHITE() -> Color32 {
    pick(Color32::from_rgb(0xFF, 0xFF, 0xFF), Color32::from_rgb(0x2C, 0x2D, 0x31))
}
/// Muted surface: table headers, card title strips, hovered rows.
#[allow(non_snake_case)]
#[inline]
pub fn HEADER() -> Color32 {
    pick(Color32::from_rgb(0xF7, 0xF8, 0xF9), Color32::from_rgb(0x29, 0x2A, 0x2E))
}
#[allow(non_snake_case)]
#[inline]
pub fn BORDER() -> Color32 {
    pick(Color32::from_rgb(0xE1, 0xE4, 0xE8), Color32::from_rgb(0x3B, 0x3D, 0x42))
}
#[allow(non_snake_case)]
#[inline]
pub fn TEXT() -> Color32 {
    pick(Color32::from_rgb(0x1C, 0x20, 0x24), Color32::from_rgb(0xE4, 0xE6, 0xE9))
}
#[allow(non_snake_case)]
#[inline]
pub fn DIM() -> Color32 {
    pick(Color32::from_rgb(0x63, 0x6B, 0x75), Color32::from_rgb(0x9C, 0xA2, 0xAA))
}
#[allow(non_snake_case)]
#[inline]
pub fn LINK() -> Color32 {
    pick(Color32::from_rgb(0x1A, 0x64, 0xD6), Color32::from_rgb(0x5B, 0x9B, 0xF8))
}
#[allow(non_snake_case)]
#[inline]
pub fn LINK_ON() -> Color32 {
    pick(Color32::from_rgb(0x14, 0x52, 0xB4), Color32::from_rgb(0x7D, 0xB0, 0xFA))
}
/// The accent: primary buttons, selection, active tab.
#[allow(non_snake_case)]
#[inline]
pub fn SELECT() -> Color32 {
    pick(Color32::from_rgb(0x1A, 0x64, 0xD6), Color32::from_rgb(0x3D, 0x82, 0xF0))
}
#[allow(non_snake_case)]
#[inline]
pub fn ACCENT_SOFT() -> Color32 {
    pick(Color32::from_rgb(0xEE, 0xF3, 0xFB), Color32::from_rgb(0x22, 0x33, 0x4D))
}
#[allow(non_snake_case)]
#[inline]
pub fn GREEN() -> Color32 {
    pick(Color32::from_rgb(0x2F, 0x8F, 0x46), Color32::from_rgb(0x4C, 0xB8, 0x67))
}
#[allow(non_snake_case)]
#[inline]
pub fn AMBER() -> Color32 {
    pick(Color32::from_rgb(0xB7, 0x79, 0x1F), Color32::from_rgb(0xE0, 0xA5, 0x4A))
}
#[allow(non_snake_case)]
#[inline]
pub fn RED() -> Color32 {
    pick(Color32::from_rgb(0xC9, 0x3A, 0x3A), Color32::from_rgb(0xEA, 0x5E, 0x56))
}
/// Control outlines, plain and pressed.
#[allow(non_snake_case)]
#[inline]
pub fn CONTROL_BORDER() -> Color32 {
    pick(Color32::from_rgb(0xCF, 0xD4, 0xDA), Color32::from_rgb(0x4A, 0x4C, 0x53))
}
#[allow(non_snake_case)]
#[inline]
pub fn CONTROL_BORDER_STRONG() -> Color32 {
    pick(Color32::from_rgb(0xB4, 0xBB, 0xC4), Color32::from_rgb(0x60, 0x63, 0x6B))
}
/// Surface under the pointer, and pressed / open.
#[allow(non_snake_case)]
#[inline]
pub fn HOVER() -> Color32 {
    pick(Color32::from_rgb(0xEF, 0xF1, 0xF4), Color32::from_rgb(0x35, 0x37, 0x3C))
}
#[allow(non_snake_case)]
#[inline]
pub fn PRESSED() -> Color32 {
    pick(Color32::from_rgb(0xE3, 0xE7, 0xEC), Color32::from_rgb(0x40, 0x43, 0x49))
}
/// Selected text and selected list items.
#[allow(non_snake_case)]
#[inline]
pub fn SELECTION() -> Color32 {
    pick(Color32::from_rgb(0xCF, 0xE0, 0xF7), Color32::from_rgb(0x2A, 0x4B, 0x7C))
}
/// Window chrome: toolbar and status bar.
#[allow(non_snake_case)]
#[inline]
pub fn CHROME() -> Color32 {
    pick(Color32::from_rgb(0xF6, 0xF6, 0xF7), Color32::from_rgb(0x2A, 0x2B, 0x2F))
}
/// Lines between window areas.
#[allow(non_snake_case)]
#[inline]
pub fn HAIRLINE() -> Color32 {
    pick(Color32::from_rgb(0xD9, 0xD9, 0xDC), Color32::from_rgb(0x3A, 0x3B, 0x40))
}
/// Group box surface and outline (a native "box").
#[allow(non_snake_case)]
#[inline]
pub fn GROUP_FILL() -> Color32 {
    pick(Color32::from_rgb(0xF7, 0xF7, 0xF8), Color32::from_rgb(0x29, 0x2A, 0x2E))
}
#[allow(non_snake_case)]
#[inline]
pub fn GROUP_LINE() -> Color32 {
    pick(Color32::from_rgb(0xE2, 0xE2, 0xE5), Color32::from_rgb(0x39, 0x3A, 0x3F))
}
/// The text console's screen: warm paper in light mode, near black in dark.
#[allow(non_snake_case)]
#[inline]
pub fn TERMINAL_BG() -> Color32 {
    pick(Color32::from_rgb(0xF4, 0xF4, 0xF0), Color32::from_rgb(0x16, 0x17, 0x1A))
}
/// The console's block cursor (with focus, and without).
pub fn terminal_cursor(focused: bool) -> Color32 {
    let a = if focused { 0x90 } else { 0x30 };
    if is_dark() {
        Color32::from_rgba_unmultiplied(0xE4, 0xE6, 0xE9, a)
    } else {
        Color32::from_rgba_unmultiplied(0x20, 0x20, 0x20, a)
    }
}
/// Off switches, empty marks.
#[allow(non_snake_case)]
#[inline]
pub fn TRACK() -> Color32 {
    pick(Color32::from_rgb(0xC9, 0xCD, 0xD2), Color32::from_rgb(0x56, 0x59, 0x60))
}
/// Disabled icons and text.
#[allow(non_snake_case)]
#[inline]
pub fn DISABLED() -> Color32 {
    pick(Color32::from_rgb(0xA9, 0xAE, 0xB4), Color32::from_rgb(0x6E, 0x73, 0x7B))
}
/// Menu and list items under the pointer (a little stronger than HOVER,
/// which disappears on a white popup).
#[allow(non_snake_case)]
#[inline]
pub fn MENU_HOVER() -> Color32 {
    pick(Color32::from_rgb(0xE4, 0xE8, 0xED), Color32::from_rgb(0x3B, 0x3E, 0x44))
}
#[allow(non_snake_case)]
#[inline]
pub fn GAUGE_BG() -> Color32 {
    pick(Color32::from_rgb(0xE6, 0xE8, 0xEB), Color32::from_rgb(0x3C, 0x3E, 0x44))
}

/// The dark navigation sidebar.
#[allow(non_snake_case)]
#[inline]
pub fn NAV_BG() -> Color32 {
    pick(Color32::from_rgb(0xEB, 0xEB, 0xED), Color32::from_rgb(0x20, 0x21, 0x24))
}
#[allow(non_snake_case)]
#[inline]
pub fn NAV_ITEM() -> Color32 {
    pick(Color32::from_rgb(0xD6, 0xD6, 0xDA), Color32::from_rgb(0x38, 0x3A, 0x3F))
}
#[allow(non_snake_case)]
#[inline]
pub fn NAV_TEXT() -> Color32 {
    pick(Color32::from_rgb(0x2E, 0x34, 0x3B), Color32::from_rgb(0xD5, 0xD8, 0xDC))
}
/// Selected item text in the sidebar.
#[allow(non_snake_case)]
#[inline]
pub fn NAV_STRONG() -> Color32 {
    pick(Color32::from_rgb(0x10, 0x13, 0x17), Color32::from_rgb(0xF6, 0xF7, 0xF8))
}
#[allow(non_snake_case)]
#[inline]
pub fn NAV_DIM() -> Color32 {
    pick(Color32::from_rgb(0x74, 0x7C, 0x86), Color32::from_rgb(0x8D, 0x93, 0x9B))
}

/// Rounding used for cards and for controls.
pub const CARD_ROUND: f32 = 4.0;
pub const CONTROL_ROUND: f32 = 4.0;

pub fn status_color(s: Status) -> Color32 {
    match s {
        Status::Ok => GREEN(),
        Status::Warning => AMBER(),
        Status::Critical => RED(),
        Status::Na => DIM(),
    }
}

/// The heavier text face: titles, section headings, the active tab.
pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("semibold".into())
}

/// The operating system's interface font pair (regular, semibold), read
/// from the system at start-up — nothing is bundled. egui's own fonts stay
/// behind them for any glyph the system font lacks.
fn system_fonts() -> Option<(egui::FontData, egui::FontData)> {
    let load = |path: &str, index: u32| -> Option<egui::FontData> {
        let bytes = std::fs::read(path).ok()?;
        let mut f = egui::FontData::from_owned(bytes);
        f.index = index;
        Some(f)
    };
    let pairs: &[((&str, u32), (&str, u32))] = if cfg!(target_os = "macos") {
        &[(
            ("/System/Library/Fonts/HelveticaNeue.ttc", 0),
            ("/System/Library/Fonts/HelveticaNeue.ttc", 10), // Medium
        )]
    } else if cfg!(target_os = "windows") {
        &[(("C:\\Windows\\Fonts\\segoeui.ttf", 0), ("C:\\Windows\\Fonts\\seguisb.ttf", 0))]
    } else {
        &[
            (
                ("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", 0),
                ("/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf", 0),
            ),
            (
                ("/usr/share/fonts/noto/NotoSans-Regular.ttf", 0),
                ("/usr/share/fonts/noto/NotoSans-SemiBold.ttf", 0),
            ),
            (
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 0),
            ),
        ]
    };
    pairs.iter().find_map(|(r, b)| Some((load(r.0, r.1)?, load(b.0, b.1)?)))
}

#[allow(non_snake_case)]
fn CJK_Y_OFFSET() -> f32 {
    std::env::var("IPMI_CJK_Y").ok().and_then(|v| v.parse().ok()).unwrap_or(0.14)
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut semibold_list = fallback.clone();
    if let Some((regular, medium)) = system_fonts() {
        fonts.font_data.insert("system".into(), regular);
        fonts.font_data.insert("system-semibold".into(), medium);
        if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            list.insert(0, "system".into());
        }
        semibold_list.insert(0, "system-semibold".into());
    }
    // Inter (SIL Open Font License, assets/fonts/Inter-LICENSE.txt) comes
    // first on every platform: a UI face with a real SemiBold, so text looks
    // the same on macOS, Windows and Linux. The system font stays behind it
    // for characters Inter lacks.
    fonts.font_data.insert(
        "inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
    );
    if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        list.insert(0, "inter".into());
    }
    semibold_list.insert(0, "inter-semibold".into());
    // Japanese or Chinese characters, behind the Latin faces.
    if let Some((mut regular, mut bold)) = crate::i18n::cjk_fonts(crate::i18n::current()) {
        // CJK fonts sit higher on the line than Inter: move them down so
        // mixed text ("IPMI デバイス") shares one baseline.
        let tweak = egui::FontTweak { y_offset_factor: CJK_Y_OFFSET(), ..Default::default() };
        regular.tweak = tweak;
        if let Some(b) = bold.as_mut() {
            b.tweak = tweak;
        }
        let has_bold = bold.is_some();
        fonts.font_data.insert("cjk".into(), regular);
        if let Some(b) = bold {
            fonts.font_data.insert("cjk-bold".into(), b);
        }
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push("cjk".into());
            }
        }
        semibold_list.push(if has_bold { "cjk-bold" } else { "cjk" }.into());
    }
    fonts.families.insert(semibold(), semibold_list);
    ctx.set_fonts(fonts);
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    apply_visuals(ctx);
}

/// Builds the widget look from the current palette (light or dark).
pub fn apply_visuals(ctx: &egui::Context) {
    let dark = is_dark();
    let mut style = (*ctx.style()).clone();
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let control_fill = pick(Color32::from_rgb(0xF1, 0xF2, 0xF4), Color32::from_rgb(0x3A, 0x3C, 0x41));
    let shadow = if dark { 110 } else { 40 };
    let r = egui::Rounding::same(CONTROL_ROUND);
    v.panel_fill = BG();
    v.window_fill = WHITE();
    v.faint_bg_color = HEADER();
    v.extreme_bg_color = WHITE();
    v.override_text_color = Some(TEXT());
    v.window_stroke = Stroke::new(1.0_f32, BORDER());
    v.window_rounding = egui::Rounding::same(8.0);
    v.window_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(shadow),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 4.0),
        blur: 14.0,
        spread: 0.0,
        color: Color32::from_black_alpha(shadow - 10),
    };
    v.menu_rounding = egui::Rounding::same(6.0);
    // Text selection and selected items: a light tint with dark-blue text,
    // so selected text stays readable (a solid blue made it vanish).
    v.selection.bg_fill = SELECTION();
    v.selection.stroke = Stroke::new(1.0_f32, LINK_ON());
    v.hyperlink_color = LINK();
    v.widgets.noninteractive.bg_fill = WHITE();
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER());
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT());
    v.widgets.noninteractive.rounding = r;
    // Controls keep their text colour in every state; hover and press only
    // shade the surface (blue text on hover read as a link, and the blue
    // outlines made menus flicker between boxes).
    v.widgets.inactive.bg_fill = control_fill;
    v.widgets.inactive.weak_bg_fill = WHITE();
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, CONTROL_BORDER());
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT());
    v.widgets.inactive.rounding = r;
    v.widgets.inactive.expansion = 0.0;
    // Desktop push buttons do not light up under the pointer; only a
    // press shades them.
    v.widgets.hovered.bg_fill = control_fill;
    v.widgets.hovered.weak_bg_fill = WHITE();
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, CONTROL_BORDER());
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT());
    v.widgets.hovered.rounding = r;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.bg_fill = PRESSED();
    v.widgets.active.weak_bg_fill = PRESSED();
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, CONTROL_BORDER_STRONG());
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT());
    v.widgets.active.rounding = r;
    v.widgets.active.expansion = 0.0;
    // An open menu's button looks hovered, not pressed.
    v.widgets.open = v.widgets.hovered;
    v.widgets.open.bg_fill = PRESSED();
    v.widgets.open.weak_bg_fill = PRESSED();
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = egui::Rounding::same(5.0);
    }
    v.widgets.open.bg_stroke = Stroke::NONE;
    v.striped = true;
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    // Desktop control sizes: 22-point push buttons and fields.
    style.spacing.button_padding = Vec2::new(10.0, 3.0);
    style.spacing.interact_size = Vec2::new(40.0, 22.0);
    style.spacing.indent = 16.0;
    style.spacing.window_margin = egui::Margin::same(16.0);
    style.spacing.menu_margin = egui::Margin::same(6.0);
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style.text_styles = [
        (egui::TextStyle::Body, FontId::proportional(13.0)),
        (egui::TextStyle::Button, FontId::proportional(13.0)),
        (egui::TextStyle::Small, FontId::proportional(11.5)),
        (egui::TextStyle::Heading, FontId::new(18.0, semibold())),
        (egui::TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    // The same look whatever egui thinks the system theme is; the app
    // picks light or dark itself.
    ctx.set_style_of(egui::Theme::Light, style.clone());
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// A white rounded card with a soft shadow.
pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(PANEL())
        .stroke(Stroke::new(1.0_f32, BORDER()))
        .rounding(egui::Rounding::same(CARD_ROUND))
}

/// A titled group box, as desktop settings panes draw them: the title
/// above, the content in a lightly filled rounded box.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = (ui.available_width() - 2.0).max(80.0);
    let mut out: Option<R> = None;
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.label(RichText::new(title).size(12.5).family(semibold()).color(TEXT()));
        ui.add_space(4.0);
        egui::Frame::none()
            .fill(GROUP_FILL())
            .stroke(Stroke::new(1.0_f32, GROUP_LINE()))
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::same(10.0_f32))
            .show(ui, |ui| {
                ui.set_width(width - 22.0);
                out = Some(add(ui));
            });
        ui.add_space(8.0);
    });
    out.expect("section body always runs")
}

/// A segmented control (the desktop way to switch views): a grey track
/// with the chosen segment raised in white. Returns the segment clicked.
pub fn segmented(ui: &mut Ui, items: &[(&str, bool)], selected: usize) -> Option<usize> {
    let h = 24.0;
    let avail = ui.available_width();
    let n = items.len().max(1) as f32;
    let lay = |size: f32| -> Vec<_> {
        items.iter().map(|(t, _)| ui.painter().layout_no_wrap(t.to_string(), FontId::proportional(size), TEXT())).collect()
    };
    // Longer names (Japanese, Chinese, a narrow window) get slightly
    // smaller text rather than running off the edge.
    let mut galleys = lay(12.5);
    let width = |g: &[std::sync::Arc<egui::Galley>]| g.iter().map(|g| g.size().x).sum::<f32>();
    let room = avail - 10.0 * n - 4.0;
    if width(&galleys) > room {
        let size = (12.5 * room / width(&galleys)).clamp(10.0, 12.5);
        galleys = lay(size);
    }
    let text_w: f32 = width(&galleys);
    let pad = ((avail - text_w - 4.0) / (2.0 * n)).clamp(5.0, 13.0);
    let total = text_w + pad * 2.0 * n + 4.0;
    let (row, _) = ui.allocate_exact_size(Vec2::new(avail, h), egui::Sense::hover());
    let track = Rect::from_center_size(row.center(), Vec2::new(total.min(avail), h));
    let p = ui.painter().clone();
    p.rect_filled(track, egui::Rounding::same(6.0), Color32::from_black_alpha(16));
    let mut x = track.left() + 2.0;
    let mut clicked = None;
    for (i, ((_, enabled), g)) in items.iter().zip(galleys).enumerate() {
        let w = g.size().x + pad * 2.0;
        let seg = Rect::from_min_size(egui::pos2(x, track.top() + 2.0), Vec2::new(w, h - 4.0));
        let sense = if *enabled { egui::Sense::click() } else { egui::Sense::hover() };
        let r = ui.interact(seg, ui.id().with(("segmented", i)), sense);
        if i == selected {
            p.rect_filled(seg.translate(Vec2::new(0.0, 0.5)), egui::Rounding::same(4.5), Color32::from_black_alpha(30));
            p.rect_filled(seg, egui::Rounding::same(4.5), WHITE());
        } else {
            if r.is_pointer_button_down_on() && *enabled {
                p.rect_filled(seg, egui::Rounding::same(4.5), Color32::from_black_alpha(14));
            }
            // A divider between two unselected neighbours.
            if i > 0 && i - 1 != selected {
                p.vline(x - 0.5, (seg.top() + 4.0)..=(seg.bottom() - 4.0), Stroke::new(1.0_f32, Color32::from_black_alpha(28)));
            }
        }
        let col = if !*enabled { DISABLED() } else { TEXT() };
        p.galley(seg.center() - g.size() / 2.0, g, col);
        if r.clicked() && *enabled && i != selected {
            clicked = Some(i);
        }
        let r = if *enabled { r } else { r.on_hover_text(t("Sign in first")) };
        let _ = r;
        x += w;
    }
    clicked
}

/// A text tab with an underline when selected: the one tab style used for
/// the session pages and Group Management.
pub fn underline_tab(ui: &mut Ui, text: &str, on: bool, enabled: bool) -> Response {
    let family = if on { semibold() } else { egui::FontFamily::Proportional };
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::new(13.0, family), TEXT());
    let size = Vec2::new(galley.size().x + 8.0, 30.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(size, sense);
    let color = if !enabled {
        DISABLED()
    } else if on {
        SELECT()
    } else if r.hovered() {
        TEXT()
    } else {
        DIM()
    };
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    if on {
        ui.painter().rect_filled(
            Rect::from_min_max(
                egui::pos2(rect.left() + 2.0, rect.bottom() - 1.0),
                egui::pos2(rect.right() - 2.0, rect.bottom() + 1.0),
            ),
            0.0,
            SELECT(),
        );
    }
    r
}

/// A neutral outlined tag ("Sample data").
pub fn tag(ui: &mut Ui, text: &str) -> Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, DIM());
    let size = galley.size() + Vec2::new(12.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_stroke(rect, egui::Rounding::same(3.0), Stroke::new(1.0_f32, BORDER()));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, DIM());
    resp
}

/// Two-column key/value line, label dimmed on the left.
/// Width of the label column in every settings form, so labels, fields
/// and buttons line up from one box to the next.
pub const FORM_LABEL_W: f32 = 150.0;

/// A form label: right-aligned in the label column.
pub fn form_label(ui: &mut Ui, text: &str) {
    ui.add_sized(
        [FORM_LABEL_W, 22.0],
        egui::Label::new(RichText::new(text).color(DIM())).halign(egui::Align::RIGHT),
    );
}

/// Skips the label column (for rows of buttons under a field).
pub fn form_indent(ui: &mut Ui) {
    ui.add_space(FORM_LABEL_W + ui.spacing().item_spacing.x);
}

/// Two boxes side by side with the same height (the taller one's, from the
/// last frame) and their titles on one line.
pub fn section_pair(
    ui: &mut Ui,
    id: &str,
    left_title: &str,
    left: impl FnOnce(&mut Ui),
    right_title: &str,
    right: impl FnOnce(&mut Ui),
) {
    let key = ui.id().with(("section-pair", id));
    let want: f32 = ui.ctx().data(|d| d.get_temp(key)).unwrap_or(0.0);
    let gap = 12.0;
    let col_w = ((ui.available_width() - gap) / 2.0).floor();
    let mut tallest = 0.0_f32;
    ui.horizontal_top(|ui| {
        let normal_gap = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, (title, body)) in [(left_title, Box::new(left) as Box<dyn FnOnce(&mut Ui)>), (right_title, Box::new(right))]
            .into_iter()
            .enumerate()
        {
            if i == 1 {
                ui.add_space(gap);
            }
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = normal_gap;
                    ui.set_width(col_w);
                    section(ui, title, |ui| {
                        let h = ui.scope(|ui| body(ui)).response.rect.height();
                        tallest = tallest.max(h);
                        // Pad the shorter box down to the taller one.
                        ui.add_space((want - h).max(0.0));
                    });
                },
            );
        }
    });
    if (tallest - want).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(key, tallest));
        ui.ctx().request_repaint();
    }
}

pub fn kv(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        form_label(ui, label);
        ui.label(RichText::new(value).color(TEXT()));
    });
}

/// Small green tick / red cross / grey dash used in the user table.
pub fn mark(ui: &mut Ui, kind: Status) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
    let c = rect.center();
    let p = ui.painter();
    match kind {
        Status::Ok => {
            p.circle_filled(c, 7.5, GREEN());
            p.line_segment(
                [c + Vec2::new(-3.0, 0.0), c + Vec2::new(-0.8, 2.6)],
                Stroke::new(1.6_f32, Color32::WHITE),
            );
            p.line_segment(
                [c + Vec2::new(-0.8, 2.6), c + Vec2::new(3.2, -2.6)],
                Stroke::new(1.6_f32, Color32::WHITE),
            );
        }
        Status::Critical => {
            p.circle_filled(c, 7.5, RED());
            p.line_segment(
                [c + Vec2::new(-2.6, -2.6), c + Vec2::new(2.6, 2.6)],
                Stroke::new(1.6_f32, Color32::WHITE),
            );
            p.line_segment(
                [c + Vec2::new(2.6, -2.6), c + Vec2::new(-2.6, 2.6)],
                Stroke::new(1.6_f32, Color32::WHITE),
            );
        }
        _ => {
            p.circle_stroke(c, 7.0, Stroke::new(1.0_f32, TRACK()));
            p.line_segment(
                [c + Vec2::new(-3.0, 0.0), c + Vec2::new(3.0, 0.0)],
                Stroke::new(1.4_f32, DIM()),
            );
        }
    }
    resp
}

/// A rounded on/off switch.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let size = Vec2::new(34.0, 20.0);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let t = ui.ctx().animate_bool(resp.id, *on);
        let off = TRACK();
        let fill = lerp_color(off, SELECT(), t);
        ui.painter().rect_filled(rect, egui::Rounding::same(10.0), fill);
        let knob_x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
        ui.painter().circle_filled(egui::pos2(knob_x, rect.center().y), 7.5, Color32::WHITE);
        if resp.clicked() {
            *on = !*on;
            changed = true;
        }
        ui.label(RichText::new(label).color(TEXT()).size(12.5));
    });
    changed
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Colour stops along a gauge's sweep, by sensor kind: cool cyan for fans,
/// violet for voltages, a heat ramp for temperatures.
/// The colour a sensor kind is drawn in (its gauge's low end).
pub fn kind_colour(kind: crate::model::Kind) -> Color32 {
    let [r, g, b] = gauge_stops(kind)[0].1;
    Color32::from_rgb(r, g, b)
}

fn gauge_stops(kind: crate::model::Kind) -> &'static [(f32, [u8; 3])] {
    use crate::model::Kind;
    match kind {
        Kind::Fan => &[(0.0, [0x4A, 0x8F, 0xB8]), (1.0, [0x5F, 0xA8, 0xC2])],
        Kind::Voltage => &[(0.0, [0x6E, 0x74, 0xC4]), (1.0, [0x93, 0x82, 0xC9])],
        Kind::Temp => &[
            (0.0, [0x4E, 0x9E, 0x7A]),
            (0.45, [0x8F, 0xAA, 0x5A]),
            (0.7, [0xC9, 0x98, 0x4E]),
            (1.0, [0xC4, 0x63, 0x5B]),
        ],
        Kind::Power | Kind::Current => &[(0.0, [0xC2, 0x93, 0x52]), (1.0, [0xC7, 0x7E, 0x4E])],
        Kind::Other => &[(0.0, [0x5A, 0x82, 0xC0]), (1.0, [0x6E, 0x95, 0xC8])],
    }
}

fn ramp(stops: &[(f32, [u8; 3])], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (w[0], w[1]);
        if t <= t1 {
            let k = ((t - t0) / (t1 - t0).max(1e-4)).clamp(0.0, 1.0);
            return lerp_color(Color32::from_rgb(c0[0], c0[1], c0[2]), Color32::from_rgb(c1[0], c1[1], c1[2]), k);
        }
    }
    let c = stops.last().map(|s| s.1).unwrap_or([0x80, 0x80, 0x80]);
    Color32::from_rgb(c[0], c[1], c[2])
}

/// A ring gauge: a 270° track with tick marks and the warning / critical
/// limits marked on the rim; the reading sweeps in along a colour ramp with a
/// soft glow and a bright tip. Warnings turn the ring amber, critical red and
/// pulsing. The value sits in the middle, the limits and the name underneath.
pub fn gauge(ui: &mut Ui, s: &Sensor, diameter: f32) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(diameter, diameter + 14.0), egui::Sense::hover());
    let dial = Rect::from_min_size(rect.min, Vec2::splat(diameter));
    let center = dial.center() + Vec2::new(0.0, 2.0);
    let radius = diameter * 0.36;
    let ctx = ui.ctx().clone();
    let p = ui.painter();
    let dark = is_dark();
    let st = s.status();
    let width = (diameter * 0.085).max(5.5);

    let start = 135.0_f32;
    let sweep = 270.0_f32;
    let at = |deg: f32, r: f32| {
        let a = deg.to_radians();
        center + Vec2::new(a.cos(), a.sin()) * r
    };
    let arc = |from: f32, to: f32, r: f32| -> Vec<egui::Pos2> {
        let n = ((96.0 * (to - from).abs() / sweep).ceil().max(1.0)) as usize;
        (0..=n).map(|i| at(from + (to - from) * i as f32 / n as f32, r)).collect()
    };
    let span = (s.scale_max - s.scale_min).max(0.001);
    let frac_of = |v: f32| ((v - s.scale_min) / span).clamp(0.0, 1.0);

    // Track.
    let track = if s.na { GAUGE_BG().gamma_multiply(0.6) } else { GAUGE_BG() };
    p.add(egui::Shape::line(arc(start, start + sweep, radius), Stroke::new(width, track)));

    // Minor ticks just outside the track.
    let tick_in = radius + width * 0.5 + 2.0;
    let tick_col = if dark { Color32::from_white_alpha(38) } else { Color32::from_black_alpha(40) };
    for i in 0..=18 {
        let d = start + sweep * i as f32 / 18.0;
        let len = if i % 6 == 0 { 4.0 } else { 2.0 };
        p.line_segment([at(d, tick_in), at(d, tick_in + len)], Stroke::new(1.0, tick_col));
    }
    // Limits on the rim: amber for warning, red for critical.
    for (v, c) in [
        (s.low_warn, AMBER()),
        (s.high_warn, AMBER()),
        (s.low_crit, RED()),
        (s.high_crit, RED()),
    ] {
        if let Some(v) = v {
            if v > s.scale_min && v < s.scale_max {
                let d = start + sweep * frac_of(v);
                p.line_segment([at(d, tick_in - 1.0), at(d, tick_in + 5.0)], Stroke::new(2.0, c));
            }
        }
    }

    // The reading: sweeps in the first time it is drawn, then glides to new values.
    let target = if s.na { 0.0 } else { frac_of(s.reading) };
    let id = resp.id.with("gauge-frac");
    let intro_id = resp.id.with("gauge-intro");
    let now = ctx.input(|i| i.time);
    let born = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(intro_id, || now));
    let intro = ((now - born) / 0.9).clamp(0.0, 1.0) as f32;
    let intro = 1.0 - (1.0 - intro).powi(3);
    let shown = ctx.animate_value_with_time(id, target, 0.5) * intro;
    if intro < 1.0 {
        ctx.request_repaint();
    }

    if shown > 0.002 {
        let stops = gauge_stops(s.kind);
        let pulse = if st == Status::Critical {
            ctx.request_repaint();
            0.55 + 0.45 * ((now * 4.0).sin() as f32 * 0.5 + 0.5)
        } else {
            1.0
        };
        let colour_at = |t: f32| match st {
            Status::Warning => AMBER(),
            Status::Critical => RED(),
            _ => ramp(stops, t),
        };
        let end = start + sweep * shown;
        let segs = ((96.0 * shown).ceil() as usize).max(2);
        // Glow underneath: two wide, faint passes.
        let glow = if dark { [0.04, 0.07] } else { [0.0, 0.04] };
        for (k, (w, a)) in [(width * 2.6, glow[0]), (width * 1.7, glow[1])].into_iter().enumerate() {
            let _ = k;
            for i in 0..segs {
                let t0 = shown * i as f32 / segs as f32;
                let t1 = shown * (i + 1) as f32 / segs as f32;
                let c = colour_at(t1).gamma_multiply(a * pulse);
                p.line_segment([at(start + sweep * t0, radius), at(start + sweep * t1, radius)], Stroke::new(w, c));
            }
        }
        // The arc itself, coloured along the ramp.
        for i in 0..segs {
            let t0 = shown * i as f32 / segs as f32;
            let t1 = shown * (i + 1) as f32 / segs as f32;
            p.line_segment(
                [at(start + sweep * t0, radius), at(start + sweep * t1, radius)],
                Stroke::new(width, colour_at(t1)),
            );
        }
        // Round caps and a bright tip.
        p.circle_filled(at(start, radius), width / 2.0, colour_at(0.0));
        let tip = at(end, radius);
        let tip_col = colour_at(shown);
        p.circle_filled(tip, width * 0.85, tip_col.gamma_multiply(0.12 * pulse));
        p.circle_filled(tip, width / 2.0 + 0.5, tip_col);
        p.circle_filled(tip, width * 0.18, Color32::from_white_alpha(170));
    }

    // Value in the middle. A temperature ("47.0C/117F") shows Celsius
    // large with Fahrenheit small under it, so both stay readable.
    let value = s.display();
    let value_col = match st {
        Status::Warning => AMBER(),
        Status::Critical => RED(),
        Status::Na => DIM(),
        Status::Ok => TEXT(),
    };
    let (main, sub) = match value.split_once('/').filter(|_| !s.na) {
        Some((a, b)) => (a.to_string(), Some(b.to_string())),
        None => (value.clone(), None),
    };
    let chars = main.chars().count().max(1) as f32;
    let size = (diameter * 0.18).min(radius * 1.55 / (chars * 0.56)).clamp(9.0, 16.5);
    let main_at = if sub.is_some() { center - Vec2::new(0.0, 4.0) } else { center };
    p.text(
        main_at,
        egui::Align2::CENTER_CENTER,
        main,
        FontId::new(size, semibold()),
        value_col,
    );
    if let Some(sub) = sub {
        p.text(
            center + Vec2::new(0.0, size * 0.75),
            egui::Align2::CENTER_CENTER,
            sub,
            FontId::proportional(9.5),
            DIM(),
        );
    }
    let (lo, hi) = s.marks();
    if !(lo.is_empty() && hi.is_empty()) {
        p.text(
            center + Vec2::new(0.0, radius + 2.0),
            egui::Align2::CENTER_CENTER,
            match (lo.is_empty(), hi.is_empty()) {
                (true, _) => format!("max {hi}"),
                (_, true) => format!("min {lo}"),
                _ => format!("{lo} – {hi}"),
            },
            FontId::proportional(10.0),
            DIM(),
        );
    }
    p.text(
        egui::pos2(rect.center().x, rect.bottom() - 7.0),
        egui::Align2::CENTER_CENTER,
        &s.name,
        FontId::new(11.5, semibold()),
        TEXT(),
    );
    resp.on_hover_text(s.sdr_note());
}

pub fn field(ui: &mut Ui, label: &str, value: &mut String, width: f32) -> Response {
    ui.horizontal(|ui| {
        ui.add_sized(
            [150.0, 22.0],
            egui::Label::new(RichText::new(label).color(DIM())).halign(egui::Align::RIGHT),
        );
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(width)
                .margin(egui::Margin::symmetric(8.0, 4.0))
                .font(FontId::proportional(13.0)),
        )
    })
    .inner
}

pub fn read_only(ui: &mut Ui, label: &str, value: &str, width: f32) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [150.0, 22.0],
            egui::Label::new(RichText::new(label).color(DIM())).halign(egui::Align::RIGHT),
        );
        let mut v = value.to_string();
        ui.add_enabled(
            false,
            egui::TextEdit::singleline(&mut v)
                .desired_width(width)
                .margin(egui::Margin::symmetric(8.0, 4.0))
                .font(FontId::proportional(13.0)),
        );
    });
}

/// Icon-ish toolbar button: a glyph with a hover title.
pub fn tool_button(ui: &mut Ui, glyph: &str, tip: &str, color: Color32) -> Response {
    ghost_button(ui, RichText::new(glyph).size(13.0).color(color)).on_hover_text(tip)
}

/// The product mark for the sidebar: a rounded accent tile with a small
/// server glyph, and the name beside it.
pub fn logo(ui: &mut Ui, _size: f32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, egui::Rounding::same(6.0), Color32::from_rgb(0x23, 0x28, 0x2E));
        // Two stacked "server" bars with status lights.
        for k in 0..2 {
            let y = rect.top() + 9.0 + k as f32 * 8.0;
            let bar = Rect::from_min_size(egui::pos2(rect.left() + 7.0, y), Vec2::new(16.0, 5.0));
            p.rect_filled(bar, egui::Rounding::same(1.5), Color32::from_white_alpha(230));
            p.circle_filled(egui::pos2(bar.right() - 3.0, bar.center().y), 1.2, GREEN());
        }
        ui.add_space(4.0);
        ui.label(RichText::new(t("BMC Studio")).size(15.0).family(semibold()).color(NAV_STRONG()));
    });
}

/// Menus, submenus and combo-box lists: roomy items, a visible hover and
/// no outline boxes. Call first thing inside the menu's closure.
pub fn menu_style(ui: &mut Ui) {
    let st = ui.style_mut();
    st.spacing.button_padding = Vec2::new(10.0, 4.0);
    st.spacing.item_spacing.y = 2.0;
    let w = &mut st.visuals.widgets;
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.bg_stroke = Stroke::NONE;
        s.rounding = egui::Rounding::same(4.0);
        s.expansion = 0.0;
        s.fg_stroke = Stroke::new(1.0_f32, TEXT());
    }
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    // The item under the pointer: accent colour, white text, like a system
    // menu.
    w.hovered.weak_bg_fill = SELECT();
    w.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    w.active.weak_bg_fill = LINK_ON();
    w.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    w.open.weak_bg_fill = SELECT();
    w.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    st.visuals.selection.bg_fill = SELECTION();
    ui.set_min_width(200.0);
}

/// A borderless text button that still shows hover and press (egui's
/// `frame(false)` buttons give no feedback at all).
pub fn ghost_button(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            s.bg_stroke = Stroke::NONE;
            s.rounding = egui::Rounding::same(4.0);
        }
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.hovered.weak_bg_fill = HOVER();
        w.active.weak_bg_fill = PRESSED();
        ui.add(egui::Button::new(text).frame(true))
    })
    .inner
}
