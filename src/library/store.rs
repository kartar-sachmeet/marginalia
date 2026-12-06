//! JSON persistence. Layout under the data directory:
//!   library.json              folders + document metadata
//!   documents/<id>.json       notebook pages (strokes, AI text)
//!   documents/<id>.notes.json AI notes taken while using that document
//!   books/                    drop .epub files here to import them
//!   books/articles/           clipped web articles (shown in "Web articles")

use super::model::{BookAnnotations, DocumentKind, HelperSheet, Library, NotebookContent};
use super::ItemId;
use crate::ai::NoteEntry;
use anyhow::Context;
use std::path::{Path, PathBuf};

pub struct Store {
    root: PathBuf,
}

const LIBRARY_FILE: &str = "library.json";
const ANNOTATIONS_SUFFIX: &str = "annotations.json";
const HELPER_SHEET_SUFFIX: &str = "helper.json";
const BOARD_SUFFIX: &str = "board.json";
const DOCUMENTS_DIR: &str = "documents";
const BOOKS_DIR: &str = "books";
const EPUB_EXTENSION: &str = "epub";
/// Inside the books folder; where clipped web articles land.
const ARTICLES_DIR: &str = "articles";
const ARTICLES_FOLDER_NAME: &str = "Web articles";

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
        write_json(&self.document_path(id, "json"), content)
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
    }

    fn document_path(&self, id: &str, suffix: &str) -> PathBuf {
        self.root.join(DOCUMENTS_DIR).join(format!("{id}.{suffix}"))
    }

    /// Adds every .epub in the books folder that the library doesn't know yet,
    /// and clipped web articles (`books/articles`) to the "Web articles" folder.
    /// Returns how many were added.
    pub fn import_new_books(&self, library: &mut Library) -> usize {
        let books = self.root.join(BOOKS_DIR);
        let loose = add_unknown_epubs(&books, library, None);
        let articles = new_epubs(&books.join(ARTICLES_DIR), library);
        if articles.is_empty() {
            return loose;
        }
        let folder = articles_folder(library);
        loose + add_epubs(articles, library, Some(folder))
    }

    /// Where `--clip` saves web articles.
    pub fn articles_dir(&self) -> PathBuf {
        self.root.join(BOOKS_DIR).join(ARTICLES_DIR)
    }

    /// Copies an epub into the books folder (used by `--import`).
    pub fn copy_into_books(&self, source: &Path) -> anyhow::Result<PathBuf> {
        let file_name = source.file_name().context("import path has no file name")?;
        let destination = self.root.join(BOOKS_DIR).join(file_name);
        std::fs::copy(source, &destination).with_context(|| format!("copying {}", source.display()))?;
        Ok(destination)
    }
}

fn add_unknown_epubs(dir: &Path, library: &mut Library, folder: Option<ItemId>) -> usize {
    let epubs = new_epubs(dir, library);
    add_epubs(epubs, library, folder)
}

/// EPUB files in `dir` (not its subfolders) that the library doesn't list yet.
fn new_epubs(dir: &Path, library: &Library) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some(EPUB_EXTENSION))
        .filter(|path| !library.documents.iter().any(|d| matches!(&d.kind, DocumentKind::Ebook { file } if file == path)))
        .collect()
}

fn add_epubs(paths: Vec<PathBuf>, library: &mut Library, folder: Option<ItemId>) -> usize {
    let count = paths.len();
    for path in paths {
        let name = crate::reader::book::title_of(&path).unwrap_or_else(|| file_stem(&path));
        library.create_document(&name, DocumentKind::Ebook { file: path }, folder.clone());
    }
    count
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
