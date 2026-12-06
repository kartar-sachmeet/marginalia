//! Pictures from the computer's clipboard (Wayland, via `wl-paste`), sized for
//! the board and turned into PNG for the trip to the tablet.

use anyhow::{bail, Context};
use std::process::Command;

/// Preferred first: lossless, then the common photo formats.
const PICTURE_TYPES: [&str; 5] = ["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp"];

/// The clipboard's picture, scaled down to fit `max_width` x `max_height`
/// board units, as PNG bytes with its size.
pub fn paste_picture(max_width: u32, max_height: u32) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    let offered = run_wl_paste(&["--list-types"]).context("reading the clipboard (is wl-clipboard installed?)")?;
    let offered = String::from_utf8_lossy(&offered);
    let Some(kind) = PICTURE_TYPES.iter().find(|kind| offered.lines().any(|line| line.trim() == **kind)) else {
        bail!("the clipboard has no picture");
    };
    let bytes = run_wl_paste(&["--no-newline", "--type", kind])?;
    let picture = image::load_from_memory(&bytes).context("reading the pasted picture")?;
    let fitted = if picture.width() > max_width || picture.height() > max_height {
        picture.resize(max_width, max_height, image::imageops::FilterType::Lanczos3)
    } else {
        picture
    };
    let mut png = Vec::new();
    fitted.to_rgba8().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).context("encoding the picture")?;
    Ok((png, fitted.width(), fitted.height()))
}

fn run_wl_paste(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = Command::new("wl-paste").args(args).output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}
