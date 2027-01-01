//! EPUB loading: the spine becomes chapters, XHTML becomes styled text blocks.

use super::css::{Caps, Declared, Names, Shift, Stylesheet, TextAlign};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

/// How a book is typeset. Both give the same blocks and characters, so a
/// `Position` means the same place in either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Typesetting {
    /// As the book's own styles ask: quotes, chapter titles, footnote marks.
    #[default]
    Styled,
    /// How Marginalia first laid books out, without their styles. Kept exactly,
    /// for books with handwriting placed on those pages.
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunStyle {
    pub bold: bool,
    pub italic: bool,
    /// Times the book's normal text size.
    pub size: f32,
    pub caps: Caps,
    pub shift: Shift,
}

impl Default for RunStyle {
    fn default() -> Self {
        Self { bold: false, italic: false, size: 1.0, caps: Caps::Normal, shift: Shift::None }
    }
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

/// A block's shape on the page, in ems of the book's normal text. `None` is
/// where the book doesn't say.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlockStyle {
    pub align: Option<TextAlign>,
    pub left: f32,
    pub right: f32,
    /// Of the first line; negative hangs it out to the left.
    pub indent: Option<f32>,
    pub above: Option<f32>,
    pub below: Option<f32>,
    /// Goes on after a line break inside one paragraph or title.
    pub continued: bool,
    /// A list item's bullet or number, drawn beside the text but not part of it.
    pub marker: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub runs: Vec<Run>,
    pub style: BlockStyle,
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
    pub typesetting: Typesetting,
    /// In English, so long words can be hyphenated.
    pub english: bool,
}

impl Book {
    pub fn load(path: &Path, typesetting: Typesetting) -> anyhow::Result<Book> {
        let mut doc = epub::doc::EpubDoc::new(path).with_context(|| format!("opening {}", path.display()))?;
        let title = doc.get_title().unwrap_or_else(|| "Untitled".into());
        let english = doc.mdata("language").is_some_and(|language| language.value.trim().to_ascii_lowercase().starts_with(ENGLISH));
        let mut chapters = Vec::new();
        let mut images = Vec::new();
        let mut css_files = HashMap::new();
        // Spine file path → index of the chapter it became (or the next one, for
        // spine items without readable text).
        let mut chapter_of_file = HashMap::new();
        for index in 0..doc.get_num_chapters() {
            let chapter_path = doc.spine.get(index).and_then(|item| doc.resources.get(&item.idref)).map(|resource| resource.path.clone());
            if let Some(path) = &chapter_path {
                chapter_of_file.insert(path.to_string_lossy().into_owned(), chapters.len());
            }
            doc.set_current_chapter(index);
            let Some((xhtml, _mime)) = doc.get_current_str() else { continue };
            let base = chapter_path.as_deref().and_then(Path::parent).unwrap_or(Path::new(""));
            let parsed = match typesetting {
                Typesetting::Styled => parse_chapter(&xhtml, Some(chapter_styles(&xhtml, base, &mut doc, &mut css_files))),
                Typesetting::Plain => parse_chapter(&xhtml, None),
            };
            let blocks = attach_images(parsed, base, &mut doc, &mut images);
            if !blocks.is_empty() {
                chapters.push(Chapter { blocks });
            }
        }
        anyhow::ensure!(!chapters.is_empty(), "{} has no readable text", path.display());
        make_common_size_normal(&mut chapters);
        leave_common_alignment_to_reader(&mut chapters);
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
        Ok(Book { title, source: path.to_owned(), images, chapters, contents, typesetting, english })
    }

    /// The name of the chapter holding `position`, for the top of its pages.
    pub fn chapter_name(&self, position: Position) -> Option<&str> {
        self.contents_index_at(position).map(|index| self.contents[index].label.as_str()).filter(|label| !label.is_empty())
    }

    /// The first chapter of the part after the one holding `position`, if any.
    pub fn next_contents_chapter(&self, position: Position) -> Option<usize> {
        self.contents.iter().map(|entry| entry.chapter).filter(|chapter| *chapter > position.chapter).min()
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

const ENGLISH: &str = "en";

/// The styles a chapter links to or holds itself. Stylesheets are shared by
/// most chapters, so each file is read once.
fn chapter_styles<R: std::io::Read + std::io::Seek>(html: &str, base: &Path, doc: &mut epub::doc::EpubDoc<R>, files: &mut HashMap<PathBuf, String>) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    for link in html.split("<link").skip(1).filter_map(|rest| rest.split('>').next()) {
        let Some(href) = attribute(link, "href").filter(|href| href.to_ascii_lowercase().contains(".css")) else { continue };
        let path = resolve(base, &href);
        let css = files.entry(path).or_insert_with_key(|path| doc.get_resource_by_path(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default());
        sheet.add(css);
    }
    for inline in html.split("<style").skip(1).filter_map(|rest| rest.split_once('>')) {
        sheet.add(inline.1.split("</style").next().unwrap_or_default());
    }
    sheet
}

/// Books set their body text at any size ("10pt", "0.8em"); the reader's own
/// size setting decides that, so the size most text has becomes 1.
fn make_common_size_normal(chapters: &mut [Chapter]) {
    const STEPS_PER_EM: f32 = 100.0;
    let mut characters_at: HashMap<u32, usize> = HashMap::new();
    for run in chapters.iter().flat_map(|chapter| &chapter.blocks).flat_map(|block| &block.runs) {
        *characters_at.entry((run.style.size * STEPS_PER_EM).round() as u32).or_default() += run.text.len();
    }
    let Some((&common, _)) = characters_at.iter().max_by_key(|(size, characters)| (**characters, **size)) else { return };
    let normal = (common as f32 / STEPS_PER_EM).max(1.0 / STEPS_PER_EM);
    if normal == 1.0 {
        return;
    }
    for block in chapters.iter_mut().flat_map(|chapter| &mut chapter.blocks) {
        block.runs.iter_mut().for_each(|run| run.style.size /= normal);
        let style = &mut block.style;
        (style.left, style.right) = (style.left / normal, style.right / normal);
        for length in [&mut style.indent, &mut style.above, &mut style.below].into_iter().flatten() {
            *length /= normal;
        }
    }
}

/// Whether body text is justified is the reader's setting. Only where a book
/// sets most text justified does flush left mean something (a list, a poem).
fn leave_common_alignment_to_reader(chapters: &mut [Chapter]) {
    let (mut flush_left, mut all) = (0, 0);
    for block in chapters.iter().flat_map(|chapter| &chapter.blocks) {
        let characters: usize = block.runs.iter().map(|run| run.text.len()).sum();
        all += characters;
        flush_left += if block.style.align == Some(TextAlign::Left) { characters } else { 0 };
    }
    let mostly_flush_left = flush_left * 2 > all;
    for block in chapters.iter_mut().flat_map(|chapter| &mut chapter.blocks) {
        let by_setting = block.style.align == Some(TextAlign::Justify) || (mostly_flush_left && block.style.align == Some(TextAlign::Left));
        if by_setting {
            block.style.align = None;
        }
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
    parse_chapter(html, Some(Stylesheet::default())).blocks
}

/// A chapter's blocks; `BlockKind::Image(i)` points into `image_sources` until
/// `attach_images` maps it into the book.
struct ParsedChapter {
    blocks: Vec<Block>,
    image_sources: Vec<String>,
}

/// Without `styles`, as `Typesetting::Plain`.
fn parse_chapter(html: &str, styles: Option<Stylesheet>) -> ParsedChapter {
    let mut parser = HtmlParser { styles, ..HtmlParser::default() };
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

/// How text looks at some point in a chapter; elements inherit it.
#[derive(Debug, Clone, Default)]
struct Look {
    run: RunStyle,
    align: Option<TextAlign>,
    left: f32,
    right: f32,
    indent: Option<f32>,
}

/// An open element.
struct Element {
    names: Names,
    look: Look,
    below: Option<f32>,
    /// How many blocks there were when it opened.
    blocks_before: usize,
    /// For lists: the number of the item last opened, and whether items are marked.
    items: usize,
    unmarked: bool,
}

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
    /// The book's styles; `None` for `Typesetting::Plain`.
    styles: Option<Stylesheet>,
    open: Vec<Element>,
    /// The look where the block being read began.
    block_look: Option<Look>,
    /// The space the elements opened since the last block ask for above the next.
    above: Option<f32>,
    /// Line breaks since the last text.
    breaks: usize,
    marker: Option<String>,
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
        // Blocks end at the same tags whether or not the book is styled, before
        // the look changes for what follows.
        self.split_blocks(&name, raw, closing, self_closing);
        if self.styles.is_some() && self.skip_depth == 0 {
            if closing {
                self.close(&name);
            } else if !self_closing && !VOID_TAGS.contains(&name.as_str()) {
                self.open(name, raw);
            }
        }
    }

    fn split_blocks(&mut self, name: &str, raw: &str, closing: bool, self_closing: bool) {
        match name {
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
            "br" => self.line_break(),
            "hr" => {
                self.finish_block();
                self.blocks.push(Block { kind: BlockKind::Separator, runs: Vec::new(), style: BlockStyle::default() });
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.finish_block();
                if !closing {
                    self.kind = Some(BlockKind::Heading(heading_level(name)));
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
                    let style = self.block_style();
                    self.blocks.push(Block { kind: BlockKind::Image(self.image_sources.len()), runs: Vec::new(), style });
                    self.image_sources.push(source);
                }
            }
            _ => {}
        }
    }

    /// Ends the line but, in a styled book, not the title or paragraph it is in.
    fn line_break(&mut self) {
        let kind = self.kind;
        self.finish_block();
        if self.styles.is_some() {
            self.kind = kind;
            self.breaks += 1;
        }
    }

    fn look(&self) -> Look {
        self.open.last().map(|element| element.look.clone()).unwrap_or_default()
    }

    fn open(&mut self, tag: String, raw: &str) {
        // `<p>` and `<li>` may be left open; the next one ends them.
        if let Some(unclosed) = self.unclosed(&tag) {
            self.open.truncate(unclosed);
        }
        let classes = attribute(raw, "class").map(|classes| classes.split_whitespace().map(str::to_owned).collect()).unwrap_or_default();
        let names = Names { tag, classes };
        let sheet = self.styles.as_ref().expect("only styled books open elements");
        let mut declared = sheet.declared(&names, self.open.iter().map(|element| &element.names));
        if let Some(own) = attribute(raw, "style") {
            declared.read(&own);
        }
        let is_block = BLOCK_TAGS.contains(&names.tag.as_str());
        let mut look = self.look();
        let size = restyle(&mut look.run, &names.tag, &declared);
        let (mut above, mut below) = (None, None);
        // The page's own margins are the reader's to set.
        if is_block {
            self.breaks = 0;
            reshape(&mut look, &names.tag, &declared, size);
            let quote = (names.tag == "blockquote").then_some(QUOTE_GAP);
            above = declared.above.map(|length| length.of(size).clamp(0.0, MAX_GAP)).or(quote);
            below = declared.below.map(|length| length.of(size).clamp(0.0, MAX_GAP)).or(quote);
        } else if names.tag == "body" || names.tag == "html" {
            (look.align, look.indent) = (declared.align.or(look.align), declared.indent.map(|length| length.of(size)).or(look.indent));
        }
        self.above = larger(self.above, above);
        if names.tag == "li" {
            self.marker = self.next_marker(&declared);
        }
        let unmarked = declared.unmarked_list.unwrap_or_else(|| self.open.last().is_some_and(|element| element.unmarked));
        self.open.push(Element { names, look, below, blocks_before: self.blocks.len(), items: 0, unmarked });
    }

    fn unclosed(&self, tag: &str) -> Option<usize> {
        let ends_it: &[&str] = match tag {
            "p" => &BLOCK_TAGS,
            "li" => &["ul", "ol"],
            _ => return None,
        };
        let last = self.open.iter().rposition(|element| element.names.tag == tag)?;
        let inside = &self.open[last + 1..];
        (!inside.iter().any(|element| ends_it.contains(&element.names.tag.as_str()))).then_some(last)
    }

    /// The bullet or number for the list item being opened.
    fn next_marker(&mut self, item: &Declared) -> Option<String> {
        let list = self.open.iter_mut().rev().find(|element| matches!(element.names.tag.as_str(), "ul" | "ol"))?;
        list.items += 1;
        if item.unmarked_list.unwrap_or(list.unmarked) {
            return None;
        }
        Some(if list.names.tag == "ol" { format!("{}.", list.items) } else { BULLET.to_owned() })
    }

    fn close(&mut self, tag: &str) {
        let Some(index) = self.open.iter().rposition(|element| element.names.tag == tag) else { return };
        let element = &self.open[index];
        if self.blocks.len() > element.blocks_before {
            if let Some(last) = self.blocks.last_mut() {
                last.style.below = larger(last.style.below, element.below);
            }
        }
        if BLOCK_TAGS.contains(&tag) {
            self.breaks = 0;
        }
        self.open.truncate(index);
    }

    /// The shape of the block ending here.
    fn block_style(&mut self) -> BlockStyle {
        if self.styles.is_none() {
            return BlockStyle::default();
        }
        let Look { align, left, right, indent, .. } = self.block_look.take().unwrap_or_else(|| self.look());
        let continued = self.breaks > 0;
        // One break ends the line; each one more leaves a gap.
        let gap = self.breaks.checked_sub(2).map(|_| (self.breaks - 1) as f32 * LINE_BREAK_GAP);
        self.breaks = 0;
        let above = larger(self.above.take(), gap);
        BlockStyle { align, left, right, indent, above, below: None, continued, marker: self.marker.take() }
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
            if !has_text {
                self.block_look = Some(self.look());
            }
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
        if self.styles.is_some() {
            return self.open.last().map(|element| element.look.run).unwrap_or_default();
        }
        let bold = self.bold_depth > 0;
        RunStyle { bold, italic: !bold && self.italic_depth > 0, ..RunStyle::default() }
    }

    fn finish_block(&mut self) {
        let runs: Vec<Run> = std::mem::take(&mut self.runs).into_iter().filter(|r| !r.text.is_empty()).collect();
        let kind = self.kind.take().unwrap_or(BlockKind::Paragraph);
        self.pending_space = false;
        if !runs.is_empty() {
            let mut style = self.block_style();
            // Some books type their bullets and numbers out.
            if runs[0].text.starts_with(|c: char| !c.is_alphabetic() && !OPENING_QUOTES.contains(&c)) {
                style.marker = None;
            }
            self.blocks.push(Block { kind, runs, style });
        }
    }
}

/// Tags without an end tag.
const VOID_TAGS: [&str; 11] = ["br", "hr", "img", "image", "input", "meta", "link", "col", "wbr", "source", "area"];
/// Elements whose margins shape the page.
const BLOCK_TAGS: [&str; 26] = [
    "p", "div", "li", "blockquote", "section", "article", "aside", "header", "footer", "main", "nav", "center", "pre", "figure", "figcaption", "ul", "ol", "dl", "dt", "dd", "h1", "h2", "h3", "h4", "h5", "h6",
];
const BULLET: &str = "•";
const OPENING_QUOTES: [char; 6] = ['"', '\'', '“', '‘', '(', '['];
/// In ems: how far quotes and lists are set in, and the space around quotes.
const QUOTE_MARGIN: f32 = 2.0;
const QUOTE_GAP: f32 = 1.0;
const LIST_MARGIN: f32 = 1.6;
const LINE_BREAK_GAP: f32 = 0.7;
/// Books made for tall pages drop their titles further than reads well here.
const MAX_GAP: f32 = 4.0;
const SMALL_SIZE: f32 = 0.83;
const BIG_SIZE: f32 = 1.2;
/// Text never gets smaller or larger than this, however elements nest.
const SIZE_RANGE: (f32, f32) = (0.5, 2.4);

fn heading_level(name: &str) -> u8 {
    name[1..].parse().unwrap_or(1)
}

/// How much larger than the text a heading is.
pub fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.6,
        2 => 1.4,
        3 => 1.2,
        _ => 1.1,
    }
}

fn larger(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        _ => a.or(b),
    }
}

/// Applies an element's text styles; returns its text size.
fn restyle(run: &mut RunStyle, tag: &str, declared: &Declared) -> f32 {
    let inherited = run.size;
    match tag {
        "b" | "strong" | "th" => run.bold = true,
        "i" | "em" | "cite" | "dfn" | "var" => run.italic = true,
        "small" => run.size *= SMALL_SIZE,
        "big" => run.size *= BIG_SIZE,
        "sup" => run.shift = Shift::Super,
        "sub" => run.shift = Shift::Sub,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            run.bold = true;
            run.size *= heading_scale(heading_level(tag));
        }
        _ => {}
    }
    run.italic = declared.italic.unwrap_or(run.italic);
    run.bold = declared.bold.unwrap_or(run.bold);
    run.caps = declared.caps.unwrap_or(run.caps);
    // On blocks and table cells it means something else, and on a footnote
    // mark the tag already says which way it goes.
    if tag == "span" || tag == "a" {
        run.shift = declared.shift.unwrap_or(run.shift);
    }
    if let Some(size) = declared.size {
        run.size = size.of(inherited);
    }
    run.size = run.size.clamp(SIZE_RANGE.0, SIZE_RANGE.1);
    run.size
}

/// Applies a block element's margins, indent and alignment.
fn reshape(look: &mut Look, tag: &str, declared: &Declared, size: f32) {
    let (left, right) = match tag {
        "blockquote" => (QUOTE_MARGIN, QUOTE_MARGIN),
        "ul" | "ol" => (LIST_MARGIN, 0.0),
        "dd" => (QUOTE_MARGIN, 0.0),
        _ => (0.0, 0.0),
    };
    let side = |margin: Option<super::css::Measure>, padding: Option<super::css::Measure>, usual: f32| {
        if margin.is_none() && padding.is_none() {
            return usual;
        }
        [margin, padding].into_iter().flatten().map(|length| length.of(size)).sum::<f32>().max(0.0)
    };
    look.left += side(declared.margin_left, declared.padding_left, left);
    look.right += side(declared.margin_right, declared.padding_right, right);
    look.align = if tag == "center" { Some(TextAlign::Center) } else { declared.align.or(look.align) };
    look.indent = declared.indent.map(|length| length.of(size)).or(look.indent);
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
        assert!(blocks[1].runs.iter().any(|r| r.style.bold && r.text.contains("bold")));
        assert_eq!(blocks[2].text(), "Second");
    }

    #[test]
    fn contents_fall_back_to_chapter_headings() {
        let heading = Block { kind: BlockKind::Heading(1), runs: vec![Run { text: "The Archive".into(), style: RunStyle::default() }], style: BlockStyle::default() };
        let paragraph = Block { kind: BlockKind::Paragraph, runs: vec![Run { text: "Text".into(), style: RunStyle::default() }], style: BlockStyle::default() };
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
            None,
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

    const QUOTING_CHAPTER: &str = "<body><h3 class=\"title\"><span class=\"small\">CHAPTER ONE</span><br/><br/>The Heroic</h3>\
        <p class=\"quote\">I drink <span class=\"it\">not</span> from joy.</p><p class=\"by\">—Omar</p>\
        <p>Heroism.<sup><a href=\"n\">1</a></sup> Water is H<sub>2</sub>O.<p>Unclosed<ul><li>One</li><li>• Two</li></ul><blockquote><p>Said</p></blockquote></body>";
    const QUOTING_STYLES: &str = ".title { text-align: right; margin-top: 3em; margin-bottom: 1.5em; font-size: 1.5em } .small { font-size: .8em }
        .quote { margin-left: 2em; font-size: .9em; text-indent: 0 } .it { font-style: italic } .by { text-align: right }";

    fn styled(html: &str, css: &str) -> Vec<Block> {
        let mut sheet = Stylesheet::default();
        sheet.add(css);
        parse_chapter(html, Some(sheet)).blocks
    }

    #[test]
    fn a_books_styles_shape_its_titles_quotes_and_footnote_marks() {
        let blocks = styled(QUOTING_CHAPTER, QUOTING_STYLES);
        let (number, title, quote) = (&blocks[0], &blocks[1], &blocks[2]);
        assert!(matches!((number.kind, title.kind), (BlockKind::Heading(3), BlockKind::Heading(3))), "a line break doesn't end the title");
        assert!(title.style.continued && title.runs[0].style.bold);
        assert_eq!((title.style.align, title.runs[0].style.size), (Some(TextAlign::Right), 1.5));
        assert!((number.runs[0].style.size - 1.2).abs() < 0.001);
        assert_eq!((number.style.above, number.style.below, title.style.below), (Some(MAX_GAP), None, Some(2.25)));
        assert!((quote.style.left - 1.8).abs() < 0.001);
        assert_eq!(quote.runs.iter().map(|run| run.style.italic).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(blocks[3].style.align, Some(TextAlign::Right));
        let shifts: Vec<_> = blocks[4].runs.iter().map(|run| (run.text.as_str(), run.style.shift)).collect();
        assert_eq!(shifts, [("Heroism.", Shift::None), ("1", Shift::Super), (" Water is H", Shift::None), ("2", Shift::Sub), ("O.", Shift::None)]);
        assert_eq!(blocks[5].style.left, 0.0, "an unclosed paragraph ends at the next");
        assert_eq!((blocks[6].style.marker.as_deref(), blocks[7].style.marker.as_deref()), (Some(BULLET), None));
        assert_eq!((blocks[8].style.left, blocks[8].style.above), (QUOTE_MARGIN, Some(QUOTE_GAP)));
    }

    #[test]
    fn styles_never_move_a_position() {
        let texts = |blocks: &[Block]| blocks.iter().map(Block::text).collect::<Vec<_>>();
        let plain = parse_chapter(QUOTING_CHAPTER, None).blocks;
        assert_eq!(texts(&plain), texts(&styled(QUOTING_CHAPTER, QUOTING_STYLES)));
        assert!(plain.iter().all(|block| block.style == BlockStyle::default()));
    }

    #[test]
    fn the_size_most_text_has_is_the_normal_one() {
        let blocks = styled("<p>Most of the book is this size.</p><h1>Title</h1>", "body, p { font-size: 0.8em } h1 { font-size: 1.6em }");
        let mut chapters = vec![Chapter { blocks }];
        make_common_size_normal(&mut chapters);
        assert_eq!(chapters[0].blocks[0].runs[0].style.size, 1.0);
        assert_eq!(chapters[0].blocks[1].runs[0].style.size, 2.0);
    }

    #[test]
    fn skips_script_and_style_content() {
        let blocks = html_to_blocks("<style>p{}</style><p>Visible</p><script>var x;</script>");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text(), "Visible");
    }
}
