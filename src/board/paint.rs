//! Draws a board: as ink on white paper on the tablet, as colored chalk on
//! black on the computer. Both draw the same stretch of the same board, so
//! they show the same thing.

use super::{Board, BoardImage, BoardStroke, PenColor};
use crate::geometry::{Point, Rect};
use std::collections::HashMap;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

/// How a board looks on one side.
#[derive(Clone, Copy)]
pub struct Look {
    pub background: [u8; 3],
    ink: fn(PenColor) -> [u8; 3],
    /// E-ink shows grays only; pictures are turned gray when first shown.
    grayscale_pictures: bool,
}

/// The tablet: ink on paper.
pub const PAPER: Look = Look {
    background: [0xFF; 3],
    ink: |color| [color.on_paper(); 3],
    grayscale_pictures: true,
};

/// The computer: Khan Academy's blackboard.
#[cfg(any(test, feature = "emulator"))]
pub const BLACKBOARD: Look = Look { background: [0x00; 3], ink: PenColor::on_blackboard, grayscale_pictures: false };

impl Look {
    pub fn ink(&self, color: PenColor) -> [u8; 3] {
        (self.ink)(color)
    }
}

/// Which stretch of the board is shown, and at what size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Board y at the top edge of the screen.
    pub top: f32,
    /// Screen pixels per board unit.
    pub scale: f32,
}

impl View {
    pub fn to_screen(self, p: Point) -> Point {
        Point::new(p.x * self.scale, (p.y - self.top) * self.scale)
    }

    pub fn to_board(self, p: Point) -> Point {
        Point::new(p.x / self.scale, p.y / self.scale + self.top)
    }

    pub fn rect_to_screen(self, r: Rect) -> Rect {
        let origin = self.to_screen(Point::new(r.x, r.y));
        Rect::new(origin.x, origin.y, r.w * self.scale, r.h * self.scale)
    }

    /// The board area a screen of `width` x `height` pixels shows.
    fn visible(self, width: u32, height: u32) -> Rect {
        Rect::new(0.0, self.top, width as f32 / self.scale, height as f32 / self.scale)
    }
}

pub struct Painter {
    look: Look,
    /// Decoded pictures by id.
    pictures: HashMap<String, Pixmap>,
}

impl Painter {
    pub fn new(look: Look) -> Self {
        Self { look, pictures: HashMap::new() }
    }

    /// Clears `target` and draws everything visible in `view`.
    pub fn paint_board(&mut self, target: &mut Pixmap, board: &Board, view: View) {
        let [r, g, b] = self.look.background;
        target.fill(tiny_skia::Color::from_rgba8(r, g, b, 0xFF));
        self.pictures.retain(|id, _| board.images.iter().any(|image| &image.id == id));
        let visible = view.visible(target.width(), target.height());
        for image in board.images.iter().filter(|image| image.rect.intersects(&visible)) {
            self.paint_picture(target, image, view);
        }
        for stroke in board.strokes.iter().filter(|s| s.stroke.bounds().intersects(&visible)) {
            self.paint_points(target, stroke, 0, view);
        }
    }

    /// Draws the points of `stroke` from index `from` on (the newest ones,
    /// while a pen moves) and returns the screen area that changed.
    pub fn paint_points(&self, target: &mut Pixmap, stroke: &BoardStroke, from: usize, view: View) -> Option<Rect> {
        let points = &stroke.stroke.points;
        let [r, g, b] = self.look.ink(stroke.color);
        let mut paint = Paint::default();
        paint.set_color_rgba8(r, g, b, 0xFF);
        paint.anti_alias = true;
        let mut changed: Option<Rect> = None;
        let mut grow = |area: Rect| changed = Some(changed.map_or(area, |c| c.union(&area)));
        if points.len() == 1 {
            let (center, width) = (view.to_screen(points[0].pos()), stroke.stroke.width_at(points[0].pressure) * view.scale);
            let circle = PathBuilder::from_circle(center.x, center.y, width / 2.0)?;
            target.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
            grow(Rect::new(center.x, center.y, 0.0, 0.0).inflate(width));
            return changed;
        }
        for index in from.max(1)..points.len() {
            let (a, b) = (points[index - 1], points[index]);
            let width = stroke.stroke.width_at((a.pressure + b.pressure) / 2.0) * view.scale;
            let (start, end) = (view.to_screen(a.pos()), view.to_screen(b.pos()));
            let mut builder = PathBuilder::new();
            builder.move_to(start.x, start.y);
            builder.line_to(end.x, end.y);
            let Some(path) = builder.finish() else { continue };
            let style = tiny_skia::Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
            target.stroke_path(&path, &paint, &style, Transform::identity(), None);
            grow(Rect::bounding([start, end]).unwrap_or_default().inflate(width));
        }
        changed
    }

    fn paint_picture(&mut self, target: &mut Pixmap, image: &BoardImage, view: View) {
        let grayscale = self.look.grayscale_pictures;
        let picture = self.pictures.entry(image.id.clone()).or_insert_with(|| decode_picture(&image.png, grayscale));
        let place = view.rect_to_screen(image.rect);
        let scale = Transform::from_row(place.w / picture.width() as f32, 0.0, 0.0, place.h / picture.height() as f32, place.x, place.y);
        let quality = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..PixmapPaint::default() };
        target.draw_pixmap(0, 0, picture.as_ref(), &quality, scale, None);
    }
}

/// A pasted picture, ready to draw; a gray box if it can't be read.
fn decode_picture(png: &[u8], grayscale: bool) -> Pixmap {
    const PLACEHOLDER_GRAY: u8 = 0x99;
    let Ok(mut picture) = Pixmap::decode_png(png) else {
        let mut placeholder = Pixmap::new(1, 1).expect("1x1 pixmap");
        placeholder.fill(tiny_skia::Color::from_rgba8(PLACEHOLDER_GRAY, PLACEHOLDER_GRAY, PLACEHOLDER_GRAY, 0xFF));
        return placeholder;
    };
    if grayscale {
        for pixel in picture.data_mut().as_chunks_mut::<4>().0 {
            // Rec. 601 luma, in integers.
            let luma = ((pixel[0] as u32 * 299 + pixel[1] as u32 * 587 + pixel[2] as u32 * 114) / 1000) as u8;
            // Premultiplied: gray can't exceed the pixel's alpha.
            let gray = luma.min(pixel[3]);
            pixel[..3].fill(gray);
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Change, PenColor};
    use crate::ink::StrokePoint;

    fn pixel(target: &Pixmap, x: u32, y: u32) -> [u8; 3] {
        let p = target.pixel(x, y).unwrap();
        [p.red(), p.green(), p.blue()]
    }

    fn board_with_a_line(color: PenColor) -> Board {
        let mut board = Board::default();
        let point = |x: f32| StrokePoint { x, y: 1000.0, pressure: 0.5 };
        board.apply(Change::Begin { id: "t1".into(), color, width: 8.0, point: point(100.0) });
        board.apply(Change::Extend { id: "t1".into(), points: vec![point(300.0)] });
        board
    }

    #[test]
    fn the_same_stroke_is_ink_on_paper_and_chalk_on_the_blackboard() {
        let board = board_with_a_line(PenColor::Yellow);
        let view = View { top: 900.0, scale: 0.5 };
        let mut tablet = Pixmap::new(702, 936).unwrap();
        Painter::new(PAPER).paint_board(&mut tablet, &board, view);
        let mut computer = Pixmap::new(702, 936).unwrap();
        Painter::new(BLACKBOARD).paint_board(&mut computer, &board, view);
        // Board (200, 1000) is at screen (100, 50) at this view.
        assert_eq!(pixel(&tablet, 100, 50), [PenColor::Yellow.on_paper(); 3]);
        assert_eq!(pixel(&computer, 100, 50), PenColor::Yellow.on_blackboard());
        assert_eq!(pixel(&tablet, 100, 300), [0xFF; 3]);
        assert_eq!(pixel(&computer, 100, 300), [0x00; 3]);
    }

    #[test]
    fn views_map_both_ways() {
        let view = View { top: 1872.0, scale: 0.75 };
        let p = Point::new(300.0, 2500.0);
        let back = view.to_board(view.to_screen(p));
        assert!((back.x - p.x).abs() < 0.01 && (back.y - p.y).abs() < 0.01);
    }
}
