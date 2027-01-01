//! Line icons drawn from simple vector primitives, so the UI ships no image assets.
//! Every icon is defined in a unit square and scaled into the target rectangle.

use super::canvas::{Canvas, Gray};
use crate::geometry::{Point, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Menu,
    Back,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Close,
    /// Arrows pointing up and down: make a section taller or shorter.
    Expand,
    Plus,
    Pen,
    Highlighter,
    Eraser,
    Lasso,
    /// A magnifying glass: the magnifier that follows the pen.
    Magnifier,
    Undo,
    Redo,
    Sparkle,
    Folder,
    Notebook,
    Book,
    QuickNote,
    Star,
    Trash,
    Copy,
    TextSize,
    Send,
    Page,
    /// Coding agents, on their folders in Agents: Claude Code's sunburst,
    /// Codex's prompt, Antigravity's rising orbit, Grok Build's slashed ring,
    /// and a plain terminal for any other agent.
    ClaudeCode,
    Codex,
    Antigravity,
    Grok,
    Agent,
    /// A robot's head: the Agents folder.
    Robot,
    /// A globe: the Web articles folder.
    Web,
    Clock,
}

const ICON_LINE_WIDTH: f32 = 3.0;

impl Icon {
    /// The icon for a coding agent, by the tool name the agent hub reports.
    pub fn for_agent(tool: &str) -> Icon {
        match tool {
            "claude-code" | "claude" => Icon::ClaudeCode,
            "codex" => Icon::Codex,
            "antigravity" => Icon::Antigravity,
            "grok" => Icon::Grok,
            _ => Icon::Agent,
        }
    }
}

pub fn draw_icon(canvas: &mut Canvas, icon: Icon, rect: Rect, color: Gray) {
    let unit = |x: f32, y: f32| Point::new(rect.x + x * rect.w, rect.y + y * rect.h);
    let line = |canvas: &mut Canvas, pts: &[(f32, f32)]| {
        let points: Vec<Point> = pts.iter().map(|&(x, y)| unit(x, y)).collect();
        canvas.polyline(&points, color, ICON_LINE_WIDTH, 255);
    };
    match icon {
        Icon::Menu => {
            for y in [0.25, 0.5, 0.75] {
                line(canvas, &[(0.15, y), (0.85, y)]);
            }
        }
        Icon::Back => {
            line(canvas, &[(0.5, 0.2), (0.2, 0.5), (0.5, 0.8)]);
            line(canvas, &[(0.2, 0.5), (0.85, 0.5)]);
        }
        Icon::ChevronLeft => line(canvas, &[(0.62, 0.2), (0.32, 0.5), (0.62, 0.8)]),
        Icon::ChevronRight => line(canvas, &[(0.38, 0.2), (0.68, 0.5), (0.38, 0.8)]),
        Icon::ChevronDown => line(canvas, &[(0.2, 0.38), (0.5, 0.68), (0.8, 0.38)]),
        Icon::ChevronUp => line(canvas, &[(0.2, 0.62), (0.5, 0.32), (0.8, 0.62)]),
        Icon::Close => {
            line(canvas, &[(0.25, 0.25), (0.75, 0.75)]);
            line(canvas, &[(0.75, 0.25), (0.25, 0.75)]);
        }
        Icon::Expand => {
            line(canvas, &[(0.5, 0.12), (0.5, 0.88)]);
            line(canvas, &[(0.28, 0.32), (0.5, 0.12), (0.72, 0.32)]);
            line(canvas, &[(0.28, 0.68), (0.5, 0.88), (0.72, 0.68)]);
        }
        Icon::Plus => {
            line(canvas, &[(0.5, 0.15), (0.5, 0.85)]);
            line(canvas, &[(0.15, 0.5), (0.85, 0.5)]);
        }
        Icon::Pen => {
            line(canvas, &[(0.25, 0.75), (0.7, 0.3), (0.8, 0.2), (0.85, 0.25), (0.78, 0.35), (0.33, 0.8), (0.2, 0.85), (0.25, 0.75)]);
            line(canvas, &[(0.62, 0.38), (0.7, 0.46)]);
        }
        Icon::Highlighter => {
            line(canvas, &[(0.3, 0.6), (0.65, 0.25), (0.8, 0.4), (0.45, 0.75), (0.3, 0.6)]);
            line(canvas, &[(0.3, 0.6), (0.2, 0.8), (0.45, 0.75)]);
        }
        Icon::Eraser => {
            line(canvas, &[(0.2, 0.62), (0.55, 0.27), (0.8, 0.52), (0.5, 0.82), (0.32, 0.82), (0.2, 0.7), (0.2, 0.62)]);
            line(canvas, &[(0.38, 0.45), (0.63, 0.7)]);
        }
        Icon::Lasso => {
            let loop_points: Vec<Point> = (0..=24)
                .map(|i| {
                    let t = i as f32 / 24.0 * std::f32::consts::TAU;
                    unit(0.5 + 0.32 * t.cos(), 0.42 + 0.22 * t.sin())
                })
                .collect();
            canvas.dashed_polyline(&loop_points, color, ICON_LINE_WIDTH, true);
            line(canvas, &[(0.3, 0.6), (0.25, 0.85)]);
        }
        Icon::Magnifier => {
            let lens: Vec<(f32, f32)> = (0..=24)
                .map(|i| {
                    let t = i as f32 / 24.0 * std::f32::consts::TAU;
                    (0.42 + 0.27 * t.cos(), 0.42 + 0.27 * t.sin())
                })
                .collect();
            line(canvas, &lens);
            line(canvas, &[(0.62, 0.62), (0.88, 0.88)]);
        }
        Icon::Undo => {
            line(canvas, &[(0.35, 0.2), (0.15, 0.4), (0.35, 0.6)]);
            line(canvas, &[(0.15, 0.4), (0.6, 0.4), (0.8, 0.55), (0.8, 0.7), (0.6, 0.82), (0.4, 0.82)]);
        }
        Icon::Redo => {
            line(canvas, &[(0.65, 0.2), (0.85, 0.4), (0.65, 0.6)]);
            line(canvas, &[(0.85, 0.4), (0.4, 0.4), (0.2, 0.55), (0.2, 0.7), (0.4, 0.82), (0.6, 0.82)]);
        }
        Icon::Sparkle => {
            line(canvas, &[(0.45, 0.1), (0.53, 0.42), (0.85, 0.5), (0.53, 0.58), (0.45, 0.9), (0.37, 0.58), (0.08, 0.5), (0.37, 0.42), (0.45, 0.1)]);
            line(canvas, &[(0.8, 0.1), (0.8, 0.3)]);
            line(canvas, &[(0.7, 0.2), (0.9, 0.2)]);
        }
        Icon::Clock => {
            canvas.stroke_circle(unit(0.5, 0.5), rect.w * 0.38, color, ICON_LINE_WIDTH);
            line(canvas, &[(0.5, 0.26), (0.5, 0.5), (0.66, 0.6)]);
        }
        Icon::Folder => line(canvas, &[(0.1, 0.25), (0.4, 0.25), (0.48, 0.35), (0.9, 0.35), (0.9, 0.8), (0.1, 0.8), (0.1, 0.25)]),
        Icon::ClaudeCode => {
            const RAYS: usize = 8;
            for ray in 0..RAYS {
                let angle = ray as f32 / RAYS as f32 * std::f32::consts::TAU;
                let (inner, outer) = (0.12, if ray % 2 == 0 { 0.42 } else { 0.32 });
                line(canvas, &[(0.5 + inner * angle.cos(), 0.5 + inner * angle.sin()), (0.5 + outer * angle.cos(), 0.5 + outer * angle.sin())]);
            }
        }
        Icon::Codex => {
            line(canvas, &[(0.1, 0.18), (0.9, 0.18), (0.9, 0.82), (0.1, 0.82), (0.1, 0.18)]);
            line(canvas, &[(0.25, 0.36), (0.42, 0.5), (0.25, 0.64)]);
            line(canvas, &[(0.5, 0.66), (0.75, 0.66)]);
        }
        Icon::Antigravity => {
            line(canvas, &[(0.5, 0.12), (0.5, 0.62)]);
            line(canvas, &[(0.32, 0.3), (0.5, 0.12), (0.68, 0.3)]);
            line(canvas, &[(0.12, 0.6), (0.22, 0.76), (0.5, 0.86), (0.78, 0.76), (0.88, 0.6)]);
        }
        Icon::Grok => {
            const SEGMENTS: usize = 24;
            let ring: Vec<(f32, f32)> = (0..=SEGMENTS)
                .map(|i| i as f32 / SEGMENTS as f32 * std::f32::consts::TAU)
                .map(|angle| (0.5 + 0.34 * angle.cos(), 0.5 + 0.34 * angle.sin()))
                .collect();
            line(canvas, &ring);
            line(canvas, &[(0.15, 0.88), (0.85, 0.12)]);
        }
        Icon::Robot => {
            // Head, antenna, ears, eyes and a mouth.
            line(canvas, &[(0.2, 0.32), (0.8, 0.32), (0.8, 0.84), (0.2, 0.84), (0.2, 0.32)]);
            line(canvas, &[(0.5, 0.32), (0.5, 0.16)]);
            canvas.fill_circle(unit(0.5, 0.13), rect.w * 0.05, color);
            line(canvas, &[(0.2, 0.5), (0.1, 0.5), (0.1, 0.66), (0.2, 0.66)]);
            line(canvas, &[(0.8, 0.5), (0.9, 0.5), (0.9, 0.66), (0.8, 0.66)]);
            canvas.fill_circle(unit(0.37, 0.52), rect.w * 0.065, color);
            canvas.fill_circle(unit(0.63, 0.52), rect.w * 0.065, color);
            line(canvas, &[(0.36, 0.7), (0.64, 0.7)]);
        }
        Icon::Web => {
            // A globe: its outline, a meridian, the equator and two parallels.
            const SEGMENTS: usize = 32;
            let ellipse = |radius_x: f32, radius_y: f32| -> Vec<(f32, f32)> {
                (0..=SEGMENTS)
                    .map(|i| i as f32 / SEGMENTS as f32 * std::f32::consts::TAU)
                    .map(|angle| (0.5 + radius_x * angle.cos(), 0.5 + radius_y * angle.sin()))
                    .collect()
            };
            line(canvas, &ellipse(0.38, 0.38));
            line(canvas, &ellipse(0.16, 0.38));
            line(canvas, &[(0.12, 0.5), (0.88, 0.5)]);
            line(canvas, &[(0.19, 0.31), (0.81, 0.31)]);
            line(canvas, &[(0.19, 0.69), (0.81, 0.69)]);
        }
        Icon::Agent => {
            line(canvas, &[(0.15, 0.2), (0.85, 0.2), (0.85, 0.8), (0.15, 0.8), (0.15, 0.2)]);
            line(canvas, &[(0.15, 0.34), (0.85, 0.34)]);
            line(canvas, &[(0.3, 0.55), (0.45, 0.55)]);
        }
        Icon::Notebook => {
            line(canvas, &[(0.22, 0.1), (0.8, 0.1), (0.8, 0.9), (0.22, 0.9), (0.22, 0.1)]);
            line(canvas, &[(0.35, 0.1), (0.35, 0.9)]);
        }
        Icon::Book => {
            line(canvas, &[(0.5, 0.25), (0.3, 0.18), (0.1, 0.2), (0.1, 0.82), (0.3, 0.8), (0.5, 0.87), (0.7, 0.8), (0.9, 0.82), (0.9, 0.2), (0.7, 0.18), (0.5, 0.25), (0.5, 0.87)]);
        }
        Icon::QuickNote => {
            line(canvas, &[(0.15, 0.15), (0.85, 0.15), (0.85, 0.62), (0.62, 0.85), (0.15, 0.85), (0.15, 0.15)]);
            line(canvas, &[(0.62, 0.85), (0.62, 0.62), (0.85, 0.62)]);
        }
        Icon::Star => {
            let star: Vec<(f32, f32)> = (0..=10)
                .map(|i| {
                    let radius = if i % 2 == 0 { 0.42 } else { 0.18 };
                    let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                    (0.5 + radius * angle.cos(), 0.53 + radius * angle.sin())
                })
                .collect();
            line(canvas, &star);
        }
        Icon::Trash => {
            line(canvas, &[(0.15, 0.25), (0.85, 0.25)]);
            line(canvas, &[(0.4, 0.25), (0.4, 0.13), (0.6, 0.13), (0.6, 0.25)]);
            line(canvas, &[(0.22, 0.25), (0.28, 0.88), (0.72, 0.88), (0.78, 0.25)]);
        }
        Icon::Copy => {
            line(canvas, &[(0.3, 0.3), (0.85, 0.3), (0.85, 0.88), (0.3, 0.88), (0.3, 0.3)]);
            line(canvas, &[(0.15, 0.7), (0.15, 0.12), (0.7, 0.12)]);
        }
        Icon::TextSize => {
            line(canvas, &[(0.1, 0.8), (0.32, 0.2), (0.54, 0.8)]);
            line(canvas, &[(0.18, 0.6), (0.46, 0.6)]);
            line(canvas, &[(0.6, 0.8), (0.73, 0.45), (0.86, 0.8)]);
        }
        Icon::Send => {
            line(canvas, &[(0.12, 0.18), (0.88, 0.5), (0.12, 0.82), (0.25, 0.5), (0.12, 0.18)]);
            line(canvas, &[(0.25, 0.5), (0.6, 0.5)]);
        }
        Icon::Page => {
            line(canvas, &[(0.2, 0.1), (0.62, 0.1), (0.8, 0.28), (0.8, 0.9), (0.2, 0.9), (0.2, 0.1)]);
        }
    }
}
