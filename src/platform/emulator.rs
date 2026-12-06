//! Desktop emulator. Left mouse = pen tip, right mouse = eraser end, scroll wheel
//! or arrow keys = page turn, Esc = back. Hold Shift for heavy pressure or Ctrl
//! for light pressure.

use super::Platform;
use crate::geometry::{Point, Rect};
use crate::gfx::Canvas;
use crate::input::{InputEvent, Key, PenEnd, Phase, SwipeDirection};
use crate::ui::Refresh;
use minifb::{KeyRepeat, MouseButton, MouseMode, ScaleMode, Window, WindowOptions};

const LIGHT_PRESSURE: f32 = 0.2;
const NORMAL_PRESSURE: f32 = 0.5;
const HEAVY_PRESSURE: f32 = 0.9;
/// Opens at half size so the 1872 px tall panel fits on a laptop screen.
const INITIAL_WINDOW_SCALE: usize = 2;
const TARGET_FPS: usize = 120;
/// Ignore tiny trackpad scroll deltas so one flick turns one page.
const SCROLL_THRESHOLD: f32 = 1.0;

pub struct Emulator {
    window: Window,
    width: usize,
    height: usize,
    pen: Option<(PenEnd, Point)>,
    buffer: Vec<u32>,
}

impl Emulator {
    pub fn new(width: u32, height: u32) -> anyhow::Result<Self> {
        let options = WindowOptions { resize: true, scale_mode: ScaleMode::AspectRatioStretch, ..WindowOptions::default() };
        let (w, h) = (width as usize, height as usize);
        let mut window = Window::new("Marginalia — reMarkable 2 emulator", w / INITIAL_WINDOW_SCALE, h / INITIAL_WINDOW_SCALE, options)?;
        window.set_target_fps(TARGET_FPS);
        Ok(Self { window, width: w, height: h, pen: None, buffer: vec![0; w * h] })
    }

    fn to_canvas(&self, x: f32, y: f32) -> Point {
        window_to_buffer(self.window.get_size(), (self.width, self.height), Point::new(x, y))
    }

    fn pressure(&self) -> f32 {
        if self.window.is_key_down(minifb::Key::LeftShift) {
            HEAVY_PRESSURE
        } else if self.window.is_key_down(minifb::Key::LeftCtrl) {
            LIGHT_PRESSURE
        } else {
            NORMAL_PRESSURE
        }
    }

    fn pen_events(&mut self, events: &mut Vec<InputEvent>) {
        let Some((x, y)) = self.window.get_unscaled_mouse_pos(MouseMode::Clamp) else { return };
        let pos = self.to_canvas(x, y);
        let pressure = self.pressure();
        let pressed = if self.window.get_mouse_down(MouseButton::Left) {
            Some(PenEnd::Tip)
        } else if self.window.get_mouse_down(MouseButton::Right) {
            Some(PenEnd::Eraser)
        } else {
            None
        };
        match (self.pen, pressed) {
            (None, Some(end)) => events.push(InputEvent::Pen { phase: Phase::Down, pos, pressure, end }),
            (Some((end, last)), Some(_)) if last != pos => events.push(InputEvent::Pen { phase: Phase::Move, pos, pressure, end }),
            (Some((end, _)), None) => events.push(InputEvent::Pen { phase: Phase::Up, pos, pressure, end }),
            _ => {}
        }
        self.pen = pressed.map(|end| (self.pen.map_or(end, |(e, _)| e), pos));
    }
}

/// Window coordinates → buffer coordinates, for a buffer shown with
/// `ScaleMode::AspectRatioStretch` (scaled to fit, centered).
pub fn window_to_buffer(window: (usize, usize), buffer: (usize, usize), at: Point) -> Point {
    let (window_w, window_h) = (window.0 as f32, window.1 as f32);
    let (buffer_w, buffer_h) = (buffer.0 as f32, buffer.1 as f32);
    let scale = (window_w / buffer_w).min(window_h / buffer_h);
    let offset_x = (window_w - buffer_w * scale) / 2.0;
    let offset_y = (window_h - buffer_h * scale) / 2.0;
    Point::new(((at.x - offset_x) / scale).clamp(0.0, buffer_w - 1.0), ((at.y - offset_y) / scale).clamp(0.0, buffer_h - 1.0))
}

impl Platform for Emulator {
    fn poll(&mut self) -> Vec<InputEvent> {
        self.window.update();
        let mut events = Vec::new();
        self.pen_events(&mut events);
        if let Some((_, dy)) = self.window.get_scroll_wheel() {
            if dy.abs() >= SCROLL_THRESHOLD {
                let direction = if dy < 0.0 { SwipeDirection::Forward } else { SwipeDirection::Backward };
                events.push(InputEvent::Swipe { direction });
            }
        }
        for key in self.window.get_keys_pressed(KeyRepeat::Yes) {
            let mapped = match key {
                minifb::Key::Left => Key::Left,
                minifb::Key::Right => Key::Right,
                minifb::Key::Up => Key::Up,
                minifb::Key::Down => Key::Down,
                minifb::Key::Escape => Key::Escape,
                minifb::Key::M => Key::Menu,
                _ => continue,
            };
            events.push(InputEvent::Key(mapped));
        }
        events
    }

    fn present(&mut self, canvas: &Canvas, _region: Rect, _refresh: Refresh) {
        // A desktop window has no waveforms; the hint matters only on e-ink.
        self.buffer = canvas.to_rgb_u32();
        if let Err(error) = self.window.update_with_buffer(&self.buffer, self.width, self.height) {
            eprintln!("marginalia: window update failed: {error}");
        }
    }

    fn is_running(&mut self) -> bool {
        self.window.is_open()
    }
}
