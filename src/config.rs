//! Device constants and filesystem locations.

use std::path::PathBuf;

/// reMarkable 2 panel resolution in portrait orientation.
pub const SCREEN_WIDTH: u32 = 1404;
pub const SCREEN_HEIGHT: u32 = 1872;
/// Pixel density of the rM2 panel; used to tell Claude the physical size of the canvas.
pub const SCREEN_DPI: u32 = 226;
const MILLIMETRES_PER_INCH: f32 = 25.4;

pub fn screen_width_mm() -> f32 {
    SCREEN_WIDTH as f32 / SCREEN_DPI as f32 * MILLIMETRES_PER_INCH
}

pub fn screen_height_mm() -> f32 {
    SCREEN_HEIGHT as f32 / SCREEN_DPI as f32 * MILLIMETRES_PER_INCH
}

const DATA_DIR_ENV: &str = "MARGINALIA_HOME";

/// Where the library, notebooks and imported books live.
/// Override with `MARGINALIA_HOME`; defaults to `~/.local/share/marginalia`
/// (on the tablet that resolves to `/home/root/.local/share/marginalia`).
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(DATA_DIR_ENV) {
        return PathBuf::from(dir);
    }
    home_dir().join(".local/share/marginalia")
}

/// Card-sized book covers, rebuilt from the books whenever missing.
pub fn covers_dir() -> PathBuf {
    data_dir().join("covers")
}

/// Coding agents' replies, copied in by the agent hub on the computer.
pub fn agents_dir() -> PathBuf {
    data_dir().join("agents")
}

fn config_file() -> PathBuf {
    home_dir().join(".config/marginalia/config.json")
}

/// Where the stock reMarkable app keeps documents; Marginalia reads its EPUBs.
pub fn stock_library_dir() -> PathBuf {
    home_dir().join(".local/share/remarkable/xochitl")
}

fn home_dir() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/home/root"))
}

const LOCK_SCREEN_DIR: &str = "lockscreen";

/// The lock screen's artworks: beside the binary on the tablet (copied there by
/// `tools/marginalia-device deploy`), otherwise the repository's `assets/lockscreen`.
pub fn lock_screen_art_dir() -> PathBuf {
    let beside_binary = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(LOCK_SCREEN_DIR)));
    beside_binary
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets").join(LOCK_SCREEN_DIR))
}

/// The parsed `~/.config/marginalia/config.json`, if present. AI keys and the
/// provider choice live here (see `ai::provider`).
pub fn config_json() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(config_file()).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("marginalia: ignoring {}: {error}", config_file().display());
            None
        }
    }
}

/// Present while the AI panel's "Auto send" is switched on.
pub fn ai_auto_send_file() -> PathBuf {
    data_dir().join("ai-auto-send")
}

/// Present once the welcome tour was finished or skipped.
pub fn welcome_tour_seen_file() -> PathBuf {
    data_dir().join("welcome-tour-seen")
}

/// Remembers which AI service the quick menu last switched to.
pub fn ai_provider_choice_file() -> PathBuf {
    data_dir().join("ai-provider")
}
