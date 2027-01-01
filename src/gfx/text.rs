//! Fonts, measurement and glyph rasterisation.
//!
//! `Fonts` is immutable and shared across threads (the pagination worker measures
//! text with it). `TextRenderer` owns a glyph cache and is used only on the UI thread.

use super::canvas::{Canvas, Gray};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Face {
    SansRegular,
    SansBold,
    SerifRegular,
    SerifBold,
    SerifItalic,
    Classic,
    SansItalic,
    SansBoldItalic,
    SerifBoldItalic,
    ClassicBold,
    ClassicItalic,
    ClassicBoldItalic,
}

const FACE_COUNT: usize = 12;

impl Face {
    fn index(self) -> usize {
        self as usize
    }
}

static SANS_REGULAR: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf");
static SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Bold.ttf");
static SERIF_REGULAR: &[u8] = include_bytes!("../../assets/fonts/NotoSerif-Regular.ttf");
static SERIF_BOLD: &[u8] = include_bytes!("../../assets/fonts/NotoSerif-Bold.ttf");
static SERIF_ITALIC: &[u8] = include_bytes!("../../assets/fonts/NotoSerif-Italic.ttf");
static CLASSIC: &[u8] = include_bytes!("../../assets/fonts/LiberationSerif-Regular.ttf");
static SANS_ITALIC: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Italic.ttf");
static SANS_BOLD_ITALIC: &[u8] = include_bytes!("../../assets/fonts/NotoSans-BoldItalic.ttf");
static SERIF_BOLD_ITALIC: &[u8] = include_bytes!("../../assets/fonts/NotoSerif-BoldItalic.ttf");
static CLASSIC_BOLD: &[u8] = include_bytes!("../../assets/fonts/LiberationSerif-Bold.ttf");
static CLASSIC_ITALIC: &[u8] = include_bytes!("../../assets/fonts/LiberationSerif-Italic.ttf");
static CLASSIC_BOLD_ITALIC: &[u8] = include_bytes!("../../assets/fonts/LiberationSerif-BoldItalic.ttf");

/// In the order of `Face`.
static FACE_FILES: [&[u8]; FACE_COUNT] = [
    SANS_REGULAR,
    SANS_BOLD,
    SERIF_REGULAR,
    SERIF_BOLD,
    SERIF_ITALIC,
    CLASSIC,
    SANS_ITALIC,
    SANS_BOLD_ITALIC,
    SERIF_BOLD_ITALIC,
    CLASSIC_BOLD,
    CLASSIC_ITALIC,
    CLASSIC_BOLD_ITALIC,
];

/// Each face is read when first used: parsing one takes a noticeable moment on
/// the tablet, and most screens need only a few.
pub struct Fonts {
    faces: [OnceLock<fontdue::Font>; FACE_COUNT],
}

impl Fonts {
    pub fn load() -> Arc<Fonts> {
        Arc::new(Fonts { faces: std::array::from_fn(|_| OnceLock::new()) })
    }

    pub fn font(&self, face: Face) -> &fontdue::Font {
        self.faces[face.index()].get_or_init(|| {
            fontdue::Font::from_bytes(FACE_FILES[face.index()], fontdue::FontSettings::default()).expect("bundled font must parse")
        })
    }

    /// The requested face if it has a glyph for `ch`, otherwise the first bundled
    /// face that does. AI replies can contain any character, so text must never
    /// silently turn into empty boxes.
    pub fn face_for(&self, face: Face, ch: char) -> Face {
        const FALLBACK_ORDER: [Face; 3] = [Face::SansRegular, Face::SerifRegular, Face::Classic];
        let has_glyph = |f: Face| self.font(f).lookup_glyph_index(ch) != 0;
        if ch.is_whitespace() || has_glyph(face) {
            return face;
        }
        FALLBACK_ORDER.into_iter().find(|f| has_glyph(*f)).unwrap_or(face)
    }

    pub fn advance(&self, face: Face, ch: char, px: f32) -> f32 {
        self.font(self.face_for(face, ch)).metrics(ch, px).advance_width
    }

    /// (ascent, line height) for a face at a size.
    pub fn vertical_metrics(&self, face: Face, px: f32) -> (f32, f32) {
        const FALLBACK_LINE_FACTOR: f32 = 1.3;
        match self.font(face).horizontal_line_metrics(px) {
            Some(m) => (m.ascent, m.new_line_size),
            None => (px, px * FALLBACK_LINE_FACTOR),
        }
    }
}

/// Measures text widths with a per-instance advance cache. Cheap to create;
/// each thread keeps its own.
pub struct TextMeasurer {
    fonts: Arc<Fonts>,
    advances: HashMap<(Face, char, u32), f32>,
}

impl TextMeasurer {
    pub fn new(fonts: Arc<Fonts>) -> Self {
        Self { fonts, advances: HashMap::new() }
    }

    pub fn fonts(&self) -> &Arc<Fonts> {
        &self.fonts
    }

    pub fn width(&mut self, face: Face, px: f32, text: &str) -> f32 {
        let key_px = px.to_bits();
        let fonts = &self.fonts;
        text.chars()
            .map(|ch| *self.advances.entry((face, ch, key_px)).or_insert_with(|| fonts.advance(face, ch, px)))
            .sum()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: Face,
    ch: char,
    px_tenths: u32,
}

struct Glyph {
    metrics: fontdue::Metrics,
    coverage: Vec<u8>,
}

pub struct TextRenderer {
    measurer: TextMeasurer,
    glyphs: HashMap<GlyphKey, Glyph>,
}

/// Horizontal alignment for single-line labels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl TextRenderer {
    pub fn new(fonts: Arc<Fonts>) -> Self {
        Self { measurer: TextMeasurer::new(fonts), glyphs: HashMap::new() }
    }

    pub fn fonts(&self) -> &Arc<Fonts> {
        self.measurer.fonts()
    }

    pub fn width(&mut self, face: Face, px: f32, text: &str) -> f32 {
        self.measurer.width(face, px, text)
    }

    pub fn line_height(&self, face: Face, px: f32) -> f32 {
        self.fonts().vertical_metrics(face, px).1
    }

    /// Draws text with its baseline at `baseline_y`; returns the advance width.
    pub fn draw(&mut self, canvas: &mut Canvas, face: Face, px: f32, x: f32, baseline_y: f32, text: &str, color: Gray) -> f32 {
        const TENTHS: f32 = 10.0;
        let mut pen_x = x;
        let fonts = self.measurer.fonts().clone();
        for ch in text.chars() {
            let key = GlyphKey { face, ch, px_tenths: (px * TENTHS) as u32 };
            let glyph = self.glyphs.entry(key).or_insert_with(|| {
                let (metrics, coverage) = fonts.font(fonts.face_for(face, ch)).rasterize(ch, px);
                Glyph { metrics, coverage }
            });
            let m = glyph.metrics;
            if m.width > 0 && m.height > 0 {
                let left = (pen_x + m.xmin as f32).round() as i32;
                let top = (baseline_y - (m.height as i32 + m.ymin) as f32).round() as i32;
                canvas.blend_mask(left, top, m.width, m.height, &glyph.coverage, color);
            }
            pen_x += m.advance_width;
        }
        pen_x - x
    }

    /// Draws a single line vertically centred in `rect`, truncated with an ellipsis if needed.
    pub fn draw_label(&mut self, canvas: &mut Canvas, face: Face, px: f32, rect: crate::geometry::Rect, text: &str, color: Gray, align: Align) {
        let fitted = self.fit(face, px, text, rect.w);
        let width = self.width(face, px, &fitted);
        let (ascent, line_height) = self.fonts().vertical_metrics(face, px);
        let baseline = rect.y + (rect.h - line_height) / 2.0 + ascent;
        let x = match align {
            Align::Left => rect.x,
            Align::Center => rect.x + (rect.w - width) / 2.0,
            Align::Right => rect.right() - width,
        };
        self.draw(canvas, face, px, x, baseline, &fitted, color);
    }

    fn fit(&mut self, face: Face, px: f32, text: &str, max_width: f32) -> String {
        const ELLIPSIS: char = '…';
        if self.width(face, px, text) <= max_width {
            return text.to_owned();
        }
        let mut fitted: String = String::new();
        for ch in text.chars() {
            let candidate = format!("{fitted}{ch}{ELLIPSIS}");
            if self.width(face, px, &candidate) > max_width {
                break;
            }
            fitted.push(ch);
        }
        fitted.push(ELLIPSIS);
        fitted
    }

    /// Greedy word wrap. Returns the lines; `draw_paragraph` renders them.
    pub fn wrap(&mut self, face: Face, px: f32, text: &str, max_width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
                if !line.is_empty() && self.width(face, px, &candidate) > max_width {
                    lines.push(std::mem::take(&mut line));
                    line = word.to_owned();
                } else {
                    line = candidate;
                }
            }
            lines.push(line);
        }
        lines
    }

    /// Draws wrapped text starting at `top`; returns the y just below the last line.
    pub fn draw_paragraph(&mut self, canvas: &mut Canvas, face: Face, px: f32, rect: crate::geometry::Rect, text: &str, color: Gray) -> f32 {
        let (ascent, line_height) = self.fonts().vertical_metrics(face, px);
        let mut y = rect.y;
        for line in self.wrap(face, px, text, rect.w) {
            if y + line_height > rect.bottom() {
                break;
            }
            self.draw(canvas, face, px, rect.x, y + ascent, &line, color);
            y += line_height;
        }
        y
    }
}
