//! Showing a fixed-size picture in a resizable desktop window: scaled to fit,
//! centred, with bars on the sides that don't fit.
//!
//! minifb 0.27 can do this itself (`ScaleMode::AspectRatioStretch`), but its
//! Linux scaler garbles the picture whenever the window is wider than the
//! picture's shape: it passes width and height swapped and writes rows with
//! a negative step. Tiling window managers make such windows all the time, so
//! we scale here and hand minifb a buffer exactly the window's size, which its
//! `Stretch` mode copies unchanged.

use crate::geometry::Point;
use minifb::{ScaleMode, Window};

/// With a buffer the size of the window, minifb's `Stretch` is a plain copy.
pub const SCALE_MODE: ScaleMode = ScaleMode::Stretch;
/// The bars beside or above the picture.
const BAR_COLOR: u32 = 0x000000;

/// Where a picture of one size lands in a window of another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    scale: f32,
    offset_x: f32,
    offset_y: f32,
}

impl Fit {
    fn new(window: (usize, usize), picture: (usize, usize)) -> Self {
        let (window_w, window_h) = (window.0 as f32, window.1 as f32);
        let (picture_w, picture_h) = (picture.0 as f32, picture.1 as f32);
        let scale = (window_w / picture_w).min(window_h / picture_h);
        Self { scale, offset_x: (window_w - picture_w * scale) / 2.0, offset_y: (window_h - picture_h * scale) / 2.0 }
    }

    /// The picture pixel under window position `x` along one axis, if any.
    fn picture_index(window_pos: usize, offset: f32, scale: f32, picture_len: usize) -> Option<usize> {
        let at = (window_pos as f32 + 0.5 - offset) / scale;
        (at >= 0.0 && (at as usize) < picture_len).then_some(at as usize)
    }
}

/// Window coordinates → picture coordinates, matching what `Letterbox` shows.
pub fn window_to_buffer(window: (usize, usize), picture: (usize, usize), at: Point) -> Point {
    let fit = Fit::new(window, picture);
    let (picture_w, picture_h) = (picture.0 as f32, picture.1 as f32);
    Point::new(((at.x - fit.offset_x) / fit.scale).clamp(0.0, picture_w - 1.0), ((at.y - fit.offset_y) / fit.scale).clamp(0.0, picture_h - 1.0))
}

/// Scales pictures into a window-sized buffer it keeps between frames.
#[derive(Default)]
pub struct Letterbox {
    pixels: Vec<u32>,
    /// For each window column, the picture column it shows (or none: a bar).
    columns: Vec<Option<usize>>,
    /// The window and picture sizes `columns` was worked out for.
    sizes: Option<((usize, usize), (usize, usize))>,
}

impl Letterbox {
    /// Shows `picture` (`size.0` × `size.1`, 0RGB) fitted to the window.
    pub fn show(&mut self, window: &mut Window, picture: &[u32], size: (usize, usize)) -> minifb::Result<()> {
        let window_size = window.get_size();
        if window_size.0 == 0 || window_size.1 == 0 {
            // Not laid out yet; minifb copes with any buffer then.
            return window.update_with_buffer(picture, size.0, size.1);
        }
        self.fit(picture, size, window_size);
        window.update_with_buffer(&self.pixels, window_size.0, window_size.1)
    }

    fn fit(&mut self, picture: &[u32], size: (usize, usize), window: (usize, usize)) {
        let fit = Fit::new(window, size);
        if self.sizes != Some((window, size)) {
            self.columns = (0..window.0).map(|x| Fit::picture_index(x, fit.offset_x, fit.scale, size.0)).collect();
            self.pixels = vec![BAR_COLOR; window.0 * window.1];
            self.sizes = Some((window, size));
        }
        for (y, row) in self.pixels.chunks_exact_mut(window.0).enumerate() {
            let Some(source_y) = Fit::picture_index(y, fit.offset_y, fit.scale, size.1) else {
                row.fill(BAR_COLOR);
                continue;
            };
            let source_row = &picture[source_y * size.0..][..size.0];
            for (pixel, column) in row.iter_mut().zip(&self.columns) {
                *pixel = column.map_or(BAR_COLOR, |x| source_row[x]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose every pixel says where it came from.
    fn numbered(width: usize, height: usize) -> Vec<u32> {
        (0..width * height).map(|i| i as u32 + 1).collect()
    }

    #[test]
    fn a_wide_window_gets_side_bars_and_an_undistorted_picture() {
        // 3:4 picture in a window wider than 3:4: the case minifb garbles.
        let (picture_size, window) = ((3, 4), (10, 8));
        let picture = numbered(3, 4);
        let mut letterbox = Letterbox::default();
        letterbox.fit(&picture, picture_size, window);
        // Scale 2: the picture is 6 wide, centred with 2-pixel bars.
        let row = |y: usize| &letterbox.pixels[y * window.0..][..window.0];
        assert_eq!(row(0), &[0, 0, 1, 1, 2, 2, 3, 3, 0, 0]);
        assert_eq!(row(1), row(0));
        assert_eq!(row(7), &[0, 0, 10, 10, 11, 11, 12, 12, 0, 0]);
    }

    #[test]
    fn a_tall_window_gets_bars_above_and_below() {
        let picture = numbered(2, 2);
        let mut letterbox = Letterbox::default();
        letterbox.fit(&picture, (2, 2), (4, 8));
        let rows: Vec<&[u32]> = letterbox.pixels.chunks(4).collect();
        assert_eq!(rows[1], &[0; 4]);
        assert_eq!(rows[2], &[1, 1, 2, 2]);
        assert_eq!(rows[5], &[3, 3, 4, 4]);
        assert_eq!(rows[6], &[0; 4]);
    }

    #[test]
    fn mouse_positions_map_back_to_the_pixels_shown() {
        let at = window_to_buffer((10, 8), (3, 4), Point::new(4.5, 7.5));
        assert_eq!((at.x as usize, at.y as usize), (1, 3));
        // Over a bar: clamped to the picture's edge.
        assert_eq!(window_to_buffer((10, 8), (3, 4), Point::new(0.0, 0.0)), Point::new(0.0, 0.0));
    }
}
