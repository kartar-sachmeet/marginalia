//! Page "dog-ears": tap the bottom-right one with the pen for the next page,
//! the bottom-left one (in books) for the previous page, without reaching for
//! a toolbar.

use super::theme::{PAGE_CORNER_SIZE, TAP_SLOP_PX};
use crate::config::SCREEN_WIDTH;
use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, Gray};
use crate::input::Phase;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Previous page.
    Left,
    /// Next page.
    Right,
}

pub struct PageCorner {
    side: Side,
    press: Option<Point>,
}

pub enum CornerResult {
    /// The event was not in the corner; handle it normally.
    NotMine,
    /// Consumed, nothing to do yet.
    Consumed,
    /// A complete tap: turn the page (which way depends on the side).
    Turn,
}

impl PageCorner {
    pub fn new(side: Side) -> Self {
        Self { side, press: None }
    }

    /// The zone sits just above `bottom` so it stays reachable when the AI panel is open.
    pub fn zone(side: Side, bottom: f32) -> Rect {
        let x = match side {
            Side::Left => 0.0,
            Side::Right => SCREEN_WIDTH as f32 - PAGE_CORNER_SIZE,
        };
        Rect::new(x, bottom - PAGE_CORNER_SIZE, PAGE_CORNER_SIZE, PAGE_CORNER_SIZE)
    }

    pub fn handle(&mut self, phase: Phase, pos: Point, bottom: f32) -> CornerResult {
        let zone = Self::zone(self.side, bottom);
        match phase {
            Phase::Down if zone.contains(pos) => {
                self.press = Some(pos);
                CornerResult::Consumed
            }
            Phase::Move if self.press.is_some() => CornerResult::Consumed,
            Phase::Up => match self.press.take() {
                Some(start) if start.distance_to(pos) <= TAP_SLOP_PX * 3.0 && zone.contains(pos) => CornerResult::Turn,
                Some(_) => CornerResult::Consumed,
                None => CornerResult::NotMine,
            },
            _ => CornerResult::NotMine,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, bottom: f32) {
        const FOLD_SIZE: f32 = 54.0;
        const FOLD_INSET: f32 = 14.0;
        let zone = Self::zone(self.side, bottom);
        // The fold points into the page from the corner it sits in.
        let (corner_x, inward) = match self.side {
            Side::Left => (zone.x + FOLD_INSET, FOLD_SIZE),
            Side::Right => (zone.right() - FOLD_INSET, -FOLD_SIZE),
        };
        let corner = Point::new(corner_x, zone.bottom() - FOLD_INSET);
        let fold = [corner, Point::new(corner.x + inward, corner.y), Point::new(corner.x, corner.y - FOLD_SIZE)];
        canvas.fill_polygon(&fold, Gray::LIGHT);
        canvas.polyline(&[fold[1], fold[2]], Gray::MID, 2.0, 255);
    }
}
