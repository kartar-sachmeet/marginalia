//! Turns the AI's drawing items into ink and text, and prepares the images the
//! AI draws from. Notebooks (AI notes), book pages and the helper sheet share it.

use crate::ai::requests::{CanvasItem, CanvasPoint, GRID_SPACING_PX};
use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::{Author, InkTool, Stroke};
use crate::library::TextItem;

const AI_TEXT_RIGHT_MARGIN: f32 = 60.0;
const AI_TEXT_SIZE_RANGE: (f32, f32) = (18.0, 96.0);
/// Narrower text boxes would wrap after every word.
const MIN_AI_TEXT_WIDTH: f32 = 96.0;
const AI_STROKE_WIDTH_RANGE: (f32, f32) = (2.0, 12.0);
const ELLIPSE_SEGMENTS: usize = 64;
const GRID_LABEL_PX: f32 = 20.0;
/// White space kept around handwriting sent to the AI.
const HANDWRITING_PADDING: f32 = 20.0;

/// One drawing item, ready to store.
pub enum Drawn {
    Stroke(Stroke),
    Text(TextItem),
}

/// Converts an item to ink or text. Its coordinates are clamped to `area`
/// (a `w` x `h` space starting at 0,0) and then moved by `area.x`, `area.y`.
pub fn to_content(item: &CanvasItem, area: Rect) -> Option<Drawn> {
    let place = |p: &CanvasPoint| Point::new(p.x.clamp(0.0, area.w) + area.x, p.y.clamp(0.0, area.h) + area.y);
    let points: Vec<Point> = item.points.iter().map(place).collect();
    let width = item.stroke_width.clamp(AI_STROKE_WIDTH_RANGE.0, AI_STROKE_WIDTH_RANGE.1);
    let stroke = |pts: &[Point]| Some(Drawn::Stroke(Stroke::from_points(InkTool::Fineliner, width, pts, Author::Ai)));
    match (item.kind.as_str(), points.as_slice()) {
        ("text", [origin, ..]) => Some(Drawn::Text(TextItem {
            x: origin.x,
            y: origin.y,
            width: (area.right() - AI_TEXT_RIGHT_MARGIN - origin.x).max(MIN_AI_TEXT_WIDTH),
            size: item.size.clamp(AI_TEXT_SIZE_RANGE.0, AI_TEXT_SIZE_RANGE.1),
            text: item.text.clone(),
            author: Author::Ai,
        })),
        ("polyline", pts) if !pts.is_empty() => stroke(pts),
        ("rect", [a, b, ..]) => stroke(&[*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y), *a]),
        ("ellipse", [a, b, ..]) => {
            let center = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
            let (rx, ry) = ((b.x - a.x).abs() / 2.0, (b.y - a.y).abs() / 2.0);
            let outline: Vec<Point> = (0..=ELLIPSE_SEGMENTS)
                .map(|i| {
                    let t = i as f32 / ELLIPSE_SEGMENTS as f32 * std::f32::consts::TAU;
                    Point::new(center.x + rx * t.cos(), center.y + ry * t.sin())
                })
                .collect();
            stroke(&outline)
        }
        _ => None,
    }
}

/// Prints a labelled coordinate grid over a page image, so the AI can measure positions.
pub fn add_coordinate_grid(canvas: &mut Canvas, text: &mut TextRenderer) {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    let step = GRID_SPACING_PX as usize;
    for x in (step..width).step_by(step) {
        canvas.line(Point::new(x as f32, 0.0), Point::new(x as f32, height as f32), Gray::LIGHT, 1.0);
        text.draw(canvas, Face::SansRegular, GRID_LABEL_PX, x as f32 + 4.0, GRID_LABEL_PX + 4.0, &x.to_string(), Gray::MID);
    }
    for y in (step..height).step_by(step) {
        canvas.line(Point::new(0.0, y as f32), Point::new(width as f32, y as f32), Gray::LIGHT, 1.0);
        text.draw(canvas, Face::SansRegular, GRID_LABEL_PX, 4.0, y as f32 - 4.0, &y.to_string(), Gray::MID);
    }
}

/// Handwriting cropped to its bounds on white, as the AI reads it; `None` if there is none.
pub fn handwriting_png(strokes: &[Stroke], max_edge: u32) -> Option<Vec<u8>> {
    let bounds = strokes.iter().map(Stroke::bounds).reduce(|a, b| a.union(&b))?.inflate(HANDWRITING_PADDING);
    let mut canvas = Canvas::new(bounds.w.ceil() as u32, bounds.h.ceil() as u32);
    for stroke in strokes {
        let mut shifted = stroke.clone();
        shifted.translate(-bounds.x, -bounds.y);
        shifted.render(&mut canvas);
    }
    canvas.region_png(canvas.bounds(), Some(max_edge)).ok().map(|(png, _, _)| png)
}

/// Where a text item's lines end, measured as it is drawn.
pub fn text_bottom(text: &mut TextRenderer, item: &TextItem) -> f32 {
    let lines = text.wrap(Face::SansRegular, item.size, &item.text, item.width).len().max(1);
    item.y + lines as f32 * text.line_height(Face::SansRegular, item.size)
}

/// Whether the eraser at `at` touches a text item.
pub fn text_hit(text: &mut TextRenderer, item: &TextItem, at: Point, radius: f32) -> bool {
    let bounds = Rect::new(item.x, item.y, item.width, text_bottom(text, item) - item.y);
    bounds.inflate(radius).contains(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};

    fn item(kind: &str, points: &[(f32, f32)]) -> CanvasItem {
        CanvasItem {
            kind: kind.into(),
            points: points.iter().map(|&(x, y)| CanvasPoint { x, y }).collect(),
            text: "hello".into(),
            size: 32.0,
            stroke_width: 4.0,
        }
    }

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32)
    }

    #[test]
    fn converts_each_ai_item_kind() {
        let kinds = ["text", "rect", "ellipse", "polyline"];
        let drawn: Vec<Drawn> = kinds.iter().filter_map(|kind| to_content(&item(kind, &[(10.0, 10.0), (50.0, 60.0)]), screen())).collect();
        assert!(matches!(drawn[0], Drawn::Text(_)));
        assert!(drawn[1..].iter().all(|d| matches!(d, Drawn::Stroke(s) if s.author == Author::Ai)));
        assert_eq!(drawn.len(), kinds.len());
    }

    #[test]
    fn coordinates_are_clamped_then_moved_into_the_area() {
        let Some(Drawn::Stroke(stroke)) = to_content(&item("polyline", &[(-50.0, 99999.0)]), screen()) else { panic!("expected a stroke") };
        assert_eq!((stroke.points[0].x, stroke.points[0].y), (0.0, SCREEN_HEIGHT as f32));
        let sheet_section = Rect::new(24.0, 1000.0, 1200.0, 5000.0);
        let Some(Drawn::Text(text)) = to_content(&item("text", &[(10.0, 20.0)]), sheet_section) else { panic!("expected text") };
        assert_eq!((text.x, text.y), (34.0, 1020.0));
    }
}
