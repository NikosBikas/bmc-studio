//! A small set of line icons drawn with the painter (no image files, no
//! icon font): 16-unit artboards, 1.5-unit strokes, rounded ends — the
//! common look of professional desktop toolbars. Everything here is drawn
//! from scratch for this app.

use eframe::egui::{self, pos2, Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Refresh,
    Stop,
    Fullscreen,
    Camera,
    ZoomIn,
    ZoomOut,
    Fit,
    Keyboard,
    Clipboard,
    Copy,
    Window,
    Dock,
    Power,
    Mouse,
    Pause,
    Play,
    Eye,
    Lock,
    Command,
    Info,
    Chevron,
    Monitor,
    Gauge,
    List,
    Users,
    Terminal,
    Disc,
    Settings,
    Chip,
    Plus,
    Search,
    Minus,
    Appearance,
    Close,
    Record,
}

/// Maps the 16-unit artboard onto `rect`.
struct Pen<'a> {
    p: &'a Painter,
    o: Pos2,
    k: f32,
    s: Stroke,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.o.x + x * self.k, self.o.y + y * self.k)
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::line(v, self.s));
    }
    fn closed(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(Shape::closed_line(v, self.s));
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let rc = Rect::from_min_max(self.pt(x, y), self.pt(x + w, y + h));
        self.p.rect_stroke(rc, egui::Rounding::same(r * self.k), self.s);
    }
    fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let rc = Rect::from_min_max(self.pt(x, y), self.pt(x + w, y + h));
        self.p.rect_filled(rc, egui::Rounding::same(r * self.k), self.s.color);
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.p.circle_stroke(self.pt(x, y), r * self.k, self.s);
    }
    fn dot(&self, x: f32, y: f32, r: f32) {
        self.p.circle_filled(self.pt(x, y), r * self.k, self.s.color);
    }
    /// Arc around (cx, cy), angles in degrees (0 = right, clockwise).
    fn arc(&self, cx: f32, cy: f32, r: f32, from: f32, to: f32) {
        let n = (((to - from).abs() / 10.0).ceil() as usize).max(2);
        let v: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                self.pt(cx + a.cos() * r, cy + a.sin() * r)
            })
            .collect();
        self.p.add(Shape::line(v, self.s));
    }
    fn caps(&self, pts: &[(f32, f32)]) {
        // Round the ends of open lines.
        for &(x, y) in pts {
            self.dot(x, y, self.s.width / self.k / 2.0);
        }
    }
}

/// Draws `icon` centred in `rect`.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height());
    let k = side / 16.0;
    let o = rect.center() - Vec2::splat(side / 2.0);
    let pen = Pen { p, o, k, s: Stroke::new((1.5 * k).max(1.2), color) };
    match icon {
        Icon::Refresh => {
            // A clockwise arc with an arrowhead at its end (it read as a
            // power symbol with the old open-top shape).
            pen.arc(8.0, 8.0, 5.2, 10.0, 290.0);
            let a = 290.0_f32.to_radians();
            let end = (8.0 + a.cos() * 5.2, 8.0 + a.sin() * 5.2);
            let tan = (-a.sin(), a.cos());
            let nor = (a.cos(), a.sin());
            let tri = [
                pen.pt(end.0 + tan.0 * 2.6, end.1 + tan.1 * 2.6),
                pen.pt(end.0 + nor.0 * 2.3, end.1 + nor.1 * 2.3),
                pen.pt(end.0 - nor.0 * 2.3, end.1 - nor.1 * 2.3),
            ];
            p.add(Shape::convex_polygon(tri.to_vec(), color, Stroke::NONE));
        }
        Icon::Stop => {
            pen.rect(3.0, 3.0, 10.0, 10.0, 2.0);
        }
        Icon::Fullscreen => {
            pen.line(&[(2.5, 6.0), (2.5, 2.5), (6.0, 2.5)]);
            pen.line(&[(10.0, 2.5), (13.5, 2.5), (13.5, 6.0)]);
            pen.line(&[(13.5, 10.0), (13.5, 13.5), (10.0, 13.5)]);
            pen.line(&[(6.0, 13.5), (2.5, 13.5), (2.5, 10.0)]);
        }
        Icon::Camera => {
            pen.closed(&[(1.8, 5.0), (4.8, 5.0), (6.0, 3.2), (10.0, 3.2), (11.2, 5.0), (14.2, 5.0), (14.2, 13.0), (1.8, 13.0)]);
            pen.circle(8.0, 8.8, 2.6);
        }
        Icon::ZoomIn | Icon::ZoomOut | Icon::Search => {
            pen.circle(7.0, 7.0, 4.6);
            pen.line(&[(10.4, 10.4), (14.0, 14.0)]);
            if icon != Icon::Search {
                pen.line(&[(4.8, 7.0), (9.2, 7.0)]);
            }
            if icon == Icon::ZoomIn {
                pen.line(&[(7.0, 4.8), (7.0, 9.2)]);
            }
        }
        Icon::Fit => {
            pen.rect(2.0, 3.0, 12.0, 10.0, 1.5);
            pen.line(&[(5.0, 8.0), (11.0, 8.0)]);
            pen.line(&[(6.6, 6.4), (5.0, 8.0), (6.6, 9.6)]);
            pen.line(&[(9.4, 6.4), (11.0, 8.0), (9.4, 9.6)]);
        }
        Icon::Keyboard => {
            pen.rect(1.5, 4.0, 13.0, 8.5, 1.5);
            for (i, y) in [6.4_f32, 8.4].iter().enumerate() {
                for j in 0..5 {
                    let x = 4.0 + j as f32 * 2.0 + if i == 1 { 1.0 } else { 0.0 };
                    if i == 1 && j == 4 {
                        continue;
                    }
                    pen.dot(x, *y, 0.55);
                }
            }
            pen.line(&[(5.5, 10.5), (10.5, 10.5)]);
        }
        Icon::Clipboard => {
            pen.rect(3.0, 3.0, 10.0, 11.5, 1.5);
            pen.fill_rect(5.8, 1.6, 4.4, 2.6, 1.0);
            pen.line(&[(5.5, 8.0), (10.5, 8.0)]);
            pen.line(&[(5.5, 10.8), (9.0, 10.8)]);
        }
        Icon::Copy => {
            pen.rect(5.0, 5.0, 9.0, 9.0, 1.5);
            pen.line(&[(11.0, 3.0), (11.0, 2.5), (2.5, 2.5), (2.5, 11.0), (3.0, 11.0)]);
        }
        Icon::Window => {
            pen.rect(1.8, 3.0, 12.4, 10.0, 1.5);
            pen.line(&[(1.8, 5.8), (14.2, 5.8)]);
            pen.dot(3.8, 4.4, 0.5);
            pen.dot(5.4, 4.4, 0.5);
        }
        Icon::Dock => {
            pen.rect(1.8, 3.0, 12.4, 10.0, 1.5);
            pen.line(&[(6.0, 3.0), (6.0, 13.0)]);
            pen.line(&[(9.5, 6.5), (11.5, 8.0), (9.5, 9.5)]);
        }
        Icon::Power => {
            pen.arc(8.0, 8.8, 5.2, -50.0, 230.0);
            pen.line(&[(8.0, 2.0), (8.0, 7.6)]);
            pen.caps(&[(8.0, 2.0), (8.0, 7.6)]);
        }
        Icon::Mouse => {
            pen.rect(4.5, 2.0, 7.0, 12.0, 3.5);
            pen.line(&[(8.0, 2.4), (8.0, 6.0)]);
        }
        Icon::Pause => {
            pen.fill_rect(4.0, 3.0, 2.6, 10.0, 0.8);
            pen.fill_rect(9.4, 3.0, 2.6, 10.0, 0.8);
        }
        Icon::Play => {
            let v = [pen.pt(4.5, 2.8), pen.pt(13.0, 8.0), pen.pt(4.5, 13.2)];
            p.add(Shape::convex_polygon(v.to_vec(), color, Stroke::NONE));
        }
        Icon::Eye => {
            pen.arc(8.0, 13.0, 8.0, 210.0, 330.0);
            pen.arc(8.0, 3.0, 8.0, 30.0, 150.0);
            pen.circle(8.0, 8.0, 2.2);
        }
        Icon::Lock => {
            pen.rect(3.0, 7.0, 10.0, 7.0, 1.5);
            pen.arc(8.0, 7.0, 3.0, 180.0, 360.0);
            pen.dot(8.0, 10.5, 0.9);
        }
        Icon::Command => {
            pen.rect(5.5, 5.5, 5.0, 5.0, 0.0);
            pen.arc(4.0, 4.0, 1.6, 0.0, 270.0);
            pen.arc(12.0, 4.0, 1.6, -90.0, 180.0);
            pen.arc(4.0, 12.0, 1.6, 90.0, 360.0);
            pen.arc(12.0, 12.0, 1.6, 180.0, 450.0);
        }
        Icon::Info => {
            pen.circle(8.0, 8.0, 6.2);
            pen.line(&[(8.0, 7.2), (8.0, 11.2)]);
            pen.dot(8.0, 5.0, 0.9);
        }
        Icon::Chevron => {
            pen.line(&[(4.5, 6.5), (8.0, 10.0), (11.5, 6.5)]);
        }
        Icon::Monitor => {
            pen.rect(1.8, 2.5, 12.4, 8.5, 1.5);
            pen.line(&[(8.0, 11.0), (8.0, 13.5)]);
            pen.line(&[(5.0, 13.5), (11.0, 13.5)]);
        }
        Icon::Gauge => {
            pen.arc(8.0, 9.5, 5.8, 150.0, 390.0);
            pen.line(&[(8.0, 9.5), (10.8, 6.3)]);
            pen.dot(8.0, 9.5, 1.1);
        }
        Icon::List => {
            for y in [4.0_f32, 8.0, 12.0] {
                pen.dot(3.0, y, 0.9);
                pen.line(&[(5.8, y), (13.5, y)]);
            }
        }
        Icon::Users => {
            pen.circle(6.0, 5.5, 2.4);
            pen.arc(6.0, 13.5, 4.5, 200.0, 340.0);
            pen.arc(11.2, 5.8, 2.0, -100.0, 100.0);
            pen.arc(11.0, 13.5, 3.8, 250.0, 340.0);
        }
        Icon::Terminal => {
            pen.rect(1.8, 2.5, 12.4, 11.0, 1.5);
            pen.line(&[(4.5, 6.0), (6.8, 8.0), (4.5, 10.0)]);
            pen.line(&[(8.5, 10.4), (11.5, 10.4)]);
        }
        Icon::Disc => {
            pen.circle(8.0, 8.0, 6.0);
            pen.circle(8.0, 8.0, 1.6);
        }
        Icon::Settings => {
            pen.circle(8.0, 8.0, 2.2);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let (c, s) = (a.cos(), a.sin());
                pen.line(&[(8.0 + c * 4.4, 8.0 + s * 4.4), (8.0 + c * 6.2, 8.0 + s * 6.2)]);
            }
            pen.circle(8.0, 8.0, 4.4);
        }
        Icon::Chip => {
            pen.rect(4.0, 4.0, 8.0, 8.0, 1.2);
            for t in [6.0_f32, 8.0, 10.0] {
                pen.line(&[(t, 1.8), (t, 4.0)]);
                pen.line(&[(t, 12.0), (t, 14.2)]);
                pen.line(&[(1.8, t), (4.0, t)]);
                pen.line(&[(12.0, t), (14.2, t)]);
            }
        }
        Icon::Plus => {
            pen.line(&[(8.0, 3.0), (8.0, 13.0)]);
            pen.line(&[(3.0, 8.0), (13.0, 8.0)]);
        }
        Icon::Appearance => {
            // A circle, half filled: light / dark.
            pen.circle(8.0, 8.0, 6.0);
            let c = pen.pt(8.0, 8.0);
            let r = 6.0 * pen.k;
            let n = 24;
            let mut pts = vec![c + egui::vec2(0.0, -r)];
            for k in 0..=n {
                let a = (-90.0_f32 + 180.0 * k as f32 / n as f32).to_radians();
                pts.push(c + egui::vec2(a.cos() * r, a.sin() * r));
            }
            pen.p.add(Shape::convex_polygon(pts, pen.s.color, Stroke::NONE));
        }
        Icon::Minus => {
            pen.line(&[(3.0, 8.0), (13.0, 8.0)]);
        }
        Icon::Close => {
            pen.line(&[(4.0, 4.0), (12.0, 12.0)]);
            pen.line(&[(12.0, 4.0), (4.0, 12.0)]);
        }
        Icon::Record => {
            pen.circle(8.0, 8.0, 5.8);
            pen.dot(8.0, 8.0, 3.0);
        }
    }
}

/// A square, frameless toolbar button with the icon, a hover tint and a
/// tooltip. `on` draws it pressed (for toggles).
pub fn button(ui: &mut Ui, icon: Icon, tip: &str, on: bool, enabled: bool) -> Response {
    let size = Vec2::splat(28.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    if on {
        p.rect_filled(rect, egui::Rounding::same(4.0), crate::theme::PRESSED());
    } else if hovered {
        let fill = if resp.is_pointer_button_down_on() { crate::theme::PRESSED() } else { crate::theme::HOVER() };
        p.rect_filled(rect, egui::Rounding::same(4.0), fill);
    }
    let col = if !enabled {
        crate::theme::DISABLED()
    } else if on {
        crate::theme::SELECT()
    } else {
        crate::theme::TEXT()
    };
    paint(p, rect.shrink(6.0), icon, col);
    resp.on_hover_text(tip)
}

/// An icon followed by a label, for menus and text buttons.
pub fn label_button(ui: &mut Ui, icon: Icon, text: &str) -> Response {
    let font = egui::FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, crate::theme::TEXT());
    let size = Vec2::new(galley.size().x + 34.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, egui::Rounding::same(4.0), crate::theme::HOVER());
    }
    paint(p, Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(15.0)), icon, crate::theme::TEXT());
    p.galley(pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, crate::theme::TEXT());
    resp
}

/// A thin vertical rule between toolbar groups.
pub fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 20.0), Sense::hover());
    ui.painter().line_segment(
        [pos2(rect.center().x, rect.top()), pos2(rect.center().x, rect.bottom())],
        Stroke::new(1.0_f32, crate::theme::BORDER()),
    );
}
