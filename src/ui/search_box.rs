//! The library's search: a field under the top bar and the keyboard to type
//! in it. Typing repaints only the field; the results follow once it pauses,
//! so the e-ink screen doesn't redraw the grid for every letter.

use super::keyboard::{Keyboard, Typed};
use super::theme::*;
use super::widgets::{icon_button, text_button};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::library::search::NameQuery;
use std::time::{Duration, Instant};

const MARGIN: f32 = 40.0;
const GAP: f32 = 20.0;
const FIELD_HEIGHT: f32 = 84.0;
const FIELD_INSET: f32 = 20.0;
const FIELD_ICON: f32 = 44.0;
const KEYBOARD_BUTTON_WIDTH: f32 = 250.0;
/// Low enough that two rows of cards and the pager fit above it.
const KEYBOARD_HEIGHT: f32 = 460.0;
const PLACEHOLDER: &str = "Search all names";
/// How long typing pauses before the results are looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(350);

/// What a press did.
#[derive(Debug, PartialEq, Eq)]
pub enum SearchInput {
    /// Not on the field or the keyboard.
    Missed,
    Consumed,
    /// Painted straight to the canvas.
    Painted,
    /// The results or the room for them changed: redraw the screen.
    Changed,
}

pub struct SearchBox {
    typed: String,
    /// What the results on screen are for; follows `typed` after a pause.
    query: NameQuery,
    last_typed: Option<Instant>,
    keyboard: Keyboard,
    keyboard_open: bool,
}

impl SearchBox {
    pub fn new() -> Self {
        Self { typed: String::new(), query: NameQuery::default(), last_typed: None, keyboard: Keyboard::new(keyboard_area()), keyboard_open: true }
    }

    pub fn query(&self) -> &NameQuery {
        &self.query
    }

    pub fn keyboard_open(&self) -> bool {
        self.keyboard_open
    }

    /// The room between the field and the keyboard (or the screen's end).
    pub fn results_area(&self) -> Rect {
        let top = field_row().bottom();
        let bottom = if self.keyboard_open { keyboard_area().y } else { SCREEN_HEIGHT as f32 };
        Rect::new(0.0, top, SCREEN_WIDTH as f32, bottom - top)
    }

    pub fn press(&mut self, pos: Point, canvas: &mut Canvas, text: &mut TextRenderer) -> SearchInput {
        if !self.typed.is_empty() && clear_button().contains(pos) {
            self.typed.clear();
            self.look_up();
            return SearchInput::Changed;
        }
        if keyboard_button().contains(pos) {
            self.keyboard_open = !self.keyboard_open;
            return SearchInput::Changed;
        }
        if field().contains(pos) {
            let opens = !self.keyboard_open;
            self.keyboard_open = true;
            return if opens { SearchInput::Changed } else { SearchInput::Consumed };
        }
        if !self.keyboard_open || pos.y < keyboard_area().y {
            return SearchInput::Missed;
        }
        let before = self.typed.len();
        let pressed = self.keyboard.press(pos, &mut self.typed);
        if self.typed.len() != before {
            self.last_typed = Some(Instant::now());
            self.draw_field(canvas, text);
        }
        match pressed {
            Typed::Text => SearchInput::Painted,
            Typed::Keys => {
                self.keyboard.draw(canvas, text);
                SearchInput::Painted
            }
            Typed::Nothing => SearchInput::Consumed,
        }
    }

    /// Looks up what was typed once typing has paused; true if the results may differ.
    pub fn poll(&mut self) -> bool {
        self.last_typed.is_some_and(|typed| typed.elapsed() >= TYPING_PAUSE) && self.look_up()
    }

    fn look_up(&mut self) -> bool {
        self.last_typed = None;
        let query = NameQuery::new(&self.typed);
        let changed = query != self.query;
        self.query = query;
        changed
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        self.draw_field(canvas, text);
        text_button(canvas, text, keyboard_button(), if self.keyboard_open { "Hide keyboard" } else { "Keyboard" }, false);
        if self.keyboard_open {
            self.keyboard.draw(canvas, text);
        }
    }

    fn draw_field(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let field = field();
        canvas.fill_rect(field, Gray::WHITE);
        canvas.stroke_rounded_rect(field, CORNER_RADIUS, Gray::BLACK, RULE_WIDTH);
        let icon = Rect::new(field.x + FIELD_INSET, field.center().y - FIELD_ICON / 2.0, FIELD_ICON, FIELD_ICON);
        draw_icon(canvas, Icon::Magnifier, icon, Gray::DARK);
        let left = icon.right() + FIELD_INSET;
        let typing = Rect::new(left, field.y, clear_button().x - left, field.h);
        let (shown, color) = if self.typed.is_empty() { (PLACEHOLDER, Gray::MID) } else { (self.typed.as_str(), Gray::BLACK) };
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, typing, shown, color, Align::Left);
        if !self.typed.is_empty() {
            icon_button(canvas, clear_button().inflate(-RULE_WIDTH), Icon::Close, false);
        }
        canvas.mark_dirty(field);
    }
}

fn field_row() -> Rect {
    Rect::new(MARGIN, TOPBAR_HEIGHT + GAP, SCREEN_WIDTH as f32 - 2.0 * MARGIN, FIELD_HEIGHT)
}

fn keyboard_button() -> Rect {
    let row = field_row();
    Rect::new(row.right() - KEYBOARD_BUTTON_WIDTH, row.y, KEYBOARD_BUTTON_WIDTH, row.h)
}

fn field() -> Rect {
    let row = field_row();
    Rect::new(row.x, row.y, row.w - KEYBOARD_BUTTON_WIDTH - GAP, row.h)
}

fn clear_button() -> Rect {
    let field = field();
    Rect::new(field.right() - field.h, field.y, field.h, field.h)
}

fn keyboard_area() -> Rect {
    Rect::new(MARGIN, SCREEN_HEIGHT as f32 - GAP - KEYBOARD_HEIGHT, SCREEN_WIDTH as f32 - 2.0 * MARGIN, KEYBOARD_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_follow_once_typing_pauses() {
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        let mut text = TextRenderer::new(crate::gfx::Fonts::load());
        let mut search = SearchBox::new();
        let digit_one = Point::new(keyboard_area().x + GAP, keyboard_area().y + GAP);
        assert_eq!(search.press(digit_one, &mut canvas, &mut text), SearchInput::Painted);
        assert!(!search.poll(), "still typing");
        assert!(search.query().is_empty());
        search.last_typed = Some(Instant::now() - TYPING_PAUSE);
        assert!(search.poll());
        assert_eq!(*search.query(), NameQuery::new("1"));
        assert_eq!(search.press(clear_button().center(), &mut canvas, &mut text), SearchInput::Changed);
        assert!(search.query().is_empty(), "clearing empties the results at once");
        assert_eq!(search.press(keyboard_button().center(), &mut canvas, &mut text), SearchInput::Changed);
        assert_eq!(search.press(digit_one, &mut canvas, &mut text), SearchInput::Missed, "a hidden keyboard takes no presses");
    }
}
