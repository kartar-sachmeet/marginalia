//! Device-independent input events. Every platform backend translates its raw
//! events (evdev on the tablet, mouse in the emulator) into these.

use crate::geometry::Point;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// What is touching the screen: either end of the Marker, or a finger.
/// Fingers only ever produce a press and a release (no moves); they tap
/// buttons and swipe pages but never write ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenEnd {
    Tip,
    Eraser,
    Finger,
}

// Most keys and swipes come from the emulator's keyboard and wheel; the tablet
// produces pen, finger and menu-gesture input.
#[cfg_attr(not(feature = "emulator"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Escape,
    /// Three-finger swipe down on the tablet (M in the emulator): the quick menu.
    Menu,
}

// Keys and swipes come from the emulator's keyboard and wheel; the tablet
// only produces pen, finger and power-button input.
#[cfg_attr(not(feature = "emulator"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    Pen { phase: Phase, pos: Point, pressure: f32, end: PenEnd },
    /// The pen tip hovering above the screen without touching it; `None` once it
    /// leaves hover range or touches down.
    Hover { pos: Option<Point> },
    /// A finger swipe across the page, already classified by the backend.
    Swipe { direction: SwipeDirection },
    /// Two fingers pinching or spreading. `scale` is their spread now over their
    /// spread at `Down`; `center` is the point midway between them, so moving
    /// both fingers together pans.
    Pinch { phase: Phase, center: Point, scale: f32 },
    Key(Key),
    /// The power button was pressed: lock (and sleep) or wake.
    PowerButton,
    /// The tablet woke from sleep; whatever woke it, the lock screen should go.
    Woke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeDirection {
    Forward,
    Backward,
}

/// Horizontal travel needed before a press-and-release counts as a page swipe.
const SWIPE_MIN_DISTANCE_PX: f32 = 100.0;
/// A swipe must be clearly more sideways than vertical.
const SWIPE_MAX_SLOPE: f32 = 0.75;

/// Reads a press at `start` released at `end` as a page swipe, if it is one.
/// Moving right-to-left turns forward, like flicking a paper page.
pub fn classify_swipe(start: Point, end: Point) -> Option<SwipeDirection> {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    if dx.abs() < SWIPE_MIN_DISTANCE_PX || dy.abs() > dx.abs() * SWIPE_MAX_SLOPE {
        return None;
    }
    Some(if dx < 0.0 { SwipeDirection::Forward } else { SwipeDirection::Backward })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swipes_need_distance_and_a_sideways_direction() {
        let start = Point::new(700.0, 900.0);
        assert_eq!(classify_swipe(start, Point::new(400.0, 950.0)), Some(SwipeDirection::Forward));
        assert_eq!(classify_swipe(start, Point::new(1000.0, 880.0)), Some(SwipeDirection::Backward));
        assert_eq!(classify_swipe(start, Point::new(650.0, 900.0)), None, "too short");
        assert_eq!(classify_swipe(start, Point::new(400.0, 1300.0)), None, "too steep");
    }
}
