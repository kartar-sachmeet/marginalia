//! Downloads an article's pictures and prepares them for the panel: grayscale,
//! transparent parts on white, no wider than the screen. Photos stay JPEG;
//! charts, diagrams and SVG become PNG, which keeps thin lines and text crisp.

use super::xhtml::PictureSink;
use crate::config::SCREEN_WIDTH;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::time::Duration;

/// Anything smaller is an icon, avatar or tracking pixel.
const MIN_PICTURE_EDGE: u32 = 48;
const MAX_PICTURE_BYTES: u64 = 25 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;
/// SVG charts are drawn for ~100 DPI screens; render them at up to twice that.
const MAX_SVG_SCALE: f32 = 2.0;
const IMAGES_FOLDER: &str = "images";
/// "Too many requests" and "service unavailable" are worth another try.
const RETRY_STATUSES: [u16; 2] = [429, 503];
const MAX_ATTEMPTS: u32 = 4;
const FIRST_RETRY_WAIT: Duration = Duration::from_secs(1);
const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);

pub struct Picture {
    /// Path inside the EPUB's content folder, e.g. `images/3.png`.
    pub file: String,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

pub struct Pictures {
    agent: ureq::Agent,
    svg_options: resvg::usvg::Options<'static>,
    pub stored: Vec<Picture>,
    file_of_url: HashMap<String, Option<String>>,
}

impl Pictures {
    pub fn new(agent: ureq::Agent) -> Self {
        let mut svg_options = resvg::usvg::Options::default();
        // Chart labels are SVG text; without fonts they would vanish.
        svg_options.fontdb_mut().load_system_fonts();
        Self { agent, svg_options, stored: Vec::new(), file_of_url: HashMap::new() }
    }

    /// Image servers (Wikimedia's, for one) answer quick successive requests
    /// with "too many requests"; wait as asked, or a little longer each time.
    fn download(&self, url: &str) -> Option<Vec<u8>> {
        let mut wait = FIRST_RETRY_WAIT;
        let mut attempt = 1;
        let response = loop {
            match self.agent.get(url).call() {
                Ok(response) => break response,
                Err(ureq::Error::Status(status, response)) if RETRY_STATUSES.contains(&status) && attempt < MAX_ATTEMPTS => {
                    let asked = response.header("retry-after").and_then(|s| s.trim().parse().ok()).map(Duration::from_secs);
                    std::thread::sleep(asked.unwrap_or(wait).min(MAX_RETRY_WAIT));
                    wait *= 2;
                    attempt += 1;
                }
                Err(error) => {
                    eprintln!("  skipped picture {url}: {error}");
                    return None;
                }
            }
        };
        let mut bytes = Vec::new();
        response.into_reader().take(MAX_PICTURE_BYTES).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    fn store(&mut self, gray: image::GrayImage, photo: bool) -> Option<String> {
        if gray.width() < MIN_PICTURE_EDGE || gray.height() < MIN_PICTURE_EDGE {
            return None;
        }
        let gray = shrink_to_screen(gray);
        let mut bytes = Vec::new();
        let (extension, media_type) = if photo {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY).encode_image(&gray).ok()?;
            ("jpg", "image/jpeg")
        } else {
            gray.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).ok()?;
            ("png", "image/png")
        };
        let file = format!("{IMAGES_FOLDER}/{}.{extension}", self.stored.len() + 1);
        self.stored.push(Picture { file: file.clone(), media_type, bytes });
        Some(file)
    }

    fn render_svg(&self, data: &[u8]) -> Option<image::GrayImage> {
        let tree = resvg::usvg::Tree::from_data(data, &self.svg_options).ok()?;
        let size = tree.size();
        let scale = (SCREEN_WIDTH as f32 / size.width()).min(MAX_SVG_SCALE);
        let (width, height) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
        pixmap.fill(resvg::tiny_skia::Color::WHITE);
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        // Opaque after filling with white, so the premultiplied colour is the colour.
        let pixels = pixmap.data().as_chunks::<4>().0.iter().map(|p| crate::gfx::image::luma(p[0], p[1], p[2])).collect();
        image::GrayImage::from_raw(width, height, pixels)
    }
}

impl PictureSink for Pictures {
    fn add_url(&mut self, url: &str) -> Option<String> {
        if let Some(known) = self.file_of_url.get(url) {
            return known.clone();
        }
        let file = self.download(url).and_then(|bytes| {
            if looks_like_svg(&bytes) {
                let gray = self.render_svg(&bytes)?;
                self.store(gray, false)
            } else {
                let format = image::guess_format(&bytes).ok()?;
                let decoded = image::load_from_memory_with_format(&bytes, format).ok()?;
                self.store(on_white(&decoded), matches!(format, ImageFormat::Jpeg | ImageFormat::WebP))
            }
        });
        self.file_of_url.insert(url.to_owned(), file.clone());
        file
    }

    fn add_svg(&mut self, markup: &str) -> Option<String> {
        let gray = self.render_svg(markup.as_bytes())?;
        self.store(gray, false)
    }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    const SNIFF_BYTES: usize = 512;
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(SNIFF_BYTES)]).to_ascii_lowercase();
    head.contains("<svg")
}

/// Grayscale with any transparency composited onto the white page.
fn on_white(image: &DynamicImage) -> image::GrayImage {
    let rgba = image.to_rgba8();
    let pixels = rgba
        .pixels()
        .map(|p| {
            let gray = u32::from(crate::gfx::image::luma(p[0], p[1], p[2]));
            let alpha = u32::from(p[3]);
            ((gray * alpha + u32::from(u8::MAX) * (u32::from(u8::MAX) - alpha)) / u32::from(u8::MAX)) as u8
        })
        .collect();
    image::GrayImage::from_raw(rgba.width(), rgba.height(), pixels).expect("same dimensions as the source")
}

fn shrink_to_screen(gray: image::GrayImage) -> image::GrayImage {
    if gray.width() <= SCREEN_WIDTH {
        return gray;
    }
    let height = (u64::from(gray.height()) * u64::from(SCREEN_WIDTH) / u64::from(gray.width())).max(1) as u32;
    image::imageops::resize(&gray, SCREEN_WIDTH, height, FilterType::Lanczos3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_svg_charts_render_to_a_png_on_white() {
        let mut pictures = Pictures::new(ureq::agent());
        let chart = r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="150"><rect x="10" y="10" width="100" height="100" fill="black"/></svg>"#;
        let file = pictures.add_svg(chart).expect("rendered");
        assert_eq!(file, "images/1.png");
        let stored = crate::gfx::image::decode(&pictures.stored[0].bytes).expect("a PNG the reader can decode");
        assert_eq!((stored.width, stored.height), (600, 300), "drawn at twice its size");
        assert_eq!(stored.pixels[0], u8::MAX, "background is white");
        assert_eq!(stored.pixels[100 * stored.width + 100], 0, "the bar is black");
    }

    #[test]
    fn tiny_icons_are_left_out() {
        let mut pictures = Pictures::new(ureq::agent());
        let icon = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><circle cx="8" cy="8" r="8"/></svg>"#;
        assert!(pictures.add_svg(icon).is_none());
    }
}
