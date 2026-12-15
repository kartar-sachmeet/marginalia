//! Pinch to zoom on PDF pages.
//!
//! The page is addressed in "page pixels": the screen's pixels with the page
//! fitted to the whole screen, which is where notes are stored. Zoomed in, the
//! screen shows part of that page, `scale` times larger.

use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};

/// The closest you can zoom in.
pub const MAX_ZOOM: f32 = 4.0;
/// Pinched back to within this of the whole page, the page fits again.
const SNAP_TO_FIT: f32 = 1.1;
const PERCENT: f32 = 100.0;

/// Where the page lands on screen: screen = page × scale + shift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMapping {
    pub scale: f32,
    pub shift: Point,
}

impl PageMapping {
    /// The page point under `screen`.
    pub fn to_page(self, screen: Point) -> Point {
        Point::new((screen.x - self.shift.x) / self.scale, (screen.y - self.shift.y) / self.scale)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageZoom {
    scale: f32,
    /// The page point at the screen's top-left corner.
    offset: Point,
}

impl PageZoom {
    /// The whole page, as it opens.
    pub const FIT: Self = Self { scale: 1.0, offset: Point { x: 0.0, y: 0.0 } };

    pub fn is_fit(self) -> bool {
        self == Self::FIT
    }

    pub fn scale(self) -> f32 {
        self.scale
    }

    pub fn percent(self) -> u32 {
        (self.scale * PERCENT).round() as u32
    }

    /// The part of the page on screen, in page pixels.
    pub fn visible(self) -> Rect {
        let (width, height) = screen_size();
        Rect::new(self.offset.x, self.offset.y, width / self.scale, height / self.scale)
    }

    pub fn mapping(self) -> PageMapping {
        PageMapping { scale: self.scale, shift: Point::new(-self.offset.x * self.scale, -self.offset.y * self.scale) }
    }

    /// The zoom that `start` becomes when two fingers that began around `from`
    /// are now around `to`, spread `ratio` times as far apart: the page point
    /// that was between the fingers stays between them.
    pub fn pinched(start: PageZoom, from: Point, to: Point, ratio: f32) -> Self {
        let scale = (start.scale * ratio).clamp(1.0, MAX_ZOOM);
        let anchor = start.mapping().to_page(from);
        Self::clamped(scale, Point::new(anchor.x - to.x / scale, anchor.y - to.y / scale))
    }

    /// When the fingers lift: nearly the whole page snaps back to it.
    pub fn settled(self) -> Self {
        if self.scale < SNAP_TO_FIT {
            Self::FIT
        } else {
            self
        }
    }

    /// Moved by `delta` screen pixels, as a finger dragging the page would.
    pub fn dragged(self, delta: Point) -> Self {
        Self::clamped(self.scale, Point::new(self.offset.x - delta.x / self.scale, self.offset.y - delta.y / self.scale))
    }

    /// The same zoom and column, at the top of a page (for the next page).
    pub fn at_top(self) -> Self {
        Self::clamped(self.scale, Point::new(self.offset.x, 0.0))
    }

    /// The same zoom and column, at the bottom of a page (for the previous one).
    pub fn at_bottom(self) -> Self {
        Self::clamped(self.scale, Point::new(self.offset.x, f32::MAX))
    }

    /// Keeps the screen on the page.
    fn clamped(scale: f32, offset: Point) -> Self {
        let (width, height) = screen_size();
        let furthest = Point::new(width - width / scale, height - height / scale);
        Self { scale, offset: Point::new(offset.x.clamp(0.0, furthest.x), offset.y.clamp(0.0, furthest.y)) }
    }
}

fn screen_size() -> (f32, f32) {
    (SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        a.distance_to(b) < 0.01
    }

    #[test]
    fn the_point_between_the_fingers_stays_put() {
        let fingers = Point::new(400.0, 600.0);
        let zoom = PageZoom::pinched(PageZoom::FIT, fingers, fingers, 2.0);
        assert_eq!(zoom.scale(), 2.0);
        assert!(close(zoom.mapping().to_page(fingers), fingers), "{zoom:?}");
        // Moving both fingers drags the page with them.
        let moved = PageZoom::pinched(zoom, fingers, Point::new(300.0, 600.0), 1.0);
        assert!(close(moved.mapping().to_page(Point::new(300.0, 600.0)), fingers), "{moved:?}");
    }

    #[test]
    fn zoom_stays_on_the_page_and_within_limits() {
        let corner = Point::new(0.0, 0.0);
        let zoom = PageZoom::pinched(PageZoom::FIT, corner, Point::new(700.0, 900.0), 10.0);
        assert_eq!(zoom.scale(), MAX_ZOOM);
        assert_eq!(zoom.visible().x, 0.0);
        assert_eq!(zoom.visible().y, 0.0);
        let out = PageZoom::pinched(zoom, corner, corner, 0.1);
        assert_eq!(out.scale(), 1.0);
        assert!(out.is_fit());
        let far = zoom.dragged(Point::new(-1.0e6, -1.0e6)).visible();
        assert!((far.right() - SCREEN_WIDTH as f32).abs() < 0.01 && (far.bottom() - SCREEN_HEIGHT as f32).abs() < 0.01, "{far:?}");
    }

    #[test]
    fn nearly_whole_pages_snap_back_and_pages_turn_to_their_top_or_bottom() {
        let middle = Point::new(700.0, 900.0);
        assert!(PageZoom::pinched(PageZoom::FIT, middle, middle, 1.05).settled().is_fit());
        let zoom = PageZoom::pinched(PageZoom::FIT, middle, middle, 2.0);
        assert_eq!(zoom.settled(), zoom);
        assert_eq!(zoom.at_top().visible().y, 0.0);
        assert!((zoom.at_bottom().visible().bottom() - SCREEN_HEIGHT as f32).abs() < 0.01);
        assert_eq!(zoom.at_top().visible().x, zoom.visible().x, "the column stays");
    }
}
