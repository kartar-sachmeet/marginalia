//! `marginalia --board`: the computer's side of a shared board, Khan Academy
//! style: bright pens on black. It mirrors the board open on the tablet: what
//! either side writes shows on both, and both scroll together.
//!
//! Mouse: left button writes, right button erases, the wheel scrolls; Shift +
//! drag moves a picture. Keys: 1–6 pick a pen color, Ctrl+V pastes a picture,
//! Ctrl+Z undoes, Delete removes the picture under the mouse, R starts and
//! stops recording (the board and the microphone, to ~/Videos/Marginalia).
//!
//! `marginalia-tablet watch` opens this window when a board opens on the
//! tablet; it closes itself when the tablet leaves the board (unless recording).

mod clipboard;
mod recorder;

use crate::board::link::Connector;
use crate::board::paint::{Painter, View, BLACKBOARD};
use crate::board::session::Session;
use crate::board::{Applied, Board, PenColor, BOARD_PORT, BOARD_WIDTH, VIEW_HEIGHT};
use crate::geometry::{Point, Rect};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Fonts, Gray, TextRenderer};
use crate::platform::window_fit::{window_to_buffer, Letterbox, SCALE_MODE};
use anyhow::Context;
use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
use recorder::Recorder;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::{Duration, Instant};
use tiny_skia::{Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

/// The board as the window and the video show it: the tablet's screen, 3:4.
const FRAME_WIDTH: u32 = 1080;
const FRAME_HEIGHT: u32 = 1440;
const SCALE: f32 = FRAME_WIDTH as f32 / BOARD_WIDTH;
const WINDOW_FPS: usize = 60;
const INITIAL_WINDOW_DIVISOR: usize = 2;
pub const TABLET_ADDRESS: &str = "10.11.99.1";
const NORMAL_PRESSURE: f32 = 0.5;
/// Board units the view moves per wheel notch.
const SCROLL_STEP: f32 = 60.0;
/// The tablet redraws when the view moves; send it once the wheel rests.
const SCROLL_SETTLE: Duration = Duration::from_millis(300);
const ERASER_RADIUS: f32 = 18.0;
const MESSAGE_TIME: Duration = Duration::from_secs(4);
/// A pasted picture fits in this share of the screen.
const PASTE_MAX_SHARE: (f32, f32) = (0.6, 0.5);
const SWATCH_RADIUS: f32 = 18.0;
const SWATCH_STEP: f32 = 52.0;
const SWATCH_MARGIN: f32 = 36.0;
const OVERLAY_TEXT_PX: f32 = 26.0;
const OVERLAY_PADDING: f32 = 14.0;
const RECORDING_RED: [u8; 3] = [0xE5, 0x39, 0x35];
/// After the tablet leaves the board, the window waits this long (a cable
/// blip reconnects within it) and then closes, unless it is recording.
const CLOSE_AFTER_DISCONNECT: Duration = Duration::from_secs(3);

/// A picture being dragged with Shift held: where it would land.
struct PictureDrag {
    id: String,
    grab: Point,
    rect: Rect,
}

/// Everything but the window: the board, its picture, the pen and the overlay.
struct Desk {
    session: Session,
    painter: Painter,
    /// The board as recorded; the overlay goes on a copy.
    board_pixels: Pixmap,
    /// A wheel scroll not yet sent: the top it reached, and when.
    pending_top: Option<(f32, Instant)>,
    drag: Option<PictureDrag>,
    recorder: Option<Recorder>,
    message: Option<(String, Instant)>,
    text: TextRenderer,
}

impl Desk {
    fn new(board: Board) -> Self {
        let mut desk = Self {
            session: Session::new(board, 'd'),
            painter: Painter::new(BLACKBOARD),
            board_pixels: Pixmap::new(FRAME_WIDTH, FRAME_HEIGHT).expect("frame size is non-zero"),
            pending_top: None,
            drag: None,
            recorder: None,
            message: None,
            text: TextRenderer::new(Fonts::load()),
        };
        desk.repaint();
        desk
    }

    fn view(&self) -> View {
        View { top: self.pending_top.map_or(self.session.board().top, |(top, _)| top), scale: SCALE }
    }

    fn repaint(&mut self) {
        let view = self.view();
        self.painter.paint_board(&mut self.board_pixels, self.session.board(), view);
    }

    /// Shows what a change did: new points alone, anything else in full.
    fn show(&mut self, applied: &Applied) {
        match applied {
            Applied::Nothing => {}
            Applied::StrokeGrew { id, from } => {
                let view = self.view();
                if let Some(stroke) = self.session.board().stroke(id) {
                    self.painter.paint_points(&mut self.board_pixels, stroke, *from, view);
                }
            }
            Applied::Redraw => self.repaint(),
        }
    }

    fn say(&mut self, message: impl Into<String>) {
        self.message = Some((message.into(), Instant::now()));
    }

    // ----- actions ------------------------------------------------------------

    fn pen_down(&mut self, at: Point) {
        let applied = self.session.begin_stroke(self.view().to_board(at), NORMAL_PRESSURE);
        self.show(&applied);
    }

    fn pen_move(&mut self, at: Point) {
        let applied = self.session.extend_stroke(self.view().to_board(at), NORMAL_PRESSURE);
        self.show(&applied);
    }

    fn erase(&mut self, at: Point) {
        if self.session.erase(self.view().to_board(at), ERASER_RADIUS) {
            self.repaint();
        }
    }

    fn scroll_by(&mut self, board_units: f32) {
        let top = (self.view().top + board_units).clamp(0.0, self.session.board().max_top());
        self.pending_top = Some((top, Instant::now()));
        self.repaint();
    }

    /// Sends a rested wheel scroll to the tablet.
    fn settle_scroll(&mut self, force: bool) {
        if let Some((top, at)) = self.pending_top {
            if force || at.elapsed() >= SCROLL_SETTLE {
                self.pending_top = None;
                self.session.scroll_to(top);
                self.repaint();
            }
        }
    }

    fn undo(&mut self) {
        if self.session.undo() {
            self.repaint();
        }
    }

    /// Ctrl+V: the clipboard's picture, centered where the mouse is.
    fn paste(&mut self, at: Point) {
        let max = ((BOARD_WIDTH * PASTE_MAX_SHARE.0) as u32, (VIEW_HEIGHT * PASTE_MAX_SHARE.1) as u32);
        match clipboard::paste_picture(max.0, max.1) {
            Ok((png, width, height)) => {
                let center = self.view().to_board(at);
                let (w, h) = (width as f32, height as f32);
                let x = (center.x - w / 2.0).clamp(0.0, (BOARD_WIDTH - w).max(0.0));
                let y = (center.y - h / 2.0).max(0.0);
                self.session.add_image(Rect::new(x, y, w, h), png);
                self.repaint();
            }
            Err(error) => self.say(format!("Can't paste: {error}")),
        }
    }

    fn remove_picture_at(&mut self, at: Point) {
        if let Some(id) = self.session.board().image_at(self.view().to_board(at)).map(|image| image.id.clone()) {
            self.session.remove(&id);
            self.repaint();
        }
    }

    fn start_drag(&mut self, at: Point) -> bool {
        let at = self.view().to_board(at);
        let Some(image) = self.session.board().image_at(at) else { return false };
        self.drag = Some(PictureDrag { id: image.id.clone(), grab: Point::new(at.x - image.rect.x, at.y - image.rect.y), rect: image.rect });
        true
    }

    fn continue_drag(&mut self, at: Point) {
        let at = self.view().to_board(at);
        if let Some(drag) = &mut self.drag {
            drag.rect = Rect::new(at.x - drag.grab.x, at.y - drag.grab.y, drag.rect.w, drag.rect.h);
        }
    }

    fn end_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.session.move_image(&drag.id, drag.rect);
            self.repaint();
        }
    }

    fn toggle_recording(&mut self) {
        match self.recorder.take() {
            Some(recorder) => {
                let path = recorder.stop();
                self.say(format!("Saved {}", path.display()));
            }
            None => match Recorder::start(FRAME_WIDTH, FRAME_HEIGHT) {
                Ok(recorder) => self.recorder = Some(recorder),
                Err(error) => self.say(format!("Can't record: {error:#}")),
            },
        }
    }

    /// Which pen color's swatch is under `at`, if any.
    fn swatch_at(at: Point) -> Option<PenColor> {
        PenColor::ALL.into_iter().enumerate().find(|(index, _)| Self::swatch_center(*index).distance_to(at) <= SWATCH_RADIUS * 1.5).map(|(_, color)| color)
    }

    fn swatch_center(index: usize) -> Point {
        Point::new(SWATCH_MARGIN, SWATCH_MARGIN + index as f32 * SWATCH_STEP)
    }

    // ----- each frame ---------------------------------------------------------

    fn tick(&mut self) {
        for applied in self.session.receive() {
            // While the wheel moves the view, the tablet's changes wait for the repaint.
            if self.pending_top.is_some() {
                continue;
            }
            self.show(&applied);
        }
        self.settle_scroll(false);
        if let Some(recorder) = &mut self.recorder {
            recorder.offer(self.board_pixels.data());
        }
        if self.message.as_ref().is_some_and(|(_, at)| at.elapsed() > MESSAGE_TIME) {
            self.message = None;
        }
    }

    /// The window's picture: the board, then the palette and notices on top.
    fn compose(&mut self) -> Pixmap {
        let mut frame = self.board_pixels.clone();
        if let Some(drag) = &self.drag {
            let outline = self.view().rect_to_screen(drag.rect);
            stroke_rect(&mut frame, outline, PenColor::White.on_blackboard());
        }
        for (index, color) in PenColor::ALL.into_iter().enumerate() {
            let center = Self::swatch_center(index);
            fill_circle(&mut frame, center, SWATCH_RADIUS, color.on_blackboard());
            if color == self.session.pen() {
                stroke_circle(&mut frame, center, SWATCH_RADIUS + 6.0, PenColor::White.on_blackboard());
            }
        }
        if let Some(recorder) = &self.recorder {
            let seconds = recorder.elapsed().as_secs();
            let label = format!("REC {:02}:{:02}", seconds / 60, seconds % 60);
            let at = Point::new(FRAME_WIDTH as f32 - OVERLAY_PADDING, OVERLAY_PADDING);
            let drawn = self.label(&mut frame, &label, at, Align::Right);
            fill_circle(&mut frame, Point::new(drawn.x - OVERLAY_PADDING, drawn.center().y), OVERLAY_TEXT_PX / 3.0, RECORDING_RED);
        }
        if let Some((message, _)) = self.message.clone() {
            let at = Point::new(FRAME_WIDTH as f32 / 2.0, FRAME_HEIGHT as f32 - OVERLAY_TEXT_PX * 3.0);
            self.label(&mut frame, &message, at, Align::Center);
        }
        frame
    }

    /// A light-on-dark text label anchored at `at` (top edge); returns where it went.
    fn label(&mut self, frame: &mut Pixmap, text: &str, at: Point, align: Align) -> Rect {
        let width = self.text.width(Face::SansBold, OVERLAY_TEXT_PX, text) + 2.0 * OVERLAY_PADDING;
        let height = OVERLAY_TEXT_PX * 1.8;
        let x = match align {
            Align::Right => at.x - width,
            Align::Center => at.x - width / 2.0,
            Align::Left => at.x,
        };
        let mut patch = Canvas::new(width.ceil() as u32, height.ceil() as u32);
        patch.clear(Gray(0x26));
        let inside = patch.bounds();
        self.text.draw_label(&mut patch, Face::SansBold, OVERLAY_TEXT_PX, inside, text, Gray::WHITE, Align::Center);
        frame.draw_pixmap(x.round() as i32, at.y.round() as i32, patch.pixmap().as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        Rect::new(x, at.y, width, height)
    }

    fn title(&self) -> String {
        let link = if self.session.is_connected() { "connected to the tablet" } else { "waiting for the tablet (open a board there)" };
        let recording = if self.recorder.is_some() { " · recording" } else { "" };
        format!("Marginalia board — {link}{recording} · 1–6 colors · Ctrl+V paste · R record")
    }

    fn finish(&mut self) {
        self.settle_scroll(true);
        if let Some(recorder) = self.recorder.take() {
            eprintln!("marginalia: board: saved {}", recorder.stop().display());
        }
    }
}

// ----- the window -------------------------------------------------------------

/// `host` is an IP address, with a port when it is the near end of a tunnel.
fn board_address(host: &str) -> anyhow::Result<SocketAddr> {
    let with_port = host.parse::<SocketAddr>().ok();
    let plain = || host.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, BOARD_PORT));
    with_port.map_or_else(plain, Ok).with_context(|| format!("{host} is not an IP address"))
}

pub fn run(host: &str) -> anyhow::Result<()> {
    let connector = Connector::start(board_address(host)?);
    let options = WindowOptions { resize: true, scale_mode: SCALE_MODE, ..WindowOptions::default() };
    let size = (FRAME_WIDTH as usize, FRAME_HEIGHT as usize);
    let mut window = Window::new("Marginalia board", size.0 / INITIAL_WINDOW_DIVISOR, size.1 / INITIAL_WINDOW_DIVISOR, options)?;
    window.set_target_fps(WINDOW_FPS);
    let mut desk = Desk::new(Board::default());
    let mut input = MouseState::default();
    let mut title = String::new();
    let mut lost_since: Option<Instant> = None;
    let mut letterbox = Letterbox::default();
    let mut ever_connected = false;
    while window.is_open() {
        if let Some(link) = connector.connected() {
            desk.session.connect(link, false);
        }
        let connected = desk.session.is_connected();
        ever_connected |= connected;
        lost_since = if connected || !ever_connected { None } else { lost_since.or(Some(Instant::now())) };
        if lost_since.is_some_and(|at| at.elapsed() >= CLOSE_AFTER_DISCONNECT) && desk.recorder.is_none() {
            break;
        }
        desk.tick();
        input.update(&window, &mut desk);
        handle_keys(&window, &mut desk, input.at);
        let frame = desk.compose();
        let pixels: Vec<u32> = frame.data().as_chunks::<4>().0.iter().map(|px| (px[0] as u32) << 16 | (px[1] as u32) << 8 | px[2] as u32).collect();
        letterbox.show(&mut window, &pixels, size)?;
        let wanted = desk.title();
        if wanted != title {
            window.set_title(&wanted);
            title = wanted;
        }
    }
    desk.finish();
    Ok(())
}

/// The mouse buttons as they were last frame, to see presses and releases.
#[derive(Default)]
struct MouseState {
    left: bool,
    right: bool,
    dragging_picture: bool,
    at: Point,
}

impl MouseState {
    fn update(&mut self, window: &Window, desk: &mut Desk) {
        if let Some((x, y)) = window.get_unscaled_mouse_pos(MouseMode::Clamp) {
            self.at = window_to_buffer(window.get_size(), (FRAME_WIDTH as usize, FRAME_HEIGHT as usize), Point::new(x, y));
        }
        let (left, right) = (window.get_mouse_down(MouseButton::Left), window.get_mouse_down(MouseButton::Right));
        let shift = window.is_key_down(Key::LeftShift) || window.is_key_down(Key::RightShift);
        match (self.left, left) {
            (false, true) => {
                if let Some(color) = Desk::swatch_at(self.at) {
                    desk.session.pick_pen(color);
                } else if shift && desk.start_drag(self.at) {
                    self.dragging_picture = true;
                } else {
                    desk.pen_down(self.at);
                }
            }
            (true, true) if self.dragging_picture => desk.continue_drag(self.at),
            (true, true) => desk.pen_move(self.at),
            (true, false) => {
                if std::mem::take(&mut self.dragging_picture) {
                    desk.end_drag();
                }
                desk.session.end_stroke();
            }
            (false, false) => {}
        }
        if right {
            desk.erase(self.at);
        }
        (self.left, self.right) = (left, right);
        if let Some((_, dy)) = window.get_scroll_wheel() {
            desk.scroll_by(-dy.signum() * SCROLL_STEP);
        }
    }
}

fn handle_keys(window: &Window, desk: &mut Desk, mouse: Point) {
    let ctrl = window.is_key_down(Key::LeftCtrl) || window.is_key_down(Key::RightCtrl);
    for key in window.get_keys_pressed(KeyRepeat::No) {
        match key {
            Key::V if ctrl => desk.paste(mouse),
            Key::Z if ctrl => desk.undo(),
            Key::R if !ctrl => desk.toggle_recording(),
            Key::Delete | Key::Backspace => desk.remove_picture_at(mouse),
            Key::PageDown | Key::Down => {
                desk.scroll_by(VIEW_HEIGHT / 2.0);
                desk.settle_scroll(true);
            }
            Key::PageUp | Key::Up => {
                desk.scroll_by(-VIEW_HEIGHT / 2.0);
                desk.settle_scroll(true);
            }
            key => {
                let number = [Key::Key1, Key::Key2, Key::Key3, Key::Key4, Key::Key5, Key::Key6].iter().position(|k| *k == key);
                if let Some(color) = number.and_then(|index| PenColor::ALL.get(index)) {
                    desk.session.pick_pen(*color);
                }
            }
        }
    }
}

// ----- small drawing helpers (the overlay is in color, unlike `Canvas`) ------

fn solid(color: [u8; 3]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], 0xFF);
    paint.anti_alias = true;
    paint
}

fn fill_circle(frame: &mut Pixmap, center: Point, radius: f32, color: [u8; 3]) {
    if let Some(path) = PathBuilder::from_circle(center.x, center.y, radius) {
        frame.fill_path(&path, &solid(color), tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_circle(frame: &mut Pixmap, center: Point, radius: f32, color: [u8; 3]) {
    const RING_WIDTH: f32 = 3.0;
    if let Some(path) = PathBuilder::from_circle(center.x, center.y, radius) {
        frame.stroke_path(&path, &solid(color), &tiny_skia::Stroke { width: RING_WIDTH, ..Default::default() }, Transform::identity(), None);
    }
}

fn stroke_rect(frame: &mut Pixmap, rect: Rect, color: [u8; 3]) {
    const OUTLINE_WIDTH: f32 = 2.0;
    let Some(shape) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w.max(1.0), rect.h.max(1.0)) else { return };
    let path = PathBuilder::from_rect(shape);
    frame.stroke_path(&path, &solid(color), &tiny_skia::Stroke { width: OUTLINE_WIDTH, ..Default::default() }, Transform::identity(), None);
}

// ----- a picture of the window, for checking the look -----------------------

/// Renders the window with a sample board (a worked example and a picture).
pub fn screenshot(out: &Path) -> anyhow::Result<()> {
    let mut desk = Desk::new(Board::default());
    let curve = |f: &dyn Fn(f32) -> f32, from: f32, to: f32| -> Vec<Point> {
        (0..=40).map(|i| from + (to - from) * i as f32 / 40.0).map(|x| Point::new(x, f(x))).collect()
    };
    let draw = |desk: &mut Desk, color: PenColor, points: Vec<Point>| {
        desk.session.pick_pen(color);
        let view = desk.view();
        desk.pen_down(view.to_screen(points[0]));
        for p in &points[1..] {
            desk.pen_move(view.to_screen(*p));
        }
        desk.session.end_stroke();
    };
    draw(&mut desk, PenColor::White, vec![Point::new(200.0, 1100.0), Point::new(1200.0, 1100.0)]);
    draw(&mut desk, PenColor::White, vec![Point::new(700.0, 500.0), Point::new(700.0, 1500.0)]);
    draw(&mut desk, PenColor::Green, curve(&|x| 1100.0 - ((x - 700.0) / 18.0).powi(2) + 300.0, 330.0, 1070.0));
    draw(&mut desk, PenColor::Yellow, curve(&|x| 200.0 + 30.0 * ((x - 150.0) / 40.0).sin(), 150.0, 900.0));
    draw(&mut desk, PenColor::Pink, vec![Point::new(470.0, 1400.0), Point::new(930.0, 1400.0)]);
    let mut picture = image::RgbaImage::new(320, 200);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        *pixel = image::Rgba([(x * 255 / 320) as u8, (y * 255 / 200) as u8, 180, 255]);
    }
    let mut png = Vec::new();
    picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    desk.session.add_image(Rect::new(1000.0, 250.0, 320.0, 200.0), png);
    desk.repaint();
    desk.session.pick_pen(PenColor::Blue);
    desk.say("Saved ~/Videos/Marginalia/board-sample.mp4");
    desk.compose().save_png(out)?;
    Ok(())
}
