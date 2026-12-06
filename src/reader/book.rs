//! EPUB loading: the spine becomes chapters, XHTML becomes styled text blocks.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// A location in the book's text, independent of font or page size. Reading
/// positions are stored this way so a reflow never loses your place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct Position {
    pub chapter: usize,
    pub block: usize,
    /// Character offset inside the block's text.
    pub offset: usize,
}

impl Position {
    pub const fn chapter_start(chapter: usize) -> Self {
        Self { chapter, block: 0, offset: 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStyle {
    Regular,
    Bold,
    Italic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: RunStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    Separator,
    /// A picture, chart or diagram: an index into `Book::images`.
    Image(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub runs: Vec<Run>,
}

impl Block {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Chapter {
    pub blocks: Vec<Block>,
}

/// One line of the book's table of contents.
#[derive(Debug, Clone, PartialEq)]
pub struct ContentsEntry {
    pub label: String,
    /// Nesting level: 0 for top-level entries.
    pub depth: usize,
    pub chapter: usize,
}

/// An image in the book. Only its size is read when the book opens; the
/// pixels are decoded when a page shows it (see `reader::images`).
#[derive(Debug, Clone, PartialEq)]
pub struct BookImage {
    /// Path inside the EPUB.
    pub path: PathBuf,
    pub width: usize,
    pub height: usize,
}

/// Smaller images are spacers and tracking pixels, not content.
const MIN_IMAGE_EDGE: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct Book {
    pub title: String,
    /// The EPUB file, for loading images on demand.
    pub source: PathBuf,
    pub images: Vec<BookImage>,
    pub chapters: Vec<Chapter>,
    /// The table of contents; never empty for a loaded book (falls back to one
    /// entry per chapter when the EPUB has none).
    pub contents: Vec<ContentsEntry>,
}

impl Book {
    pub fn load(path: &Path) -> anyhow::Result<Book> {
        let mut doc = epub::doc::EpubDoc::new(path).with_context(|| format!("opening {}", path.display()))?;
        let title = doc.get_title().unwrap_or_else(|| "Untitled".into());
        let mut chapters = Vec::new();
        let mut images = Vec::new();
        // Spine file path → index of the chapter it became (or the next one, for
        // spine items without readable text).
        let mut chapter_of_file = std::collections::HashMap::new();
        for index in 0..doc.get_num_chapters() {
            let chapter_path = doc.spine.get(index).and_then(|item| doc.resources.get(&item.idref)).map(|resource| resource.path.clone());
            if let Some(path) = &chapter_path {
                chapter_of_file.insert(path.to_string_lossy().into_owned(), chapters.len());
            }
            doc.set_current_chapter(index);
            let Some((xhtml, _mime)) = doc.get_current_str() else { continue };
            let parsed = parse_chapter(&xhtml);
            let base = chapter_path.as_deref().and_then(Path::parent).unwrap_or(Path::new(""));
            let blocks = attach_images(parsed, base, &mut doc, &mut images);
            if !blocks.is_empty() {
                chapters.push(Chapter { blocks });
            }
        }
        anyhow::ensure!(!chapters.is_empty(), "{} has no readable text", path.display());
        let last_chapter = chapters.len() - 1;
        let mut contents = Vec::new();
        flatten_contents(&doc.toc, 0, &mut |label, depth, target| {
            let file = target.split('#').next().unwrap_or_default();
            if let Some(&chapter) = chapter_of_file.get(file) {
                contents.push(ContentsEntry { label: label.trim().to_owned(), depth, chapter: chapter.min(last_chapter) });
            }
        });
        if contents.is_empty() {
            contents = chapter_contents(&chapters);
        }
        Ok(Book { title, source: path.to_owned(), images, chapters, contents })
    }

    /// The contents entry for the chapter holding `position` (the last entry
    /// starting at or before it).
    pub fn contents_index_at(&self, position: Position) -> Option<usize> {
        self.contents.iter().rposition(|entry| entry.chapter <= position.chapter)
    }

    /// Plain text between two positions; used to give the AI the visible page.
    pub fn text_between(&self, start: Position, end: Position) -> String {
        let mut out = String::new();
        let mut position = start;
        while position < end {
            let Some(chapter) = self.chapters.get(position.chapter) else { break };
            let Some(block) = chapter.blocks.get(position.block) else {
                position = Position::chapter_start(position.chapter + 1);
                continue;
            };
            let text: Vec<char> = block.text().chars().collect();
            let stop = if end.chapter == position.chapter && end.block == position.block { end.offset } else { text.len() };
            out.extend(&text[position.offset.min(text.len())..stop.min(text.len())]);
            out.push('\n');
            position = Position { chapter: position.chapter, block: position.block + 1, offset: 0 };
        }
        out
    }
}

fn flatten_contents(points: &[epub::doc::NavPoint], depth: usize, visit: &mut impl FnMut(&str, usize, &str)) {
    for point in points {
        visit(&point.label, depth, &point.content.to_string_lossy());
        flatten_contents(&point.children, depth + 1, visit);
    }
}

/// A table of contents built from the chapters themselves: each chapter's first
/// heading, or its number.
fn chapter_contents(chapters: &[Chapter]) -> Vec<ContentsEntry> {
    chapters
        .iter()
        .enumerate()
        .map(|(chapter, content)| {
            let heading = content.blocks.iter().find(|b| matches!(b.kind, BlockKind::Heading(_))).map(Block::text);
            let label = heading.filter(|h| !h.trim().is_empty()).unwrap_or_else(|| format!("Section {}", chapter + 1));
            ContentsEntry { label: label.trim().to_owned(), depth: 0, chapter }
        })
        .collect()
}

pub fn title_of(path: &Path) -> Option<String> {
    epub::doc::EpubDoc::new(path).ok()?.get_title()
}

/// Gives a chapter's image blocks book-wide image indices, reading each image's
/// size from the EPUB; images that are missing, unreadable or tiny are dropped.
fn attach_images<R: std::io::Read + std::io::Seek>(
    parsed: ParsedChapter,
    base: &Path,
    doc: &mut epub::doc::EpubDoc<R>,
    images: &mut Vec<BookImage>,
) -> Vec<Block> {
    let mut book_index_of = Vec::with_capacity(parsed.image_sources.len());
    for source in &parsed.image_sources {
        let path = resolve(base, source);
        let size = doc.get_resource_by_path(&path).and_then(|bytes| crate::gfx::image::size(&bytes));
        book_index_of.push(match size {
            Some((width, height)) if width >= MIN_IMAGE_EDGE && height >= MIN_IMAGE_EDGE => {
                images.push(BookImage { path, width, height });
                Some(images.len() - 1)
            }
            _ => None,
        });
    }
    parsed
        .blocks
        .into_iter()
        .filter_map(|mut block| {
            if let BlockKind::Image(local) = block.kind {
                block.kind = BlockKind::Image(book_index_of[local]?);
            }
            Some(block)
        })
        .collect()
}

/// Resolves an `src` relative to the chapter's folder inside the EPUB.
fn resolve(base: &Path, source: &str) -> PathBuf {
    let without_fragment = source.split(['#', '?']).next().unwrap_or_default();
    let decoded = without_fragment.replace("%20", " ");
    let mut resolved = PathBuf::new();
    for component in base.join(decoded).components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(part) => resolved.push(part),
            _ => {}
        }
    }
    resolved
}

/// Converts XHTML into blocks. Deliberately forgiving: unknown tags are ignored,
/// so malformed books still produce readable text.
#[cfg(test)]
pub fn html_to_blocks(html: &str) -> Vec<Block> {
    parse_chapter(html).blocks
}

/// A chapter's blocks; `BlockKind::Image(i)` points into `image_sources` until
/// `attach_images` maps it into the book.
struct ParsedChapter {
    blocks: Vec<Block>,
    image_sources: Vec<String>,
}

fn parse_chapter(html: &str) -> ParsedChapter {
    let mut parser = HtmlParser::default();
    let mut chars = html.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                let mut tag = String::new();
                for c in chars.by_ref() {
                    if c == '>' {
                        break;
                    }
                    tag.push(c);
                }
                parser.tag(&tag);
            }
            '&' => {
                let mut entity = String::new();
                while let Some(&c) = chars.peek() {
                    chars.next();
                    if c == ';' || entity.len() > MAX_ENTITY_LENGTH {
                        break;
                    }
                    entity.push(c);
                }
                parser.text(&decode_entity(&entity));
            }
            _ => parser.text(ch.encode_utf8(&mut [0; 4])),
        }
    }
    parser.finish_block();
    ParsedChapter { blocks: parser.blocks, image_sources: parser.image_sources }
}

const MAX_ENTITY_LENGTH: usize = 10;

#[derive(Default)]
struct HtmlParser {
    blocks: Vec<Block>,
    image_sources: Vec<String>,
    runs: Vec<Run>,
    kind: Option<BlockKind>,
    bold_depth: usize,
    italic_depth: usize,
    skip_depth: usize,
    /// Inside `<pre>`, line breaks are kept (code, poetry, ASCII tables).
    preformatted_depth: usize,
    pending_space: bool,
}

impl HtmlParser {
    fn tag(&mut self, raw: &str) {
        let raw = raw.trim();
        if raw.starts_with('!') || raw.starts_with('?') {
            return;
        }
        let closing = raw.starts_with('/');
        let self_closing = raw.ends_with('/');
        let name: String = raw
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "head" | "script" | "style" | "title" => {
                if closing {
                    self.skip_depth = self.skip_depth.saturating_sub(1);
                } else if !self_closing {
                    self.skip_depth += 1;
                }
            }
            "pre" => {
                self.finish_block();
                adjust(&mut self.preformatted_depth, closing);
            }
            "b" | "strong" => adjust(&mut self.bold_depth, closing),
            "i" | "em" | "cite" => adjust(&mut self.italic_depth, closing),
            "br" => self.finish_block(),
            "hr" => {
                self.finish_block();
                self.blocks.push(Block { kind: BlockKind::Separator, runs: Vec::new() });
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.finish_block();
                if !closing {
                    let level = name[1..].parse().unwrap_or(1);
                    self.kind = Some(BlockKind::Heading(level));
                }
            }
            "p" | "div" | "li" | "blockquote" | "section" | "tr" | "dt" | "dd" | "figcaption" => self.finish_block(),
            // Table rows read as one line each, cells separated by a bar.
            "td" | "th" if !closing && self.runs.iter().any(|run| !run.text.is_empty()) => self.text(TABLE_CELL_SEPARATOR),
            // `image` is SVG's, used for covers and full-page pictures.
            "img" | "image" if !closing && self.skip_depth == 0 => {
                let source = attribute(raw, "src").or_else(|| attribute(raw, "xlink:href")).or_else(|| attribute(raw, "href"));
                if let Some(source) = source {
                    self.finish_block();
                    self.blocks.push(Block { kind: BlockKind::Image(self.image_sources.len()), runs: Vec::new() });
                    self.image_sources.push(source);
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if self.skip_depth > 0 {
            return;
        }
        for ch in text.chars() {
            if ch == '\n' && self.preformatted_depth > 0 {
                self.finish_block();
                continue;
            }
            if ch.is_whitespace() {
                self.pending_space = true;
                continue;
            }
            let style = self.style();
            let has_text = self.runs.iter().any(|r| !r.text.is_empty());
            if self.runs.last().map(|r| r.style) != Some(style) {
                self.runs.push(Run { text: String::new(), style });
            }
            let run = self.runs.last_mut().expect("just ensured a run exists");
            if self.pending_space && has_text {
                run.text.push(' ');
            }
            self.pending_space = false;
            run.text.push(ch);
        }
    }

    fn style(&self) -> RunStyle {
        if self.bold_depth > 0 {
            RunStyle::Bold
        } else if self.italic_depth > 0 {
            RunStyle::Italic
        } else {
            RunStyle::Regular
        }
    }

    fn finish_block(&mut self) {
        let runs: Vec<Run> = std::mem::take(&mut self.runs).into_iter().filter(|r| !r.text.is_empty()).collect();
        let kind = self.kind.take().unwrap_or(BlockKind::Paragraph);
        self.pending_space = false;
        if !runs.is_empty() {
            self.blocks.push(Block { kind, runs });
        }
    }
}

const TABLE_CELL_SEPARATOR: &str = " | ";

/// The value of attribute `name` in a raw tag like `img src="a.png" alt=""`.
fn attribute(raw: &str, name: &str) -> Option<String> {
    let mut rest = raw;
    while let Some(found) = rest.find(name) {
        let preceded_by_space = rest[..found].ends_with(|c: char| c.is_whitespace());
        let after = rest[found + name.len()..].trim_start();
        rest = &rest[found + name.len()..];
        let Some(value) = after.strip_prefix('=').map(str::trim_start) else { continue };
        if !preceded_by_space {
            continue;
        }
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let inner = &value[1..];
        return inner.find(quote).map(|end| decode_entities(&inner[..end]));
    }
    None
}

/// Attribute values may contain `&amp;` and friends.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        match rest[start + 1..].find(';').filter(|end| *end <= MAX_ENTITY_LENGTH) {
            Some(end) => {
                out.push_str(&decode_entity(&rest[start + 1..start + 1 + end]));
                rest = &rest[start + 2 + end..];
            }
            None => {
                out.push('&');
                rest = &rest[start + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn adjust(depth: &mut usize, closing: bool) {
    if closing {
        *depth = depth.saturating_sub(1);
    } else {
        *depth += 1;
    }
}

fn decode_entity(entity: &str) -> String {
    if let Some(number) = entity.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => number.parse().ok(),
        };
        return code.and_then(char::from_u32).map(String::from).unwrap_or_default();
    }
    match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "rsquo" => "’",
        "lsquo" => "‘",
        "rdquo" => "”",
        "ldquo" => "“",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        _ => "",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paragraphs_headings_and_styles() {
        let html = "<html><head><title>x</title></head><body><h1>Chapter One</h1>\
                    <p>Hello <b>bold</b> and <i>italic</i> &amp; more.</p><p>Second</p></body></html>";
        let blocks = html_to_blocks(html);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(blocks[1].text(), "Hello bold and italic & more.");
        assert!(blocks[1].runs.iter().any(|r| r.style == RunStyle::Bold && r.text.contains("bold")));
        assert_eq!(blocks[2].text(), "Second");
    }

    #[test]
    fn contents_fall_back_to_chapter_headings() {
        let heading = Block { kind: BlockKind::Heading(1), runs: vec![Run { text: "The Archive".into(), style: RunStyle::Regular }] };
        let paragraph = Block { kind: BlockKind::Paragraph, runs: vec![Run { text: "Text".into(), style: RunStyle::Regular }] };
        let chapters = vec![Chapter { blocks: vec![heading, paragraph.clone()] }, Chapter { blocks: vec![paragraph] }];
        let contents = chapter_contents(&chapters);
        assert_eq!(contents[0].label, "The Archive");
        assert_eq!(contents[1].label, "Section 2");
        let book = Book { title: String::new(), chapters, contents, ..Default::default() };
        assert_eq!(book.contents_index_at(Position { chapter: 1, block: 0, offset: 0 }), Some(1));
    }

    #[test]
    fn images_become_their_own_blocks_and_tables_read_by_row() {
        let parsed = parse_chapter(
            "<p>Before</p><figure><img alt=\"x\" src=\"../Images/chart%201.png?v=2\"/><figcaption>Sales</figcaption></figure>\
             <table><tr><th>Year</th><th>Units</th></tr><tr><td>2025</td><td>12</td></tr></table>",
        );
        let kinds: Vec<_> = parsed.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds[..3], [BlockKind::Paragraph, BlockKind::Image(0), BlockKind::Paragraph]);
        assert_eq!(parsed.image_sources, ["../Images/chart%201.png?v=2"]);
        assert_eq!(resolve(Path::new("OEBPS/Text"), &parsed.image_sources[0]), PathBuf::from("OEBPS/Images/chart 1.png"));
        let rows: Vec<_> = parsed.blocks[3..].iter().map(Block::text).collect();
        assert_eq!(rows, ["Year | Units", "2025 | 12"]);
    }

    #[test]
    fn preformatted_text_keeps_its_lines() {
        let blocks = html_to_blocks("<p>Run:</p><pre><code>for i in x:\n    print(i)</code></pre>");
        let lines: Vec<_> = blocks.iter().map(Block::text).collect();
        assert_eq!(lines, ["Run:", "for i in x:", "print(i)"]);
    }

    #[test]
    fn skips_script_and_style_content() {
        let blocks = html_to_blocks("<style>p{}</style><p>Visible</p><script>var x;</script>");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text(), "Visible");
    }
}
