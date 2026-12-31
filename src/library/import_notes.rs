//! Copies the stock app's handwriting into Marginalia (`marginalia --import-notes`).
//!
//! They go in the "Old notes" folder, inside the stock folders they were in.
//! Notebooks become Marginalia notebooks, every page and stroke, kept in
//! Marginalia's own folder: the stock files are only read. Stock pages scroll on
//! as far as you write, so a long one becomes several pages, cut between lines
//! of writing. Handwriting on PDFs becomes notes on the same PDF. An ebook
//! reflows here, so its handwriting goes on the fixed-page PDF the stock app
//! made of it, listed beside the ebook as "… (my notes)".
//!
//! Running it again adds what is new and refreshes what changed on the stock
//! side, except documents opened or written on in Marginalia since: those stay.

use super::model::{now_seconds, StockOrigin, EPUB_EXTENSION, PDF_EXTENSION};
use super::stock::{self, FolderMirror, Item};
use super::stock_ink::{StockId, StockLine, StockPage, StockText, TEXT_END, TEXT_START};
use super::{BookAnnotations, DocumentKind, ItemId, Library, NotebookContent, Page, Store, Template, TextItem};
use crate::config::{SCREEN_DPI, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::ink::{Author, InkTool, Stroke, StrokePoint};
use crate::library::model::Ruling;
use crate::pdf::PdfFile;
use crate::reader::Position;
use anyhow::Context;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const PAGE_WIDTH: f32 = SCREEN_WIDTH as f32;
const PAGE_HEIGHT: f32 = SCREEN_HEIGHT as f32;
/// Ink this little past the edge stays there rather than shrinking the page.
const EDGE_TOLERANCE: f32 = 16.0;
/// Where a long page may be cut: in its last part, at the lowest gap between
/// lines of writing at least this tall.
const EARLIEST_CUT: f32 = 0.6;
const MIN_LINE_GAP: f32 = 14.0;
/// Room above the writing on a continued page, clear of the clock and page number.
const CONTINUED_TOP_ROOM: f32 = 90.0;
/// Handwritten pages added between a book's pages become a notebook of their own.
const ADDED_PAGES_SUFFIX: &str = " (added pages)";
const MY_NOTES_SUFFIX: &str = " (my notes)";
const POINTS_PER_INCH: f32 = 72.0;
const MILLIS_PER_SECOND: u64 = 1000;

// The stock app's pens and colours, by their numbers in page files.
const PENCIL_TOOLS: [u32; 4] = [1, 7, 13, 14];
const BALLPOINT_TOOLS: [u32; 2] = [2, 15];
const FINELINER_TOOLS: [u32; 2] = [4, 17];
const HIGHLIGHTER_TOOLS: [u32; 3] = [5, 18, 23];
const ERASER_TOOLS: [u32; 2] = [6, 8];
const GRAY_COLOR: u32 = 1;
const WHITE_COLOR: u32 = 2;

/// Typed text, laid out as the stock app does closely enough to keep ink beside it.
const TEXT_SIZE: f32 = 40.0;
const TEXT_LINE_HEIGHT: f32 = 70.0;
const TEXT_AVERAGE_CHAR_WIDTH: f32 = 0.5 * TEXT_SIZE;

#[derive(Debug, Default)]
pub struct Report {
    pub notebooks: usize,
    pub notebook_pages: usize,
    pub books: usize,
    pub book_pages: usize,
    pub strokes: usize,
    pub unchanged: usize,
    /// Changed on the stock side but opened here since, so left alone.
    pub kept: Vec<String>,
    pub problems: Vec<String>,
}

pub fn run(store: &Store, library: &mut Library, stock_dir: &Path) -> Report {
    let items = stock::read_items(stock_dir);
    let mut import = Import { store, stock_dir, folders: FolderMirror::for_old_notes(library), library, report: Report::default() };
    let mut uuids: Vec<&String> = items.keys().filter(|uuid| !items[*uuid].is_folder && !stock::is_trashed(&items, uuid)).collect();
    uuids.sort();
    for uuid in uuids {
        let item = &items[uuid];
        if let Err(error) = import.document(&items, uuid, item) {
            import.report.problems.push(format!("{}: {error:#}", item.name));
        }
    }
    import.report
}

struct Import<'a> {
    store: &'a Store,
    library: &'a mut Library,
    stock_dir: &'a Path,
    folders: FolderMirror,
    report: Report,
}

/// One page listed in a document's `.content` file.
#[derive(Clone)]
struct PageEntry {
    id: String,
    template: String,
    /// For books: the PDF page it shows; `None` for a blank page added between.
    pdf_page: Option<usize>,
}

impl Import<'_> {
    fn document(&mut self, items: &HashMap<String, Item>, uuid: &str, item: &Item) -> anyhow::Result<()> {
        let content_file = self.stock_dir.join(format!("{uuid}.content"));
        if !content_file.is_file() || !self.stock_dir.join(uuid).is_dir() {
            return Ok(()); // nothing written in it
        }
        let content: Value = serde_json::from_str(&std::fs::read_to_string(&content_file)?).context("reading its page list")?;
        let pages = page_entries(&content);
        let is_book = matches!(content["fileType"].as_str(), Some(EPUB_EXTENSION | PDF_EXTENSION));
        let known = self.library.documents.iter().find(|d| d.stock.as_ref().is_some_and(|s| s.id == uuid));
        if let Some((known, origin)) = known.and_then(|d| Some((d, d.stock.as_ref()?))) {
            if origin.modified == item.modified {
                self.report.unchanged += 1;
                return Ok(());
            }
            if known.modified > origin.imported_at {
                self.report.kept.push(item.name.clone());
                return Ok(());
            }
        }
        let known = known.map(|d| d.id.clone());
        let id = if is_book { self.book(items, uuid, item, &pages, known)? } else { Some(self.notebook(items, uuid, item, &item.name, &pages, known)?) };
        if let Some(document) = id.and_then(|id| self.library.document_mut(&id)) {
            document.stock = Some(StockOrigin { id: uuid.to_owned(), modified: item.modified, imported_at: now_seconds() });
        }
        Ok(())
    }

    fn read_page(&mut self, uuid: &str, name: &str, page: &PageEntry) -> Option<StockPage> {
        let file = self.stock_dir.join(uuid).join(format!("{}.rm", page.id));
        if !file.is_file() {
            return None; // a page never written on
        }
        let read = std::fs::read(&file).map_err(anyhow::Error::from).and_then(|bytes| StockPage::parse(&bytes));
        read.map_err(|error| self.report.problems.push(format!("{name}, page {}: {error:#}", page.id))).ok()
    }

    fn notebook(&mut self, items: &HashMap<String, Item>, uuid: &str, item: &Item, name: &str, pages: &[PageEntry], known: Option<ItemId>) -> anyhow::Result<ItemId> {
        let parent = self.folders.mirror(self.library, items, &item.parent);
        let id = known.unwrap_or_else(|| self.library.create_document(name, DocumentKind::Notebook, Some(parent)));
        let mut content = NotebookContent::default();
        let mut ink = Vec::new();
        for entry in pages {
            let page = self.read_page(uuid, &item.name, entry).unwrap_or_default();
            for (page, strokes) in notebook_pages(&page, &entry.template) {
                content.pages.push(page);
                ink.push(strokes);
            }
        }
        if content.pages.is_empty() {
            content = NotebookContent::with_one_page(Template::Blank);
        }
        self.report.strokes += ink.iter().map(Vec::len).sum::<usize>();
        self.report.notebooks += 1;
        self.report.notebook_pages += content.pages.len();
        self.store.save_imported_notebook(&id, &mut content, &ink)?;
        if let Some(document) = self.library.document_mut(&id) {
            document.name = name.to_owned();
            document.created = item.created / MILLIS_PER_SECOND;
            document.modified = item.modified / MILLIS_PER_SECOND;
            // Open where the writing left off, as the newest page is usually last.
            document.last_page = content.pages.len() - 1;
        }
        Ok(id)
    }

    /// Pages of paper added to a book, as a notebook beside it.
    fn added_pages(&mut self, items: &HashMap<String, Item>, uuid: &str, item: &Item, pages: &[PageEntry]) -> anyhow::Result<()> {
        let origin = StockOrigin { id: format!("{uuid}{ADDED_PAGES_SUFFIX}"), modified: item.modified, imported_at: now_seconds() };
        let known = self.library.documents.iter().find(|d| d.stock.as_ref().is_some_and(|s| s.id == origin.id));
        if known.is_some_and(|d| d.stock.as_ref().is_some_and(|s| d.modified > s.imported_at)) {
            return Ok(()); // written on here since
        }
        let known = known.map(|d| d.id.clone());
        let id = self.notebook(items, uuid, item, &format!("{}{ADDED_PAGES_SUFFIX}", item.name), pages, known)?;
        if let Some(document) = self.library.document_mut(&id) {
            document.stock = Some(origin);
        }
        Ok(())
    }

    /// Handwriting on a book's pages. `None` if there is none.
    fn book(&mut self, items: &HashMap<String, Item>, uuid: &str, item: &Item, pages: &[PageEntry], known: Option<ItemId>) -> anyhow::Result<Option<ItemId>> {
        let written: Vec<(&PageEntry, StockPage)> = pages.iter().filter_map(|entry| Some((entry, self.read_page(uuid, &item.name, entry)?))).collect();
        let written: Vec<_> = written.into_iter().filter(|(_, page)| page.placed_lines(|_| 0.0).iter().any(is_visible)).collect();
        let (written, added): (Vec<_>, Vec<_>) = written.into_iter().partition(|(entry, _)| entry.pdf_page.is_some());
        if !added.is_empty() {
            let added: Vec<PageEntry> = added.into_iter().map(|(entry, _)| entry.clone()).collect();
            self.added_pages(items, uuid, item, &added)?;
        }
        if written.is_empty() {
            return Ok(None);
        }
        let file = self.stock_dir.join(format!("{uuid}.{PDF_EXTENSION}"));
        let pdf = PdfFile::open(&file)?;
        let mut annotations = BookAnnotations::default();
        for (entry, page) in &written {
            let Some((index, size)) = entry.pdf_page.and_then(|index| Some((index, pdf.page_size(index)?))) else {
                self.report.problems.push(format!("{}: handwriting on a page the PDF doesn't have was not copied", item.name));
                continue;
            };
            for stroke in page.placed_lines(|_| 0.0).iter().filter(|line| is_visible(line)).map(|line| to_stroke(line, &on_pdf_page(size))) {
                annotations.add(Position::chapter_start(index), stroke);
                self.report.strokes += 1;
            }
            self.report.book_pages += 1;
        }
        let kind = DocumentKind::Pdf { file };
        let listed = known.or_else(|| self.library.documents.iter().find(|d| d.kind == kind).map(|d| d.id.clone()));
        let id = match listed {
            Some(id) => id,
            None => {
                let parent = self.folders.mirror(self.library, items, &item.parent);
                let id = self.library.create_document(&format!("{}{MY_NOTES_SUFFIX}", item.name), kind, Some(parent));
                if let Some(document) = self.library.document_mut(&id) {
                    document.created = item.created / MILLIS_PER_SECOND;
                    document.modified = item.modified / MILLIS_PER_SECOND;
                    document.position = annotations.pages.first().map(|page| page.anchor);
                }
                id
            }
        };
        let already_noted = self.library.document(&id).is_some_and(|d| d.stock.is_none()) && !self.store.load_annotations(&id).pages.is_empty();
        if already_noted {
            self.report.kept.push(item.name.clone());
            return Ok(None);
        }
        self.store.save_annotations(&id, &annotations)?;
        self.report.books += 1;
        Ok(Some(id))
    }
}

/// The pages in order. Newer documents list them under `cPages` (deleted pages
/// included), older ones as plain ids beside a map to the PDF's pages.
fn page_entries(content: &Value) -> Vec<PageEntry> {
    let entry = |id: &Value, template: &Value, pdf_page: Option<i64>| {
        Some(PageEntry { id: id.as_str()?.to_owned(), template: template.as_str().unwrap_or_default().to_owned(), pdf_page: pdf_page.and_then(|page| usize::try_from(page).ok()) })
    };
    if let Some(pages) = content["cPages"]["pages"].as_array() {
        // Ids like "ba" < "bb" < "bbn" give the order.
        let mut pages: Vec<&Value> = pages.iter().filter(|page| page["deleted"].is_null()).collect();
        pages.sort_by_key(|page| page["idx"]["value"].as_str().unwrap_or_default());
        return pages.iter().filter_map(|page| entry(&page["id"], &page["template"]["value"], page["redir"]["value"].as_i64())).collect();
    }
    let map = content["redirectionPageMap"].as_array();
    let pages = content["pages"].as_array().map(Vec::as_slice).unwrap_or_default();
    let shown = |index: usize| map.map_or(Some(index as i64), |map| map.get(index)?.as_i64());
    pages.iter().enumerate().filter_map(|(index, id)| entry(id, &Value::Null, shown(index))).collect()
}

/// Where a stock page's coordinates land on a Marginalia page.
struct Placement {
    scale: f32,
    /// Added after scaling.
    x: f32,
    y: f32,
}

impl Placement {
    fn down(&self, y: f32) -> f32 {
        y * self.scale + self.y
    }
}

/// The stock app shows a PDF at its printed size, centred, from the top;
/// Marginalia fits it to the screen, centred both ways.
fn on_pdf_page((width, height): (f32, f32)) -> Placement {
    let fitted = (PAGE_WIDTH / width).min(PAGE_HEIGHT / height);
    let scale = fitted / (SCREEN_DPI as f32 / POINTS_PER_INCH);
    Placement { scale, x: PAGE_WIDTH / 2.0, y: (PAGE_HEIGHT - height * fitted) / 2.0 }
}

/// White ink only covers other ink, and eraser strokes have already erased.
fn is_visible(line: &StockLine) -> bool {
    !line.points.is_empty() && line.color != WHITE_COLOR && !ERASER_TOOLS.contains(&line.tool)
}

fn to_stroke(line: &StockLine, placement: &Placement) -> Stroke {
    let tool = match line.tool {
        tool if HIGHLIGHTER_TOOLS.contains(&tool) => InkTool::Highlighter,
        tool if PENCIL_TOOLS.contains(&tool) => InkTool::Pencil,
        _ if line.color == GRAY_COLOR => InkTool::Pencil,
        tool if FINELINER_TOOLS.contains(&tool) => InkTool::Fineliner,
        tool if BALLPOINT_TOOLS.contains(&tool) => InkTool::Ballpoint,
        _ => InkTool::Marker,
    };
    let width = line.points.iter().map(|p| p.width).sum::<f32>() / line.points.len() as f32 * placement.scale;
    let mut stroke = Stroke { tool, width, points: Vec::with_capacity(line.points.len()), author: Author::User };
    for point in &line.points {
        let pressure = stroke.pressure_for_width(point.width * placement.scale);
        stroke.points.push(StrokePoint { x: point.x * placement.scale + placement.x, y: placement.down(point.y), pressure });
    }
    stroke
}

/// A stock page as Marginalia pages: shrunk only if it is wider than the
/// screen, and split where it is longer.
fn notebook_pages(page: &StockPage, template: &str) -> Vec<(Page, Vec<Stroke>)> {
    let paragraphs = page.text.as_ref().map(layout_text);
    let character_y = |id| paragraphs.as_ref().map_or(0.0, |p| p.character_y(id));
    let lines: Vec<StockLine> = page.placed_lines(character_y).into_iter().filter(is_visible).collect();
    let placement = fit_width(&lines);
    let strokes: Vec<Stroke> = lines.iter().map(|line| to_stroke(line, &placement)).collect();
    let texts: Vec<TextItem> = paragraphs.map(|p| p.items).unwrap_or_default().into_iter().map(|item| place_text(item, &placement)).collect();
    let extent = |stroke: &Stroke| {
        let ys = stroke.points.iter().map(|p| p.y);
        (ys.clone().fold(f32::MAX, f32::min), ys.fold(f32::MIN, f32::max))
    };
    let mut extents: Vec<(f32, f32)> = strokes.iter().map(extent).collect();
    extents.extend(texts.iter().map(|text| (text.y, text.y + text_height(text))));
    let cuts = page_cuts(&mut extents);
    let tops: Vec<f32> = cuts.iter().map(|cut| if *cut > 0.0 { cut - CONTINUED_TOP_ROOM } else { 0.0 }).collect();
    let mut pages: Vec<(Page, Vec<Stroke>)> = tops.iter().map(|top| (blank_page(template, &placement, *top), Vec::new())).collect();
    let page_of = |middle: f32| cuts.partition_point(|cut| *cut <= middle).saturating_sub(1);
    for mut stroke in strokes {
        let (top, bottom) = extent(&stroke);
        let index = page_of((top + bottom) / 2.0);
        stroke.translate(0.0, -tops[index]);
        pages[index].1.push(stroke);
    }
    for mut text in texts {
        let index = page_of(text.y);
        text.y -= tops[index];
        pages[index].0.texts.push(text);
    }
    pages
}

fn fit_width(lines: &[StockLine]) -> Placement {
    let half = PAGE_WIDTH / 2.0;
    let points = || lines.iter().flat_map(|line| &line.points);
    let (mut left, mut right) = points().fold((-half, half), |(left, right), p| (left.min(p.x), right.max(p.x)));
    if left > -half - EDGE_TOLERANCE {
        left = -half;
    }
    if right < half + EDGE_TOLERANCE {
        right = half;
    }
    let top = points().fold(0.0_f32, |top, p| top.min(p.y));
    let scale = PAGE_WIDTH / (right - left);
    Placement { scale, x: -left * scale, y: -top * scale }
}

/// Where each page's writing starts, given the top and bottom of everything on it.
fn page_cuts(extents: &mut [(f32, f32)]) -> Vec<f32> {
    extents.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end = extents.iter().fold(0.0_f32, |end, (_, bottom)| end.max(*bottom));
    let mut cuts = vec![0.0];
    let mut room = PAGE_HEIGHT;
    while let Some(top) = cuts.last().copied().filter(|top| end > top + room + EDGE_TOLERANCE) {
        cuts.push(next_cut(extents, top, room));
        room = PAGE_HEIGHT - CONTINUED_TOP_ROOM;
    }
    cuts
}

/// The lowest good gap between lines of writing in the `room` below `top`,
/// or the end of that room if the writing leaves none.
fn next_cut(extents: &[(f32, f32)], top: f32, room: f32) -> f32 {
    let (earliest, latest) = (top + room * EARLIEST_CUT, top + room);
    let mut cut = None;
    let mut covered = top;
    for (start, end) in extents.iter().copied().chain([(f32::MAX, f32::MAX)]) {
        let gap_end = start.min(latest);
        if gap_end >= earliest && gap_end - covered.max(earliest) >= MIN_LINE_GAP {
            cut = Some((covered.max(earliest) + gap_end) / 2.0);
        }
        if start >= latest {
            break;
        }
        covered = covered.max(end);
    }
    cut.unwrap_or(latest)
}

/// A page with the stock template's lines where they were under the writing.
fn blank_page(template: &str, placement: &Placement, top: f32) -> Page {
    // First line (or grid origin) and spacing, from the stock template files.
    let (template, first, spacing) = match template.trim_start_matches("P ").trim_start_matches("LS ") {
        "Lined heading" => (Template::Lined, 287.0, 78.7),
        "Lines medium" => (Template::Lined, 177.8, 78.7),
        "Lines large" => (Template::Lined, 162.0, 97.0),
        "Checklist" => (Template::Lined, 325.0, 97.4),
        "Cornell" => (Template::Lined, 103.0, 76.4),
        "Grid large" => (Template::Grid, 0.0, 104.0),
        "Grid small" => (Template::Grid, 0.0, 52.0),
        "Grid bottom" => (Template::Grid, 1010.0, 78.3),
        "Dots S" => (Template::Dots, 0.0, 42.5),
        _ => return Page { template: Template::Blank, ..Page::default() },
    };
    let spacing = spacing * placement.scale;
    let first = placement.down(first) - top;
    let first = if first < 0.0 { first.rem_euclid(spacing) } else { first };
    Page { template, ruling: Some(Ruling { first, spacing }), ..Page::default() }
}

struct TextLayout {
    items: Vec<TextItem>,
    /// Each character with how far down the page its line is.
    lines: Vec<(StockId, f32)>,
    start: f32,
    end: f32,
}

impl TextLayout {
    fn character_y(&self, id: StockId) -> f32 {
        match id {
            TEXT_START => self.start,
            TEXT_END => self.end,
            id => self.lines.iter().find(|(character, _)| *character == id).map_or(self.end, |(_, y)| *y),
        }
    }
}

/// One text item per paragraph, wrapped by an estimate of the line length.
fn layout_text(text: &StockText) -> TextLayout {
    let mut layout = TextLayout { items: Vec::new(), lines: Vec::new(), start: text.y, end: text.y };
    let mut paragraph = String::new();
    let mut top = text.y;
    let flush = |paragraph: &mut String, top: f32, items: &mut Vec<TextItem>| {
        let item = TextItem { x: text.x, y: top, width: text.width, size: TEXT_SIZE, text: std::mem::take(paragraph), author: Author::User };
        let height = text_height(&item);
        if !item.text.trim().is_empty() {
            items.push(item);
        }
        height
    };
    for character in &text.chars {
        layout.lines.push((character.id, top));
        match character.value {
            Some('\n') => top += flush(&mut paragraph, top, &mut layout.items),
            Some(value) => paragraph.push(value),
            None => {}
        }
    }
    flush(&mut paragraph, top, &mut layout.items);
    layout.end = top;
    layout
}

fn text_height(item: &TextItem) -> f32 {
    let per_line = (item.width / (TEXT_AVERAGE_CHAR_WIDTH * item.size / TEXT_SIZE)).max(1.0);
    let lines = (item.text.chars().count() as f32 / per_line).ceil().max(1.0);
    lines * TEXT_LINE_HEIGHT * item.size / TEXT_SIZE
}

fn place_text(item: TextItem, placement: &Placement) -> TextItem {
    TextItem { x: item.x * placement.scale + placement.x, y: placement.down(item.y), width: item.width * placement.scale, size: item.size * placement.scale, ..item }
}

#[cfg(test)]
mod tests {
    use super::super::stock_ink::sample;
    use super::*;

    const NOTEBOOK: &str = r#"{"fileType":"notebook","cPages":{"pages":[
        {"id":"second","idx":{"value":"bb"},"template":{"value":"Blank"}},
        {"id":"gone","idx":{"value":"bab"},"deleted":{"value":1}},
        {"id":"first","idx":{"value":"ba"},"template":{"value":"P Lines medium"}}]}}"#;

    fn write_metadata(dir: &Path, modified: u64) {
        let json = format!(r#"{{"visibleName":"Journal","type":"DocumentType","parent":"","createdTime":"5000","lastModified":"{modified}"}}"#);
        std::fs::write(dir.join("n1.metadata"), json).unwrap();
    }

    #[test]
    fn copies_every_page_once_and_splits_long_ones_between_lines() {
        let root = std::env::temp_dir().join(format!("marginalia-import-test-{}", std::process::id()));
        let stock = root.join("stock");
        std::fs::create_dir_all(stock.join("n1")).unwrap();
        write_metadata(&stock, 9000);
        std::fs::write(stock.join("n1.content"), NOTEBOOK).unwrap();
        // Lines of writing 40 px tall, 100 px apart, down to y = 2940.
        let rows: Vec<Vec<(f32, f32)>> = (0..30).map(|row| vec![(-600.0, row as f32 * 100.0), (600.0, row as f32 * 100.0 + 40.0)]).collect();
        let rows: Vec<&[(f32, f32)]> = rows.iter().map(Vec::as_slice).collect();
        std::fs::write(stock.join("n1/first.rm"), sample::page(&rows)).unwrap();
        std::fs::write(stock.join("n1/second.rm"), sample::page(&[&[(0.0, 10.0)]])).unwrap();

        let store = Store::open(root.join("data")).unwrap();
        let mut library = Library::default();
        let report = run(&store, &mut library, &stock);
        assert_eq!((report.notebooks, report.notebook_pages, report.strokes), (1, 3, 31), "{report:?}");
        let id = library.documents[0].id.clone();
        assert_eq!(library.path_names(library.documents[0].parent.as_deref()), [stock::OLD_NOTES_FOLDER_NAME]);
        assert_eq!((library.documents[0].created, library.documents[0].modified), (5, 9));

        let mut content = store.load_notebook(&id).unwrap();
        for page in &mut content.pages {
            assert!(page.strokes.is_empty(), "ink is read page by page");
            store.load_page_ink(&id, page);
        }
        assert_eq!(content.pages.iter().map(|p| p.strokes.len()).collect::<Vec<_>>(), [19, 11, 1]);
        for point in content.pages.iter().flat_map(|p| &p.strokes).flat_map(|s| &s.points) {
            assert!((0.0..PAGE_WIDTH).contains(&point.x) && (0.0..PAGE_HEIGHT).contains(&point.y), "{point:?}");
        }

        // Writing on a page moves it into the JSON; the others stay in their files.
        content.pages[0].ink_file = None;
        store.save_notebook(&id, &content).unwrap();
        let saved = store.load_notebook(&id).unwrap();
        assert_eq!(saved.pages.iter().map(|p| p.strokes.len()).collect::<Vec<_>>(), [19, 0, 0]);

        assert_eq!(run(&store, &mut library, &stock).unchanged, 1, "a second run copies nothing");
        library.touch(&id);
        library.document_mut(&id).unwrap().modified += 10;
        write_metadata(&stock, 12_000);
        assert_eq!(run(&store, &mut library, &stock).kept, ["Journal"], "edited here: never overwritten");
        assert_eq!(library.documents.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}
