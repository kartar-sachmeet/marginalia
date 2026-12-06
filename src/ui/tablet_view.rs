//! Tablet mode: the reMarkable becomes a pen tablet for the computer it's
//! connected to. The computer runs `tools/marginalia-tablet watch`, which sees
//! the state file below over SSH, starts remouse (remarkable-mouse), and
//! reports back through the link file (see `tablet_link`).
//!
//! The screen is drawn for the way the tablet is held (sideways by default)
//! and outlines the part that reaches the computer screen. The pen is ignored
//! except for the "hold to return" button; holding rather than tapping keeps a
//! stray click on the computer from leaving tablet mode.

use super::tablet_link::{HostLink, Orientation, DEFAULT_ORIENTATION, LINK_FILE_NAME};
use super::theme::*;
use super::widgets::popover;
use super::{Action, UiContext};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::Rect;
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray};
use crate::input::{InputEvent, Phase};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Name of the flag file the host script polls; its presence means "tablet mode on".
pub const STATE_FILE_NAME: &str = "tablet-mode";
const EXIT_HOLD: Duration = Duration::from_millis(1000);
/// How often to look at the link file; the host refreshes it every second.
const LINK_CHECK_INTERVAL: Duration = Duration::from_millis(500);

const EXIT_BUTTON_WIDTH: f32 = 600.0;
const EXIT_BUTTON_MAX_HEIGHT: f32 = 100.0;
const EXIT_BUTTON_MIN_HEIGHT: f32 = 72.0;
const EXIT_ICON_SIZE: f32 = 48.0;
const EXIT_ICON_INSET: f32 = 26.0;
const EXIT_LABEL_GAP: f32 = 18.0;
/// Space around the exit button and inside the screen outline.
const PADDING: f32 = 24.0;
/// Space above and below the exit button when it sits in the strip outside the screen area.
const STRIP_MARGIN: f32 = 12.0;
/// Inset of the outline while no computer has reported its screen yet.
const UNKNOWN_AREA_INSET: f32 = 140.0;
const AREA_OUTLINE_WIDTH: f32 = 4.0;
const MESSAGE_WIDTH_FRACTION: f32 = 0.72;
const TITLE_HEIGHT: f32 = 80.0;
const TITLE_GAP: f32 = 36.0;
const TITLE_SCALE: f32 = 1.3;
const MESSAGE_HEIGHT: f32 = 420.0;
const CAPTION_HEIGHT: f32 = 44.0;

const WAITING_MESSAGE: &str = "Waiting for your computer.\n\n\
     Connect the tablet by USB and run this on the computer:\n    tools/marginalia-tablet watch\n\n\
     It starts forwarding the pen within a second, and stops when you return here.";
const CONNECTED_MESSAGE: &str = "Connected. The pen now moves your computer's cursor: hover to point, \
     press to click, with pressure in drawing apps.\n\n\
     The outlined area is your screen.";

pub fn state_file() -> PathBuf {
    crate::config::data_dir().join(STATE_FILE_NAME)
}

pub fn link_file() -> PathBuf {
    crate::config::data_dir().join(LINK_FILE_NAME)
}

/// Clears a stale flag, e.g. after a crash while in tablet mode.
pub fn clear_stale_state() {
    let _ = std::fs::remove_file(state_file());
}

pub struct TabletView {
    hold_started: Option<Instant>,
    link: Option<HostLink>,
    link_checked: Instant,
    /// Upright drawing for the way the tablet is held, reused between frames.
    view: Option<Canvas>,
}

impl TabletView {
    pub fn enter() -> Self {
        if let Err(error) = std::fs::write(state_file(), "on\n") {
            eprintln!("marginalia: could not signal tablet mode: {error}");
        }
        Self { hold_started: None, link: HostLink::read_fresh(&link_file()), link_checked: Instant::now(), view: None }
    }

    pub fn leave(&self) {
        clear_stale_state();
    }

    fn orientation(&self) -> Orientation {
        self.link.map_or(DEFAULT_ORIENTATION, |link| link.orientation)
    }

    fn view_size(&self) -> (f32, f32) {
        let (width, height) = self.orientation().turn().view_size(SCREEN_WIDTH, SCREEN_HEIGHT);
        (width as f32, height as f32)
    }

    /// The outline of the computer screen, in view coordinates.
    fn screen_area(&self) -> Rect {
        let (width, height) = self.view_size();
        match self.link {
            Some(link) => link.mapped_area(width, height),
            None => Rect::new(0.0, 0.0, width, height).inflate(-UNKNOWN_AREA_INSET),
        }
    }

    /// The exit button, in view coordinates: in the dead strip above the
    /// screen area when it fits, so holding it doesn't also drag the cursor.
    fn exit_button(&self) -> Rect {
        let (width, _) = self.view_size();
        let area = self.screen_area();
        let strip_height = area.y - 2.0 * STRIP_MARGIN;
        let (top, height) = if strip_height >= EXIT_BUTTON_MIN_HEIGHT {
            let height = strip_height.min(EXIT_BUTTON_MAX_HEIGHT);
            ((area.y - height) / 2.0, height)
        } else {
            (area.y + PADDING, EXIT_BUTTON_MAX_HEIGHT)
        };
        Rect::new((width - EXIT_BUTTON_WIDTH) / 2.0, top, EXIT_BUTTON_WIDTH, height)
    }

    fn exit_button_on_panel(&self) -> Rect {
        self.orientation().turn().rect_to_panel(self.exit_button(), SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32)
    }

    pub fn handle(&mut self, event: &InputEvent) -> Action {
        let InputEvent::Pen { phase, pos, .. } = *event else { return Action::None };
        match phase {
            Phase::Down if self.exit_button_on_panel().contains(pos) => {
                self.hold_started = Some(Instant::now());
                Action::Redraw
            }
            Phase::Up if self.hold_started.take().is_some() => Action::Redraw,
            _ => Action::None,
        }
    }

    pub fn tick(&mut self) -> Action {
        match self.hold_started {
            Some(started) if started.elapsed() >= EXIT_HOLD => {
                self.hold_started = None;
                self.leave();
                Action::Home
            }
            Some(_) => Action::Redraw,
            None => self.check_link(),
        }
    }

    fn check_link(&mut self) -> Action {
        if self.link_checked.elapsed() < LINK_CHECK_INTERVAL {
            return Action::None;
        }
        self.link_checked = Instant::now();
        let link = HostLink::read_fresh(&link_file());
        if link == self.link {
            return Action::None;
        }
        self.link = link;
        Action::Redraw
    }

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let turn = self.orientation().turn();
        let (width, height) = turn.view_size(canvas.width(), canvas.height());
        let mut view = match self.view.take() {
            Some(view) if (view.width(), view.height()) == (width, height) => view,
            _ => Canvas::new(width, height),
        };
        self.draw_upright(&mut view, ctx);
        canvas.draw_turned(&view, turn);
        self.view = Some(view);
    }

    fn draw_upright(&self, view: &mut Canvas, ctx: &mut UiContext) {
        view.clear(Gray::WHITE);
        let area = self.screen_area();
        let outline = if self.link.is_some() { Gray::DARK } else { Gray::LIGHT };
        // Inset by half the line so an outline on the panel's edge stays whole.
        view.stroke_rounded_rect(area.inflate(-AREA_OUTLINE_WIDTH / 2.0), CORNER_RADIUS, outline, AREA_OUTLINE_WIDTH);
        self.draw_exit_button(view, ctx);

        let message_width = area.w * MESSAGE_WIDTH_FRACTION;
        let left = area.center().x - message_width / 2.0;
        let title = Rect::new(left, area.center().y - (TITLE_HEIGHT + TITLE_GAP + MESSAGE_HEIGHT) / 2.0, message_width, TITLE_HEIGHT);
        ctx.text.draw_label(view, Face::SerifBold, TITLE_FONT_PX * TITLE_SCALE, title, "Tablet mode", Gray::BLACK, Align::Center);
        let message = if self.link.is_some() { CONNECTED_MESSAGE } else { WAITING_MESSAGE };
        let body = Rect::new(left, title.bottom() + TITLE_GAP, message_width, MESSAGE_HEIGHT);
        ctx.text.draw_paragraph(view, Face::SansRegular, UI_FONT_PX, body, message, Gray::DARK);

        let caption = Rect::new(area.x, area.bottom() - PADDING - CAPTION_HEIGHT, area.w, CAPTION_HEIGHT);
        let caption_text = "Swipe down with three fingers for the menu";
        ctx.text.draw_label(view, Face::SansRegular, SMALL_FONT_PX, caption, caption_text, Gray::MID, Align::Center);
    }

    fn draw_exit_button(&self, view: &mut Canvas, ctx: &mut UiContext) {
        let button = self.exit_button();
        popover(view, button);
        if let Some(started) = self.hold_started {
            let progress = (started.elapsed().as_secs_f32() / EXIT_HOLD.as_secs_f32()).min(1.0);
            view.fill_rounded_rect(Rect::new(button.x, button.y, button.w * progress, button.h), CORNER_RADIUS, Gray::LIGHT);
        }
        let icon = Rect::new(button.x + EXIT_ICON_INSET, button.center().y - EXIT_ICON_SIZE / 2.0, EXIT_ICON_SIZE, EXIT_ICON_SIZE);
        draw_icon(view, Icon::Back, icon, Gray::BLACK);
        let label = Rect::new(icon.right() + EXIT_LABEL_GAP, button.y, button.right() - icon.right() - 2.0 * EXIT_LABEL_GAP, button.h);
        ctx.text.draw_label(view, Face::SansBold, UI_FONT_PX, label, "Hold to return to Marginalia", Gray::BLACK, Align::Left);
    }
}
