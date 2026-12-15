//! Talks to `marginalia-display`, the small Qt Quick program that owns the e-ink
//! panel through reMarkable's official `epaper` platform plugin.
//!
//! Pixels travel through a shared grayscale frame file in tmpfs; only the changed
//! rows are written. Then one text command per update tells the display which
//! rectangle to repaint:
//!
//! ```text
//! U <x> <y> <width> <height> <ink|ui|page>
//! Q
//! ```
//!
//! Only pixels that actually differ from what is already on the panel are sent:
//! a redraw that changes one button refreshes one button, not the whole screen.
//! Changes far apart (the clock at the top, a button at the bottom) go as
//! separate updates, so the unchanged screen between them is left alone.
//!
//! Pen speed: the e-ink plugin only uses its fast monochrome waveform when the
//! changed area is pure black and white. So ink is first shown dithered to black
//! and white while the pen moves, and repainted in true gray once the pen pauses
//! (the same trick the stock app uses).

use crate::geometry::Rect;
use crate::gfx::Canvas;
use crate::ui::Refresh;
use anyhow::Context;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

const DISPLAY_PROGRAM: &str = "marginalia-display";
const FRAME_FILE_NAME: &str = "marginalia-frame";
const SHARED_MEMORY_DIRS: [&str; 2] = ["/dev/shm", "/tmp"];
/// Plugins shipped next to the binary (e.g. `scenegraph/libqsgepaper.so`) win
/// over the system's, for firmware that lacks them.
const BUNDLED_PLUGIN_DIR: &str = "plugins";
const RGBA_BYTES: usize = 4;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// Ink updates are sent to the panel at most this often (overridable with
/// MARGINALIA_INK_BATCH_MS). Each panel update that overlaps one still running
/// must wait for it, so many tiny updates queue up and the ink falls behind.
/// Zero by default: the display puts the panel in its Pen screen mode for ink,
/// which is built for rapid overlapping updates.
const DEFAULT_INK_BATCH: Duration = Duration::from_millis(0);
const INK_BATCH_ENV: &str = "MARGINALIA_INK_BATCH_MS";
/// How long after the pen leaves the screen quick ink is repainted in true gray.
const INK_SETTLE_DELAY: Duration = Duration::from_millis(400);
/// With the pen still hovering the writer is between words, and a gray repaint
/// now would hold up the next stroke; wait this long before repainting anyway.
const INK_SETTLE_WHILE_HOVERING: Duration = Duration::from_millis(2500);
/// 4×4 ordered-dither thresholds (Bayer matrix scaled to 0..=255).
const DITHER_THRESHOLDS: [[u8; 4]; 4] = [[8, 136, 40, 168], [200, 72, 232, 104], [56, 184, 24, 152], [248, 120, 216, 88]];
const BLACK: u8 = 0;
const WHITE: u8 = 255;
const SHUTDOWN_POLL: Duration = Duration::from_millis(50);
/// Changed rows further apart than this are refreshed as separate updates.
const BAND_GAP_ROWS: usize = 32;

pub struct Display {
    frame: File,
    frame_path: PathBuf,
    child: Child,
    commands: ChildStdin,
    width: usize,
    height: usize,
    row: Vec<u8>,
    /// What the shared frame (and so the panel) currently holds.
    shown: Vec<u8>,
    /// Area shown as quick black-and-white ink, still to be repainted in gray.
    unsettled_ink: Option<Rect>,
    last_ink: Instant,
    /// Quick ink already in the frame but not yet announced to the panel.
    unsent_ink: Option<Rect>,
    last_ink_sent: Instant,
    ink_batch: Duration,
}

fn ink_batch_from_env() -> Duration {
    std::env::var(INK_BATCH_ENV).ok().and_then(|ms| ms.parse().ok()).map_or(DEFAULT_INK_BATCH, Duration::from_millis)
}

/// (left, top, right, bottom) in whole pixels; right and bottom exclusive.
type PixelBounds = (usize, usize, usize, usize);

fn union(pending: Option<Rect>, region: Rect) -> Rect {
    pending.map_or(region, |pending| pending.union(&region))
}

fn to_rect((left, top, right, bottom): PixelBounds) -> Rect {
    Rect::new(left as f32, top as f32, (right - left) as f32, (bottom - top) as f32)
}

/// Grows the last band by a changed row next to it, or starts a new band when
/// the row is further than BAND_GAP_ROWS below. Rows arrive top to bottom.
fn add_to_bands(bands: &mut Vec<PixelBounds>, row: PixelBounds) {
    match bands.last_mut() {
        Some(band) if row.1 - band.3 < BAND_GAP_ROWS => *band = (band.0.min(row.0), band.1, band.2.max(row.2), row.3),
        _ => bands.push(row),
    }
}

/// Black or white for a gray pixel at (x, y), so that areas average to the gray.
fn dither(gray: u8, x: usize, y: usize) -> u8 {
    if gray < DITHER_THRESHOLDS[y % 4][x % 4] { BLACK } else { WHITE }
}

fn frame_path() -> PathBuf {
    let dir = SHARED_MEMORY_DIRS.iter().map(Path::new).find(|dir| dir.is_dir()).unwrap_or(Path::new("/tmp"));
    dir.join(FRAME_FILE_NAME)
}

impl Display {
    /// Creates the shared frame and starts the display program from `install_dir`.
    pub fn start(install_dir: &Path, width: u32, height: u32) -> anyhow::Result<Self> {
        let (width, height) = (width as usize, height as usize);
        let frame_path = frame_path();
        let frame = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&frame_path).with_context(|| format!("creating {}", frame_path.display()))?;
        frame.set_len((width * height) as u64)?;

        let program = install_dir.join(DISPLAY_PROGRAM);
        let mut command = Command::new(&program);
        command
            .args(["-platform", "epaper"])
            .arg(&frame_path)
            .args([width.to_string(), height.to_string()])
            .env("QT_QUICK_BACKEND", "epaper")
            .stdin(Stdio::piped());
        let bundled_plugins = install_dir.join(BUNDLED_PLUGIN_DIR);
        if bundled_plugins.is_dir() {
            command.env("QT_PLUGIN_PATH", &bundled_plugins);
        }
        let mut child = command.spawn().with_context(|| format!("starting {}", program.display()))?;
        let commands = child.stdin.take().context("display program has no stdin")?;
        Ok(Self {
            frame,
            frame_path,
            child,
            commands,
            width,
            height,
            row: Vec::with_capacity(width),
            // The frame file starts zeroed: all black until the first draw.
            shown: vec![BLACK; width * height],
            unsettled_ink: None,
            last_ink: Instant::now(),
            unsent_ink: None,
            last_ink_sent: Instant::now(),
            ink_batch: ink_batch_from_env(),
        })
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Copies `region` of the canvas into the shared frame and asks for a repaint.
    pub fn show(&mut self, canvas: &Canvas, region: Rect, refresh: Refresh) -> std::io::Result<()> {
        let Some((left, top, right, bottom)) = self.pixel_bounds(region) else { return Ok(()) };
        let quick = refresh == Refresh::Ink;
        if quick {
            self.unsettled_ink = Some(union(self.unsettled_ink, region));
            self.last_ink = Instant::now();
        }
        let mut bands: Vec<PixelBounds> = Vec::new();
        for y in top..bottom {
            self.fill_row(canvas, y, left, right, quick);
            let row_start = y * self.width + left;
            let shown = &mut self.shown[row_start..row_start + self.row.len()];
            let Some(first) = self.row.iter().zip(shown.iter()).position(|(new, old)| new != old) else { continue };
            let last = self.row.iter().zip(shown.iter()).rposition(|(new, old)| new != old).expect("a difference exists");
            shown[first..=last].copy_from_slice(&self.row[first..=last]);
            self.frame.write_all_at(&self.row[first..=last], (row_start + first) as u64)?;
            add_to_bands(&mut bands, (left + first, y, left + last + 1, y + 1));
        }
        if quick {
            for band in bands {
                self.unsent_ink = Some(union(self.unsent_ink, to_rect(band)));
            }
            return self.flush_ink(false);
        }
        let mode = if refresh == Refresh::Page { "page" } else { "ui" };
        for (left, top, right, bottom) in bands {
            self.send_update(left, top, right, bottom, mode)?;
        }
        Ok(())
    }

    /// Announces batched ink to the panel once the batch interval has passed.
    fn flush_ink(&mut self, force: bool) -> std::io::Result<()> {
        if !force && self.last_ink_sent.elapsed() < self.ink_batch {
            return Ok(());
        }
        let Some(region) = self.unsent_ink.take() else { return Ok(()) };
        self.last_ink_sent = Instant::now();
        match self.pixel_bounds(region) {
            Some((left, top, right, bottom)) => self.send_update(left, top, right, bottom, "ink"),
            None => Ok(()),
        }
    }

    fn send_update(&mut self, left: usize, top: usize, right: usize, bottom: usize, mode: &str) -> std::io::Result<()> {
        writeln!(self.commands, "U {left} {top} {} {} {mode}", right - left, bottom - top)?;
        self.commands.flush()
    }

    /// Builds row `y` (columns `left..right`) as it should appear on the panel.
    fn fill_row(&mut self, canvas: &Canvas, y: usize, left: usize, right: usize, quick: bool) {
        let rgba = canvas.pixmap().data();
        let start = (y * self.width + left) * RGBA_BYTES;
        let end = (y * self.width + right) * RGBA_BYTES;
        // The canvas is opaque gray, so the red channel is the gray level.
        let grays = rgba[start..end].iter().step_by(RGBA_BYTES);
        self.row.clear();
        if quick {
            self.row.extend(grays.enumerate().map(|(offset, &gray)| dither(gray, left + offset, y)));
        } else {
            self.row.extend(grays);
        }
    }

    /// Once the writer has stopped, repaints quick ink in true gray. `pen_near`:
    /// the pen is still in hover range, so more strokes are probably coming.
    pub fn settle(&mut self, canvas: &Canvas, pen_near: bool) -> std::io::Result<()> {
        self.flush_ink(false)?;
        let wait = if pen_near { INK_SETTLE_WHILE_HOVERING } else { INK_SETTLE_DELAY };
        if self.last_ink.elapsed() < wait {
            return Ok(());
        }
        self.flush_ink(true)?;
        match self.unsettled_ink.take() {
            Some(region) => self.show(canvas, region, Refresh::Ui),
            None => Ok(()),
        }
    }

    /// Integer pixel bounds covering `region`, clipped to the screen.
    fn pixel_bounds(&self, region: Rect) -> Option<PixelBounds> {
        let clamp = |value: f32, limit: usize| (value.max(0.0) as usize).min(limit);
        let left = clamp(region.x.floor(), self.width);
        let top = clamp(region.y.floor(), self.height);
        let right = clamp(region.right().ceil(), self.width);
        let bottom = clamp(region.bottom().ceil(), self.height);
        (left < right && top < bottom).then_some((left, top, right, bottom))
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = writeln!(self.commands, "Q").and_then(|_| self.commands.flush());
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        while self.is_alive() && Instant::now() < deadline {
            std::thread::sleep(SHUTDOWN_POLL);
        }
        if self.is_alive() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.frame_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_far_apart_become_separate_bands() {
        let mut bands = Vec::new();
        for y in 0..40 {
            add_to_bands(&mut bands, (600, y, 800, y + 1));
        }
        add_to_bands(&mut bands, (1000, 40 + BAND_GAP_ROWS - 1, 1100, 40 + BAND_GAP_ROWS));
        add_to_bands(&mut bands, (100, 1800, 200, 1801));
        assert_eq!(bands, vec![(600, 0, 1100, 40 + BAND_GAP_ROWS), (100, 1800, 200, 1801)]);
    }

    #[test]
    fn dither_keeps_black_and_white_and_averages_grays() {
        let tile = |gray: u8| (0..16).filter(|i| dither(gray, i % 4, i / 4) == BLACK).count();
        assert_eq!(tile(0), 16, "black stays black");
        assert_eq!(tile(255), 0, "white stays white");
        assert_eq!(tile(128), 8, "mid gray is half black");
    }
}
