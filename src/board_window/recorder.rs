//! Records the board and the microphone as an MP4 with ffmpeg: the video is
//! the board alone (no palette, no desktop), the sound is the default input.
//!
//! Frames and sound are both stamped with the wall clock, so they stay in
//! step even when a frame is dropped.

use anyhow::Context;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const FRAMES_PER_SECOND: u32 = 30;
/// Frames waiting for ffmpeg; beyond this, frames are dropped rather than
/// slowing the board down.
const FRAME_BACKLOG: usize = 4;
const VIDEOS_SUBDIR: &str = "Videos/Marginalia";

pub struct Recorder {
    ffmpeg: Child,
    frames: Option<SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    started: Instant,
    last_frame: Option<Instant>,
    path: PathBuf,
}

impl Recorder {
    pub fn start(width: u32, height: u32) -> anyhow::Result<Self> {
        let path = new_video_path()?;
        let size = format!("{width}x{height}");
        let mut ffmpeg = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-thread_queue_size", "512", "-use_wallclock_as_timestamps", "1"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s", &size, "-i", "-"])
            .args(["-thread_queue_size", "512", "-f", "pulse", "-i", "default"])
            .args(["-fps_mode", "cfr", "-r", &FRAMES_PER_SECOND.to_string()])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"])
            .args(["-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .context("starting ffmpeg (is it installed?)")?;
        let mut input = ffmpeg.stdin.take().context("ffmpeg has no input")?;
        let (frames, waiting) = mpsc::sync_channel::<Vec<u8>>(FRAME_BACKLOG);
        let writer = std::thread::spawn(move || {
            for frame in waiting {
                if input.write_all(&frame).is_err() {
                    break;
                }
            }
        });
        Ok(Self { ffmpeg, frames: Some(frames), writer: Some(writer), started: Instant::now(), last_frame: None, path })
    }

    /// Offers the current board; kept at the video's frame rate.
    pub fn offer(&mut self, rgba: &[u8]) {
        let interval = Duration::from_secs(1) / FRAMES_PER_SECOND;
        if self.last_frame.is_some_and(|last| last.elapsed() < interval) {
            return;
        }
        self.last_frame = Some(Instant::now());
        if let Some(frames) = &self.frames {
            let _ = frames.try_send(rgba.to_vec());
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Finishes the file and returns where it is.
    pub fn stop(mut self) -> PathBuf {
        // No more frames: the writer closes ffmpeg's input.
        drop(self.frames.take());
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        // The microphone never ends by itself; ffmpeg finishes the file on Ctrl+C.
        // SAFETY: kill() on our own child's pid has no memory effects.
        unsafe {
            libc::kill(self.ffmpeg.id() as libc::pid_t, libc::SIGINT);
        }
        let _ = self.ffmpeg.wait();
        self.path.clone()
    }
}

/// ~/Videos/Marginalia/board-<date and time>.mp4
fn new_video_path() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let folder = PathBuf::from(home).join(VIDEOS_SUBDIR);
    std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    let stamp = Command::new("date").arg("+%Y-%m-%d_%H-%M-%S").output().context("reading the date")?;
    let stamp = String::from_utf8_lossy(&stamp.stdout).trim().to_owned();
    Ok(folder.join(format!("board-{stamp}.mp4")))
}
