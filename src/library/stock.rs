//! Read-only access to the stock reMarkable library (the files the stock app
//! keeps in `~/.local/share/remarkable/xochitl`).
//!
//! Each item there is `<uuid>.metadata` (JSON: name, type, parent, deleted) plus
//! its content, e.g. `<uuid>.epub` or `<uuid>.pdf`. Marginalia lists those books
//! in place, never copying or modifying them, and mirrors the stock folders that
//! contain them under one "reMarkable" folder.

use super::model::{DocumentKind, ItemId, Library, EPUB_EXTENSION, PDF_EXTENSION};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const METADATA_EXTENSION: &str = "metadata";
/// Book files the stock app keeps, in order of preference: the EPUB reflows,
/// so it wins when a book has both.
const BOOK_EXTENSIONS: [&str; 2] = [EPUB_EXTENSION, PDF_EXTENSION];
const COLLECTION_TYPE: &str = "CollectionType";
const TRASH_PARENT: &str = "trash";
const ROOT_PARENT: &str = "";
/// The Marginalia folder that mirrors the stock library.
pub const MIRROR_FOLDER_NAME: &str = "reMarkable";
/// Marks the mirror folder itself in `Folder::stock_id`.
const MIRROR_ROOT_ID: &str = "stock-root";
/// The folder holding the notes copied from the stock app, with the stock
/// folders they were in; their ids carry a prefix, apart from the books' mirror.
pub const OLD_NOTES_FOLDER_NAME: &str = "Old notes";
const OLD_NOTES_ROOT_ID: &str = "old-notes-root";
const OLD_NOTES_PREFIX: &str = "old-notes:";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    visible_name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    parent: String,
    #[serde(default)]
    deleted: bool,
    /// Milliseconds since 1970, written as strings.
    #[serde(default)]
    created_time: String,
    #[serde(default)]
    last_modified: String,
}

#[derive(Debug)]
pub(super) struct Item {
    pub name: String,
    pub parent: String,
    pub is_folder: bool,
    book: Option<DocumentKind>,
    /// Milliseconds since 1970; 0 if unknown.
    pub created: u64,
    pub modified: u64,
}

pub(super) fn read_items(dir: &Path) -> HashMap<String, Item> {
    let Ok(entries) = std::fs::read_dir(dir) else { return HashMap::new() };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some(METADATA_EXTENSION))
        .filter_map(|path| {
            let uuid = path.file_stem()?.to_str()?.to_owned();
            let metadata: Metadata = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            if metadata.deleted {
                return None;
            }
            let book = BOOK_EXTENSIONS
                .iter()
                .map(|extension| path.with_extension(extension))
                .find(|file| file.is_file())
                .and_then(|file| DocumentKind::for_book_file(&file));
            let item = Item {
                name: metadata.visible_name,
                parent: metadata.parent,
                is_folder: metadata.kind == COLLECTION_TYPE,
                book,
                created: metadata.created_time.parse().unwrap_or_default(),
                modified: metadata.last_modified.parse().unwrap_or_default(),
            };
            Some((uuid, item))
        })
        .collect()
}

/// Whether `uuid` sits somewhere inside the trash (or under a missing folder).
pub(super) fn is_trashed(items: &HashMap<String, Item>, uuid: &str) -> bool {
    let mut seen = HashSet::new();
    let mut current = uuid;
    while let Some(item) = items.get(current) {
        match item.parent.as_str() {
            TRASH_PARENT => return true,
            ROOT_PARENT => return false,
            parent if !seen.insert(parent) => return true, // a cycle: treat as unreachable
            parent => current = parent,
        }
    }
    true
}

/// Brings the library's view of the stock books up to date. Returns how many
/// books were added.
pub fn sync(library: &mut Library, stock_dir: &Path) -> usize {
    let items = read_items(stock_dir);
    let books: Vec<&Item> = items.iter().filter(|(uuid, item)| item.book.is_some() && !is_trashed(&items, uuid)).map(|(_, item)| item).collect();
    forget_vanished_books(library, stock_dir);
    if books.is_empty() {
        return 0;
    }
    let mut folders = FolderMirror::for_books(library);
    let mut added = 0;
    for item in books {
        let kind = item.book.clone().expect("filtered on book above");
        let parent = folders.mirror(library, &items, &item.parent);
        match library.documents.iter_mut().find(|d| d.kind.book_file() == kind.book_file()) {
            Some(existing) => existing.name.clone_from(&item.name),
            None => {
                library.create_document(&item.name, kind, Some(parent));
                added += 1;
            }
        }
    }
    added
}

/// Drops entries for stock books that were deleted on the stock side.
fn forget_vanished_books(library: &mut Library, stock_dir: &Path) {
    library.documents.retain(|document| match document.kind.book_file() {
        Some(file) if file.starts_with(stock_dir) => file.is_file(),
        _ => true,
    });
}

/// Maps stock folder uuids to Marginalia folders, creating them on demand.
pub(super) struct FolderMirror {
    by_stock_id: HashMap<String, ItemId>,
    root_name: &'static str,
    root_id: &'static str,
    /// Before the stock folder's uuid in `Folder::stock_id`.
    id_prefix: &'static str,
}

impl FolderMirror {
    fn for_books(library: &Library) -> Self {
        Self::new(library, MIRROR_FOLDER_NAME, MIRROR_ROOT_ID, "")
    }

    pub fn for_old_notes(library: &Library) -> Self {
        Self::new(library, OLD_NOTES_FOLDER_NAME, OLD_NOTES_ROOT_ID, OLD_NOTES_PREFIX)
    }

    fn new(library: &Library, root_name: &'static str, root_id: &'static str, id_prefix: &'static str) -> Self {
        let by_stock_id = library.folders.iter().filter_map(|f| Some((f.stock_id.clone()?, f.id.clone()))).collect();
        Self { by_stock_id, root_name, root_id, id_prefix }
    }

    /// The Marginalia folder for stock folder `uuid` (root → the folder holding them all).
    pub fn mirror(&mut self, library: &mut Library, items: &HashMap<String, Item>, uuid: &str) -> ItemId {
        let stock_id = if uuid == ROOT_PARENT { self.root_id.to_owned() } else { format!("{}{uuid}", self.id_prefix) };
        if let Some(id) = self.by_stock_id.get(&stock_id) {
            if let Some(item) = items.get(uuid).filter(|item| item.is_folder) {
                if let Some(folder) = library.folders.iter_mut().find(|f| &f.id == id) {
                    folder.name.clone_from(&item.name);
                }
            }
            return id.clone();
        }
        let (name, parent) = match items.get(uuid).filter(|item| item.is_folder) {
            Some(item) => (item.name.clone(), Some(self.mirror(library, items, &item.parent))),
            None => (self.root_name.to_owned(), None),
        };
        let id = library.create_folder(&name, parent);
        if let Some(folder) = library.folders.iter_mut().find(|f| f.id == id) {
            folder.stock_id = Some(stock_id.clone());
        }
        self.by_stock_id.insert(stock_id, id.clone());
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, uuid: &str, name: &str, kind: &str, parent: &str, books: &[&str]) {
        let json = format!(r#"{{"visibleName":"{name}","type":"{kind}","parent":"{parent}","deleted":false}}"#);
        std::fs::write(dir.join(format!("{uuid}.metadata")), json).unwrap();
        for extension in books {
            std::fs::write(dir.join(format!("{uuid}.{extension}")), extension.as_bytes()).unwrap();
        }
    }

    #[test]
    fn mirrors_folders_with_books_and_skips_trash() {
        let dir = std::env::temp_dir().join(format!("marginalia-stock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "f1", "Novels", COLLECTION_TYPE, "", &[]);
        write(&dir, "f2", "Empty", COLLECTION_TYPE, "", &[]);
        write(&dir, "b1", "Dune", "DocumentType", "f1", &["epub", "pdf"]);
        write(&dir, "b2", "Loose book", "DocumentType", "", &["epub"]);
        write(&dir, "b3", "Thrown away", "DocumentType", "trash", &["epub"]);
        write(&dir, "p1", "Paper", "DocumentType", "", &["pdf"]);
        write(&dir, "n1", "A notebook", "DocumentType", "", &[]);

        let mut library = Library::default();
        assert_eq!(sync(&mut library, &dir), 3);
        let kind_of = |name: &str| library.documents.iter().find(|d| d.name == name).unwrap().kind.label();
        assert_eq!(kind_of("Dune"), "Ebook", "the EPUB wins over the stock app's PDF copy");
        assert_eq!(kind_of("Paper"), "PDF");
        assert_eq!(sync(&mut library, &dir), 0, "a second sync adds nothing");
        let folder_names: Vec<_> = library.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(folder_names.len(), 2, "only the mirror root and folders holding books: {folder_names:?}");
        let dune = library.documents.iter().find(|d| d.name == "Dune").unwrap();
        let novels = library.folders.iter().find(|f| Some(&f.id) == dune.parent.as_ref()).unwrap();
        assert_eq!(novels.name, "Novels");
        assert_eq!(library.folders.iter().find(|f| Some(&f.id) == novels.parent.as_ref()).unwrap().name, MIRROR_FOLDER_NAME);

        std::fs::remove_file(dir.join("b2.epub")).unwrap();
        sync(&mut library, &dir);
        assert!(library.documents.iter().all(|d| d.name != "Loose book"), "deleted on the stock side");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
