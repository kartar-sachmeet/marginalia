//! The magnifier: a pane docked at the bottom of the screen, the size of the
//! AI panel, showing part of the page enlarged. While it is open the page is
//! drawn smaller, fitted into the space above the pane, so the pane covers
//! nothing; hovering the pen over the page picks what the pane shows.
//!
//! Positions on the page ("page points") are those of the full-size page, as
//! notes are stored; `to_page` and `page_rect` convert between the two.

use super::theme::*;
use super::widgets::{hline, icon_button};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use tiny_skia::{IntRect, Pixmap};

/// How much larger than the full-size page the pane shows it.
pub const ZOOM: f32 = 2.0;
/// The same height as the AI panel, so the page gives up the same room for either.
const PANE_HEIGHT: f32 = AI_PANEL_HEIGHT;
/// Room for the close button with a little space above it.
const HEADER_HEIGHT: f32 = TOOL_BUTTON_SIZE + 16.0;
const PADDING: f32 = 16.0;
/// Hover moves shorter than this (in page points) keep the view where it is:
/// every change repaints the whole pane on e-ink.
const MOVE_THRESHOLD: f32 = 20.0;
/// Where the view starts before the pen has hovered: the top of the text block.
const START_FOCUS: (f32, f32) = (0.5, 0.2);

#[derive(Default)]
pub struct Magnifier {
    on: bool,
    /// The part of the page shown, in page points.
    source: Option<Rect>,
}

impl Magnifier {
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Opens or closes the pane; the caller redraws the screen.
    pub fn toggle(&mut self) {
        self.on = !self.on;
        self.source = None;
    }

    pub fn pane() -> Rect {
        Rect::new(0.0, SCREEN_HEIGHT as f32 - PANE_HEIGHT, SCREEN_WIDTH as f32, PANE_HEIGHT)
    }

    fn inside() -> Rect {
        let pane = Self::pane();
        Rect::new(PADDING, pane.y + HEADER_HEIGHT, pane.w - 2.0 * PADDING, pane.h - HEADER_HEIGHT - PADDING)
    }

    fn close_button() -> Rect {
        let pane = Self::pane();
        Rect::new(pane.right() - PADDING - TOOL_BUTTON_SIZE, pane.y + (HEADER_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    /// Whether `pos` is on the open pane.
    pub fn contains(&self, pos: Point) -> bool {
        self.on && Self::pane().contains(pos)
    }

    /// Whether `pos` is the pane's close button.
    pub fn is_close_button(&self, pos: Point) -> bool {
        self.on && Self::close_button().contains(pos)
    }

    /// The bottom of the space the page has: the pane's top while it is open.
    pub fn page_bottom(&self) -> f32 {
        if self.on {
            Self::pane().y
        } else {
            SCREEN_HEIGHT as f32
        }
    }

    /// How much smaller the page is drawn: 1 with the pane closed.
    pub fn page_scale(&self) -> f32 {
        self.page_bottom() / SCREEN_HEIGHT as f32
    }

    /// Where the whole page is drawn on screen: fitted above the pane, centred.
    pub fn page_rect(&self) -> Rect {
        let scale = self.page_scale();
        let width = SCREEN_WIDTH as f32 * scale;
        Rect::new((SCREEN_WIDTH as f32 - width) / 2.0, 0.0, width, SCREEN_HEIGHT as f32 * scale)
    }

    /// A screen position as a page point.
    pub fn to_page(&self, screen: Point) -> Point {
        let page = self.page_rect();
        let scale = self.page_scale();
        Point::new((screen.x - page.x) / scale, (screen.y - page.y) / scale)
    }

    /// The part of the page shown in the pane, in page points.
    pub fn source(&mut self) -> Rect {
        *self.source.get_or_insert_with(|| {
            let start = Point::new(SCREEN_WIDTH as f32 * START_FOCUS.0, SCREEN_HEIGHT as f32 * START_FOCUS.1);
            Self::source_around(start)
        })
    }

    fn source_around(focus: Point) -> Rect {
        let inside = Self::inside();
        let (width, height) = (inside.w / ZOOM, inside.h / ZOOM);
        Rect::new(
            (focus.x - width / 2.0).clamp(0.0, SCREEN_WIDTH as f32 - width),
            (focus.y - height / 2.0).clamp(0.0, SCREEN_HEIGHT as f32 - height),
            width,
            height,
        )
    }

    /// The pen hovering over the screen at `pos`. Returns the new source when
    /// the view should move; the caller then draws it.
    pub fn follow(&mut self, pos: Point) -> Option<Rect> {
        if !self.on || !self.page_rect().contains(pos) {
            return None;
        }
        let wanted = Self::source_around(self.to_page(pos));
        let current = self.source();
        if wanted.center().distance_to(current.center()) < MOVE_THRESHOLD {
            return None;
        }
        self.source = Some(wanted);
        Some(wanted)
    }

    /// Draws the pane, showing `page` (the full-size page with its notes)
    /// enlarged around the current source; `page_label` says which page it is.
    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer, page: &Pixmap, page_label: &str) {
        if !self.on {
            return;
        }
        let pane = Self::pane();
        canvas.fill_rect(pane, Gray::WHITE);
        hline(canvas, pane.x, pane.y, pane.w, Gray::BLACK);
        canvas.line(Point::new(pane.x, pane.y + 4.0), Point::new(pane.right(), pane.y + 4.0), Gray::BLACK, 2.0);
        let title = Rect::new(PADDING * 2.0, pane.y, pane.w / 2.0, HEADER_HEIGHT);
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, title, "Magnifier", Gray::BLACK, Align::Left);
        let header = Rect::new(pane.x, pane.y, pane.w, HEADER_HEIGHT);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, header, page_label, Gray::MID, Align::Center);
        let hint = Rect::new(pane.w * 0.62, pane.y, pane.w * 0.38 - TOOL_BUTTON_SIZE - 3.0 * PADDING, HEADER_HEIGHT);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, hint, "Hover the pen to move", Gray::MID, Align::Right);
        icon_button(canvas, Self::close_button(), Icon::Close, false);
        self.show(canvas, page);
    }

    /// Fills the pane with the current source, enlarged from `page`.
    pub fn show(&mut self, canvas: &mut Canvas, page: &Pixmap) {
        let source = self.source();
        let Some(area) = IntRect::from_xywh(source.x as i32, source.y as i32, source.w as u32, source.h as u32) else { return };
        if let Some(enlarged) = page.clone_rect(area) {
            canvas.draw_pixmap_scaled(&enlarged, Self::inside());
        }
        canvas.stroke_rect(Self::inside(), Gray::LIGHT, 1.0);
    }

    /// Fills the pane with a sharper picture of `source`, if it still shows that.
    /// Returns whether it did.
    pub fn sharpen(&self, canvas: &mut Canvas, source: Rect, picture: &Pixmap) -> bool {
        let current = self.on && self.source == Some(source);
        if current {
            canvas.draw_pixmap_scaled(picture, Self::inside());
            canvas.stroke_rect(Self::inside(), Gray::LIGHT, 1.0);
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_the_page_fits_above_the_pane_and_maps_back_to_page_points() {
        let mut magnifier = Magnifier::default();
        assert_eq!(magnifier.page_rect(), Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32));
        magnifier.toggle();
        let page = magnifier.page_rect();
        assert!((page.bottom() - Magnifier::pane().y).abs() < 0.01, "the page ends where the pane starts");
        assert!((page.w / page.h - SCREEN_WIDTH as f32 / SCREEN_HEIGHT as f32).abs() < 0.001, "same shape");
        let corner = magnifier.to_page(Point::new(page.right(), page.bottom()));
        assert!((corner.x - SCREEN_WIDTH as f32).abs() < 0.01 && (corner.y - SCREEN_HEIGHT as f32).abs() < 0.01);
    }

    #[test]
    fn hovering_moves_the_view_only_over_the_page_and_past_a_threshold() {
        let mut magnifier = Magnifier::default();
        magnifier.toggle();
        let page = magnifier.page_rect();
        let over_page = Point::new(page.x + page.w * 0.3, page.y + page.h * 0.7);
        let source = magnifier.follow(over_page).expect("moves");
        assert!(source.contains(magnifier.to_page(over_page)));
        assert!(magnifier.follow(Point::new(over_page.x + 2.0, over_page.y)).is_none(), "small move");
        assert!(magnifier.follow(Magnifier::pane().center()).is_none(), "over the pane itself");
        let inside = Magnifier::inside();
        assert!((source.w * ZOOM - inside.w).abs() < 0.01 && (source.h * ZOOM - inside.h).abs() < 0.01);
    }

    #[test]
    fn the_pane_shows_the_source_enlarged() {
        let mut magnifier = Magnifier::default();
        magnifier.toggle();
        let page_point = Point::new(400.0, 500.0);
        let page = magnifier.page_rect();
        let scale = magnifier.page_scale();
        let source = magnifier.follow(Point::new(page.x + page_point.x * scale, page.y + page_point.y * scale)).expect("moves");
        // A full-size page with one black square where the pen points.
        let mut full_page = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        full_page.fill_rect(Rect::new(page_point.x - 10.0, page_point.y - 10.0, 20.0, 20.0), Gray::BLACK);
        let mut screen = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        magnifier.show(&mut screen, full_page.pixmap());
        let inside = Magnifier::inside();
        let shown = Point::new(inside.x + (page_point.x - source.x) * ZOOM, inside.y + (page_point.y - source.y) * ZOOM);
        let index = (shown.y as usize * SCREEN_WIDTH as usize + shown.x as usize) * 4;
        assert_eq!(screen.pixmap().data()[index], 0, "the square shows where the pen points, enlarged");
    }
}
