use crate::ink::{Author, Stroke};
use crate::reader::{Position, Typesetting};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const EPUB_EXTENSION: &str = "epub";
pub const PDF_EXTENSION: &str = "pdf";
use std::time::{SystemTime, UNIX_EPOCH};

pub type ItemId = String;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DocumentKind {
    Notebook,
    /// A fast-capture page; lives in "Quick notes" until filed into a folder.
    QuickNote,
    /// A canvas the AI can read and draw on, following handwritten instructions.
    AiNote,
    Ebook { file: PathBuf },
    /// A PDF: fixed pages you can write on, like a notebook's.
    Pdf { file: PathBuf },
    /// A tall page shared live with the computer (`marginalia --board`).
    Board,
    /// A coding agent's reply, typeset as a PDF by the agent hub on the computer
    /// (`tools/agents/hub`). Read and written on like a PDF; feedback goes back
    /// to the agent.
    AgentReply { file: PathBuf },
}

impl DocumentKind {
    pub fn label(&self) -> &'static str {
        match self {
            DocumentKind::Notebook => "Notebook",
            DocumentKind::QuickNote => "Quick note",
            DocumentKind::AiNote => "AI note",
            DocumentKind::Ebook { .. } => "Ebook",
            DocumentKind::Pdf { .. } => "PDF",
            DocumentKind::Board => "Board",
            DocumentKind::AgentReply { .. } => "Agent reply",
        }
    }

    pub fn has_pages(&self) -> bool {
        !matches!(self, DocumentKind::Ebook { .. })
    }

    /// The file behind a book (EPUB or PDF); notebooks have none.
    pub fn book_file(&self) -> Option<&Path> {
        match self {
            DocumentKind::Ebook { file } | DocumentKind::Pdf { file } | DocumentKind::AgentReply { file } => Some(file),
            _ => None,
        }
    }

    /// The kind for a book file, from its extension; `None` if Marginalia can't read it.
    pub fn for_book_file(file: &Path) -> Option<Self> {
        let extension = file.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            EPUB_EXTENSION => Some(DocumentKind::Ebook { file: file.to_owned() }),
            PDF_EXTENSION => Some(DocumentKind::Pdf { file: file.to_owned() }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: ItemId,
    pub name: String,
    pub parent: Option<ItemId>,
    /// For folders mirroring the stock reMarkable library: the stock folder's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentMeta {
    pub id: ItemId,
    pub name: String,
    pub kind: DocumentKind,
    pub parent: Option<ItemId>,
    pub created: u64,
    pub modified: u64,
    #[serde(default)]
    pub favorite: bool,
    /// Reading position for ebooks; survives font changes because it is a text
    /// position, not a page number.
    #[serde(default)]
    pub position: Option<Position>,
    #[serde(default)]
    pub last_page: usize,
    /// Ebooks: the page shown when the book was last closed, and the page
    /// count at that layout, for the library card.
    #[serde(default)]
    pub reading_progress: Option<ReadingProgress>,
    /// Arrived (an agent's reply) and not opened yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// Agent replies: the notes last sent back to the agent, so a second tap
    /// on Send doesn't send them twice, and whether the agent has them yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<SentFeedback>,
    /// Agent replies and the files they touched: which agent they came from,
    /// shown as its tool's icon beside the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentTag>,
    /// Copied from the stock app (`--import-notes`): from what, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock: Option<StockOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockOrigin {
    /// The stock document's uuid.
    pub id: String,
    /// The stock app's own modification time, in its milliseconds.
    pub modified: u64,
    /// Seconds since 1970.
    pub imported_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTag {
    /// "Marginalia", "Helper · jepa-2-0".
    pub name: String,
    /// The coding tool: "claude-code", "codex", "antigravity", "grok".
    pub tool: String,
    /// Set on an agent's latest reply while it is busy with its next one.
    #[serde(default)]
    pub working: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentFeedback {
    /// `feedback::ink_fingerprint` of the notes sent.
    pub ink: u64,
    /// Seconds since 1970.
    pub sent_at: u64,
    #[serde(default)]
    pub delivered_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingProgress {
    pub page: usize,
    pub pages: usize,
}

/// How the library lists documents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    /// Most recently read or edited first.
    #[default]
    Recent,
    Title,
    /// Newest first.
    Added,
}

impl SortOrder {
    pub fn label(self) -> &'static str {
        match self {
            SortOrder::Recent => "Recent",
            SortOrder::Title => "Title",
            SortOrder::Added => "Added",
        }
    }

    pub fn next(self) -> Self {
        match self {
            SortOrder::Recent => SortOrder::Title,
            SortOrder::Title => SortOrder::Added,
            SortOrder::Added => SortOrder::Recent,
        }
    }

    pub fn sort(self, documents: &mut [&DocumentMeta]) {
        match self {
            SortOrder::Recent => documents.sort_by_key(|d| std::cmp::Reverse(d.modified)),
            SortOrder::Title => documents.sort_by_cached_key(|d| d.name.to_lowercase()),
            SortOrder::Added => documents.sort_by_key(|d| std::cmp::Reverse(d.created)),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Library {
    pub folders: Vec<Folder>,
    pub documents: Vec<DocumentMeta>,
    #[serde(default)]
    next_id: u64,
    /// Reading settings shared by all books, like the stock reader.
    #[serde(default)]
    pub reader_settings: crate::reader::LayoutSettings,
    #[serde(default)]
    pub sort: SortOrder,
}

pub fn now_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// Name of the folder quick notes land in, created on first use.
pub const QUICK_NOTES_FOLDER: &str = "Quick notes";

impl Library {
    fn new_id(&mut self, prefix: &str) -> ItemId {
        self.next_id += 1;
        format!("{prefix}-{}-{}", now_seconds(), self.next_id)
    }

    pub fn create_folder(&mut self, name: &str, parent: Option<ItemId>) -> ItemId {
        let id = self.new_id("folder");
        self.folders.push(Folder { id: id.clone(), name: name.to_owned(), parent, stock_id: None });
        id
    }

    pub fn create_document(&mut self, name: &str, kind: DocumentKind, parent: Option<ItemId>) -> ItemId {
        let id = self.new_id("doc");
        let now = now_seconds();
        self.documents.push(DocumentMeta {
            id: id.clone(),
            name: name.to_owned(),
            kind,
            parent,
            created: now,
            modified: now,
            favorite: false,
            position: None,
            last_page: 0,
            reading_progress: None,
            unread: false,
            feedback: None,
            agent: None,
            stock: None,
        });
        id
    }

    pub fn quick_notes_folder(&mut self) -> ItemId {
        if let Some(folder) = self.folders.iter().find(|f| f.name == QUICK_NOTES_FOLDER && f.parent.is_none()) {
            return folder.id.clone();
        }
        self.create_folder(QUICK_NOTES_FOLDER, None)
    }

    /// Next free "<base> N" name among documents of the same kind.
    pub fn next_name(&self, base: &str) -> String {
        let count = self.documents.iter().filter(|d| d.name.starts_with(base)).count();
        format!("{base} {}", count + 1)
    }

    pub fn document(&self, id: &str) -> Option<&DocumentMeta> {
        self.documents.iter().find(|d| d.id == id)
    }

    pub fn document_mut(&mut self, id: &str) -> Option<&mut DocumentMeta> {
        self.documents.iter_mut().find(|d| d.id == id)
    }

    pub fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn subfolders(&self, parent: Option<&str>) -> Vec<&Folder> {
        let mut folders: Vec<&Folder> = self.folders.iter().filter(|f| f.parent.as_deref() == parent).collect();
        folders.sort_by_cached_key(|f| f.name.to_lowercase());
        folders
    }

    /// Documents in a folder, in the library's sort order.
    pub fn documents_in(&self, parent: Option<&str>) -> Vec<&DocumentMeta> {
        self.documents_where(|d| d.parent.as_deref() == parent)
    }

    /// Documents matching `filter`, in the library's sort order.
    pub fn documents_where(&self, filter: impl Fn(&DocumentMeta) -> bool) -> Vec<&DocumentMeta> {
        let mut docs: Vec<&DocumentMeta> = self.documents.iter().filter(|d| filter(d)).collect();
        self.sort.sort(&mut docs);
        docs
    }

    /// The documents last read or edited, newest first, wherever they are. Ones
    /// that only arrived (a book copied over, an agent's reply) don't count
    /// until they are opened.
    pub fn recent(&self, count: usize) -> Vec<&DocumentMeta> {
        let mut documents: Vec<&DocumentMeta> = self.documents.iter().filter(|d| !d.unread && d.modified > d.created).collect();
        SortOrder::Recent.sort(&mut documents);
        documents.truncate(count);
        documents
    }

    /// Marks a document as just opened or edited: it sorts first and is no longer unread.
    pub fn touch(&mut self, id: &str) {
        if let Some(doc) = self.document_mut(id) {
            doc.unread = false;
            doc.modified = now_seconds();
        }
    }

    pub fn move_document(&mut self, id: &str, folder: Option<ItemId>) {
        if let Some(doc) = self.document_mut(id) {
            doc.parent = folder;
        }
    }

    pub fn remove_document(&mut self, id: &str) {
        self.documents.retain(|d| d.id != id);
    }

    /// Deletes a folder; its contents move up to the folder's parent so nothing is lost.
    pub fn remove_folder(&mut self, id: &str) {
        let Some(parent) = self.folder(id).map(|f| f.parent.clone()) else { return };
        for doc in self.documents.iter_mut().filter(|d| d.parent.as_deref() == Some(id)) {
            doc.parent = parent.clone();
        }
        for folder in self.folders.iter_mut().filter(|f| f.parent.as_deref() == Some(id)) {
            folder.parent = parent.clone();
        }
        self.folders.retain(|f| f.id != id);
    }

    /// "My files › Projects › Ideas" style breadcrumb.
    pub fn path_names(&self, folder: Option<&str>) -> Vec<String> {
        let mut names = Vec::new();
        let mut current = folder.and_then(|id| self.folder(id));
        while let Some(f) = current {
            names.push(f.name.clone());
            current = f.parent.as_deref().and_then(|id| self.folder(id));
        }
        names.reverse();
        names
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Template {
    #[default]
    Blank,
    Lined,
    Grid,
    Dots,
}

impl Template {
    pub const ALL: [Template; 4] = [Template::Blank, Template::Lined, Template::Grid, Template::Dots];

    pub fn label(self) -> &'static str {
        match self {
            Template::Blank => "Blank",
            Template::Lined => "Lined",
            Template::Grid => "Grid",
            Template::Dots => "Dots",
        }
    }
}

/// Where an imported page's template lines are, so its writing still sits on them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ruling {
    /// How far down the first line (or row of the grid) is.
    pub first: f32,
    pub spacing: f32,
}

/// Typed text placed on a page: by the AI, or in the stock app before importing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextItem {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub size: f32,
    pub text: String,
    #[serde(default)]
    pub author: Author,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub template: Template,
    /// Imported pages: the template's own spacing instead of Marginalia's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruling: Option<Ruling>,
    /// Imported pages not written on since: the file holding their ink, read
    /// when the page is shown (`Store::load_page_ink`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink_file: Option<String>,
    #[serde(default)]
    pub strokes: Vec<Stroke>,
    #[serde(default)]
    pub texts: Vec<TextItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NotebookContent {
    pub pages: Vec<Page>,
}

impl NotebookContent {
    /// For saving: ink that is in a page's own file is left out.
    pub fn without_filed_ink(&self) -> Self {
        let page = |page: &Page| match &page.ink_file {
            Some(_) => Page { strokes: Vec::new(), texts: page.texts.clone(), ink_file: page.ink_file.clone(), ..*page },
            None => page.clone(),
        };
        Self { pages: self.pages.iter().map(page).collect() }
    }

    pub fn with_one_page(template: Template) -> Self {
        Self { pages: vec![Page { template, ..Page::default() }] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_list_in_the_chosen_sort_order() {
        let mut library = Library::default();
        for (name, created, modified) in [("banana", 1, 30), ("Apple", 2, 10), ("cherry", 3, 20)] {
            let id = library.create_document(name, DocumentKind::Notebook, None);
            let doc = library.document_mut(&id).unwrap();
            (doc.created, doc.modified) = (created, modified);
        }
        let names = |library: &Library| library.documents_in(None).iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&library), ["banana", "cherry", "Apple"], "recently read or edited first");
        library.sort = SortOrder::Title;
        assert_eq!(names(&library), ["Apple", "banana", "cherry"]);
        library.sort = SortOrder::Added;
        assert_eq!(names(&library), ["cherry", "Apple", "banana"]);
        assert_eq!(SortOrder::Added.next(), SortOrder::Recent);
    }

    #[test]
    fn recent_lists_what_was_opened_since_it_arrived() {
        let mut library = Library { sort: SortOrder::Title, ..Library::default() };
        let folder = library.create_folder("Projects", None);
        for (name, created, modified, unread) in [("read", 1, 20, false), ("arrived", 50, 50, false), ("unread", 1, 40, true), ("edited", 1, 30, false), ("older", 1, 10, false)] {
            let id = library.create_document(name, DocumentKind::Notebook, Some(folder.clone()));
            let doc = library.document_mut(&id).unwrap();
            (doc.created, doc.modified, doc.unread) = (created, modified, unread);
        }
        assert_eq!(library.recent(2).iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["edited", "read"]);
    }

    #[test]
    fn removing_a_folder_keeps_its_documents() {
        let mut library = Library::default();
        let outer = library.create_folder("Outer", None);
        let inner = library.create_folder("Inner", Some(outer.clone()));
        let doc = library.create_document("Note", DocumentKind::Notebook, Some(inner.clone()));
        library.remove_folder(&inner);
        assert_eq!(library.document(&doc).unwrap().parent.as_deref(), Some(outer.as_str()));
    }

    #[test]
    fn quick_notes_folder_is_created_once() {
        let mut library = Library::default();
        let first = library.quick_notes_folder();
        let second = library.quick_notes_folder();
        assert_eq!(first, second);
        assert_eq!(library.folders.len(), 1);
    }
}

/// Pen notes written over an ebook's pages. Each group is anchored to the text
/// position where its page began, so it comes back with that text.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookAnnotations {
    /// Ebooks: how the pages the notes sit on are laid out. Notes from before
    /// books were set in their own styles say nothing, and sit on plain pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typesetting: Option<Typesetting>,
    pub pages: Vec<PageInk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageInk {
    pub anchor: crate::reader::Position,
    pub strokes: Vec<crate::ink::Stroke>,
    /// Text the AI helper wrote on the page.
    #[serde(default)]
    pub texts: Vec<TextItem>,
}

impl BookAnnotations {
    fn belongs(anchor: crate::reader::Position, start: crate::reader::Position, end: crate::reader::Position) -> bool {
        anchor == start || (anchor >= start && anchor < end)
    }

    /// Strokes written on the page spanning `start..end`.
    pub fn on_page(&self, start: crate::reader::Position, end: crate::reader::Position) -> impl Iterator<Item = &crate::ink::Stroke> {
        self.pages.iter().filter(move |page| Self::belongs(page.anchor, start, end)).flat_map(|page| page.strokes.iter())
    }

    /// Mutable stroke lists on the page spanning `start..end` (for erasing).
    pub fn on_page_mut(&mut self, start: crate::reader::Position, end: crate::reader::Position) -> impl Iterator<Item = &mut Vec<crate::ink::Stroke>> {
        self.pages.iter_mut().filter(move |page| Self::belongs(page.anchor, start, end)).map(|page| &mut page.strokes)
    }

    /// Text items on the page spanning `start..end`.
    pub fn texts_on_page(&self, start: crate::reader::Position, end: crate::reader::Position) -> impl Iterator<Item = &TextItem> {
        self.pages.iter().filter(move |page| Self::belongs(page.anchor, start, end)).flat_map(|page| page.texts.iter())
    }

    /// Mutable text lists on the page spanning `start..end` (for erasing).
    pub fn texts_on_page_mut(&mut self, start: crate::reader::Position, end: crate::reader::Position) -> impl Iterator<Item = &mut Vec<TextItem>> {
        self.pages.iter_mut().filter(move |page| Self::belongs(page.anchor, start, end)).map(|page| &mut page.texts)
    }

    fn page_at(&mut self, start: crate::reader::Position) -> &mut PageInk {
        let index = match self.pages.iter().position(|page| page.anchor == start) {
            Some(index) => index,
            None => {
                self.pages.push(PageInk { anchor: start, strokes: Vec::new(), texts: Vec::new() });
                self.pages.len() - 1
            }
        };
        &mut self.pages[index]
    }

    /// Adds a stroke to the page that starts at `start`.
    pub fn add(&mut self, start: crate::reader::Position, stroke: crate::ink::Stroke) {
        self.page_at(start).strokes.push(stroke);
    }

    /// Adds text to the page that starts at `start`.
    pub fn add_text(&mut self, start: crate::reader::Position, text: TextItem) {
        self.page_at(start).texts.push(text);
    }

    /// Drops pages whose ink and text were all erased.
    pub fn prune(&mut self) {
        self.pages.retain(|page| !page.strokes.is_empty() || !page.texts.is_empty());
    }
}

/// The AI helper's scratch sheet for a book: worked solutions and diagrams
/// the AI drew, and the user's own ink on it. It grows downwards; `height`
/// is where its content ends.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HelperSheet {
    #[serde(default)]
    pub strokes: Vec<Stroke>,
    #[serde(default)]
    pub texts: Vec<TextItem>,
    #[serde(default)]
    pub height: f32,
}

impl HelperSheet {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty() && self.texts.is_empty()
    }
}
