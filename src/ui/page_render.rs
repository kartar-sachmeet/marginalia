//! Drawing notebook pages: templates, ink and AI text.

use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::library::model::Ruling;
use crate::library::{Page, Template, TextItem};

const LINE_SPACING_PX: f32 = 68.0;
const GRID_SPACING_PX: f32 = 56.0;
const DOT_SPACING_PX: f32 = 56.0;
/// Guards against a damaged file asking for endless lines.
const MIN_SPACING_PX: f32 = 8.0;
const DOT_RADIUS: f32 = 2.0;
const TEMPLATE_TOP_MARGIN: f32 = 180.0;
const TEMPLATE_LINE_WIDTH: f32 = 1.5;

pub fn draw_template(canvas: &mut Canvas, template: Template, ruling: Option<Ruling>, area: Rect) {
    let row_spacing = |usual: f32| ruling.map_or(usual, |r| r.spacing).max(MIN_SPACING_PX);
    let first_row = |usual: f32| area.y + ruling.map_or(usual, |r| r.first);
    match template {
        Template::Blank => {}
        Template::Lined => {
            let mut y = first_row(TEMPLATE_TOP_MARGIN);
            while y < area.bottom() {
                canvas.line(Point::new(area.x, y), Point::new(area.right(), y), Gray::LIGHT, TEMPLATE_LINE_WIDTH);
                y += row_spacing(LINE_SPACING_PX);
            }
        }
        Template::Grid => {
            let mut x = area.x;
            while x < area.right() {
                canvas.line(Point::new(x, area.y), Point::new(x, area.bottom()), Gray::FAINT, TEMPLATE_LINE_WIDTH);
                x += row_spacing(GRID_SPACING_PX);
            }
            let mut y = first_row(0.0);
            while y < area.bottom() {
                canvas.line(Point::new(area.x, y), Point::new(area.right(), y), Gray::FAINT, TEMPLATE_LINE_WIDTH);
                y += row_spacing(GRID_SPACING_PX);
            }
        }
        Template::Dots => {
            let mut y = first_row(DOT_SPACING_PX);
            while y < area.bottom() {
                let mut x = area.x + DOT_SPACING_PX;
                while x < area.right() {
                    canvas.fill_circle(Point::new(x, y), DOT_RADIUS, Gray::MID);
                    x += row_spacing(DOT_SPACING_PX);
                }
                y += row_spacing(DOT_SPACING_PX);
            }
        }
    }
}

pub fn draw_text_item(canvas: &mut Canvas, text: &mut TextRenderer, item: &TextItem) {
    const MAX_TEXT_HEIGHT: f32 = 4000.0;
    let rect = Rect::new(item.x, item.y, item.width, MAX_TEXT_HEIGHT);
    text.draw_paragraph(canvas, Face::SansRegular, item.size, rect, &item.text, Gray::BLACK);
}

pub fn draw_page(canvas: &mut Canvas, text: &mut TextRenderer, page: &Page) {
    canvas.clear(Gray::WHITE);
    draw_template(canvas, page.template, page.ruling, canvas.bounds());
    for stroke in &page.strokes {
        stroke.render(canvas);
    }
    for item in &page.texts {
        draw_text_item(canvas, text, item);
    }
}

/// A downscaled render of a page, for library cards and page overviews.
pub fn thumbnail(text: &mut TextRenderer, page: &Page, width: u32, height: u32) -> Canvas {
    let mut full = Canvas::new(crate::config::SCREEN_WIDTH, crate::config::SCREEN_HEIGHT);
    draw_page(&mut full, text, page);
    let mut small = Canvas::new(width, height);
    small.draw_pixmap_scaled(full.pixmap(), Rect::new(0.0, 0.0, width as f32, height as f32));
    small
}
