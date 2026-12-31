//! The tablet's side of a shared board (see `crate::board`). The pen writes,
//! the eraser end erases, a finger drag scrolls; the computer's strokes appear
//! as they are drawn. A small toolbar at the top right holds the way back,
//! the pen colors (gray here, bright on the computer) and undo.

use super::theme::*;
use super::widgets::{icon_button, popover};
use super::{Action, UiContext};
use crate::board::link::Listener;
use crate::board::paint::{Painter, View, PAPER};
use crate::board::session::Session;
use crate::board::{Applied, PenColor, BOARD_PORT, VIEW_HEIGHT};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray};
use crate::input::{InputEvent, Key, PenEnd, Phase};
use crate::library::ItemId;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

/// Present while a board is open, so `marginalia-tablet watch` on the computer
/// can open the board window by itself.
const OPEN_FLAG_NAME: &str = "board-open";

/// How often to try listening again while the USB cable is unplugged.
const LISTEN_RETRY: Duration = Duration::from_secs(3);
/// Saved this long after the last change, so a burst of strokes saves once.
const SAVE_DELAY: Duration = Duration::from_secs(2);
const TOOL: f32 = 72.0;
const TOOL_GAP: f32 = 8.0;
const TOOLBAR_PADDING: f32 = 12.0;
const TOOLBAR_MARGIN: f32 = 20.0;
const SWATCH_RING: f32 = 4.0;
const STATUS_WIDTH: f32 = 330.0;
/// Without a pen on the tablet, the toolbar has back, the colors and undo.
const TOOL_COUNT: usize = PenColor::ALL.len() + 2;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Back,
    Color(PenColor),
    Undo,
}

enum Gesture {
    Idle,
    Pen,
    Erase,
    /// A finger drag from this point, with the view's top when it started.
    Scroll(Point, f32),
    Toolbar,
}

pub struct BoardView {
    id: ItemId,
    session: Session,
    painter: Painter,
    listener: Option<Listener>,
    listen_tried: Instant,
    was_connected: bool,
    gesture: Gesture,
    changed_at: Option<Instant>,
}

impl BoardView {
    pub fn open(id: ItemId, ctx: &mut UiContext) -> Self {
        let board = ctx.store.load_board(&id);
        if let Err(error) = std::fs::write(open_flag(), "on\n") {
            eprintln!("marginalia: board: could not signal the computer: {error}");
        }
        Self {
            id,
            session: Session::new(board, 't'),
            painter: Painter::new(PAPER),
            listener: start_listening(),
            listen_tried: Instant::now(),
            was_connected: false,
            gesture: Gesture::Idle,
            changed_at: None,
        }
    }

    pub fn save(&mut self, ctx: &mut UiContext) {
        if let Err(error) = ctx.store.save_board(&self.id, self.session.board()) {
            eprintln!("marginalia: could not save the board: {error}");
        }
        ctx.library.touch(&self.id);
        ctx.save_library();
        self.changed_at = None;
    }

    /// Leaves the board: saved, and the computer's window may close.
    pub fn close(&mut self, ctx: &mut UiContext) {
        self.save(ctx);
        clear_open_flag();
    }

    fn view(&self) -> View {
        View { top: self.session.board().top, scale: 1.0 }
    }

    // ----- toolbar ------------------------------------------------------------

    fn tools() -> impl Iterator<Item = Tool> {
        std::iter::once(Tool::Back).chain(PenColor::ALL.into_iter().map(Tool::Color)).chain(std::iter::once(Tool::Undo))
    }

    fn toolbar() -> Rect {
        let width = TOOL_COUNT as f32 * (TOOL + TOOL_GAP) - TOOL_GAP + 2.0 * TOOLBAR_PADDING;
        Rect::new(crate::config::SCREEN_WIDTH as f32 - TOOLBAR_MARGIN - width, TOOLBAR_MARGIN, width, TOOL + 2.0 * TOOLBAR_PADDING)
    }

    fn tool_rect(index: usize) -> Rect {
        let bar = Self::toolbar();
        Rect::new(bar.x + TOOLBAR_PADDING + index as f32 * (TOOL + TOOL_GAP), bar.y + TOOLBAR_PADDING, TOOL, TOOL)
    }

    /// The clock and battery go in the free space left of the connection status.
    /// Level with the toolbar.
    pub fn status_center() -> Point {
        Point::new(Self::status_rect().x / 2.0, Self::toolbar().center().y)
    }

    fn status_rect() -> Rect {
        let bar = Self::toolbar();
        Rect::new(bar.x - TOOL_GAP * 2.0 - STATUS_WIDTH, bar.y, STATUS_WIDTH, bar.h)
    }

    fn press_toolbar(&mut self, pos: Point) -> Action {
        let Some(tool) = Self::tools().enumerate().find(|(index, _)| Self::tool_rect(*index).contains(pos)).map(|(_, tool)| tool) else {
            return Action::None;
        };
        match tool {
            Tool::Back => return Action::Back,
            Tool::Color(color) => self.session.pick_pen(color),
            Tool::Undo => {
                self.session.undo();
                self.changed_at = Some(Instant::now());
            }
        }
        Action::Redraw
    }

    // ----- input --------------------------------------------------------------

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas) -> Action {
        match *event {
            InputEvent::Key(Key::Escape) => Action::Back,
            InputEvent::Pen { phase, pos, pressure, end } => self.handle_pen(phase, pos, pressure, end, canvas),
            _ => Action::None,
        }
    }

    fn handle_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas) -> Action {
        if phase == Phase::Down {
            if Self::toolbar().contains(pos) {
                self.gesture = Gesture::Toolbar;
                return self.press_toolbar(pos);
            }
            self.gesture = match end {
                PenEnd::Tip => {
                    let applied = self.session.begin_stroke(self.view().to_board(pos), pressure);
                    self.paint(&applied, canvas);
                    Gesture::Pen
                }
                PenEnd::Eraser => Gesture::Erase,
                PenEnd::Finger => Gesture::Scroll(pos, self.session.board().top),
            };
        }
        let action = match self.gesture {
            Gesture::Pen if phase != Phase::Down => {
                let applied = self.session.extend_stroke(self.view().to_board(pos), pressure);
                self.paint(&applied, canvas);
                Action::None
            }
            Gesture::Erase if self.session.erase(self.view().to_board(pos), ERASER_RADIUS) => Action::Redraw,
            // E-ink can't follow a drag smoothly: the board moves when the finger lifts.
            Gesture::Scroll(start, top) if phase == Phase::Up => {
                self.session.scroll_to(top + start.y - pos.y);
                Action::Redraw
            }
            _ => Action::None,
        };
        if phase == Phase::Up {
            self.session.end_stroke();
            self.changed_at = Some(Instant::now());
            self.gesture = Gesture::Idle;
        }
        action
    }

    /// Draws just the new points of a growing stroke, at ink speed.
    fn paint(&self, applied: &Applied, canvas: &mut Canvas) {
        let Applied::StrokeGrew { id, from } = applied else { return };
        let Some(stroke) = self.session.board().stroke(id) else { return };
        if let Some(changed) = self.painter.paint_points(canvas.pixmap_mut(), stroke, *from, self.view()) {
            canvas.mark_dirty(changed);
        }
    }

    // ----- background ---------------------------------------------------------

    pub fn tick(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let mut action = Action::None;
        if self.listener.is_none() && self.listen_tried.elapsed() >= LISTEN_RETRY {
            self.listen_tried = Instant::now();
            self.listener = start_listening();
            if self.listener.is_some() {
                action = Action::Redraw;
            }
        }
        if let Some(link) = self.listener.as_ref().and_then(Listener::accepted) {
            self.session.connect(link, true);
        }
        let connected = self.session.is_connected();
        if connected != self.was_connected {
            self.was_connected = connected;
            action = Action::Redraw;
        }
        for applied in self.session.receive() {
            match applied {
                Applied::StrokeGrew { .. } if !matches!(action, Action::Redraw) => self.paint(&applied, canvas),
                Applied::Nothing | Applied::StrokeGrew { .. } => {}
                Applied::Redraw => action = Action::Redraw,
            }
            self.changed_at.get_or_insert_with(Instant::now);
        }
        if self.changed_at.is_some_and(|at| at.elapsed() >= SAVE_DELAY) && self.session.take_unsaved() {
            self.save(ctx);
        }
        action
    }

    // ----- drawing ------------------------------------------------------------

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let view = self.view();
        self.painter.paint_board(canvas.pixmap_mut(), self.session.board(), view);
        canvas.mark_dirty(canvas.bounds());
        self.draw_toolbar(canvas, ctx);
        self.draw_position(canvas, ctx);
    }

    fn draw_toolbar(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        popover(canvas, Self::toolbar());
        for (index, tool) in Self::tools().enumerate() {
            let rect = Self::tool_rect(index);
            match tool {
                Tool::Back => icon_button(canvas, rect, Icon::Back, false),
                Tool::Undo => icon_button(canvas, rect, Icon::Undo, false),
                Tool::Color(color) => {
                    let center = rect.center();
                    let radius = rect.w * 0.32;
                    canvas.fill_circle(center, radius, Gray(color.on_paper()));
                    ctx.text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, rect, color.initial(), Gray::WHITE, Align::Center);
                    if color == self.session.pen() {
                        canvas.stroke_circle(center, radius + SWATCH_RING * 2.0, Gray::BLACK, SWATCH_RING);
                    }
                }
            }
        }
        let status = if self.session.is_connected() {
            "Computer connected"
        } else if self.listener.is_some() {
            "Waiting for the computer"
        } else {
            "Connect the USB cable"
        };
        popover(canvas, Self::status_rect());
        ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, Self::status_rect().inflate(-TOOLBAR_PADDING), status, Gray::BLACK, Align::Center);
    }

    /// How far down the board you are, in screens, bottom right.
    fn draw_position(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        const LABEL: (f32, f32) = (220.0, 56.0);
        let top = self.session.board().top;
        if top <= 0.0 {
            return;
        }
        let screen = (top / VIEW_HEIGHT * 10.0).round() / 10.0 + 1.0;
        let size = canvas.bounds();
        let rect = Rect::new(size.right() - LABEL.0 - TOOLBAR_MARGIN, size.bottom() - LABEL.1 - TOOLBAR_MARGIN, LABEL.0, LABEL.1);
        popover(canvas, rect);
        ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, rect, &format!("Screen {screen}"), Gray::MID, Align::Center);
    }
}

fn open_flag() -> std::path::PathBuf {
    crate::config::data_dir().join(OPEN_FLAG_NAME)
}

/// Also run at start and exit, in case Marginalia stopped with a board open.
pub fn clear_open_flag() {
    let _ = std::fs::remove_file(open_flag());
}

/// Never open to Wi-Fi: only the computer on the USB cable can see and write on
/// the board, or one that may log in to the tablet (the agent hub tunnels here
/// over SSH, which works with the cable out); the emulator, only from itself.
fn listen_address() -> SocketAddr {
    const USB_ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 11, 99, 1);
    let host = if cfg!(feature = "emulator") { Ipv4Addr::LOCALHOST } else { USB_ADDRESS };
    SocketAddr::new(IpAddr::V4(host), BOARD_PORT)
}

/// Fails while the USB network is down (cable unplugged); tried again later.
fn start_listening() -> Option<Listener> {
    Listener::start(listen_address()).map_err(|error| eprintln!("marginalia: board: not listening yet: {error}")).ok()
}
