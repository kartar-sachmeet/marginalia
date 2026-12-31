//! JSON persistence. Layout under the data directory:
//!   library.json              folders + document metadata
//!   documents/<id>.json       notebook pages (strokes, AI text)
//!   documents/<id>.ink/       ink of imported pages not written on since, a file per page
//!   documents/<id>.notes.json AI notes taken while using that document
//!   books/                    drop .epub and .pdf files here to import them
//!   books/articles/           clipped web articles (shown in "Web articles")

use super::{page_ink, Page};
use super::model::{BookAnnotations, DocumentKind, HelperSheet, Library, NotebookContent};
use super::ItemId;
use crate::ai::NoteEntry;
use crate::ink::Stroke;
use anyhow::Context;
use std::path::{Path, PathBuf};

pub struct Store {
    root: PathBuf,
}

const LIBRARY_FILE: &str = "library.json";
const ANNOTATIONS_SUFFIX: &str = "annotations.json";
const HELPER_SHEET_SUFFIX: &str = "helper.json";
const INK_SUFFIX: &str = "ink";
const BOARD_SUFFIX: &str = "board.json";
const DOCUMENTS_DIR: &str = "documents";
const BOOKS_DIR: &str = "books";
/// Inside the books folder; where clipped web articles land.
const ARTICLES_DIR: &str = "articles";
pub const ARTICLES_FOLDER_NAME: &str = "Web articles";

impl Store {
    pub fn open(root: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(root.join(DOCUMENTS_DIR))?;
        std::fs::create_dir_all(root.join(BOOKS_DIR))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn load_library(&self) -> Library {
        read_json(&self.root.join(LIBRARY_FILE)).unwrap_or_default()
    }

    pub fn save_library(&self, library: &Library) -> anyhow::Result<()> {
        write_json(&self.root.join(LIBRARY_FILE), library)
    }

    pub fn load_notebook(&self, id: &str) -> Option<NotebookContent> {
        read_json(&self.document_path(id, "json"))
    }

    pub fn save_notebook(&self, id: &str, content: &NotebookContent) -> anyhow::Result<()> {
        write_json(&self.document_path(id, "json"), &content.without_filed_ink())
    }

    /// Reads the ink of an imported page about to be shown.
    pub fn load_page_ink(&self, id: &str, page: &mut Page) {
        let Some(file) = &page.ink_file else { return };
        match page_ink::read(&self.document_path(id, INK_SUFFIX).join(file)) {
            Ok(strokes) => page.strokes = strokes,
            Err(error) => eprintln!("marginalia: could not read a page's ink: {error:#}"),
        }
    }

    /// Saves a notebook copied from the stock app, each page's ink in its own file.
    pub fn save_imported_notebook(&self, id: &str, content: &mut NotebookContent, ink: &[Vec<Stroke>]) -> anyhow::Result<()> {
        let dir = self.document_path(id, INK_SUFFIX);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
        for (index, (page, strokes)) in content.pages.iter_mut().zip(ink).enumerate() {
            if strokes.is_empty() {
                continue;
            }
            let file = format!("{index}.{INK_SUFFIX}");
            page_ink::write(&dir.join(&file), strokes)?;
            page.ink_file = Some(file);
        }
        self.save_notebook(id, content)
    }

    pub fn load_notes(&self, id: &str) -> Vec<NoteEntry> {
        read_json(&self.document_path(id, "notes.json")).unwrap_or_default()
    }

    pub fn save_notes(&self, id: &str, notes: &[NoteEntry]) -> anyhow::Result<()> {
        write_json(&self.document_path(id, "notes.json"), &notes)
    }

    pub fn load_annotations(&self, id: &str) -> BookAnnotations {
        read_json(&self.document_path(id, ANNOTATIONS_SUFFIX)).unwrap_or_default()
    }

    pub fn save_annotations(&self, id: &str, annotations: &BookAnnotations) -> anyhow::Result<()> {
        write_json(&self.document_path(id, ANNOTATIONS_SUFFIX), annotations)
    }

    pub fn load_helper_sheet(&self, id: &str) -> HelperSheet {
        read_json(&self.document_path(id, HELPER_SHEET_SUFFIX)).unwrap_or_default()
    }

    pub fn save_helper_sheet(&self, id: &str, sheet: &HelperSheet) -> anyhow::Result<()> {
        write_json(&self.document_path(id, HELPER_SHEET_SUFFIX), sheet)
    }

    pub fn load_board(&self, id: &str) -> crate::board::Board {
        read_json(&self.document_path(id, BOARD_SUFFIX)).unwrap_or_default()
    }

    pub fn save_board(&self, id: &str, board: &crate::board::Board) -> anyhow::Result<()> {
        write_json(&self.document_path(id, BOARD_SUFFIX), board)
    }

    pub fn delete_document_files(&self, id: &str) {
        for suffix in ["json", "notes.json", ANNOTATIONS_SUFFIX, HELPER_SHEET_SUFFIX, BOARD_SUFFIX] {
            let _ = std::fs::remove_file(self.document_path(id, suffix));
        }
        let _ = std::fs::remove_dir_all(self.document_path(id, INK_SUFFIX));
    }

    fn document_path(&self, id: &str, suffix: &str) -> PathBuf {
        self.root.join(DOCUMENTS_DIR).join(format!("{id}.{suffix}"))
    }

    /// Adds every .epub and .pdf in the books folder that the library doesn't know yet,
    /// and clipped web articles (`books/articles`) to the "Web articles" folder.
    /// Returns how many were added.
    pub fn import_new_books(&self, library: &mut Library) -> usize {
        let books = self.root.join(BOOKS_DIR);
        let loose = new_books(&books, library);
        let loose = add_books(loose, library, None);
        let articles = new_books(&books.join(ARTICLES_DIR), library);
        if articles.is_empty() {
            return loose;
        }
        let folder = articles_folder(library);
        loose + add_books(articles, library, Some(folder))
    }

    /// Where EPUBs and PDFs of Marginalia's own are kept.
    pub fn books_dir(&self) -> PathBuf {
        self.root.join(BOOKS_DIR)
    }

    /// Where `--clip` saves web articles.
    pub fn articles_dir(&self) -> PathBuf {
        self.root.join(BOOKS_DIR).join(ARTICLES_DIR)
    }

    /// Copies an EPUB or PDF into the books folder (used by `--import`).
    pub fn copy_into_books(&self, source: &Path) -> anyhow::Result<PathBuf> {
        let file_name = source.file_name().context("import path has no file name")?;
        let destination = self.root.join(BOOKS_DIR).join(file_name);
        std::fs::copy(source, &destination).with_context(|| format!("copying {}", source.display()))?;
        Ok(destination)
    }
}

/// Books (EPUB or PDF) in `dir`, not its subfolders, that the library doesn't list yet.
fn new_books(dir: &Path, library: &Library) -> Vec<DocumentKind> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| DocumentKind::for_book_file(&entry.path()))
        .filter(|kind| !library.documents.iter().any(|d| d.kind.book_file() == kind.book_file()))
        .collect()
}

fn add_books(books: Vec<DocumentKind>, library: &mut Library, folder: Option<ItemId>) -> usize {
    let count = books.len();
    for kind in books {
        let name = book_title(&kind);
        library.create_document(&name, kind, folder.clone());
    }
    count
}

/// The title stored in the book, else its file name.
pub fn book_title(kind: &DocumentKind) -> String {
    let title = match kind {
        DocumentKind::Ebook { file } => crate::reader::book::title_of(file),
        DocumentKind::Pdf { file } => crate::pdf::title_of(file),
        _ => None,
    };
    let file = kind.book_file().unwrap_or(Path::new(""));
    title.unwrap_or_else(|| file_stem(file))
}

/// The top-level "Web articles" folder, created the first time an article arrives.
fn articles_folder(library: &mut Library) -> ItemId {
    let existing = library.folders.iter().find(|f| f.name == ARTICLES_FOLDER_NAME && f.parent.is_none() && f.stock_id.is_none());
    match existing {
        Some(folder) => folder.id.clone(),
        None => library.create_folder(ARTICLES_FOLDER_NAME, None),
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("marginalia: ignoring unreadable {}: {error}", path.display());
            None
        }
    }
}

/// Writes via a temporary file and rename, so a crash or power loss mid-save
/// never leaves a half-written notebook behind.
fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(value)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_pdfs_by_title_and_ignores_other_files() {
        let root = std::env::temp_dir().join(format!("marginalia-store-test-{}", std::process::id()));
        let store = Store::open(root.clone()).expect("open store");
        let books = root.join(BOOKS_DIR);
        std::fs::write(books.join("paper.pdf"), crate::pdf::sample::document("On Margins", 2)).unwrap();
        std::fs::write(books.join("notes.txt"), b"not a book").unwrap();

        let mut library = Library::default();
        assert_eq!(store.import_new_books(&mut library), 1);
        assert_eq!(store.import_new_books(&mut library), 0, "already known");
        let paper = &library.documents[0];
        assert_eq!(paper.name, "On Margins");
        assert!(matches!(&paper.kind, DocumentKind::Pdf { file } if file.ends_with("paper.pdf")));
        let _ = std::fs::remove_dir_all(root);
    }
}
