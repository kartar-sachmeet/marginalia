//! The reMarkable 2 backend: pixels through `marginalia-display` (Qt's official
//! e-ink plugin), pen and touch straight from evdev.
//!
//! Runs while the stock interface is stopped; `tools/marginalia-device` handles
//! stopping and restarting it around Marginalia. The way out is the quick menu
//! (three-finger swipe down) or Exit in the library sidebar.

mod display;
mod evdev;
mod sleep;
mod touch;

use super::Platform;
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::Rect;
use crate::gfx::Canvas;
use crate::input::InputEvent;
use crate::ui::Refresh;
use anyhow::Context;
use display::Display;
use evdev::RawInput;
use touch::TouchGestures;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub struct Device {
    display: Display,
    events: Receiver<RawInput>,
    touch: TouchGestures,
    failed: bool,
    sleep: sleep::Sleep,
    pen_presence: Arc<evdev::PenPresence>,
}

impl Device {
    /// `install_dir` holds `marginalia-display` (and optionally bundled Qt plugins).
    pub fn start(install_dir: &Path) -> anyhow::Result<Self> {
        let (sender, events) = channel();
        let pen_presence = Arc::new(evdev::PenPresence::new());
        let pen = evdev::find_pen().context("no pen digitizer found under /sys/class/input")?;
        evdev::spawn_pen(&pen, sender.clone(), pen_presence.clone()).with_context(|| format!("reading {}", pen.display()))?;
        match evdev::find_touch() {
            Some(touch) => evdev::spawn_touch(&touch, sender.clone(), pen_presence.clone()).with_context(|| format!("reading {}", touch.display()))?,
            None => eprintln!("marginalia: no touchscreen found; continuing with the pen only"),
        }
        match evdev::find_power_key() {
            Some(power) => evdev::spawn_power_key(&power, sender.clone()).with_context(|| format!("reading {}", power.display()))?,
            None => eprintln!("marginalia: no power button found; the lock screen is unavailable"),
        }
        let display = Display::start(install_dir, SCREEN_WIDTH, SCREEN_HEIGHT)?;
        Ok(Self { display, events, touch: TouchGestures::default(), failed: false, sleep: sleep::Sleep::default(), pen_presence })
    }
}

impl Platform for Device {
    fn poll(&mut self) -> Vec<InputEvent> {
        let mut out = Vec::new();
        if self.sleep.woke() {
            out.push(InputEvent::Woke);
        }
        for raw in self.events.try_iter() {
            match raw {
                RawInput::Event(event) => out.push(event),
                RawInput::Contact(contact) => self.touch.contact(contact, &mut out),
            }
        }
        out
    }

    fn present(&mut self, canvas: &Canvas, region: Rect, refresh: Refresh) {
        if let Err(error) = self.display.show(canvas, region, refresh) {
            eprintln!("marginalia: display failed: {error}");
            self.failed = true;
        }
    }

    fn settle(&mut self, canvas: &Canvas) {
        if let Err(error) = self.display.settle(canvas, self.pen_presence.is_near()) {
            eprintln!("marginalia: display failed: {error}");
            self.failed = true;
        }
    }

    fn sleep(&mut self) {
        self.sleep.start();
    }

    fn is_running(&mut self) -> bool {
        !self.failed && self.display.is_alive()
    }
}
