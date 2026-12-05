//! Small vector icons drawn with the painter (no image assets to load).

use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, pos2, vec2};

use crate::theme::palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Connection,
    Database,
    Folder,
    Table,
    Query,
    Column,
    Key,
    Refresh,
    Plus,
    Minus,
    Undo,
    Submit,
    Play,
    Stop,
    Export,
    Filter,
    Sort,
    Close,
    First,
    Prev,
    Next,
    Last,
    Format,
    History,
}

/// Size of an icon inside a button or tree row.
pub const ICON_SIZE: f32 = 15.0;
const BUTTON_SIZE: f32 = 26.0;

/// Paints `icon` centered in `rect`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let r = Rect::from_center_size(rect.center(), vec2(ICON_SIZE, ICON_SIZE));
    let s = Stroke::new(1.4, color);
    let p = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let line = |a: Pos2, b: Pos2| painter.line_segment([a, b], s);
    match icon {
        Icon::Table | Icon::Query => {
            let body = Rect::from_min_max(p(0.08, 0.15), p(0.92, 0.85));
            painter.rect_stroke(body, 2.0, s, StrokeKind::Inside);
            line(p(0.08, 0.38), p(0.92, 0.38));
            if icon == Icon::Table {
                line(p(0.08, 0.62), p(0.92, 0.62));
                line(p(0.4, 0.38), p(0.4, 0.85));
            } else {
                line(p(0.22, 0.55), p(0.36, 0.64));
                line(p(0.36, 0.64), p(0.22, 0.73));
                line(p(0.45, 0.73), p(0.7, 0.73));
            }
        }
        Icon::Database => {
            let (l, rr) = (p(0.15, 0.0).x, p(0.85, 0.0).x);
            let ellipse = |y: f32| {
                let c = p(0.5, y);
                Shape::ellipse_stroke(c, vec2((rr - l) / 2.0, r.height() * 0.12), s)
            };
            painter.add(ellipse(0.2));
            line(p(0.15, 0.2), p(0.15, 0.8));
            line(p(0.85, 0.2), p(0.85, 0.8));
            painter.add(Shape::line(arc(p(0.5, 0.8), (rr - l) / 2.0, r.height() * 0.12, 0.0, 180.0), s));
            painter.add(Shape::line(arc(p(0.5, 0.5), (rr - l) / 2.0, r.height() * 0.12, 0.0, 180.0), s));
        }
        Icon::Connection => {
            painter.add(Shape::convex_polygon(vec![p(0.5, 0.08), p(0.92, 0.5), p(0.5, 0.92), p(0.08, 0.5)], Color32::TRANSPARENT, s));
            painter.circle_filled(p(0.5, 0.5), r.width() * 0.12, color);
        }
        Icon::Folder => {
            let pts = vec![p(0.06, 0.22), p(0.4, 0.22), p(0.5, 0.34), p(0.94, 0.34), p(0.94, 0.82), p(0.06, 0.82)];
            painter.add(Shape::closed_line(pts, s));
        }
        Icon::Column => {
            painter.rect_stroke(Rect::from_min_max(p(0.3, 0.1), p(0.7, 0.9)), 1.5, s, StrokeKind::Inside);
            line(p(0.3, 0.36), p(0.7, 0.36));
        }
        Icon::Key => {
            painter.circle_stroke(p(0.3, 0.5), r.width() * 0.18, s);
            line(p(0.48, 0.5), p(0.92, 0.5));
            line(p(0.8, 0.5), p(0.8, 0.68));
            line(p(0.68, 0.5), p(0.68, 0.64));
        }
        Icon::Refresh => {
            painter.add(Shape::line(arc(p(0.5, 0.5), r.width() * 0.36, r.height() * 0.36, 40.0, 330.0), s));
            let tip = p(0.86, 0.32);
            line(tip, p(0.86, 0.08));
            line(tip, p(0.62, 0.3));
        }
        Icon::Plus => {
            line(p(0.5, 0.15), p(0.5, 0.85));
            line(p(0.15, 0.5), p(0.85, 0.5));
        }
        Icon::Minus => {
            line(p(0.15, 0.5), p(0.85, 0.5));
        }
        Icon::Undo => {
            painter.add(Shape::line(arc(p(0.55, 0.58), r.width() * 0.32, r.height() * 0.28, 180.0, 450.0), s));
            line(p(0.23, 0.58), p(0.1, 0.4));
            line(p(0.23, 0.58), p(0.42, 0.48));
        }
        Icon::Submit => {
            line(p(0.5, 0.12), p(0.5, 0.75));
            line(p(0.5, 0.12), p(0.25, 0.38));
            line(p(0.5, 0.12), p(0.75, 0.38));
            line(p(0.18, 0.9), p(0.82, 0.9));
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(vec![p(0.22, 0.12), p(0.86, 0.5), p(0.22, 0.88)], color, Stroke::NONE));
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_min_max(p(0.2, 0.2), p(0.8, 0.8)), 2.0, color);
        }
        Icon::Export => {
            line(p(0.5, 0.1), p(0.5, 0.62));
            line(p(0.5, 0.62), p(0.28, 0.4));
            line(p(0.5, 0.62), p(0.72, 0.4));
            painter.add(Shape::line(vec![p(0.12, 0.6), p(0.12, 0.9), p(0.88, 0.9), p(0.88, 0.6)], s));
        }
        Icon::Filter => {
            let pts = vec![p(0.1, 0.18), p(0.9, 0.18), p(0.58, 0.55), p(0.58, 0.88), p(0.42, 0.78), p(0.42, 0.55)];
            painter.add(Shape::closed_line(pts, s));
        }
        Icon::Sort => {
            line(p(0.12, 0.25), p(0.88, 0.25));
            line(p(0.12, 0.5), p(0.65, 0.5));
            line(p(0.12, 0.75), p(0.42, 0.75));
        }
        Icon::Close => {
            line(p(0.25, 0.25), p(0.75, 0.75));
            line(p(0.75, 0.25), p(0.25, 0.75));
        }
        Icon::Prev | Icon::First => {
            let x = if icon == Icon::First { 0.08 } else { 0.0 };
            painter.add(egui::Shape::line(vec![p(0.62 + x, 0.22), p(0.35 + x, 0.5), p(0.62 + x, 0.78)], s));
            if icon == Icon::First {
                line(p(0.25, 0.22), p(0.25, 0.78));
            }
        }
        Icon::Next | Icon::Last => {
            let x = if icon == Icon::Last { 0.08 } else { 0.0 };
            painter.add(egui::Shape::line(vec![p(0.38 - x, 0.22), p(0.65 - x, 0.5), p(0.38 - x, 0.78)], s));
            if icon == Icon::Last {
                line(p(0.75, 0.22), p(0.75, 0.78));
            }
        }
        Icon::History => {
            // A clock.
            painter.circle_stroke(p(0.5, 0.5), r.width() * 0.4, s);
            line(p(0.5, 0.5), p(0.5, 0.25));
            line(p(0.5, 0.5), p(0.68, 0.6));
        }
        Icon::Format => {
            // Indented lines, like formatted code.
            line(p(0.1, 0.2), p(0.9, 0.2));
            line(p(0.32, 0.4), p(0.9, 0.4));
            line(p(0.32, 0.6), p(0.75, 0.6));
            line(p(0.1, 0.8), p(0.9, 0.8));
        }
    }
}

/// Points on an ellipse arc, angles in degrees (0 = right, 90 = down).
fn arc(center: Pos2, rx: f32, ry: f32, from: f32, to: f32) -> Vec<Pos2> {
    const STEPS: usize = 24;
    (0..=STEPS)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / STEPS as f32).to_radians();
            pos2(center.x + rx * a.cos(), center.y + ry * a.sin())
        })
        .collect()
}

/// A square toolbar button showing an icon, with a tooltip.
pub fn button(ui: &mut egui::Ui, icon: Icon, tooltip: &str, enabled: bool) -> Response {
    tinted_button(ui, icon, tooltip, enabled, None)
}

/// Like `button`, with the icon drawn in `tint` (e.g. green Run).
pub fn tinted_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str, enabled: bool, tint: Option<Color32>) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(BUTTON_SIZE, BUTTON_SIZE), sense);
    let pal = palette(ui);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal.hover);
    }
    let color = match (enabled, tint) {
        (false, _) => pal.weak.gamma_multiply(0.5),
        (true, Some(t)) => t,
        (true, None) => pal.text,
    };
    paint(ui.painter(), rect, icon, color);
    response.on_hover_text(tooltip)
}

/// A thin vertical separator for toolbars.
pub fn separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, BUTTON_SIZE), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment([pos2(x, rect.top() + 5.0), pos2(x, rect.bottom() - 5.0)], Stroke::new(1.0, palette(ui).border));
}
