//! The AI helper's scratch sheet, the bottom section of the AI panel's "AI
//! helper" tab: the AI's worked answers (steps, diagrams, graphs) and the
//! user's own ink, one answer below the other.
//!
//! It scrolls with a finger drag, applied when the finger lifts (one e-ink
//! redraw instead of one per movement), or with the buttons floating over its
//! right edge: up, down, taller/shorter, and clear.

use super::ai_drawing::{text_bottom, to_content, Drawn};
use super::page_render::draw_text_item;
use super::theme::*;
use super::widgets::{icon_button, popover};
use crate::ai::requests::CanvasItem;
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::eraser::erase_at;
use crate::ink::{Author, Stroke};
use crate::library::{HelperSheet, TextItem};

const FLOATING_BUTTON: f32 = 76.0;
const FLOATING_GAP: f32 = 12.0;
/// The strip on the right kept clear of the AI's drawing, under the floating buttons.
const FLOATING_COLUMN: f32 = FLOATING_BUTTON + 2.0 * FLOATING_GAP;
/// Space between one answer and the next.
const SECTION_GAP: f32 = 64.0;
/// Each answer starts with the request it answers, small.
const HEADING_PX: f32 = 26.0;
const HEADING_MARGIN: f32 = 16.0;
/// A single answer can't be taller than this (guards against runaway coordinates).
const MAX_SECTION_HEIGHT: f32 = 20_000.0;
/// The scroll buttons move by this fraction of the visible height.
const SCROLL_STEP_FRACTION: f32 = 0.8;
/// Room left under the last answer, so it never ends flush with the bottom edge.
const BOTTOM_PADDING: f32 = 96.0;
/// Fingers wobble; shorter drags are taps, not scrolls.
const MIN_SCROLL_DRAG: f32 = 30.0;
const SCROLLBAR_WIDTH: f32 = 6.0;
const MIN_SCROLLBAR_LENGTH: f32 = 40.0;
/// How much of the end of the sheet is shown to the AI for follow-up questions.
const CONTEXT_HEIGHT: f32 = 1600.0;
/// Keeps the empty-sheet hint off the rounded border.
const HINT_INSET: f32 = 24.0;
const EMPTY_HINT: &str = "Worked answers appear here. Lasso a problem on the page or write a question above, then send.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetButton {
    Up,
    Down,
    /// Makes the panel taller or shorter.
    Expand,
    Clear,
}

const BUTTONS: [(SheetButton, Icon); 4] =
    [(SheetButton::Up, Icon::ChevronUp), (SheetButton::Down, Icon::ChevronDown), (SheetButton::Expand, Icon::Expand), (SheetButton::Clear, Icon::Trash)];

pub struct SheetView {
    sheet: HelperSheet,
    /// Sheet y shown at the top of the view.
    scroll: f32,
    finger_down: Option<Point>,
    /// Changed since the host last saved it.
    unsaved: bool,
}

impl SheetView {
    pub fn new(sheet: HelperSheet) -> Self {
        Self { sheet, scroll: 0.0, finger_down: None, unsaved: false }
    }

    pub fn sheet(&self) -> &HelperSheet {
        &self.sheet
    }

    /// True once after each change, so the host saves it.
    pub fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    /// Width the AI may draw in, left of the floating buttons.
    pub fn drawing_width(view: Rect) -> f32 {
        view.w - FLOATING_COLUMN
    }

    fn button_rect(view: Rect, index: usize) -> Rect {
        let x = view.right() - FLOATING_GAP - FLOATING_BUTTON;
        // Up and down at the top; taller/shorter and clear at the bottom, away from them.
        let y = if index < 2 {
            view.y + FLOATING_GAP + index as f32 * (FLOATING_BUTTON + FLOATING_GAP)
        } else {
            view.bottom() - (BUTTONS.len() - index) as f32 * (FLOATING_BUTTON + FLOATING_GAP)
        };
        Rect::new(x, y, FLOATING_BUTTON, FLOATING_BUTTON)
    }

    pub fn button_at(view: Rect, pos: Point) -> Option<SheetButton> {
        BUTTONS.iter().enumerate().find(|(index, _)| Self::button_rect(view, *index).contains(pos)).map(|(_, (button, _))| *button)
    }

    fn max_scroll(&self, view: Rect) -> f32 {
        (self.sheet.height + BOTTOM_PADDING - view.h).max(0.0)
    }

    /// Scrolls by `delta` sheet pixels; returns whether anything moved.
    fn scroll_by(&mut self, view: Rect, delta: f32) -> bool {
        let scroll = (self.scroll + delta).clamp(0.0, self.max_scroll(view));
        let moved = scroll != self.scroll;
        self.scroll = scroll;
        moved
    }

    /// Handles a floating button other than Expand (the panel owns its height).
    /// Returns whether the view changed.
    pub fn press(&mut self, view: Rect, button: SheetButton) -> bool {
        let step = view.h * SCROLL_STEP_FRACTION;
        match button {
            SheetButton::Up => self.scroll_by(view, -step),
            SheetButton::Down => self.scroll_by(view, step),
            SheetButton::Clear => {
                let had_content = !self.sheet.is_empty();
                self.sheet = HelperSheet::default();
                self.scroll = 0.0;
                self.unsaved = true;
                had_content
            }
            SheetButton::Expand => false,
        }
    }

    /// Keeps the scroll position valid after the view changed size.
    pub fn fit(&mut self, view: Rect) {
        self.scroll = self.scroll.min(self.max_scroll(view));
    }

    /// A finger on the sheet: remembered on touch, scrolls when lifted.
    pub fn finger(&mut self, view: Rect, pos: Point, lifted: bool) -> bool {
        if !lifted {
            self.finger_down.get_or_insert(pos);
            return false;
        }
        let Some(start) = self.finger_down.take() else { return false };
        let dragged = start.y - pos.y;
        dragged.abs() >= MIN_SCROLL_DRAG && self.scroll_by(view, dragged)
    }

    fn to_sheet(&self, view: Rect, pos: Point) -> Point {
        Point::new(pos.x - view.x, pos.y - view.y + self.scroll)
    }

    /// Keeps a stroke the user wrote on the view (in screen coordinates).
    pub fn add_user_stroke(&mut self, view: Rect, mut stroke: Stroke) {
        stroke.translate(-view.x, self.scroll - view.y);
        self.sheet.height = self.sheet.height.max(stroke.bounds().bottom());
        self.sheet.strokes.push(stroke);
        self.unsaved = true;
    }

    pub fn erase(&mut self, view: Rect, pos: Point) -> bool {
        let at = self.to_sheet(view, pos);
        let erased = erase_at(&mut self.sheet.strokes, at, ERASER_RADIUS);
        self.unsaved |= erased;
        erased
    }

    /// Adds the AI's answer below the earlier ones and scrolls to its start.
    pub fn add_answer(&mut self, view: Rect, request: &str, items: &[CanvasItem], text: &mut TextRenderer) {
        let top = if self.sheet.is_empty() { 0.0 } else { self.sheet.height + SECTION_GAP };
        let heading = TextItem {
            x: 0.0,
            y: top,
            width: Self::drawing_width(view),
            size: HEADING_PX,
            text: format!("• {}", request.trim()),
            author: Author::Ai,
        };
        let mut bottom = text_bottom(text, &heading);
        let answer_area = Rect::new(0.0, bottom + HEADING_MARGIN, Self::drawing_width(view), MAX_SECTION_HEIGHT);
        self.sheet.texts.push(heading);
        for drawn in items.iter().filter_map(|item| to_content(item, answer_area)) {
            match drawn {
                Drawn::Stroke(stroke) => {
                    bottom = bottom.max(stroke.bounds().bottom());
                    self.sheet.strokes.push(stroke);
                }
                Drawn::Text(item) => {
                    bottom = bottom.max(text_bottom(text, &item));
                    self.sheet.texts.push(item);
                }
            }
        }
        self.sheet.height = self.sheet.height.max(bottom);
        self.scroll = top.min(self.max_scroll(view));
        self.unsaved = true;
    }

    /// Draws the part of the sheet from `top`, `width` x `height`, on white.
    fn render(&self, text: &mut TextRenderer, width: f32, top: f32, height: f32) -> Canvas {
        let mut canvas = Canvas::new(width.ceil() as u32, height.ceil() as u32);
        canvas.clear(Gray::WHITE);
        for stroke in &self.sheet.strokes {
            let bounds = stroke.bounds();
            if bounds.bottom() >= top && bounds.y <= top + height {
                let mut shifted = stroke.clone();
                shifted.translate(0.0, -top);
                shifted.render(&mut canvas);
            }
        }
        for item in self.sheet.texts.iter().filter(|item| item.y <= top + height) {
            if text_bottom(text, item) >= top {
                draw_text_item(&mut canvas, text, &TextItem { y: item.y - top, ..item.clone() });
            }
        }
        canvas
    }

    /// The end of the sheet, for the AI to see what it answered before.
    pub fn context_png(&self, view: Rect, text: &mut TextRenderer, max_edge: u32) -> Option<Vec<u8>> {
        if self.sheet.is_empty() {
            return None;
        }
        let height = self.sheet.height.min(CONTEXT_HEIGHT);
        let canvas = self.render(text, Self::drawing_width(view), self.sheet.height - height, height);
        canvas.region_png(canvas.bounds(), Some(max_edge)).ok().map(|(png, _, _)| png)
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, view: Rect) {
        if self.sheet.is_empty() {
            canvas.fill_rect(view, Gray::WHITE);
            let hint = Rect::new(view.x, view.y, Self::drawing_width(view), view.h).inflate(-HINT_INSET);
            text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, hint, EMPTY_HINT, Gray::MID, Align::Center);
        } else {
            let visible = self.render(text, view.w, self.scroll, view.h);
            canvas.draw_pixmap_scaled(visible.pixmap(), view);
            self.draw_scrollbar(canvas, view);
        }
        canvas.stroke_rounded_rect(view, CORNER_RADIUS, Gray::LIGHT, RULE_WIDTH);
        for (index, (_, icon)) in BUTTONS.iter().enumerate() {
            let rect = Self::button_rect(view, index);
            popover(canvas, rect);
            icon_button(canvas, rect.inflate(-4.0), *icon, false);
        }
    }

    fn draw_scrollbar(&self, canvas: &mut Canvas, view: Rect) {
        let total = self.sheet.height + BOTTOM_PADDING;
        if total <= view.h {
            return;
        }
        let length = (view.h * view.h / total).max(MIN_SCROLLBAR_LENGTH);
        let y = view.y + (view.h - length) * (self.scroll / self.max_scroll(view));
        let x = view.right() - FLOATING_COLUMN - SCROLLBAR_WIDTH;
        canvas.fill_rect(Rect::new(x, y, SCROLLBAR_WIDTH, length), Gray::MID);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::requests::CanvasPoint;
    use crate::gfx::Fonts;
    use crate::ink::InkTool;

    fn view() -> Rect {
        Rect::new(24.0, 1000.0, 1356.0, 600.0)
    }

    #[test]
    fn scrolling_stays_within_the_content() {
        let mut sheet = SheetView::new(HelperSheet { height: 2000.0, ..HelperSheet::default() });
        assert!(!sheet.press(view(), SheetButton::Up), "already at the top");
        assert!(sheet.press(view(), SheetButton::Down));
        assert_eq!(sheet.scroll, 480.0);
        for _ in 0..10 {
            sheet.press(view(), SheetButton::Down);
        }
        assert_eq!(sheet.scroll, 2000.0 + BOTTOM_PADDING - 600.0);
        // A finger drag upwards scrolls down the sheet, applied on lift.
        sheet.scroll = 0.0;
        assert!(!sheet.finger(view(), Point::new(500.0, 1500.0), false));
        assert!(sheet.finger(view(), Point::new(500.0, 1200.0), true));
        assert_eq!(sheet.scroll, 300.0);
    }

    #[test]
    fn user_ink_is_stored_in_sheet_coordinates() {
        let mut sheet = SheetView::new(HelperSheet { height: 2000.0, ..HelperSheet::default() });
        sheet.scroll = 500.0;
        let stroke = Stroke::from_points(InkTool::Fineliner, 3.0, &[Point::new(124.0, 1100.0), Point::new(224.0, 1150.0)], Author::User);
        sheet.add_user_stroke(view(), stroke);
        let first = sheet.sheet().strokes[0].points[0];
        assert_eq!((first.x, first.y), (100.0, 600.0));
        assert!(sheet.take_unsaved() && !sheet.take_unsaved());
    }

    #[test]
    fn answers_stack_below_each_other() {
        let mut text = TextRenderer::new(Fonts::load());
        let mut sheet = SheetView::new(HelperSheet::default());
        let line = CanvasItem {
            kind: "polyline".into(),
            points: vec![CanvasPoint { x: 0.0, y: 0.0 }, CanvasPoint { x: 100.0, y: 300.0 }],
            text: String::new(),
            size: 0.0,
            stroke_width: 4.0,
        };
        sheet.add_answer(view(), "first", std::slice::from_ref(&line), &mut text);
        let first_end = sheet.sheet().height;
        assert!(first_end >= 300.0);
        sheet.add_answer(view(), "second", &[line], &mut text);
        let second_heading = &sheet.sheet().texts[1];
        assert_eq!(second_heading.y, first_end + SECTION_GAP);
        assert!(sheet.scroll > 0.0, "scrolled to the new answer");
    }
}
