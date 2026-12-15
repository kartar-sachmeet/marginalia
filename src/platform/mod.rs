//! Platform backends: where pixels go and where input comes from.
//!
//! - `emulator`: a desktop window at the rM2's resolution; mouse = pen.
//! - `device`: the tablet itself; e-ink through reMarkable's Qt `epaper` plugin,
//!   pen and touch through evdev.

pub mod device;
#[cfg(feature = "emulator")]
pub mod emulator;
#[cfg(feature = "emulator")]
pub mod window_fit;

use crate::geometry::Rect;
use crate::gfx::Canvas;
use crate::input::InputEvent;
use crate::ui::Refresh;

pub trait Platform {
    /// Input since the last call; never blocks for long.
    fn poll(&mut self) -> Vec<InputEvent>;
    /// Shows `region` of the canvas using the given e-ink refresh style.
    fn present(&mut self, canvas: &Canvas, region: Rect, refresh: Refresh);
    /// Called every loop turn; lets e-ink backends tidy up quick updates.
    fn settle(&mut self, _canvas: &Canvas) {}
    /// Puts the device to sleep with the lock screen showing. Returns at once;
    /// on waking, `poll` reports [`InputEvent::Woke`]. The emulator stays awake.
    fn sleep(&mut self) {}
    /// False once the window closes or the display goes away.
    fn is_running(&mut self) -> bool;
}
