//! An on-screen keyboard, for typing what handwriting can't: Wi-Fi passwords and searches.
//!
//! Letters, with Shift for capitals, and a second layout for digits and
//! symbols. Keys don't light up when pressed: on e-ink that would cost two
//! refreshes per key, so only the text being typed is redrawn.

use super::theme::{CORNER_RADIUS, RULE_WIDTH, UI_FONT_PX};
use crate::geometry::{Point, Rect};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};

const LETTER_ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
const SYMBOL_ROWS: [&str; 3] = ["!@#$%^&*()", "-_=+[]{};:", "'\",.<>/?\\|`~"];
const DIGITS: &str = "1234567890";
const KEY_GAP: f32 = 10.0;
const ROWS: usize = 5;
/// Shift, Backspace and the layout switch take this many letter widths.
const WIDE_KEY: f32 = 1.5;
/// The space bar's share of the bottom row, in letter widths.
const SPACE_KEY: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Char(char),
    Shift,
    Backspace,
    Layout,
    Space,
}

/// What a press did to the text.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// The text changed: redraw it.
    Text,
    /// The keys changed (Shift, or the layout): redraw the keyboard.
    Keys,
    Nothing,
}

pub struct Keyboard {
    area: Rect,
    shifted: bool,
    symbols: bool,
}

impl Keyboard {
    pub fn new(area: Rect) -> Self {
        Self { area, shifted: false, symbols: false }
    }

    /// Every key and where it sits.
    fn keys(&self) -> Vec<(Rect, Key)> {
        let row_height = (self.area.h - KEY_GAP * (ROWS as f32 - 1.0)) / ROWS as f32;
        let letters_in_widest_row = DIGITS.chars().count() as f32;
        let unit = (self.area.w - KEY_GAP * (letters_in_widest_row - 1.0)) / letters_in_widest_row;
        let rows = if self.symbols { SYMBOL_ROWS } else { LETTER_ROWS };
        let mut keys = Vec::new();
        let mut place_row = |row: usize, row_keys: Vec<(f32, Key)>| {
            let gaps = KEY_GAP * (row_keys.len() as f32 - 1.0);
            let units: f32 = row_keys.iter().map(|(units, _)| units).sum();
            // A row with more keys than the digits' narrows them to fit.
            let row_unit = unit.min((self.area.w - gaps) / units);
            let mut x = self.area.x + (self.area.w - units * row_unit - gaps) / 2.0;
            let y = self.area.y + row as f32 * (row_height + KEY_GAP);
            for (units, key) in row_keys {
                keys.push((Rect::new(x, y, units * row_unit, row_height), key));
                x += units * row_unit + KEY_GAP;
            }
        };
        let characters = |text: &str| text.chars().map(|c| (1.0, Key::Char(c))).collect::<Vec<_>>();
        place_row(0, characters(DIGITS));
        place_row(1, characters(rows[0]));
        place_row(2, characters(rows[1]));
        let mut third = vec![(WIDE_KEY, Key::Shift)];
        third.extend(characters(rows[2]));
        third.push((WIDE_KEY, Key::Backspace));
        // Symbols have no capitals, so their row drops Shift to make room.
        if self.symbols {
            third.remove(0);
        }
        place_row(3, third);
        place_row(4, vec![(WIDE_KEY * 2.0, Key::Layout), (SPACE_KEY, Key::Space)]);
        keys
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        canvas.fill_rect(self.area, Gray::WHITE);
        for (rect, key) in self.keys() {
            let active = (key == Key::Shift && self.shifted) || (key == Key::Layout && self.symbols);
            let (fill, ink) = if active { (Gray::BLACK, Gray::WHITE) } else { (Gray::WHITE, Gray::BLACK) };
            canvas.fill_rounded_rect(rect, CORNER_RADIUS, fill);
            canvas.stroke_rounded_rect(rect, CORNER_RADIUS, Gray::MID, RULE_WIDTH);
            text.draw_label(canvas, Face::SansBold, UI_FONT_PX, rect, &self.label(key), ink, Align::Center);
        }
        canvas.mark_dirty(self.area);
    }

    fn label(&self, key: Key) -> String {
        match key {
            Key::Char(c) if self.shifted => c.to_uppercase().collect(),
            Key::Char(c) => c.to_string(),
            Key::Shift => "Shift".into(),
            Key::Backspace => "Delete".into(),
            Key::Layout if self.symbols => "abc".into(),
            Key::Layout => "#+=".into(),
            Key::Space => "space".into(),
        }
    }

    /// A tap at `pos`: types into `typed`.
    pub fn press(&mut self, pos: Point, typed: &mut String) -> Typed {
        let Some(key) = self.keys().into_iter().find(|(rect, _)| rect.contains(pos)).map(|(_, key)| key) else { return Typed::Nothing };
        match key {
            Key::Char(c) => {
                typed.extend(if self.shifted { c.to_uppercase().collect::<Vec<_>>() } else { vec![c] });
                if self.shifted {
                    // One capital, like a phone keyboard.
                    self.shifted = false;
                    return Typed::Keys;
                }
                Typed::Text
            }
            Key::Space => {
                typed.push(' ');
                Typed::Text
            }
            Key::Backspace => {
                typed.pop();
                Typed::Text
            }
            Key::Shift => {
                self.shifted = !self.shifted;
                Typed::Keys
            }
            Key::Layout => {
                self.symbols = !self.symbols;
                self.shifted = false;
                Typed::Keys
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(keyboard: &mut Keyboard, label: &str, typed: &mut String) -> Typed {
        let (rect, _) = keyboard.keys().into_iter().find(|(_, key)| keyboard.label(*key) == label).unwrap_or_else(|| panic!("no key {label}"));
        keyboard.press(rect.center(), typed)
    }

    #[test]
    fn types_capitals_digits_and_symbols() {
        let mut keyboard = Keyboard::new(Rect::new(0.0, 0.0, 1100.0, 560.0));
        let mut typed = String::new();
        tap(&mut keyboard, "Shift", &mut typed);
        assert_eq!(tap(&mut keyboard, "A", &mut typed), Typed::Keys, "Shift lasts one letter");
        tap(&mut keyboard, "b", &mut typed);
        tap(&mut keyboard, "7", &mut typed);
        tap(&mut keyboard, "#+=", &mut typed);
        tap(&mut keyboard, "@", &mut typed);
        tap(&mut keyboard, "space", &mut typed);
        tap(&mut keyboard, "Delete", &mut typed);
        assert_eq!(typed, "Ab7@");
        let keys = keyboard.keys();
        assert!(keys.iter().all(|(rect, _)| keyboard.area.contains(rect.center())), "every key is on the keyboard");
    }
}
