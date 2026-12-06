//! Turns book text into positioned words, one page at a time.
//!
//! Layout is a pure function of (text, start position, settings), so the UI thread
//! and the background worker always agree on where pages begin.

use super::book::{Block, BlockKind, Book, Position, RunStyle};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::gfx::text::TextMeasurer;
use crate::gfx::Face;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FontFamily {
    Serif,
    Sans,
    Classic,
}

impl FontFamily {
    pub const ALL: [FontFamily; 3] = [FontFamily::Serif, FontFamily::Sans, FontFamily::Classic];

    pub fn label(self) -> &'static str {
        match self {
            FontFamily::Serif => "Serif",
            FontFamily::Sans => "Sans",
            FontFamily::Classic => "Classic",
        }
    }

    fn face(self, style: RunStyle) -> Face {
        match (self, style) {
            (FontFamily::Sans, RunStyle::Bold) => Face::SansBold,
            (FontFamily::Sans, _) => Face::SansRegular,
            (_, RunStyle::Bold) => Face::SerifBold,
            (_, RunStyle::Italic) => Face::SerifItalic,
            (FontFamily::Serif, RunStyle::Regular) => Face::SerifRegular,
            (FontFamily::Classic, RunStyle::Regular) => Face::Classic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayoutSettings {
    pub family: FontFamily,
    pub font_px: f32,
    pub line_spacing: f32,
    pub margin: f32,
    pub justify: bool,
}

pub const MIN_FONT_PX: f32 = 22.0;
pub const MAX_FONT_PX: f32 = 72.0;
pub const FONT_STEP_PX: f32 = 4.0;
pub const MIN_MARGIN: f32 = 40.0;
pub const MAX_MARGIN: f32 = 200.0;
pub const MARGIN_STEP: f32 = 40.0;

impl Default for LayoutSettings {
    fn default() -> Self {
        // ~11pt at 226 DPI, a comfortable default on the rM2 panel.
        Self { family: FontFamily::Serif, font_px: 34.0, line_spacing: 1.35, margin: 100.0, justify: true }
    }
}

/// Vertical room kept for the page number footer.
const FOOTER_HEIGHT: f32 = 60.0;
const PARAGRAPH_INDENT_EMS: f32 = 1.5;
const PARAGRAPH_GAP_LINES: f32 = 0.35;
const HEADING_GAP_LINES: f32 = 0.8;
/// Lines that would need more than this fraction of extra space are left ragged
/// instead of being stretched into rivers of whitespace.
const MAX_JUSTIFY_STRETCH: f32 = 0.25;
const SEPARATOR_TEXT: &str = "*   *   *";
/// Book images are made for screens of roughly half the panel's density, so
/// they are shown at up to twice their pixel size (never wider than the text).
const IMAGE_UPSCALE: f32 = 2.0;
const IMAGE_GAP_LINES: f32 = 0.5;

impl LayoutSettings {
    fn heading_scale(level: u8) -> f32 {
        match level {
            1 => 1.6,
            2 => 1.4,
            3 => 1.2,
            _ => 1.1,
        }
    }

    fn content_width(&self) -> f32 {
        SCREEN_WIDTH as f32 - 2.0 * self.margin
    }

    fn content_bottom(&self) -> f32 {
        SCREEN_HEIGHT as f32 - self.margin - FOOTER_HEIGHT
    }

    fn content_height(&self) -> f32 {
        self.content_bottom() - self.margin
    }

    /// Display size of a `width`×`height` image: as wide as `IMAGE_UPSCALE`
    /// allows within the text column, and never taller than a page.
    fn image_size(&self, width: usize, height: usize) -> (f32, f32) {
        let aspect = height as f32 / width as f32;
        let shown_width = (width as f32 * IMAGE_UPSCALE).min(self.content_width());
        let shown_height = shown_width * aspect;
        if shown_height > self.content_height() {
            (self.content_height() / aspect, self.content_height())
        } else {
            (shown_width, shown_height)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedWord {
    pub x: f32,
    pub baseline: f32,
    pub text: String,
    pub face: Face,
    pub px: f32,
}

/// An image on a page: `image` indexes `Book::images`; the rest is its box in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedImage {
    pub image: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageLayout {
    pub start: Position,
    /// Start of the following page within the same chapter.
    pub end: Position,
    pub chapter_end: bool,
    pub words: Vec<PlacedWord>,
    pub images: Vec<PlacedImage>,
}

#[derive(Debug, Clone)]
struct Token {
    text: String,
    face: Face,
    start: usize,
    space_before: bool,
}

fn tokenize(block: &Block, from_offset: usize, family: FontFamily) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut index = 0;
    let mut space_pending = false;
    for run in &block.runs {
        let face = family.face(run.style);
        let mut current: Option<Token> = None;
        for ch in run.text.chars() {
            let char_index = index;
            index += 1;
            if char_index < from_offset {
                continue;
            }
            if ch == ' ' {
                if let Some(token) = current.take() {
                    tokens.push(token);
                }
                space_pending = true;
                continue;
            }
            let token = current.get_or_insert_with(|| Token {
                text: String::new(),
                face,
                start: char_index,
                space_before: space_pending && !tokens.is_empty(),
            });
            token.text.push(ch);
            space_pending = false;
        }
        if let Some(token) = current {
            tokens.push(token);
        }
    }
    tokens
}

struct LineBreaker<'a> {
    measurer: &'a mut TextMeasurer,
    px: f32,
}

impl LineBreaker<'_> {
    fn token_width(&mut self, token: &Token) -> f32 {
        self.measurer.width(token.face, self.px, &token.text)
    }

    fn space_width(&mut self, face: Face) -> f32 {
        self.measurer.width(face, self.px, " ")
    }

    /// Greedy breaking; the first line may be indented.
    fn break_lines(&mut self, tokens: Vec<Token>, width: f32, first_indent: f32) -> Vec<Vec<(Token, f32)>> {
        let mut lines = Vec::new();
        let mut line: Vec<(Token, f32)> = Vec::new();
        let mut line_width = first_indent;
        for token in tokens {
            let token_width = self.token_width(&token);
            let gap = if token.space_before && !line.is_empty() { self.space_width(token.face) } else { 0.0 };
            if !line.is_empty() && line_width + gap + token_width > width {
                lines.push(std::mem::take(&mut line));
                line_width = 0.0;
                line_width += token_width;
            } else {
                line_width += gap + token_width;
            }
            line.push((token, token_width));
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }
}

/// Lays out one page starting at `start`. If `stop` is in this chapter, the page
/// ends there even if it isn't full; that is how a chapter is split at the
/// reading position so the visible page never shifts after a reflow.
pub fn layout_page(book: &Book, start: Position, stop: Option<Position>, settings: &LayoutSettings, measurer: &mut TextMeasurer) -> PageLayout {
    let chapter = &book.chapters[start.chapter];
    let content_width = settings.content_width();
    let bottom = settings.content_bottom();
    let mut words = Vec::new();
    let mut images: Vec<PlacedImage> = Vec::new();
    let mut y = settings.margin;
    let mut block_index = start.block;
    let mut offset = start.offset;

    loop {
        let position = Position { chapter: start.chapter, block: block_index, offset };
        let Some(block) = chapter.blocks.get(block_index) else {
            return PageLayout { start, end: position, chapter_end: true, words, images };
        };
        if stop.is_some_and(|s| position >= s) {
            return PageLayout { start, end: position, chapter_end: false, words, images };
        }
        let (face_scale, is_heading) = match block.kind {
            BlockKind::Heading(level) => (LayoutSettings::heading_scale(level), true),
            _ => (1.0, false),
        };
        let px = settings.font_px * face_scale;
        let base_face = settings.family.face(if is_heading { RunStyle::Bold } else { RunStyle::Regular });
        let (ascent, natural_line) = measurer.fonts().vertical_metrics(base_face, px);
        let line_height = natural_line * settings.line_spacing;

        let page_is_empty = words.is_empty() && images.is_empty();
        if let BlockKind::Image(image) = block.kind {
            let source = &book.images[image];
            let (width, height) = settings.image_size(source.width, source.height);
            if y + height > bottom && !page_is_empty {
                return PageLayout { start, end: position, chapter_end: false, words, images };
            }
            images.push(PlacedImage { image, x: settings.margin + (content_width - width) / 2.0, y, width, height });
            y += height + line_height * IMAGE_GAP_LINES;
            block_index += 1;
            offset = 0;
            continue;
        }

        if block.kind == BlockKind::Separator {
            if y + line_height > bottom && !page_is_empty {
                return PageLayout { start, end: position, chapter_end: false, words, images };
            }
            let width = measurer.width(base_face, px, SEPARATOR_TEXT);
            words.push(PlacedWord {
                x: settings.margin + (content_width - width) / 2.0,
                baseline: y + ascent,
                text: SEPARATOR_TEXT.into(),
                face: base_face,
                px,
            });
            y += line_height;
            block_index += 1;
            offset = 0;
            continue;
        }

        if is_heading && offset == 0 && !page_is_empty {
            y += line_height * HEADING_GAP_LINES;
        }
        let mut tokens = tokenize(block, offset, settings.family);
        let limit = stop.filter(|s| s.chapter == start.chapter && s.block == block_index).map(|s| s.offset);
        if let Some(limit) = limit {
            tokens.retain(|t| t.start < limit);
        }
        let indent = if !is_heading && offset == 0 && block_index > 0 { settings.font_px * PARAGRAPH_INDENT_EMS } else { 0.0 };
        let mut breaker = LineBreaker { measurer: &mut *measurer, px };
        let lines = breaker.break_lines(tokens, content_width, indent);
        let line_count = lines.len();

        for (line_number, line) in lines.into_iter().enumerate() {
            let page_is_empty = words.is_empty() && images.is_empty();
            if y + line_height > bottom && !page_is_empty {
                let resume = Position { chapter: start.chapter, block: block_index, offset: line[0].0.start };
                return PageLayout { start, end: resume, chapter_end: false, words, images };
            }
            let first_line_indent = if line_number == 0 { indent } else { 0.0 };
            let is_last_line = line_number + 1 == line_count;
            let justify = settings.justify && !is_heading && !is_last_line;
            place_line(&mut words, line, settings.margin + first_line_indent, y + ascent, content_width - first_line_indent, px, justify, measurer);
            y += line_height;
        }
        if let Some(limit) = limit {
            let end = Position { chapter: start.chapter, block: block_index, offset: limit };
            return PageLayout { start, end, chapter_end: false, words, images };
        }
        y += line_height * if is_heading { HEADING_GAP_LINES } else { PARAGRAPH_GAP_LINES };
        block_index += 1;
        offset = 0;
    }
}

#[allow(clippy::too_many_arguments)]
fn place_line(
    words: &mut Vec<PlacedWord>,
    line: Vec<(Token, f32)>,
    left: f32,
    baseline: f32,
    width: f32,
    px: f32,
    justify: bool,
    measurer: &mut TextMeasurer,
) {
    let gaps: Vec<f32> = line
        .iter()
        .enumerate()
        .map(|(i, (token, _))| if i > 0 && token.space_before { measurer.width(token.face, px, " ") } else { 0.0 })
        .collect();
    let natural: f32 = line.iter().map(|(_, w)| w).sum::<f32>() + gaps.iter().sum::<f32>();
    let stretchable = gaps.iter().filter(|g| **g > 0.0).count();
    let extra = width - natural;
    let per_gap = if justify && stretchable > 0 && extra > 0.0 && extra < width * MAX_JUSTIFY_STRETCH {
        extra / stretchable as f32
    } else {
        0.0
    };
    let mut x = left;
    for ((token, token_width), gap) in line.into_iter().zip(gaps) {
        if gap > 0.0 {
            x += gap + per_gap;
        }
        words.push(PlacedWord { x, baseline, text: token.text, face: token.face, px });
        x += token_width;
    }
}

/// Lays out the pages of a chapter between `from` and `until` (or chapter end).
pub fn layout_span(book: &Book, from: Position, until: Option<Position>, settings: &LayoutSettings, measurer: &mut TextMeasurer) -> Vec<PageLayout> {
    let mut pages = Vec::new();
    let mut start = from;
    loop {
        let page = layout_page(book, start, until, settings, measurer);
        let done = page.chapter_end || until.is_some_and(|u| page.end >= u) || page.end == start;
        start = page.end;
        pages.push(page);
        if done {
            return pages;
        }
    }
}

/// Lays out a whole chapter, split at `split` when the reading position is inside it.
pub fn layout_chapter(book: &Book, chapter: usize, split: Option<Position>, settings: &LayoutSettings, measurer: &mut TextMeasurer) -> Vec<PageLayout> {
    let start = Position::chapter_start(chapter);
    match split.filter(|s| s.chapter == chapter && *s > start) {
        Some(split) => {
            let mut pages = layout_span(book, start, Some(split), settings, measurer);
            pages.extend(layout_span(book, split, None, settings, measurer));
            pages
        }
        None => layout_span(book, start, None, settings, measurer),
    }
}
