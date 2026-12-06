//! PDF files: their title and pages, rendered to grayscale for the panel.
//!
//! Rendering uses hayro, a PDF renderer written in Rust, so the tablet build
//! needs no C library. Pages render on a background thread (`pages`), since a
//! detailed page can take a while on the tablet's CPU.

pub mod pages;

use crate::gfx::image::{luma, GrayImage};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderSettings};
/// Glyphs and parsed resources kept between renders of the same document.
/// It borrows the document, so callers keep it beside their `PdfFile`.
pub use hayro::RenderCache;
use std::path::Path;

/// Byte-order mark that starts a UTF-16 text string in a PDF.
const UTF16_BYTE_ORDER_MARK: [u8; 2] = [0xFE, 0xFF];
/// Bytes per pixel in hayro's RGBA output.
const RGBA_CHANNELS: usize = 4;

/// An open PDF. hayro's documents are not `Send`, so each thread opens its own.
pub struct PdfFile {
    pdf: Pdf,
}

impl PdfFile {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        let pdf = Pdf::new(bytes).map_err(|error| anyhow::anyhow!("not a readable PDF ({error:?})"))?;
        Ok(Self { pdf })
    }

    pub fn page_count(&self) -> usize {
        self.pdf.pages().len()
    }

    /// The title from the document's info dictionary, if it has a useful one.
    pub fn title(&self) -> Option<String> {
        let raw = self.pdf.metadata().title.as_deref()?;
        let title = decode_text_string(raw);
        let title = title.trim();
        (!title.is_empty()).then(|| title.to_owned())
    }

    /// Page `index` scaled to fit inside `max_width`×`max_height`, keeping its
    /// shape. `None` if there is no such page or it could not be drawn.
    pub fn render_to_fit<'a>(&'a self, cache: &RenderCache<'a>, index: usize, max_width: usize, max_height: usize) -> Option<GrayImage> {
        let page = self.pdf.pages().get(index)?;
        let (width, height) = page.render_dimensions();
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let scale = (max_width as f32 / width).min(max_height as f32 / height);
        let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
        // A malformed page must not take the whole app down with it.
        let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hayro::render(page, cache, &InterpreterSettings::default(), &RenderSettings::default(), &settings)
        }));
        let pixmap = match rendered {
            Ok(pixmap) => pixmap,
            Err(_) => {
                eprintln!("marginalia: the PDF renderer failed on page {}", index + 1);
                return None;
            }
        };
        let (width, height) = (usize::from(pixmap.width()), usize::from(pixmap.height()));
        // The background is opaque white, so the premultiplied colour is the colour.
        let pixels = pixmap.data_as_u8_slice().chunks_exact(RGBA_CHANNELS).map(|rgba| luma(rgba[0], rgba[1], rgba[2])).collect();
        Some(GrayImage { width, height, pixels })
    }
}

/// The document title of the PDF at `path`, for the library.
pub fn title_of(path: &Path) -> Option<String> {
    PdfFile::open(path).ok()?.title()
}

/// PDF text strings are UTF-16 when they start with a byte-order mark, and
/// otherwise PDFDocEncoding, which matches Latin-1 for everything printable.
fn decode_text_string(raw: &[u8]) -> String {
    match raw.strip_prefix(&UTF16_BYTE_ORDER_MARK) {
        Some(utf16) => {
            let units: Vec<u16> = utf16.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        None => raw.iter().map(|&byte| char::from(byte)).collect(),
    }
}

/// Small PDFs written by hand, for tests and screenshot scenes.
pub mod sample {
    /// The US Letter page size in points (PDF's unit, 1/72 inch).
    const US_LETTER: (u32, u32) = (612, 792);

    /// A US Letter PDF with `pages` pages, each with a heading, a line of text
    /// and a ruled box, titled `title`.
    pub fn document(title: &str, pages: usize) -> Vec<u8> {
        let (width, height) = US_LETTER;
        let first_page_object = 4;
        let page_ids: Vec<usize> = (0..pages).map(|i| first_page_object + i * 2).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", page_ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ")),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        for (index, &page_id) in page_ids.iter().enumerate() {
            let content = format!(
                "BT /F1 36 Tf 72 700 Td (Chapter {number}) Tj ET\n\
                 BT /F1 14 Tf 72 660 Td (Page {number} of a sample PDF for Marginalia.) Tj ET\n\
                 4 w 72 200 468 400 re S",
                number = index + 1
            );
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                page_id + 1
            ));
            objects.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
        }
        let info_id = objects.len() + 1;
        objects.push(format!("<< /Title ({title}) >>"));

        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size {} /Root 1 0 R /Info {info_id} 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n", objects.len() + 1).as_bytes(),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file(name: &str, pages: usize) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("marginalia-pdf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, sample::document("Sample Title", pages)).unwrap();
        path
    }

    #[test]
    fn reads_page_count_and_title() {
        let path = sample_file("count.pdf", 3);
        let pdf = PdfFile::open(&path).expect("open");
        assert_eq!(pdf.page_count(), 3);
        assert_eq!(pdf.title().as_deref(), Some("Sample Title"));
        assert_eq!(title_of(&path).as_deref(), Some("Sample Title"));
    }

    #[test]
    fn renders_a_page_to_fit_with_ink_on_white() {
        let path = sample_file("render.pdf", 1);
        let pdf = PdfFile::open(&path).expect("open");
        let cache = RenderCache::new();
        let image = pdf.render_to_fit(&cache, 0, 1404, 1872).expect("render");
        // Letter is wider than the panel's shape, so the width fills.
        assert_eq!(image.width, 1404);
        assert!(image.height < 1872);
        let dark = image.pixels.iter().filter(|&&p| p < 128).count();
        assert!(dark > 1000, "heading, text and box should leave ink ({dark} dark pixels)");
        assert!(image.pixels.iter().filter(|&&p| p > 250).count() > image.pixels.len() / 2, "mostly white paper");
        assert!(pdf.render_to_fit(&cache, 1, 1404, 1872).is_none(), "no second page");
    }

    #[test]
    fn rejects_files_that_are_not_pdfs() {
        let dir = std::env::temp_dir().join(format!("marginalia-pdf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("not.pdf");
        std::fs::write(&path, b"hello").unwrap();
        assert!(PdfFile::open(&path).is_err());
    }

    #[test]
    fn decodes_utf16_and_latin1_titles() {
        assert_eq!(decode_text_string(&[0xFE, 0xFF, 0x00, b'H', 0x00, b'i']), "Hi");
        assert_eq!(decode_text_string(b"Caf\xe9"), "Café");
    }
}

/// Render timings for a real PDF: `MARGINALIA_PDF=<file> cargo test --release pdf_timing -- --ignored --nocapture`.
#[cfg(test)]
mod timing {
    use super::*;

    #[test]
    #[ignore]
    fn pdf_timing() {
        let Ok(path) = std::env::var("MARGINALIA_PDF") else { return };
        let started = std::time::Instant::now();
        let pdf = PdfFile::open(Path::new(&path)).expect("open");
        println!("opened {} pages in {} ms", pdf.page_count(), started.elapsed().as_millis());
        let cache = RenderCache::new();
        for index in 0..pdf.page_count().min(8) {
            let started = std::time::Instant::now();
            let image = pdf.render_to_fit(&cache, index, 1404, 1872);
            println!("page {}: {} ms ({:?})", index + 1, started.elapsed().as_millis(), image.map(|i| (i.width, i.height)));
        }
    }
}
