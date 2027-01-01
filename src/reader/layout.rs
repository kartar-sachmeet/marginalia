//! Turns book text into positioned words, one page at a time.
//!
//! Layout is a pure function of (text, start position, settings), so the UI thread
//! and the background worker always agree on where pages begin.

use super::book::{heading_scale, Block, BlockKind, Book, Position, RunStyle, Typesetting};
use super::css::{Caps, Shift, TextAlign};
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

    pub fn face(self, bold: bool, italic: bool) -> Face {
        match (self, bold, italic) {
            (FontFamily::Sans, false, false) => Face::SansRegular,
            (FontFamily::Sans, true, false) => Face::SansBold,
            (FontFamily::Sans, false, true) => Face::SansItalic,
            (FontFamily::Sans, true, true) => Face::SansBoldItalic,
            (FontFamily::Serif, false, false) => Face::SerifRegular,
            (FontFamily::Serif, true, false) => Face::SerifBold,
            (FontFamily::Serif, false, true) => Face::SerifItalic,
            (FontFamily::Serif, true, true) => Face::SerifBoldItalic,
            (FontFamily::Classic, false, false) => Face::Classic,
            (FontFamily::Classic, true, false) => Face::ClassicBold,
            (FontFamily::Classic, false, true) => Face::ClassicItalic,
            (FontFamily::Classic, true, true) => Face::ClassicBoldItalic,
        }
    }

    /// The faces `Typesetting::Plain` has always used.
    fn plain_face(self, style: RunStyle) -> Face {
        match self {
            FontFamily::Sans if style.bold => Face::SansBold,
            FontFamily::Sans => Face::SansRegular,
            _ if style.bold => Face::SerifBold,
            _ if style.italic => Face::SerifItalic,
            _ => self.face(false, false),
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
    /// All text in bold, for thin type on a grey screen.
    #[serde(default)]
    pub bold: bool,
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
        Self { family: FontFamily::Serif, font_px: 34.0, line_spacing: 1.35, margin: 100.0, justify: true, bold: false }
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
/// Room above the text of a styled book, for the chapter's name.
const MIN_TOP: f32 = 100.0;
/// Footnote marks, exponents and indices: how large, and how far off the line.
const SHIFTED_SIZE: f32 = 0.66;
const SUPER_RISE: f32 = 0.36;
const SUB_DROP: f32 = 0.14;
/// Small capitals beside full-size ones.
const SMALL_CAPS_SIZE: f32 = 0.78;
/// Larger text is a title even where the book doesn't call it a heading.
const TITLE_SIZE: f32 = 1.19;
/// Lines that must fit under a title for it to stay on the page.
const LINES_AFTER_TITLE: f32 = 2.0;
/// Margins never leave less than this share of the line for text.
const MIN_TEXT_SHARE: f32 = 0.55;
/// Between a list item's bullet or number and its text, in ems.
const MARKER_GAP_EMS: f32 = 0.5;
/// Words are hyphenated only to fill more than this share of a line, and never
/// at the end of more lines in a row than this.
const MIN_HYPHENATION_GAP: f32 = 0.06;
const MAX_HYPHENS_IN_A_ROW: usize = 2;
const MIN_HYPHENATED_LETTERS: usize = 6;
/// Lines may break after these, as well as at spaces.
const BREAK_AFTER: [char; 3] = ['—', '–', '-'];

impl LayoutSettings {
    fn content_width(&self) -> f32 {
        SCREEN_WIDTH as f32 - 2.0 * self.margin
    }

    fn content_bottom(&self) -> f32 {
        SCREEN_HEIGHT as f32 - self.margin - FOOTER_HEIGHT
    }

    fn content_top(&self, typesetting: Typesetting) -> f32 {
        match typesetting {
            Typesetting::Styled => self.margin.max(MIN_TOP),
            Typesetting::Plain => self.margin,
        }
    }

    /// Display size of a `width`×`height` image: as wide as `IMAGE_UPSCALE`
    /// allows within the text column, and never taller than a page.
    fn image_size(&self, width: usize, height: usize, room: f32) -> (f32, f32) {
        let aspect = height as f32 / width as f32;
        let shown_width = (width as f32 * IMAGE_UPSCALE).min(self.content_width());
        let shown_height = shown_width * aspect;
        if shown_height > room {
            (room / aspect, room)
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
    /// The word goes on in the next line; `text` ends with a hyphen it doesn't have.
    pub hyphenated: bool,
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
    px: f32,
    /// How far above the line it sits (below if negative).
    rise: f32,
    start: usize,
    space_before: bool,
    /// A line may end before it. Not so between a word and its footnote mark.
    break_before: bool,
    hyphenated: bool,
}

/// The characters `from..until` of `block` as words, each run's in its own style.
fn tokenize(block: &Block, from: usize, until: usize, typesetting: Typesetting, settings: &LayoutSettings, plain_px: f32) -> Vec<Token> {
    let styled = typesetting == Typesetting::Styled;
    let mut tokens: Vec<Token> = Vec::new();
    let mut index = 0;
    let mut space_pending = false;
    let mut after_break_character = false;
    for run in &block.runs {
        let (face, px, rise) = if styled { settings.styled_type(run.style) } else { (settings.plain_type(run.style), plain_px, 0.0) };
        let mut current: Option<Token> = None;
        for ch in run.text.chars() {
            let char_index = index;
            index += 1;
            if char_index < from {
                continue;
            }
            if char_index >= until {
                // The page before the reading position may end inside a word.
                if char_index == until && ch.is_alphabetic() && !space_pending {
                    if let Some(token) = current.as_mut().filter(|token| token.text.ends_with(char::is_alphabetic)) {
                        token.text.push('-');
                        token.hyphenated = true;
                    }
                }
                break;
            }
            if ch == ' ' {
                tokens.extend(current.take());
                space_pending = true;
                continue;
            }
            let small = styled && run.style.caps == Caps::Small && ch.is_lowercase();
            let token_px = if small { px * SMALL_CAPS_SIZE } else { px };
            let breaks_here = styled && after_break_character && ch.is_alphanumeric();
            if current.as_ref().is_some_and(|token| token.px != token_px || breaks_here) {
                tokens.extend(current.take());
            }
            let token = current.get_or_insert_with(|| Token {
                text: String::new(),
                face,
                px: token_px,
                rise,
                start: char_index,
                space_before: space_pending && !tokens.is_empty(),
                break_before: !styled || space_pending || breaks_here,
                hyphenated: false,
            });
            if styled && (small || run.style.caps == Caps::All) {
                token.text.extend(ch.to_uppercase());
            } else {
                token.text.push(ch);
            }
            space_pending = false;
            after_break_character = BREAK_AFTER.contains(&ch);
        }
        tokens.extend(current);
    }
    tokens
}

impl LayoutSettings {
    fn plain_type(&self, style: RunStyle) -> Face {
        self.family.plain_face(RunStyle { bold: style.bold || self.bold, ..style })
    }

    /// The face, size and rise of a styled book's text.
    fn styled_type(&self, style: RunStyle) -> (Face, f32, f32) {
        let face = self.family.face(style.bold || self.bold, style.italic);
        let px = self.font_px * style.size;
        match style.shift {
            Shift::None => (face, px, 0.0),
            Shift::Super => (face, px * SHIFTED_SIZE, px * SUPER_RISE),
            Shift::Sub => (face, px * SHIFTED_SIZE, -px * SUB_DROP),
        }
    }
}

struct LineBreaker<'a> {
    measurer: &'a mut TextMeasurer,
    hyphenate: bool,
}

impl LineBreaker<'_> {
    fn token_width(&mut self, token: &Token) -> f32 {
        self.measurer.width(token.face, token.px, &token.text)
    }

    fn space_width(&mut self, token: &Token) -> f32 {
        self.measurer.width(token.face, token.px, " ")
    }

    /// Greedy breaking; the first line may be indented (or hang out, if negative).
    fn break_lines(&mut self, tokens: Vec<Token>, width: f32, first_indent: f32) -> Vec<Vec<(Token, f32)>> {
        let mut lines = Vec::new();
        let mut line: Vec<(Token, f32)> = Vec::new();
        let mut line_width = first_indent;
        let mut hyphens_in_a_row = 0;
        let mut waiting: std::collections::VecDeque<Token> = tokens.into();
        while !waiting.is_empty() {
            // A word with whatever clings to it: a footnote mark, a change of style.
            let clinging = waiting.iter().skip(1).take_while(|token| !token.break_before).count();
            let mut word: Vec<(Token, f32)> = Vec::with_capacity(1 + clinging);
            for token in waiting.drain(..1 + clinging) {
                let token_width = self.token_width(&token);
                word.push((token, token_width));
            }
            let word_width: f32 = word.iter().map(|(_, width)| width).sum();
            let gap = if word[0].0.space_before && !line.is_empty() { self.space_width(&word[0].0) } else { 0.0 };
            if line.is_empty() || line_width + gap + word_width <= width {
                line_width += gap + word_width;
                line.extend(word);
                continue;
            }
            let room = width - line_width - gap;
            if self.hyphenate && hyphens_in_a_row < MAX_HYPHENS_IN_A_ROW && room > width * MIN_HYPHENATION_GAP {
                if let Some((first, rest)) = self.hyphenated(&word[0].0, room) {
                    let first_width = self.token_width(&first);
                    line.push((first, first_width));
                    word[0].0 = rest;
                    hyphens_in_a_row += 1;
                } else {
                    hyphens_in_a_row = 0;
                }
            } else {
                hyphens_in_a_row = 0;
            }
            lines.push(std::mem::take(&mut line));
            line_width = 0.0;
            // Measured again, in case it lost its beginning to the line above.
            word.into_iter().rev().for_each(|(token, _)| waiting.push_front(token));
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }

    /// `token` split so its beginning, with a hyphen, fits in `room`.
    fn hyphenated(&mut self, token: &Token, room: f32) -> Option<(Token, Token)> {
        let before = token.text.chars().take_while(|ch| !ch.is_alphabetic()).count();
        let letters: String = token.text.chars().skip(before).take_while(|ch| ch.is_alphabetic()).collect();
        // Words in capitals are names and acronyms, or changed length on the way.
        if letters.chars().count() < MIN_HYPHENATED_LETTERS || letters.chars().skip(1).any(char::is_uppercase) {
            return None;
        }
        let mut split_at = before;
        let mut best = None;
        let syllables: Vec<String> = hypher::hyphenate(&letters, hypher::Lang::English).map(str::to_owned).collect();
        for syllable in &syllables[..syllables.len() - 1] {
            split_at += syllable.chars().count();
            let start: String = token.text.chars().take(split_at).chain(['-']).collect();
            if self.measurer.width(token.face, token.px, &start) > room {
                break;
            }
            best = Some((split_at, start));
        }
        let (split_at, start) = best?;
        let rest = Token { text: token.text.chars().skip(split_at).collect(), start: token.start + split_at, space_before: false, ..token.clone() };
        Some((Token { text: start, hyphenated: true, ..token.clone() }, rest))
    }
}

/// How one block is set: its type, and where its lines go.
struct BlockSetting {
    px: f32,
    ascent: f32,
    line_height: f32,
    is_title: bool,
    left: f32,
    width: f32,
    /// Of the first line, when the block starts on this page.
    indent: f32,
    /// `None`: to both edges or not, as the reader's settings say.
    align: Option<TextAlign>,
    above: f32,
    below: f32,
}

impl BlockSetting {
    fn of(block: &Block, block_index: usize, typesetting: Typesetting, settings: &LayoutSettings, measurer: &TextMeasurer) -> Self {
        let heading = match block.kind {
            BlockKind::Heading(level) => Some(level),
            _ => None,
        };
        let styled = typesetting == Typesetting::Styled;
        let (scale, base_face) = if styled {
            let scale = block.runs.iter().filter(|run| run.style.shift == Shift::None).map(|run| run.style.size).reduce(f32::max).unwrap_or(1.0);
            (scale, settings.family.face(settings.bold, false))
        } else {
            (heading.map_or(1.0, heading_scale), settings.plain_type(RunStyle { bold: heading.is_some(), ..RunStyle::default() }))
        };
        let px = settings.font_px * scale;
        let (ascent, natural_line) = measurer.fonts().vertical_metrics(base_face, px);
        let line_height = natural_line * settings.line_spacing;
        let is_title = heading.is_some() || (styled && scale >= TITLE_SIZE);
        let (usual_above, usual_below) = if is_title { (HEADING_GAP_LINES, HEADING_GAP_LINES) } else { (0.0, PARAGRAPH_GAP_LINES) };
        let style = &block.style;
        let em = settings.font_px;
        // Deep margins shrink together rather than squeeze the text away.
        let full_width = settings.content_width();
        let margins = (style.left + style.right) * em;
        let shrink = if margins > 0.0 { (full_width * (1.0 - MIN_TEXT_SHARE) / margins).min(1.0) } else { 1.0 };
        let (left, right) = (style.left * em * shrink, style.right * em * shrink);
        let off_centre = matches!(style.align, Some(TextAlign::Center | TextAlign::Right));
        let usual_indent = if is_title || block_index == 0 || off_centre || style.marker.is_some() { 0.0 } else { PARAGRAPH_INDENT_EMS };
        let indent = match style.indent {
            _ if style.continued || off_centre || (styled && is_title) => 0.0,
            Some(indent) => (indent * em).clamp(-left, full_width * (1.0 - MIN_TEXT_SHARE)),
            None => usual_indent * em,
        };
        Self {
            px,
            ascent,
            line_height,
            is_title,
            left: settings.margin + left,
            width: full_width - left - right,
            indent,
            align: style.align,
            above: style.above.map_or_else(|| if style.continued { 0.0 } else { usual_above * line_height }, |ems| ems * em),
            below: style.below.map_or(usual_below * line_height, |ems| ems * em),
        }
    }
}

/// The least room a title at `block_index` needs to stay on the page: the rest
/// of the title and the first lines of what it is the title of.
fn room_for_title(book: &Book, position: Position, settings: &LayoutSettings, measurer: &TextMeasurer) -> f32 {
    let mut room = 0.0;
    let blocks = &book.chapters[position.chapter].blocks;
    for (index, block) in blocks.iter().enumerate().skip(position.block + 1) {
        if matches!(block.kind, BlockKind::Image(_) | BlockKind::Separator) {
            return room;
        }
        let setting = BlockSetting::of(block, index, book.typesetting, settings, measurer);
        if !setting.is_title {
            return room + setting.line_height * LINES_AFTER_TITLE;
        }
        room += setting.above + setting.line_height;
    }
    room
}

/// Lays out one page starting at `start`. If `stop` is in this chapter, the page
/// ends there even if it isn't full; that is how a chapter is split at the
/// reading position so the visible page never shifts after a reflow.
pub fn layout_page(book: &Book, start: Position, stop: Option<Position>, settings: &LayoutSettings, measurer: &mut TextMeasurer) -> PageLayout {
    let chapter = &book.chapters[start.chapter];
    let styled = book.typesetting == Typesetting::Styled;
    let top = settings.content_top(book.typesetting);
    let bottom = settings.content_bottom();
    let mut words = Vec::new();
    let mut images: Vec<PlacedImage> = Vec::new();
    let mut y = top;
    // The space the last block asked for under it.
    let mut gap = 0.0;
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
        let setting = BlockSetting::of(block, block_index, book.typesetting, settings, measurer);
        let line_height = setting.line_height;
        let page_is_empty = words.is_empty() && images.is_empty();
        let base_face = if styled { settings.family.face(settings.bold, false) } else { settings.plain_type(RunStyle::default()) };

        if let BlockKind::Image(image) = block.kind {
            y += std::mem::take(&mut gap);
            let source = &book.images[image];
            let (width, height) = settings.image_size(source.width, source.height, bottom - top);
            if y + height > bottom && !page_is_empty {
                return PageLayout { start, end: position, chapter_end: false, words, images };
            }
            let content_width = settings.content_width();
            let x = match setting.align {
                Some(TextAlign::Right) => (setting.left + setting.width - width).max(settings.margin),
                _ => settings.margin + (content_width - width) / 2.0,
            };
            images.push(PlacedImage { image, x, y, width, height });
            y += height + line_height * IMAGE_GAP_LINES;
            block_index += 1;
            offset = 0;
            continue;
        }

        if block.kind == BlockKind::Separator {
            y += std::mem::take(&mut gap);
            if y + line_height > bottom && !page_is_empty {
                return PageLayout { start, end: position, chapter_end: false, words, images };
            }
            let width = measurer.width(base_face, setting.px, SEPARATOR_TEXT);
            words.push(PlacedWord {
                x: settings.margin + (settings.content_width() - width) / 2.0,
                baseline: y + setting.ascent,
                text: SEPARATOR_TEXT.into(),
                face: base_face,
                px: setting.px,
                hyphenated: false,
            });
            y += line_height;
            block_index += 1;
            offset = 0;
            continue;
        }

        if styled {
            // Of two gaps that meet, the larger counts. Only a chapter keeps
            // the one above its first words; other pages start at the top.
            if offset == 0 && (!page_is_empty || block_index == 0) {
                let asked = if page_is_empty && block.style.above.is_none() { 0.0 } else { setting.above };
                y += gap.max(asked);
            }
        } else {
            y += gap;
            if offset == 0 && !page_is_empty {
                y += setting.above;
            }
        }
        let limit = stop.filter(|s| s.chapter == start.chapter && s.block == block_index).map(|s| s.offset);
        let tokens = tokenize(block, offset, limit.unwrap_or(usize::MAX), book.typesetting, settings, setting.px);
        let indent = if offset == 0 { setting.indent } else { 0.0 };
        let ragged = setting.align.is_some();
        let mut breaker = LineBreaker { measurer: &mut *measurer, hyphenate: styled && book.english && !setting.is_title && !ragged };
        let lines = breaker.break_lines(tokens, setting.width, indent);
        let line_count = lines.len();
        if styled && setting.is_title && offset == 0 && !page_is_empty {
            let room = line_count as f32 * line_height + room_for_title(book, position, settings, measurer);
            if y + room > bottom {
                return PageLayout { start, end: position, chapter_end: false, words, images };
            }
        }

        for (line_number, line) in lines.into_iter().enumerate() {
            let page_is_empty = words.is_empty() && images.is_empty();
            if y + line_height > bottom && !page_is_empty {
                let resume = Position { chapter: start.chapter, block: block_index, offset: if line_number == 0 { offset } else { line[0].0.start } };
                return PageLayout { start, end: resume, chapter_end: false, words, images };
            }
            let first_line_indent = if line_number == 0 { indent } else { 0.0 };
            let baseline = y + setting.ascent;
            if let Some(marker) = block.style.marker.as_ref().filter(|_| line_number == 0 && offset == 0) {
                let width = measurer.width(base_face, setting.px, marker) + settings.font_px * MARKER_GAP_EMS;
                let x = (setting.left + first_line_indent - width).max(0.0);
                words.push(PlacedWord { x, baseline, text: marker.clone(), face: base_face, px: setting.px, hyphenated: false });
            }
            let is_last_line = line_number + 1 == line_count;
            let place = LinePlace {
                left: setting.left + first_line_indent,
                baseline,
                width: setting.width - first_line_indent,
                justify: settings.justify && !setting.is_title && !is_last_line && !ragged,
                align: setting.align,
            };
            place_line(&mut words, line, place, measurer);
            y += line_height;
        }
        if let Some(limit) = limit {
            let end = Position { chapter: start.chapter, block: block_index, offset: limit };
            return PageLayout { start, end, chapter_end: false, words, images };
        }
        gap = setting.below;
        // The rest of a title broken over lines follows closely.
        if styled && chapter.blocks.get(block_index + 1).is_some_and(|next| next.style.continued) {
            gap = 0.0;
        }
        block_index += 1;
        offset = 0;
    }
}

struct LinePlace {
    left: f32,
    baseline: f32,
    width: f32,
    justify: bool,
    align: Option<TextAlign>,
}

fn place_line(words: &mut Vec<PlacedWord>, line: Vec<(Token, f32)>, place: LinePlace, measurer: &mut TextMeasurer) {
    let LinePlace { left, baseline, width, justify, align } = place;
    let gaps: Vec<f32> = line
        .iter()
        .enumerate()
        .map(|(i, (token, _))| if i > 0 && token.space_before { measurer.width(token.face, token.px, " ") } else { 0.0 })
        .collect();
    let natural: f32 = line.iter().map(|(_, w)| w).sum::<f32>() + gaps.iter().sum::<f32>();
    let stretchable = gaps.iter().filter(|g| **g > 0.0).count();
    let extra = width - natural;
    let per_gap = if justify && stretchable > 0 && extra > 0.0 && extra < width * MAX_JUSTIFY_STRETCH {
        extra / stretchable as f32
    } else {
        0.0
    };
    let mut x = match align {
        Some(TextAlign::Center) => left + extra.max(0.0) / 2.0,
        Some(TextAlign::Right) => left + extra.max(0.0),
        _ => left,
    };
    for ((token, token_width), gap) in line.into_iter().zip(gaps) {
        if gap > 0.0 {
            x += gap + per_gap;
        }
        words.push(PlacedWord { x, baseline: baseline - token.rise, text: token.text, face: token.face, px: token.px, hyphenated: token.hyphenated });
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
