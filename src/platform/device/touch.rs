//! Turns finger contacts into what the screens understand.
//!
//! - One finger: a press and a release, both reported when the finger lifts,
//!   at its start and end points. Screens tell taps and swipes apart. Waiting
//!   for the lift means a resting palm, cancelled when the pen arrives, has
//!   never triggered anything.
//! - Three fingers swiped down: [`Key::Menu`], which opens the quick menu.
//! - Any other mix of fingers, or one that turned out to be a palm: nothing.

use super::evdev::Contact;
use crate::geometry::Point;
use crate::input::{InputEvent, Key, PenEnd, Phase};
use std::collections::HashMap;

const MENU_SWIPE_FINGERS: usize = 3;
/// Average downward travel of the fingers for a menu swipe.
const MENU_SWIPE_MIN_DISTANCE_PX: f32 = 150.0;

#[derive(Default)]
pub struct TouchGestures {
    /// Where each finger now down started.
    starts: HashMap<i32, Point>,
    /// More than one finger has been down since the screen was last clear.
    multi: bool,
    /// A palm was involved: report nothing until every finger is up.
    void: bool,
    most_fingers: usize,
    /// Travel (dx, dy) of each finger lifted during a multi-finger gesture.
    travels: Vec<(f32, f32)>,
}

fn finger_event(phase: Phase, pos: Point) -> InputEvent {
    InputEvent::Pen { phase, pos, pressure: 0.0, end: PenEnd::Finger }
}

impl TouchGestures {
    pub fn contact(&mut self, contact: Contact, out: &mut Vec<InputEvent>) {
        match contact {
            Contact::Down { slot, pos } => {
                self.starts.insert(slot, pos);
                self.most_fingers = self.most_fingers.max(self.starts.len());
                self.multi |= self.starts.len() > 1;
            }
            Contact::Cancel { slot } => {
                self.starts.remove(&slot);
                self.void = true;
                self.reset_when_clear();
            }
            Contact::Up { slot, pos } => self.lift(slot, pos, out),
        }
    }

    fn lift(&mut self, slot: i32, pos: Point, out: &mut Vec<InputEvent>) {
        let Some(start) = self.starts.remove(&slot) else { return };
        if !self.void {
            if self.multi {
                self.travels.push((pos.x - start.x, pos.y - start.y));
            } else {
                out.push(finger_event(Phase::Down, start));
                out.push(finger_event(Phase::Up, pos));
            }
        }
        if self.starts.is_empty() && self.multi && !self.void && self.is_menu_swipe() {
            out.push(InputEvent::Key(Key::Menu));
        }
        self.reset_when_clear();
    }

    fn reset_when_clear(&mut self) {
        if self.starts.is_empty() {
            *self = Self::default();
        }
    }

    fn is_menu_swipe(&self) -> bool {
        if self.most_fingers < MENU_SWIPE_FINGERS || self.travels.is_empty() {
            return false;
        }
        let count = self.travels.len() as f32;
        let dx = self.travels.iter().map(|t| t.0).sum::<f32>() / count;
        let dy = self.travels.iter().map(|t| t.1).sum::<f32>() / count;
        dy >= MENU_SWIPE_MIN_DISTANCE_PX && dy > dx.abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(steps: &[Contact]) -> Vec<InputEvent> {
        let mut gestures = TouchGestures::default();
        let mut out = Vec::new();
        for &contact in steps {
            gestures.contact(contact, &mut out);
        }
        out
    }

    fn down(slot: i32, x: f32, y: f32) -> Contact {
        Contact::Down { slot, pos: Point::new(x, y) }
    }

    fn up(slot: i32, x: f32, y: f32) -> Contact {
        Contact::Up { slot, pos: Point::new(x, y) }
    }

    #[test]
    fn a_finger_reports_press_and_release_when_it_lifts() {
        let mut gestures = TouchGestures::default();
        let mut out = Vec::new();
        gestures.contact(down(0, 100.0, 100.0), &mut out);
        assert!(out.is_empty(), "nothing while the finger is down");
        gestures.contact(up(0, 400.0, 110.0), &mut out);
        assert!(matches!(out.as_slice(), [InputEvent::Pen { phase: Phase::Down, .. }, InputEvent::Pen { phase: Phase::Up, .. }]));
    }

    #[test]
    fn a_cancelled_palm_reports_nothing() {
        assert!(run(&[down(0, 100.0, 100.0), Contact::Cancel { slot: 0 }]).is_empty());
        assert!(run(&[down(0, 100.0, 100.0), down(1, 300.0, 100.0), Contact::Cancel { slot: 0 }, up(1, 600.0, 100.0)]).is_empty());
    }

    #[test]
    fn three_fingers_down_open_the_menu_without_tapping() {
        let steps = [down(0, 400.0, 300.0), down(1, 600.0, 310.0), down(2, 800.0, 305.0), up(0, 410.0, 700.0), up(1, 590.0, 720.0), up(2, 805.0, 690.0)];
        assert_eq!(run(&steps), vec![InputEvent::Key(Key::Menu)]);
    }

    #[test]
    fn three_fingers_moving_sideways_do_nothing() {
        let steps = [down(0, 400.0, 300.0), down(1, 600.0, 300.0), down(2, 800.0, 300.0), up(0, 100.0, 320.0), up(1, 300.0, 320.0), up(2, 500.0, 320.0)];
        assert!(run(&steps).is_empty());
    }
}
