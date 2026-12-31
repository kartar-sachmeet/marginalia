use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, Gray};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InkTool {
    Ballpoint,
    Fineliner,
    Marker,
    Pencil,
    Highlighter,
}

impl InkTool {
    pub const ALL: [InkTool; 5] = [InkTool::Ballpoint, InkTool::Fineliner, InkTool::Marker, InkTool::Pencil, InkTool::Highlighter];

    pub fn label(self) -> &'static str {
        match self {
            InkTool::Ballpoint => "Ballpoint",
            InkTool::Fineliner => "Fineliner",
            InkTool::Marker => "Marker",
            InkTool::Pencil => "Pencil",
            InkTool::Highlighter => "Highlighter",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            InkTool::Ballpoint => 3.0,
            InkTool::Fineliner => 3.5,
            InkTool::Marker => 7.0,
            InkTool::Pencil => 3.0,
            InkTool::Highlighter => 28.0,
        }
    }

    fn color(self) -> Gray {
        match self {
            InkTool::Pencil => Gray(0x40),
            InkTool::Highlighter => Gray(0xA0),
            _ => Gray::BLACK,
        }
    }

    fn alpha(self) -> u8 {
        const HIGHLIGHTER_ALPHA: u8 = 110;
        const PENCIL_ALPHA: u8 = 200;
        match self {
            InkTool::Highlighter => HIGHLIGHTER_ALPHA,
            InkTool::Pencil => PENCIL_ALPHA,
            _ => 255,
        }
    }

    /// How strongly pen pressure changes line width (0 = constant width).
    fn pressure_response(self) -> f32 {
        match self {
            InkTool::Ballpoint => 0.8,
            InkTool::Marker => 0.6,
            InkTool::Pencil => 0.9,
            InkTool::Fineliner | InkTool::Highlighter => 0.0,
        }
    }
}

/// Who put a stroke on the page. AI-drawn ink is kept distinguishable so it can be
/// restyled or cleared without touching the user's own writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Author {
    #[default]
    User,
    Ai,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

impl StrokePoint {
    pub fn pos(&self) -> Point {
        Point::new(self.x, self.y)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub tool: InkTool,
    pub width: f32,
    pub points: Vec<StrokePoint>,
    #[serde(default)]
    pub author: Author,
}

const NEUTRAL_PRESSURE: f32 = 0.5;
const MIN_WIDTH_FACTOR: f32 = 0.35;

impl Stroke {
    pub fn new(tool: InkTool, width: f32) -> Self {
        Self { tool, width, points: Vec::new(), author: Author::User }
    }

    /// A constant-pressure stroke through the given points (used for AI drawings).
    pub fn from_points(tool: InkTool, width: f32, points: &[Point], author: Author) -> Self {
        let points = points.iter().map(|p| StrokePoint { x: p.x, y: p.y, pressure: NEUTRAL_PRESSURE }).collect();
        Self { tool, width, points, author }
    }

    pub fn bounds(&self) -> Rect {
        Rect::bounding(self.points.iter().map(StrokePoint::pos)).unwrap_or_default().inflate(self.width)
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        for p in &mut self.points {
            p.x += dx;
            p.y += dy;
        }
    }

    pub fn width_at(&self, pressure: f32) -> f32 {
        let response = self.tool.pressure_response();
        let factor = 1.0 + response * (pressure - NEUTRAL_PRESSURE) * 2.0;
        (self.width * factor).max(self.width * MIN_WIDTH_FACTOR)
    }

    /// The pressure at which `width_at` gives `width` (for ink made elsewhere).
    pub fn pressure_for_width(&self, width: f32) -> f32 {
        let response = self.tool.pressure_response();
        if response == 0.0 || self.width <= 0.0 {
            return NEUTRAL_PRESSURE;
        }
        NEUTRAL_PRESSURE + (width / self.width - 1.0) / (response * 2.0)
    }

    /// Renders the whole stroke.
    pub fn render(&self, canvas: &mut Canvas) {
        if self.points.len() == 1 {
            let p = self.points[0];
            canvas.fill_circle(p.pos(), self.width_at(p.pressure) / 2.0, self.tool.color());
            return;
        }
        if self.tool.pressure_response() == 0.0 {
            // Constant-width tools draw as one path so translucent ink doesn't
            // darken where segments overlap.
            let points: Vec<Point> = self.points.iter().map(StrokePoint::pos).collect();
            canvas.polyline(&points, self.tool.color(), self.width, self.tool.alpha());
            return;
        }
        for index in 1..self.points.len() {
            self.render_segment(canvas, index);
        }
    }

    /// Renders only the segment ending at `index`; used while the pen is moving so
    /// latency stays constant no matter how long the stroke gets.
    pub fn render_segment(&self, canvas: &mut Canvas, index: usize) {
        if index == 0 || index >= self.points.len() {
            return;
        }
        let (a, b) = (self.points[index - 1], self.points[index]);
        let width = self.width_at((a.pressure + b.pressure) / 2.0);
        let round = self.tool != InkTool::Highlighter;
        canvas.ink_segment(a.pos(), b.pos(), width, self.tool.color(), self.tool.alpha(), round);
    }
}
