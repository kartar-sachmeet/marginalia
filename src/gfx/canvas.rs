//! The drawing surface. Wraps a tiny-skia pixmap and tracks which region changed
//! so the platform can refresh only that part of the e-ink panel.

use crate::geometry::{Point, Rect};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, StrokeDash, Transform};

/// An 8-bit gray level. E-ink shows 16 levels, so we stay in grayscale throughout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gray(pub u8);

impl Gray {
    pub const BLACK: Gray = Gray(0);
    pub const DARK: Gray = Gray(0x55);
    pub const MID: Gray = Gray(0x99);
    pub const LIGHT: Gray = Gray(0xD8);
    pub const FAINT: Gray = Gray(0xEE);
    pub const WHITE: Gray = Gray(0xFF);
}

const OPAQUE: u8 = 255;
const RGBA_BYTES: usize = 4;

/// How far the tablet is turned from its upright (portrait) position. Views
/// for a tablet held sideways draw upright on their own canvas, then
/// `draw_turned` rotates that onto the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Upright,
    /// Turned a quarter counter-clockwise: the panel's right edge is on top.
    CounterClockwise,
    /// Turned a quarter clockwise: the panel's left edge is on top.
    Clockwise,
    UpsideDown,
}

impl Turn {
    /// Size of the upright view for a panel of `panel_width` x `panel_height`.
    pub fn view_size(self, panel_width: u32, panel_height: u32) -> (u32, u32) {
        match self {
            Turn::Upright | Turn::UpsideDown => (panel_width, panel_height),
            Turn::CounterClockwise | Turn::Clockwise => (panel_height, panel_width),
        }
    }

    /// Maps a point of the upright view onto the panel.
    pub fn to_panel(self, view: Point, panel_width: f32, panel_height: f32) -> Point {
        match self {
            Turn::Upright => view,
            Turn::CounterClockwise => Point::new(panel_width - view.y, view.x),
            Turn::Clockwise => Point::new(view.y, panel_height - view.x),
            Turn::UpsideDown => Point::new(panel_width - view.x, panel_height - view.y),
        }
    }

    /// Maps a rectangle of the upright view onto the panel.
    pub fn rect_to_panel(self, view: Rect, panel_width: f32, panel_height: f32) -> Rect {
        let corners = [Point::new(view.x, view.y), Point::new(view.right(), view.bottom())];
        Rect::bounding(corners.map(|corner| self.to_panel(corner, panel_width, panel_height)))
            .unwrap_or(view)
    }

    /// Pixel of the upright view (`view_width` wide, `view_height` tall) shown at
    /// panel pixel `x`,`y`; the inverse of `to_panel`.
    fn view_pixel(self, x: usize, y: usize, view_width: usize, view_height: usize) -> (usize, usize) {
        match self {
            Turn::Upright => (x, y),
            Turn::CounterClockwise => (y, view_height - 1 - x),
            Turn::Clockwise => (view_width - 1 - y, x),
            Turn::UpsideDown => (view_width - 1 - x, view_height - 1 - y),
        }
    }
}

pub struct Canvas {
    pixmap: Pixmap,
    dirty: Option<Rect>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        let mut pixmap = Pixmap::new(width, height).expect("canvas dimensions must be non-zero");
        pixmap.fill(tiny_skia::Color::WHITE);
        Self { pixmap, dirty: Some(Rect::new(0.0, 0.0, width as f32, height as f32)) }
    }

    /// Draws a grayscale image (one byte per pixel) at `left`,`top`, unscaled.
    pub fn draw_gray(&mut self, left: usize, top: usize, width: usize, height: usize, pixels: &[u8]) {
        let canvas_width = self.pixmap.width() as usize;
        let visible_width = width.min(canvas_width.saturating_sub(left));
        let visible_height = height.min((self.pixmap.height() as usize).saturating_sub(top));
        let data = self.pixmap.data_mut();
        for y in 0..visible_height {
            let source = &pixels[y * width..y * width + visible_width];
            let start = ((top + y) * canvas_width + left) * 4;
            for (target, &gray) in data[start..start + visible_width * 4].as_chunks_mut::<4>().0.iter_mut().zip(source) {
                target.copy_from_slice(&[gray, gray, gray, u8::MAX]);
            }
        }
        self.mark_dirty(Rect::new(left as f32, top as f32, visible_width as f32, visible_height as f32));
    }

    /// Covers this canvas with `view`, an upright drawing for a tablet held at `turn`.
    /// `view` must be `turn.view_size(..)` of this canvas.
    pub fn draw_turned(&mut self, view: &Canvas, turn: Turn) {
        let (panel_width, panel_height) = (self.pixmap.width() as usize, self.pixmap.height() as usize);
        let (view_width, view_height) = (view.pixmap.width() as usize, view.pixmap.height() as usize);
        assert_eq!(
            turn.view_size(panel_width as u32, panel_height as u32),
            (view_width as u32, view_height as u32),
            "view does not match the panel at this turn"
        );
        let source = view.pixmap.data();
        let target = self.pixmap.data_mut().as_chunks_mut::<RGBA_BYTES>().0;
        for y in 0..panel_height {
            for x in 0..panel_width {
                let (u, v) = turn.view_pixel(x, y, view_width, view_height);
                let start = (v * view_width + u) * RGBA_BYTES;
                target[y * panel_width + x].copy_from_slice(&source[start..start + RGBA_BYTES]);
            }
        }
        self.mark_dirty(self.bounds());
    }

    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width() as f32, self.height() as f32)
    }

    /// For painters that bring their own colors (the shared board); they
    /// report what they changed with `mark_dirty`.
    pub fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    pub fn pixmap(&self) -> &Pixmap {
        &self.pixmap
    }

    pub fn mark_dirty(&mut self, rect: Rect) {
        self.dirty = Some(match self.dirty {
            Some(existing) => existing.union(&rect),
            None => rect,
        });
    }

    /// Whether anything changed since the last `take_dirty`.
    pub fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }

    /// Returns and clears the region changed since the last call.
    pub fn take_dirty(&mut self) -> Option<Rect> {
        self.dirty.take()
    }

    pub fn clear(&mut self, color: Gray) {
        self.pixmap.fill(tiny_skia::Color::from_rgba8(color.0, color.0, color.0, OPAQUE));
        self.mark_dirty(self.bounds());
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Gray) {
        if let Some(r) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
            self.pixmap.fill_rect(r, &paint(color, OPAQUE), Transform::identity(), None);
            self.mark_dirty(rect);
        }
    }

    pub fn stroke_rect(&mut self, rect: Rect, color: Gray, width: f32) {
        if let Some(r) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
            let path = PathBuilder::from_rect(r);
            self.pixmap.stroke_path(&path, &paint(color, OPAQUE), &line_style(width), Transform::identity(), None);
            self.mark_dirty(rect.inflate(width));
        }
    }

    pub fn fill_rounded_rect(&mut self, rect: Rect, radius: f32, color: Gray) {
        if let Some(path) = rounded_rect_path(rect, radius) {
            self.pixmap.fill_path(&path, &paint(color, OPAQUE), FillRule::Winding, Transform::identity(), None);
            self.mark_dirty(rect);
        }
    }

    pub fn stroke_rounded_rect(&mut self, rect: Rect, radius: f32, color: Gray, width: f32) {
        if let Some(path) = rounded_rect_path(rect, radius) {
            self.pixmap.stroke_path(&path, &paint(color, OPAQUE), &line_style(width), Transform::identity(), None);
            self.mark_dirty(rect.inflate(width));
        }
    }

    pub fn line(&mut self, from: Point, to: Point, color: Gray, width: f32) {
        self.polyline(&[from, to], color, width, OPAQUE);
    }

    pub fn polyline(&mut self, points: &[Point], color: Gray, width: f32, alpha: u8) {
        let Some(path) = polyline_path(points, false) else { return };
        self.pixmap.stroke_path(&path, &paint(color, alpha), &line_style(width), Transform::identity(), None);
        if let Some(bounds) = Rect::bounding(points.iter().copied()) {
            self.mark_dirty(bounds.inflate(width));
        }
    }

    pub fn dashed_polyline(&mut self, points: &[Point], color: Gray, width: f32, closed: bool) {
        const DASH_LENGTH: f32 = 10.0;
        let Some(path) = polyline_path(points, closed) else { return };
        let mut style = line_style(width);
        style.dash = StrokeDash::new(vec![DASH_LENGTH, DASH_LENGTH], 0.0);
        self.pixmap.stroke_path(&path, &paint(color, OPAQUE), &style, Transform::identity(), None);
        if let Some(bounds) = Rect::bounding(points.iter().copied()) {
            self.mark_dirty(bounds.inflate(width));
        }
    }

    /// One straight segment whose width interpolates between two pressures.
    /// Drawn as a round-capped line, which is how pressure-sensitive ink stays smooth.
    pub fn ink_segment(&mut self, from: Point, to: Point, width: f32, color: Gray, alpha: u8, round: bool) {
        let mut builder = PathBuilder::new();
        builder.move_to(from.x, from.y);
        builder.line_to(to.x, to.y);
        let Some(path) = builder.finish() else { return };
        let mut style = line_style(width);
        if !round {
            style.line_cap = LineCap::Butt;
        }
        self.pixmap.stroke_path(&path, &paint(color, alpha), &style, Transform::identity(), None);
        self.mark_dirty(Rect::bounding([from, to]).unwrap_or_default().inflate(width));
    }

    pub fn fill_circle(&mut self, center: Point, radius: f32, color: Gray) {
        if let Some(path) = PathBuilder::from_circle(center.x, center.y, radius) {
            self.pixmap.fill_path(&path, &paint(color, OPAQUE), FillRule::Winding, Transform::identity(), None);
            self.mark_dirty(Rect::new(center.x - radius, center.y - radius, radius * 2.0, radius * 2.0));
        }
    }

    pub fn stroke_circle(&mut self, center: Point, radius: f32, color: Gray, width: f32) {
        if let Some(path) = PathBuilder::from_circle(center.x, center.y, radius) {
            self.pixmap.stroke_path(&path, &paint(color, OPAQUE), &line_style(width), Transform::identity(), None);
            self.mark_dirty(Rect::new(center.x - radius, center.y - radius, radius * 2.0, radius * 2.0).inflate(width));
        }
    }

    pub fn stroke_ellipse(&mut self, rect: Rect, color: Gray, width: f32) {
        let Some(r) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) else { return };
        let Some(path) = PathBuilder::from_oval(r) else { return };
        self.pixmap.stroke_path(&path, &paint(color, OPAQUE), &line_style(width), Transform::identity(), None);
        self.mark_dirty(rect.inflate(width));
    }

    pub fn fill_polygon(&mut self, points: &[Point], color: Gray) {
        let Some(path) = polyline_path(points, true) else { return };
        self.pixmap.fill_path(&path, &paint(color, OPAQUE), FillRule::Winding, Transform::identity(), None);
        if let Some(bounds) = Rect::bounding(points.iter().copied()) {
            self.mark_dirty(bounds);
        }
    }

    /// Copies another pixmap onto the canvas, scaled to fit `dest`.
    pub fn draw_pixmap_scaled(&mut self, source: &Pixmap, dest: Rect) {
        if self.copy_unscaled(source, dest) {
            return;
        }
        let scale_x = dest.w / source.width() as f32;
        let scale_y = dest.h / source.height() as f32;
        let transform = Transform::from_row(scale_x, 0.0, 0.0, scale_y, dest.x, dest.y);
        let style = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..PixmapPaint::default() };
        self.pixmap.draw_pixmap(0, 0, source.as_ref(), &style, transform, None);
        self.mark_dirty(dest);
    }

    /// Same size at a whole-pixel position (a cached book page, an offscreen
    /// panel): plain row copies. A filtered draw of a full page costs a large
    /// part of a page turn on the tablet's processor.
    fn copy_unscaled(&mut self, source: &Pixmap, dest: Rect) -> bool {
        let same_size = dest.w == source.width() as f32 && dest.h == source.height() as f32;
        let whole_pixels = dest.x.fract() == 0.0 && dest.y.fract() == 0.0;
        let inside = dest.x >= 0.0 && dest.y >= 0.0 && dest.right() <= self.width() as f32 && dest.bottom() <= self.height() as f32;
        if !(same_size && whole_pixels && inside) {
            return false;
        }
        let (left, top) = (dest.x as usize, dest.y as usize);
        let source_stride = source.width() as usize * RGBA_BYTES;
        let target_stride = self.width() as usize * RGBA_BYTES;
        let target = self.pixmap.data_mut();
        for (row, source_row) in source.data().chunks_exact(source_stride).enumerate() {
            let start = (top + row) * target_stride + left * RGBA_BYTES;
            target[start..start + source_stride].copy_from_slice(source_row);
        }
        self.mark_dirty(dest);
        true
    }

    /// Alpha-blends an 8-bit coverage mask (a rasterised glyph) in `color`.
    pub fn blend_mask(&mut self, left: i32, top: i32, width: usize, height: usize, coverage: &[u8], color: Gray) {
        let canvas_width = self.width() as i32;
        let canvas_height = self.height() as i32;
        let data = self.pixmap.data_mut();
        for row in 0..height as i32 {
            let y = top + row;
            if y < 0 || y >= canvas_height {
                continue;
            }
            for col in 0..width as i32 {
                let x = left + col;
                if x < 0 || x >= canvas_width {
                    continue;
                }
                let alpha = coverage[(row as usize) * width + col as usize] as u32;
                if alpha == 0 {
                    continue;
                }
                let index = ((y * canvas_width + x) * 4) as usize;
                for channel in 0..3 {
                    let dst = data[index + channel] as u32;
                    data[index + channel] = ((dst * (255 - alpha) + color.0 as u32 * alpha) / 255) as u8;
                }
                data[index + 3] = OPAQUE;
            }
        }
        self.mark_dirty(Rect::new(left as f32, top as f32, width as f32, height as f32));
    }

    /// 0RGB pixels for desktop windows.
    pub fn to_rgb_u32(&self) -> Vec<u32> {
        self.pixmap
            .data()
            .chunks_exact(4)
            .map(|px| ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32)
            .collect()
    }

    /// PNG of a region, optionally downscaled so the longer edge is at most `max_edge`.
    pub fn region_png(&self, region: Rect, max_edge: Option<u32>) -> anyhow::Result<(Vec<u8>, u32, u32)> {
        let crop = self.crop(region)?;
        let (width, height) = (crop.width(), crop.height());
        let scale = max_edge.map_or(1.0, |edge| (edge as f32 / width.max(height) as f32).min(1.0));
        let out_w = ((width as f32 * scale).round() as u32).max(1);
        let out_h = ((height as f32 * scale).round() as u32).max(1);
        let mut out = Canvas::new(out_w, out_h);
        out.draw_pixmap_scaled(&crop, Rect::new(0.0, 0.0, out_w as f32, out_h as f32));
        Ok((out.pixmap.encode_png()?, out_w, out_h))
    }

    pub fn crop(&self, region: Rect) -> anyhow::Result<Pixmap> {
        let x = region.x.max(0.0) as u32;
        let y = region.y.max(0.0) as u32;
        let w = (region.w as u32).min(self.width().saturating_sub(x)).max(1);
        let h = (region.h as u32).min(self.height().saturating_sub(y)).max(1);
        let mut out = Pixmap::new(w, h).ok_or_else(|| anyhow::anyhow!("empty crop"))?;
        out.draw_pixmap(-(x as i32), -(y as i32), self.pixmap.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        Ok(out)
    }

    pub fn save_png(&self, path: &std::path::Path) -> anyhow::Result<()> {
        self.pixmap.save_png(path)?;
        Ok(())
    }

    pub fn encode_png(&self) -> anyhow::Result<Vec<u8>> {
        Ok(self.pixmap.encode_png()?)
    }
}

fn paint(color: Gray, alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.0, color.0, color.0, alpha);
    paint.anti_alias = true;
    paint
}

fn line_style(width: f32) -> tiny_skia::Stroke {
    tiny_skia::Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

fn polyline_path(points: &[Point], closed: bool) -> Option<tiny_skia::Path> {
    let (first, rest) = points.split_first()?;
    let mut builder = PathBuilder::new();
    builder.move_to(first.x, first.y);
    for p in rest {
        builder.line_to(p.x, p.y);
    }
    if rest.is_empty() {
        // A single tap still deserves a visible dot.
        builder.line_to(first.x + 0.01, first.y);
    }
    if closed {
        builder.close();
    }
    builder.finish()
}

fn rounded_rect_path(rect: Rect, radius: f32) -> Option<tiny_skia::Path> {
    let r = radius.min(rect.w / 2.0).min(rect.h / 2.0);
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    let mut builder = PathBuilder::new();
    builder.move_to(left + r, top);
    builder.line_to(right - r, top);
    builder.quad_to(right, top, right, top + r);
    builder.line_to(right, bottom - r);
    builder.quad_to(right, bottom, right - r, bottom);
    builder.line_to(left + r, bottom);
    builder.quad_to(left, bottom, left, bottom - r);
    builder.line_to(left, top + r);
    builder.quad_to(left, top, left + r, top);
    builder.close();
    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_size_draws_are_exact_copies_at_any_whole_pixel_offset() {
        let mut source = Canvas::new(4, 3);
        source.clear(Gray::WHITE);
        source.fill_rect(Rect::new(1.0, 1.0, 2.0, 1.0), Gray::BLACK);
        let mut target = Canvas::new(10, 10);
        target.clear(Gray::MID);
        target.draw_pixmap_scaled(source.pixmap(), Rect::new(5.0, 6.0, 4.0, 3.0));
        let gray_at = |canvas: &Canvas, x: usize, y: usize| canvas.pixmap().data()[(y * canvas.width() as usize + x) * RGBA_BYTES];
        assert_eq!(gray_at(&target, 6, 7), gray_at(&source, 1, 1));
        assert_eq!(gray_at(&target, 5, 6), gray_at(&source, 0, 0));
        assert_eq!(gray_at(&target, 4, 6), gray_at(&target, 0, 0), "outside the copy is untouched");
    }

    const PANEL: (u32, u32) = (6, 8);

    /// Marks the view's top-left pixel and returns where it lands on the panel.
    fn top_left_lands_at(turn: Turn) -> (usize, usize) {
        let (view_width, view_height) = turn.view_size(PANEL.0, PANEL.1);
        let mut view = Canvas::new(view_width, view_height);
        view.draw_gray(0, 0, 1, 1, &[0]);
        let mut panel = Canvas::new(PANEL.0, PANEL.1);
        panel.draw_turned(&view, turn);
        let dark = panel.pixmap.data().chunks(RGBA_BYTES).position(|pixel| pixel[0] == 0).unwrap();
        (dark % PANEL.0 as usize, dark / PANEL.0 as usize)
    }

    #[test]
    fn turned_views_land_where_to_panel_says() {
        for turn in [Turn::Upright, Turn::CounterClockwise, Turn::Clockwise, Turn::UpsideDown] {
            let (x, y) = top_left_lands_at(turn);
            // The pixel's centre, mapped like any other point.
            let expected = turn.to_panel(Point::new(0.5, 0.5), PANEL.0 as f32, PANEL.1 as f32);
            assert_eq!((x as f32 + 0.5, y as f32 + 0.5), (expected.x, expected.y), "{turn:?}");
        }
    }
}
