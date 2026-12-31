//! The shared board: one tall page written on from the tablet and the
//! computer at the same time, Khan Academy style (bright pens on black on the
//! computer, the same strokes as ink on paper on the tablet).
//!
//! Everything that happens to a board is a [`Change`]. Each side applies its
//! own changes locally and sends them to the other over a [`link::Link`];
//! applying the same changes gives both sides the same board. Ids carry the
//! side that made them, so the two never collide.

pub mod link;
pub mod paint;
pub mod session;

use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::ink::{InkTool, Stroke, StrokePoint};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Board units are tablet pixels: the board is as wide as the tablet's screen
/// and grows downward without end.
pub const BOARD_WIDTH: f32 = SCREEN_WIDTH as f32;
/// How much of the board one screen shows; both sides show the same stretch.
pub const VIEW_HEIGHT: f32 = SCREEN_HEIGHT as f32;
/// The TCP port the tablet listens on while a board is open.
pub const BOARD_PORT: u16 = 7484;
pub const BOARD_TOOL: InkTool = InkTool::Ballpoint;
pub const BOARD_PEN_WIDTH: f32 = 4.0;

/// Khan Academy's pens: bright colors that read on a blackboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PenColor {
    #[default]
    White,
    Yellow,
    Green,
    Blue,
    Pink,
    Orange,
}

impl PenColor {
    pub const ALL: [PenColor; 6] = [PenColor::White, PenColor::Yellow, PenColor::Green, PenColor::Blue, PenColor::Pink, PenColor::Orange];

    /// Tells the pens apart where they are only grays.
    pub fn initial(self) -> &'static str {
        match self {
            PenColor::White => "W",
            PenColor::Yellow => "Y",
            PenColor::Green => "G",
            PenColor::Blue => "B",
            PenColor::Pink => "P",
            PenColor::Orange => "O",
        }
    }

    /// On the computer's black board.
    pub fn on_blackboard(self) -> [u8; 3] {
        match self {
            PenColor::White => [0xF2, 0xF2, 0xF2],
            PenColor::Yellow => [0xFF, 0xE0, 0x4D],
            PenColor::Green => [0x6B, 0xD9, 0x6B],
            PenColor::Blue => [0x52, 0xB2, 0xFF],
            PenColor::Pink => [0xFF, 0x6E, 0xB4],
            PenColor::Orange => [0xFF, 0x9F, 0x40],
        }
    }

    /// On the tablet's white paper: white chalk becomes black ink, and the
    /// colors become grays dark enough to read.
    pub fn on_paper(self) -> u8 {
        match self {
            PenColor::White => 0x00,
            PenColor::Yellow => 0x70,
            PenColor::Green => 0x48,
            PenColor::Blue => 0x28,
            PenColor::Pink => 0x5C,
            PenColor::Orange => 0x84,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardStroke {
    pub id: String,
    pub color: PenColor,
    pub stroke: Stroke,
}

/// A picture pasted on the computer, kept as PNG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardImage {
    pub id: String,
    pub rect: Rect,
    #[serde(with = "base64_bytes")]
    pub png: Vec<u8>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Board {
    pub strokes: Vec<BoardStroke>,
    pub images: Vec<BoardImage>,
    /// The top of the stretch both screens show.
    pub top: f32,
}

/// Something that happened to a board; also what the two sides send each other.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Change {
    /// The whole board: the tablet sends it when the computer connects.
    Snapshot(Board),
    /// A stroke starts; its points follow while the pen moves.
    Begin { id: String, color: PenColor, width: f32, point: StrokePoint },
    Extend { id: String, points: Vec<StrokePoint> },
    Remove { ids: Vec<String> },
    AddImage(BoardImage),
    MoveImage { id: String, rect: Rect },
    Scroll { top: f32 },
    /// Another pen was picked; both sides write with the same one.
    Pen { color: PenColor },
}

/// What applying a change means for the screen.
#[derive(Debug, PartialEq)]
pub enum Applied {
    Nothing,
    /// New points on a stroke, from this index on: they can be drawn alone.
    StrokeGrew { id: String, from: usize },
    /// Anything else: draw the board again.
    Redraw,
}

impl Board {
    pub fn apply(&mut self, change: Change) -> Applied {
        match change {
            Change::Snapshot(board) => *self = board,
            Change::Begin { id, color, width, point } => {
                let mut stroke = Stroke::new(BOARD_TOOL, width);
                stroke.points.push(point);
                self.strokes.push(BoardStroke { id: id.clone(), color, stroke });
                return Applied::StrokeGrew { id, from: 0 };
            }
            Change::Extend { id, points } => {
                let Some(target) = self.strokes.iter_mut().rev().find(|s| s.id == id) else { return Applied::Nothing };
                let from = target.stroke.points.len();
                target.stroke.points.extend(points);
                return Applied::StrokeGrew { id, from };
            }
            Change::Remove { ids } => {
                self.strokes.retain(|s| !ids.contains(&s.id));
                self.images.retain(|i| !ids.contains(&i.id));
            }
            Change::AddImage(image) => self.images.push(image),
            Change::MoveImage { id, rect } => match self.images.iter_mut().find(|i| i.id == id) {
                Some(image) => image.rect = rect,
                None => return Applied::Nothing,
            },
            Change::Scroll { top } => self.top = top.max(0.0),
            // The session's, not the board's.
            Change::Pen { .. } => return Applied::Nothing,
        }
        Applied::Redraw
    }

    pub fn stroke(&self, id: &str) -> Option<&BoardStroke> {
        self.strokes.iter().rev().find(|s| s.id == id)
    }

    /// Strokes the eraser at `at` (board units) touches.
    pub fn strokes_near(&self, at: Point, radius: f32) -> Vec<String> {
        self.strokes
            .iter()
            .filter(|s| s.stroke.points.iter().any(|p| p.pos().distance_to(at) <= radius + s.stroke.width))
            .map(|s| s.id.clone())
            .collect()
    }

    /// The topmost picture under `at`.
    pub fn image_at(&self, at: Point) -> Option<&BoardImage> {
        self.images.iter().rev().find(|i| i.rect.contains(at))
    }

    /// Where the lowest content ends, so scrolling can stop a screen past it.
    pub fn content_bottom(&self) -> f32 {
        let strokes = self.strokes.iter().flat_map(|s| s.stroke.points.iter().map(|p| p.y));
        let images = self.images.iter().map(|i| i.rect.bottom());
        strokes.chain(images).fold(0.0, f32::max)
    }

    /// The furthest down the view may go: until the last of the content
    /// reaches the top of the screen, leaving a fresh screen to write on.
    pub fn max_top(&self) -> f32 {
        self.content_bottom()
    }
}

/// Makes ids unique across both sides and across sessions.
pub struct IdMaker {
    side: char,
    session: u64,
    next: u64,
}

impl IdMaker {
    pub fn new(side: char) -> Self {
        let session = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default();
        Self { side, session, next: 0 }
    }

    pub fn make(&mut self) -> String {
        self.next += 1;
        format!("{}{:x}-{}", self.side, self.session, self.next)
    }
}

mod base64_bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        base64::engine::general_purpose::STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, y: f32) -> StrokePoint {
        StrokePoint { x, y, pressure: 0.5 }
    }

    #[test]
    fn both_sides_end_up_with_the_same_board() {
        let changes = vec![
            Change::Begin { id: "t1".into(), color: PenColor::Yellow, width: 4.0, point: point(10.0, 10.0) },
            Change::Begin { id: "d1".into(), color: PenColor::Blue, width: 4.0, point: point(500.0, 900.0) },
            Change::Extend { id: "t1".into(), points: vec![point(20.0, 20.0), point(30.0, 25.0)] },
            Change::AddImage(BoardImage { id: "d2".into(), rect: Rect::new(0.0, 2000.0, 300.0, 200.0), png: vec![1, 2, 3] }),
            Change::Remove { ids: vec!["d1".into()] },
            Change::Scroll { top: 1500.0 },
        ];
        let mut tablet = Board::default();
        let mut computer = Board::default();
        for change in changes {
            // Through the wire format, as the other side receives it.
            let wire: Change = serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
            tablet.apply(change);
            computer.apply(wire);
        }
        assert_eq!(serde_json::to_string(&tablet).unwrap(), serde_json::to_string(&computer).unwrap());
        assert_eq!(tablet.strokes.len(), 1);
        assert_eq!(tablet.stroke("t1").unwrap().stroke.points.len(), 3);
        assert_eq!(tablet.images[0].png, vec![1, 2, 3]);
        assert_eq!(tablet.content_bottom(), 2200.0);
    }

    #[test]
    fn growing_strokes_report_only_the_new_points() {
        let mut board = Board::default();
        board.apply(Change::Begin { id: "t1".into(), color: PenColor::White, width: 4.0, point: point(0.0, 0.0) });
        let grew = board.apply(Change::Extend { id: "t1".into(), points: vec![point(1.0, 1.0), point(2.0, 2.0)] });
        assert_eq!(grew, Applied::StrokeGrew { id: "t1".into(), from: 1 });
        assert_eq!(board.strokes_near(Point::new(2.0, 2.0), 10.0), vec!["t1".to_owned()]);
        assert!(board.strokes_near(Point::new(500.0, 500.0), 10.0).is_empty());
    }

    #[test]
    fn ids_differ_by_side() {
        let (mut tablet, mut computer) = (IdMaker::new('t'), IdMaker::new('d'));
        assert_ne!(tablet.make(), computer.make());
        assert_ne!(tablet.make(), tablet.make());
    }
}
