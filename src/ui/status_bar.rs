//! The clock and battery readout drawn at the top of every screen.
//!
//! It sits on its own white box so it can be redrawn by itself when the minute
//! changes, without repainting (or flashing) the rest of the e-ink screen.
//! A dot before the clock means an agent's reply is waiting in Agents; a Wi-Fi
//! mark after it, that the tablet is on Wi-Fi. Tapping it opens the settings.

use std::time::{Duration, Instant};

use super::theme::{RULE_WIDTH, SMALL_FONT_PX};
use crate::device_status::{Battery, DeviceStatus};
use crate::geometry::{Point, Rect};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};

/// How often to look at the clock and battery; a minute change shows within this.
const POLL_INTERVAL: Duration = Duration::from_secs(5);

const BOX_WIDTH: f32 = 280.0;
/// The tap area reaches past the box, which is small for a finger.
const TAP_MARGIN: f32 = 24.0;
const WIFI_WIDTH: f32 = 30.0;
const WIFI_HEIGHT: f32 = 22.0;
/// The unread-replies dot before the clock.
const DOT_SIZE: f32 = 12.0;
const BOX_HEIGHT: f32 = 40.0;
const GAP: f32 = 10.0;

const BATTERY_WIDTH: f32 = 46.0;
const BATTERY_HEIGHT: f32 = 20.0;
const BATTERY_NUB_WIDTH: f32 = 3.0;
const BATTERY_NUB_HEIGHT: f32 = 8.0;
/// Space between the battery outline and its bars, and between bars.
const BATTERY_INSET: f32 = 3.0;
const BATTERY_BAR_GAP: f32 = 2.0;
/// The battery shows its charge as this many bars, like a phone's.
const BATTERY_BARS: u8 = 5;
const FULL_PERCENT: u8 = 100;
const BOLT_WIDTH: f32 = 12.0;

/// What the readout shows. Kept coarse so the screen only changes when the
/// picture does: a battery going from 83% to 82% redraws nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Readout {
    hour: u8,
    minute: u8,
    battery: Option<BatteryBars>,
    unread_replies: bool,
    wifi: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BatteryBars {
    lit: u8,
    charging: bool,
}

impl Readout {
    fn of(status: DeviceStatus, unread_replies: bool) -> Self {
        let battery = status.battery.map(|Battery { percent, charging }| BatteryBars { lit: lit_bars(percent), charging });
        Self { hour: status.hour, minute: status.minute, battery, unread_replies, wifi: status.wifi }
    }
}

/// Bars lit for a charge, rounding up: any charge in a bar's fifth lights it.
fn lit_bars(percent: u8) -> u8 {
    let per_bar = FULL_PERCENT / BATTERY_BARS;
    percent.min(FULL_PERCENT).div_ceil(per_bar)
}

pub struct StatusBar {
    live: bool,
    latest: DeviceStatus,
    /// What is on screen now; None before the first draw.
    shown: Option<Readout>,
    polled: Instant,
    unread_replies: bool,
}

impl StatusBar {
    /// Follows the real clock and battery.
    pub fn live() -> Self {
        Self { live: true, latest: DeviceStatus::read(), shown: None, polled: Instant::now(), unread_replies: false }
    }

    /// Always shows `status` (for screenshot scenes, which must not change with the time).
    pub fn fixed(status: DeviceStatus) -> Self {
        Self { live: false, latest: status, shown: None, polled: Instant::now(), unread_replies: false }
    }

    /// Reads the clock and battery now and then.
    pub fn poll(&mut self) {
        if self.live && self.polled.elapsed() >= POLL_INTERVAL {
            self.polled = Instant::now();
            self.latest = DeviceStatus::read();
        }
    }

    /// Whether to show the dot for unread agent replies.
    pub fn set_unread_replies(&mut self, unread: bool) {
        self.unread_replies = unread;
    }

    /// The screen shows an older time, battery level or reply dot than the latest.
    pub fn is_stale(&self) -> bool {
        self.shown != Some(Readout::of(self.latest, self.unread_replies))
    }

    /// Where the readout goes on screens with nothing else in the way: top centre.
    pub fn default_center() -> Point {
        Point::new(crate::config::SCREEN_WIDTH as f32 / 2.0, BOX_HEIGHT / 2.0)
    }

    /// Where a tap opens the settings, for the readout centred on `center`.
    pub fn tap_area(center: Point) -> Rect {
        Rect::new(center.x - BOX_WIDTH / 2.0, center.y - BOX_HEIGHT / 2.0, BOX_WIDTH, BOX_HEIGHT).inflate(TAP_MARGIN)
    }

    /// Draws the readout centred on `center`.
    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer, center: Point) {
        let readout = Readout::of(self.latest, self.unread_replies);
        let area = Rect::new(center.x - BOX_WIDTH / 2.0, center.y - BOX_HEIGHT / 2.0, BOX_WIDTH, BOX_HEIGHT);
        canvas.fill_rect(area, Gray::WHITE);
        let clock = self.latest.clock_label();
        let clock_width = text.width(Face::SansBold, SMALL_FONT_PX, &clock);
        let battery_width = readout.battery.map_or(0.0, |battery| {
            let bolt = if battery.charging { BOLT_WIDTH + GAP / 2.0 } else { 0.0 };
            GAP * 2.0 + bolt + BATTERY_WIDTH + BATTERY_NUB_WIDTH
        });
        let dot_width = if readout.unread_replies { DOT_SIZE + GAP } else { 0.0 };
        let wifi_width = if readout.wifi { GAP * 2.0 + WIFI_WIDTH } else { 0.0 };
        let mut x = center.x - (dot_width + clock_width + wifi_width + battery_width) / 2.0;
        if readout.unread_replies {
            canvas.fill_circle(Point::new(x + DOT_SIZE / 2.0, center.y), DOT_SIZE / 2.0, Gray::BLACK);
            x += dot_width;
        }
        text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, Rect::new(x, area.y, clock_width, BOX_HEIGHT), &clock, Gray::BLACK, Align::Left);
        x += clock_width + GAP * 2.0;
        if readout.wifi {
            draw_wifi(canvas, Rect::new(x, center.y - WIFI_HEIGHT / 2.0, WIFI_WIDTH, WIFI_HEIGHT));
            x += WIFI_WIDTH + GAP * 2.0;
        }
        if let Some(battery) = readout.battery {
            let top = center.y - BATTERY_HEIGHT / 2.0;
            if battery.charging {
                draw_bolt(canvas, Rect::new(x, top, BOLT_WIDTH, BATTERY_HEIGHT));
                x += BOLT_WIDTH + GAP / 2.0;
            }
            draw_battery(canvas, Rect::new(x, top, BATTERY_WIDTH, BATTERY_HEIGHT), battery.lit);
        }
        canvas.mark_dirty(area);
        self.shown = Some(readout);
    }
}

/// An outlined battery with a nub on the right and `lit` of its bars filled.
fn draw_battery(canvas: &mut Canvas, body: Rect, lit: u8) {
    canvas.stroke_rect(body, Gray::BLACK, RULE_WIDTH);
    let nub = Rect::new(body.right(), body.center().y - BATTERY_NUB_HEIGHT / 2.0, BATTERY_NUB_WIDTH, BATTERY_NUB_HEIGHT);
    canvas.fill_rect(nub, Gray::BLACK);
    let inside = body.inflate(-BATTERY_INSET);
    let bars = f32::from(BATTERY_BARS);
    let bar_width = (inside.w - BATTERY_BAR_GAP * (bars - 1.0)) / bars;
    for bar in 0..lit.min(BATTERY_BARS) {
        let x = inside.x + f32::from(bar) * (bar_width + BATTERY_BAR_GAP);
        canvas.fill_rect(Rect::new(x, inside.y, bar_width, inside.h), Gray::BLACK);
    }
}

/// The Wi-Fi fan: a dot under two arcs.
fn draw_wifi(canvas: &mut Canvas, area: Rect) {
    const ARC_STEPS: usize = 12;
    const ARC_HALF_ANGLE: f32 = std::f32::consts::FRAC_PI_4;
    const DOT_RADIUS: f32 = 3.0;
    let base = Point::new(area.center().x, area.bottom() - DOT_RADIUS);
    canvas.fill_circle(base, DOT_RADIUS, Gray::BLACK);
    for radius in [area.h * 0.55, area.h] {
        let arc: Vec<Point> = (0..=ARC_STEPS)
            .map(|step| {
                let angle = -ARC_HALF_ANGLE + 2.0 * ARC_HALF_ANGLE * step as f32 / ARC_STEPS as f32;
                Point::new(base.x + radius * angle.sin(), base.y - radius * angle.cos())
            })
            .collect();
        canvas.polyline(&arc, Gray::BLACK, RULE_WIDTH * 1.5, u8::MAX);
    }
}

/// A lightning bolt: the battery is on the cable.
fn draw_bolt(canvas: &mut Canvas, area: Rect) {
    let at = |fx: f32, fy: f32| Point::new(area.x + area.w * fx, area.y + area.h * fy);
    let bolt = [at(0.65, 0.0), at(0.0, 0.58), at(0.45, 0.58), at(0.3, 1.0), at(1.0, 0.4), at(0.55, 0.4)];
    canvas.fill_polygon(&bolt, Gray::BLACK);
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: DeviceStatus = DeviceStatus { hour: 10, minute: 34, battery: Some(Battery { percent: 82, charging: false }), wifi: true };

    #[test]
    fn a_fixed_readout_is_stale_only_until_drawn() {
        let mut bar = StatusBar::fixed(STATUS);
        assert!(bar.is_stale());
        let mut canvas = Canvas::new(400, 100);
        let mut text = TextRenderer::new(crate::gfx::Fonts::load());
        bar.draw(&mut canvas, &mut text, Point::new(200.0, BOX_HEIGHT / 2.0));
        bar.poll();
        assert!(!bar.is_stale());
    }

    #[test]
    fn battery_bars_round_up() {
        assert_eq!([0, 1, 20, 21, 61, 81, 99, 100].map(lit_bars), [0, 1, 1, 2, 4, 5, 5, 5]);
    }
}
