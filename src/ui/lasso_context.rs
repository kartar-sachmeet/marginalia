//! The reader's lasso: what gets sent to the AI helper, and how.
//!
//! Tap the lasso button and circle part of the page; then write what you want
//! right there on the page, and tap the small "To AI" flag by the loop.
//! Double-tap the button instead to collect several parts first, from any
//! pages (turn pages as usual, or jump with the page-number pad in the bar),
//! then tap Done, write, and send the same way.
//!
//! Once sent, the flag turns into "Thinking…" where it stood until the answer
//! arrives; the reader returns to the page the lasso started on and keeps the
//! handwritten request as a note on its page.
//!
//! The reader owns the gestures and the page; this module keeps the parts,
//! the written instruction, and the flag, bar and pad that steer it.

use super::theme::*;
use super::widgets::{icon_button, popover, text_button};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::eraser::erase_at;
use crate::ink::Stroke;
use crate::reader::Position;
use std::time::{Duration, Instant};

/// A second tap on the lasso button within this time means "collect".
const DOUBLE_TAP: Duration = Duration::from_millis(450);
const LOOP_LINE_WIDTH: f32 = 2.0;
const FLAG_SEND_WIDTH: f32 = 170.0;
const FLAG_HEIGHT: f32 = 64.0;
const FLAG_GAP: f32 = 12.0;
/// The flag stays clear of the page number row and the screen edges.
const FLAG_MARGIN: f32 = 24.0;
const FOOTER_HEIGHT: f32 = 80.0;
const BAR_BUTTON_WIDTH: f32 = 150.0;
const BAR_GAP: f32 = 16.0;
const KEYPAD_KEY: (f32, f32) = (132.0, 96.0);
const KEYPAD_GAP: f32 = 12.0;
const KEYPAD_COLUMNS: usize = 3;
const KEYPAD_KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "Del", "0", "Go"];
const KEYPAD_DISPLAY_HEIGHT: f32 = 90.0;
const MAX_PAGE_DIGITS: usize = 5;

/// One circled part, ready to send: where it is, and what the AI will see of it.
pub struct ContextPart {
    /// Start of the page it was circled on, so its outline shows there.
    pub page_start: Position,
    pub page_number: Option<usize>,
    pub polygon: Vec<Point>,
    pub bounds: Rect,
    /// A sharp crop of the region (book text, pictures and the user's notes).
    pub png: Vec<u8>,
    /// The book text inside the loop.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    /// One loop, then straight on to writing.
    Single,
    /// Loops on any number of pages until Done.
    Collect,
    /// The parts are chosen; the pen writes the instruction.
    Instruct,
}

/// A sent request, shown as "Thinking…" where its flag was.
struct Waiting {
    page_start: Position,
    flag: Rect,
}

/// What a send hands back to the reader.
pub struct Sent {
    /// The page the lasso was started on, to return to.
    pub origin: Position,
    /// The handwritten request, to keep as notes on the page it was written on.
    pub instruction: Vec<Stroke>,
}

/// What the reader should do after a press on the lasso's controls.
pub enum ContextAction {
    Redraw,
    Send,
    /// The lasso was put away; the reader may bring the AI panel back.
    Cancelled,
    GoToPage(usize),
}

pub struct LassoContext {
    mode: Mode,
    parts: Vec<ContextPart>,
    instruction: Vec<Stroke>,
    last_button_tap: Option<Instant>,
    /// Digits typed on the page-number pad, while it is open.
    keypad: Option<String>,
    /// The page the reader was on when the lasso was picked up.
    origin: Position,
    waiting: Option<Waiting>,
}

impl LassoContext {
    pub fn new() -> Self {
        Self { mode: Mode::Off, parts: Vec::new(), instruction: Vec::new(), last_button_tap: None, keypad: None, origin: Position::default(), waiting: None }
    }

    pub fn is_active(&self) -> bool {
        self.mode != Mode::Off
    }

    /// The next pen loop on the page selects.
    pub fn wants_loop(&self) -> bool {
        matches!(self.mode, Mode::Single | Mode::Collect)
    }

    /// Pen strokes on the page are the instruction, not notes.
    pub fn takes_writing(&self) -> bool {
        self.mode == Mode::Instruct
    }

    /// Pages can be turned (with the pen corners too) while collecting.
    pub fn allows_page_turns(&self) -> bool {
        matches!(self.mode, Mode::Off | Mode::Collect)
    }

    /// The lasso button, tapped while reading `page_start`: on, double-tap
    /// for collecting, or off again.
    pub fn button_tapped(&mut self, page_start: Position) {
        let now = Instant::now();
        let double = self.last_button_tap.is_some_and(|last| now.duration_since(last) <= DOUBLE_TAP);
        self.last_button_tap = Some(now);
        match self.mode {
            Mode::Off => self.start_single(page_start),
            Mode::Single if double && self.parts.is_empty() => self.mode = Mode::Collect,
            _ => self.reset(),
        }
    }

    /// Starts a single loop (also the AI panel's lasso button).
    pub fn start_single(&mut self, page_start: Position) {
        self.reset();
        self.mode = Mode::Single;
        self.origin = page_start;
    }

    /// The request went out from `page_start`: the flag there becomes "Thinking…".
    pub fn sent(&mut self, page_start: Position) -> Sent {
        let (send, cancel) = self.flag(page_start);
        self.waiting = Some(Waiting { page_start, flag: send.union(&cancel) });
        let sent = Sent { origin: self.origin, instruction: std::mem::take(&mut self.instruction) };
        self.reset();
        sent
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn answered(&mut self) {
        self.waiting = None;
    }

    pub fn add_part(&mut self, part: ContextPart) {
        self.parts.push(part);
        if self.mode == Mode::Single {
            self.mode = Mode::Instruct;
        }
    }

    pub fn add_instruction(&mut self, stroke: Stroke) {
        self.instruction.push(stroke);
    }

    pub fn erase_instruction(&mut self, at: Point) -> bool {
        erase_at(&mut self.instruction, at, ERASER_RADIUS)
    }

    pub fn parts(&self) -> &[ContextPart] {
        &self.parts
    }

    pub fn instruction(&self) -> &[Stroke] {
        &self.instruction
    }

    pub fn reset(&mut self) {
        self.mode = Mode::Off;
        self.parts.clear();
        self.instruction.clear();
        self.keypad = None;
    }

    // ----- layout -------------------------------------------------------------

    /// The "To AI" flag and its cancel button, by the newest loop on this page
    /// (or above the page number when the parts are on other pages).
    fn flag(&self, page_start: Position) -> (Rect, Rect) {
        let width = FLAG_SEND_WIDTH + FLAG_GAP + FLAG_HEIGHT;
        let anchor = self.parts.iter().rev().find(|part| part.page_start == page_start).map(|part| part.bounds);
        let (x, y) = match anchor {
            Some(bounds) => (bounds.right() - width, bounds.bottom() + FLAG_GAP),
            None => ((SCREEN_WIDTH as f32 - width) / 2.0, SCREEN_HEIGHT as f32),
        };
        let x = x.clamp(FLAG_MARGIN, SCREEN_WIDTH as f32 - width - FLAG_MARGIN);
        let y = y.clamp(TOPBAR_HEIGHT, SCREEN_HEIGHT as f32 - FOOTER_HEIGHT - FLAG_HEIGHT - FLAG_MARGIN);
        let send = Rect::new(x, y, FLAG_SEND_WIDTH, FLAG_HEIGHT);
        (send, Rect::new(send.right() + FLAG_GAP, y, FLAG_HEIGHT, FLAG_HEIGHT))
    }

    fn bar() -> Rect {
        Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, TOPBAR_HEIGHT)
    }

    /// Collecting bar buttons, from the right: cancel, Done, Page.
    fn bar_button(slot_from_right: usize) -> Rect {
        let size = TOOL_BUTTON_SIZE;
        let cancel_x = SCREEN_WIDTH as f32 - BAR_GAP - size;
        let x = match slot_from_right {
            0 => cancel_x,
            slot => cancel_x - slot as f32 * (BAR_BUTTON_WIDTH + BAR_GAP),
        };
        let width = if slot_from_right == 0 { size } else { BAR_BUTTON_WIDTH };
        Rect::new(x, (TOPBAR_HEIGHT - size) / 2.0, width, size)
    }

    fn keypad_rect() -> Rect {
        let rows = KEYPAD_KEYS.len().div_ceil(KEYPAD_COLUMNS) as f32;
        let width = KEYPAD_COLUMNS as f32 * KEYPAD_KEY.0 + (KEYPAD_COLUMNS as f32 + 1.0) * KEYPAD_GAP;
        let height = KEYPAD_DISPLAY_HEIGHT + rows * (KEYPAD_KEY.1 + KEYPAD_GAP) + KEYPAD_GAP;
        Rect::new((SCREEN_WIDTH as f32 - width) / 2.0, TOPBAR_HEIGHT + KEYPAD_GAP * 2.0, width, height)
    }

    fn keypad_key(index: usize) -> Rect {
        let pad = Self::keypad_rect();
        let (col, row) = ((index % KEYPAD_COLUMNS) as f32, (index / KEYPAD_COLUMNS) as f32);
        Rect::new(
            pad.x + KEYPAD_GAP + col * (KEYPAD_KEY.0 + KEYPAD_GAP),
            pad.y + KEYPAD_DISPLAY_HEIGHT + row * (KEYPAD_KEY.1 + KEYPAD_GAP),
            KEYPAD_KEY.0,
            KEYPAD_KEY.1,
        )
    }

    // ----- input --------------------------------------------------------------

    /// A press on the lasso's own controls; `None` if it missed them.
    pub fn press(&mut self, pos: Point, page_start: Position) -> Option<ContextAction> {
        if self.keypad.is_some() {
            return Some(self.press_keypad(pos));
        }
        match self.mode {
            Mode::Collect if Self::bar().contains(pos) => Some(self.press_bar(pos)),
            Mode::Instruct => {
                let (send, cancel) = self.flag(page_start);
                if send.contains(pos) {
                    Some(ContextAction::Send)
                } else if cancel.contains(pos) {
                    self.reset();
                    Some(ContextAction::Cancelled)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn press_bar(&mut self, pos: Point) -> ContextAction {
        if Self::bar_button(0).contains(pos) {
            self.reset();
            return ContextAction::Cancelled;
        }
        if Self::bar_button(1).contains(pos) {
            if self.parts.is_empty() {
                self.reset();
                return ContextAction::Cancelled;
            }
            self.mode = Mode::Instruct;
        } else if Self::bar_button(2).contains(pos) {
            self.keypad = Some(String::new());
        }
        ContextAction::Redraw
    }

    fn press_keypad(&mut self, pos: Point) -> ContextAction {
        let Some(digits) = self.keypad.as_mut() else { return ContextAction::Redraw };
        if !Self::keypad_rect().contains(pos) {
            self.keypad = None;
            return ContextAction::Redraw;
        }
        let Some(key) = (0..KEYPAD_KEYS.len()).find(|&index| Self::keypad_key(index).contains(pos)).map(|index| KEYPAD_KEYS[index]) else {
            return ContextAction::Redraw;
        };
        match key {
            "Del" => {
                digits.pop();
            }
            "Go" => {
                let page = digits.parse().ok().filter(|&page: &usize| page > 0);
                self.keypad = None;
                if let Some(page) = page {
                    return ContextAction::GoToPage(page);
                }
            }
            digit if digits.len() < MAX_PAGE_DIGITS => digits.push_str(digit),
            _ => {}
        }
        ContextAction::Redraw
    }

    // ----- drawing ------------------------------------------------------------

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, page_start: Position, page_count: Option<usize>) {
        for part in self.parts.iter().filter(|part| part.page_start == page_start) {
            canvas.dashed_polyline(&part.polygon, Gray::BLACK, LOOP_LINE_WIDTH, true);
        }
        for stroke in &self.instruction {
            stroke.render(canvas);
        }
        match self.mode {
            Mode::Collect => self.draw_bar(canvas, text),
            Mode::Instruct => self.draw_flag(canvas, text, page_start),
            Mode::Off | Mode::Single => {}
        }
        if let Some(waiting) = &self.waiting {
            Self::draw_thinking(canvas, text, waiting, page_start);
        }
        if let Some(digits) = &self.keypad {
            Self::draw_keypad(canvas, text, digits, page_count);
        }
    }

    fn draw_flag(&self, canvas: &mut Canvas, text: &mut TextRenderer, page_start: Position) {
        let (send, cancel) = self.flag(page_start);
        popover(canvas, send.union(&cancel).inflate(FLAG_GAP / 2.0));
        text_button(canvas, text, send, "To AI", true);
        icon_button(canvas, cancel, Icon::Close, false);
    }

    /// Where the flag was on the page asked about; above the page number elsewhere.
    fn draw_thinking(canvas: &mut Canvas, text: &mut TextRenderer, waiting: &Waiting, page_start: Position) {
        let rect = if waiting.page_start == page_start {
            waiting.flag
        } else {
            let bottom = SCREEN_HEIGHT as f32 - FOOTER_HEIGHT - FLAG_MARGIN;
            Rect::new((SCREEN_WIDTH as f32 - waiting.flag.w) / 2.0, bottom - FLAG_HEIGHT, waiting.flag.w, FLAG_HEIGHT)
        };
        popover(canvas, rect.inflate(FLAG_GAP / 2.0));
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, rect, "Thinking…", Gray::BLACK, Align::Center);
    }

    fn draw_bar(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let bar = Self::bar();
        canvas.fill_rect(bar, Gray::WHITE);
        canvas.line(Point::new(0.0, bar.bottom()), Point::new(bar.right(), bar.bottom()), Gray::BLACK, RULE_WIDTH);
        let label_right = Self::bar_button(2).x - BAR_GAP;
        let count = match self.parts.len() {
            0 => "Circle what the AI should see; turn pages freely".to_owned(),
            1 => "1 part collected".to_owned(),
            n => format!("{n} parts collected"),
        };
        let label = Rect::new(BAR_GAP * 2.0, bar.y, label_right - BAR_GAP * 2.0, bar.h);
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, label, &count, Gray::BLACK, Align::Left);
        text_button(canvas, text, Self::bar_button(2), "Page", self.keypad.is_some());
        text_button(canvas, text, Self::bar_button(1), "Done", true);
        icon_button(canvas, Self::bar_button(0), Icon::Close, false);
    }

    fn draw_keypad(canvas: &mut Canvas, text: &mut TextRenderer, digits: &str, page_count: Option<usize>) {
        let pad = Self::keypad_rect();
        popover(canvas, pad);
        let display = Rect::new(pad.x, pad.y, pad.w, KEYPAD_DISPLAY_HEIGHT);
        let typed = if digits.is_empty() { "_" } else { digits };
        let label = match page_count {
            Some(count) => format!("Go to page {typed} of {count}"),
            None => format!("Go to page {typed}"),
        };
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, display, &label, Gray::BLACK, Align::Center);
        for (index, key) in KEYPAD_KEYS.iter().enumerate() {
            text_button(canvas, text, Self::keypad_key(index), key, *key == "Go");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(page_start: Position) -> ContextPart {
        ContextPart { page_start, page_number: Some(3), polygon: Vec::new(), bounds: Rect::new(100.0, 300.0, 600.0, 200.0), png: Vec::new(), text: String::new() }
    }

    #[test]
    fn one_tap_circles_once_then_takes_writing() {
        let mut lasso = LassoContext::new();
        lasso.button_tapped(Position::default());
        assert!(lasso.wants_loop() && !lasso.allows_page_turns());
        lasso.add_part(part(Position::default()));
        assert!(lasso.takes_writing() && !lasso.wants_loop());
        let (send, _) = lasso.flag(Position::default());
        assert!(send.y >= 500.0, "the flag sits under the loop");
        assert!(matches!(lasso.press(send.center(), Position::default()), Some(ContextAction::Send)));
    }

    #[test]
    fn double_tap_collects_across_pages_until_done() {
        let mut lasso = LassoContext::new();
        lasso.button_tapped(Position::default());
        lasso.button_tapped(Position::default());
        assert!(lasso.wants_loop() && lasso.allows_page_turns());
        lasso.add_part(part(Position::default()));
        lasso.add_part(part(Position::chapter_start(1)));
        assert!(lasso.wants_loop(), "still collecting");
        assert!(matches!(lasso.press(LassoContext::bar_button(1).center(), Position::default()), Some(ContextAction::Redraw)));
        assert!(lasso.takes_writing());
        assert_eq!(lasso.parts().len(), 2);
    }

    #[test]
    fn the_page_pad_jumps_to_the_typed_page() {
        let mut lasso = LassoContext::new();
        lasso.button_tapped(Position::default());
        lasso.button_tapped(Position::default());
        lasso.press(LassoContext::bar_button(2).center(), Position::default());
        let key = |label: &str| LassoContext::keypad_key(KEYPAD_KEYS.iter().position(|k| *k == label).unwrap()).center();
        for label in ["4", "2", "7", "Del"] {
            lasso.press(key(label), Position::default());
        }
        assert!(matches!(lasso.press(key("Go"), Position::default()), Some(ContextAction::GoToPage(42))));
        assert!(lasso.keypad.is_none());
    }

    #[test]
    fn sending_returns_to_the_first_page_and_hands_back_the_writing() {
        let mut lasso = LassoContext::new();
        let first = Position::chapter_start(2);
        lasso.button_tapped(first);
        lasso.button_tapped(first);
        lasso.add_part(part(Position::chapter_start(5)));
        lasso.press(LassoContext::bar_button(1).center(), Position::chapter_start(5));
        lasso.add_instruction(Stroke::new(crate::ink::InkTool::Fineliner, 2.0));
        let sent = lasso.sent(Position::chapter_start(5));
        assert_eq!(sent.origin, first);
        assert_eq!(sent.instruction.len(), 1);
        assert!(lasso.is_waiting() && !lasso.is_active());
        lasso.answered();
        assert!(!lasso.is_waiting());
    }

    #[test]
    fn a_third_tap_puts_the_lasso_away() {
        let mut lasso = LassoContext::new();
        lasso.button_tapped(Position::default());
        lasso.add_part(part(Position::default()));
        lasso.button_tapped(Position::default());
        assert!(!lasso.is_active() && lasso.parts().is_empty());
    }
}
