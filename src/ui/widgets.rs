//! Small drawing helpers shared by all screens.

use super::theme::*;
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};

pub fn icon_button(canvas: &mut Canvas, rect: Rect, icon: Icon, active: bool) {
    let (background, foreground) = if active { (Gray::BLACK, Gray::WHITE) } else { (Gray::WHITE, Gray::BLACK) };
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, background);
    let inset = rect.w.min(rect.h) * 0.22;
    draw_icon(canvas, icon, rect.inflate(-inset), foreground);
}

pub fn text_button(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, label: &str, active: bool) {
    let (background, foreground) = if active { (Gray::BLACK, Gray::WHITE) } else { (Gray::WHITE, Gray::BLACK) };
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, background);
    canvas.stroke_rounded_rect(rect, CORNER_RADIUS, Gray::BLACK, RULE_WIDTH);
    text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, rect.inflate(-12.0), label, foreground, Align::Center);
}

/// A white card with a border and shadow-like double rule, used for popovers and menus.
pub fn popover(canvas: &mut Canvas, rect: Rect) {
    const SHADOW_OFFSET: f32 = 6.0;
    canvas.fill_rounded_rect(rect.translate(SHADOW_OFFSET, SHADOW_OFFSET), CORNER_RADIUS, Gray::LIGHT);
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, Gray::WHITE);
    canvas.stroke_rounded_rect(rect, CORNER_RADIUS, Gray::BLACK, RULE_WIDTH);
}

pub fn hline(canvas: &mut Canvas, x: f32, y: f32, width: f32, color: Gray) {
    canvas.line(Point::new(x, y), Point::new(x + width, y), color, RULE_WIDTH);
}

pub fn vline(canvas: &mut Canvas, x: f32, y: f32, height: f32, color: Gray) {
    canvas.line(Point::new(x, y), Point::new(x, y + height), color, RULE_WIDTH);
}

/// A vertical list of menu rows inside a popover; returns each row's rectangle.
pub fn menu_rows(origin: Point, width: f32, count: usize, row_height: f32) -> Vec<Rect> {
    (0..count).map(|i| Rect::new(origin.x, origin.y + i as f32 * row_height, width, row_height)).collect()
}

pub fn draw_menu(canvas: &mut Canvas, text: &mut TextRenderer, rows: &[Rect], labels: &[String], selected: Option<usize>) {
    const MENU_PADDING: f32 = 10.0;
    const LABEL_INSET: f32 = 24.0;
    let Some(bounds) = rows.iter().copied().reduce(|a, b| a.union(&b)) else { return };
    popover(canvas, bounds.inflate(MENU_PADDING));
    for (index, (row, label)) in rows.iter().zip(labels).enumerate() {
        if selected == Some(index) {
            canvas.fill_rounded_rect(*row, CORNER_RADIUS, Gray::BLACK);
        }
        let color = if selected == Some(index) { Gray::WHITE } else { Gray::BLACK };
        let inner = Rect::new(row.x + LABEL_INSET, row.y, row.w - 2.0 * LABEL_INSET, row.h);
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, inner, label, color, Align::Left);
    }
}
