//! What the files page can do to the library. Runs in the app, between frames.
//!
//! Some things are only shown: books that belong to the stock reMarkable app,
//! which are never changed, and the folders that mirror something else.

use crate::library::model::Folder;
use crate::library::{agents, DocumentKind, DocumentMeta, ItemId, Library, Store};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

const PDF_MARK: &[u8] = b"%PDF";
/// An EPUB is a ZIP file.
const EPUB_MARK: &[u8] = b"PK\x03\x04";
const MAX_NAME_CHARS: usize = 150;

pub enum Request {
    List,
    /// The file behind a document, to download it.
    Locate(ItemId),
    /// A file that was uploaded to `file`; `path` names folders to put it in
    /// inside `folder`, made if they aren't there.
    Import { file: PathBuf, name: String, folder: Option<ItemId>, path: Vec<String> },
    Change(Change),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Change {
    Folder { name: String, parent: Option<ItemId> },
    Rename { id: ItemId, name: String },
    Move { ids: Vec<ItemId>, folder: Option<ItemId> },
    Delete { ids: Vec<ItemId> },
}

/// The library as the page may touch it. `open` is the document on the screen.
pub struct Files<'a> {
    pub store: &'a Store,
    pub library: &'a mut Library,
    pub open: Option<&'a str>,
}

impl Files<'_> {
    /// Answers `request`; the flag says whether the library changed.
    pub fn answer(&mut self, request: Request) -> (Result<Value, String>, bool) {
        match request {
            Request::List => (Ok(self.list()), false),
            Request::Locate(id) => (self.locate(&id), false),
            Request::Import { file, name, folder, path } => with_change(self.import(&file, &name, folder, &path)),
            Request::Change(change) => with_change(self.change(change)),
        }
    }

    fn list(&self) -> Value {
        let folders: Vec<Value> = self.library.folders.iter().map(|f| json!({ "id": f.id, "name": f.name, "parent": f.parent, "fixed": is_fixed(f) })).collect();
        let documents: Vec<Value> = self
            .library
            .documents
            .iter()
            .map(|d| {
                json!({ "id": d.id, "name": d.name, "parent": d.parent, "kind": d.kind.label(), "modified": d.modified,
                    "file": d.kind.book_file().is_some(), "fixed": self.is_mirrored(d) })
            })
            .collect();
        json!({ "folders": folders, "documents": documents })
    }

    /// Whether a document is kept in step with something else, which would undo changes made here.
    fn is_mirrored(&self, document: &DocumentMeta) -> bool {
        match &document.kind {
            DocumentKind::AgentReply { .. } => true,
            kind => kind.book_file().is_some_and(|file| !file.starts_with(self.store.root())),
        }
    }

    fn locate(&self, id: &str) -> Result<Value, String> {
        let document = self.library.document(id).ok_or("that document is gone")?;
        let file = document.kind.book_file().ok_or("notebooks can't be downloaded yet")?;
        let extension = file.extension().unwrap_or_default().to_string_lossy();
        Ok(json!({ "path": file, "name": format!("{}.{extension}", document.name) }))
    }

    fn import(&mut self, uploaded: &Path, name: &str, folder: Option<ItemId>, path: &[String]) -> Result<(), String> {
        let name = safe_file_name(name);
        let destination = free_path(&self.store.books_dir(), &name);
        let kind = DocumentKind::for_book_file(&destination).ok_or("only PDF and EPUB files can be read on the tablet")?;
        let mark = if matches!(kind, DocumentKind::Pdf { .. }) { PDF_MARK } else { EPUB_MARK };
        let mut start = [0; 4];
        let readable = std::fs::File::open(uploaded).and_then(|mut file| file.read_exact(&mut start)).is_ok();
        if !readable || start != mark {
            return Err(format!("{name} isn't really a {} file", kind.label()));
        }
        self.check_folder(folder.as_deref())?;
        std::fs::rename(uploaded, &destination).map_err(|error| format!("could not keep the file: {error}"))?;
        // PDFs often carry a title nobody chose ("Microsoft Word - final2"); the file's name was.
        let title = match &kind {
            DocumentKind::Pdf { .. } => Path::new(&name).file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            _ => crate::library::store::book_title(&kind),
        };
        let folder = path.iter().fold(folder, |parent, name| Some(self.subfolder(parent, name)));
        self.library.create_document(&title, kind, folder);
        Ok(())
    }

    /// The folder called `name` in `parent`, made if needed.
    fn subfolder(&mut self, parent: Option<ItemId>, name: &str) -> ItemId {
        let name = shortened(name);
        let existing = self.library.folders.iter().find(|f| f.parent == parent && f.name == name && !is_fixed(f)).map(|f| f.id.clone());
        existing.unwrap_or_else(|| self.library.create_folder(&name, parent))
    }

    fn change(&mut self, change: Change) -> Result<(), String> {
        match change {
            Change::Folder { name, parent } => {
                self.check_folder(parent.as_deref())?;
                self.library.create_folder(&given_name(&name)?, parent);
            }
            Change::Rename { id, name } => {
                let name = given_name(&name)?;
                self.check_changeable(&id)?;
                if let Some(document) = self.library.document_mut(&id) {
                    document.name = name;
                } else if let Some(folder) = self.library.folders.iter_mut().find(|f| f.id == id) {
                    folder.name = name;
                }
            }
            Change::Move { ids, folder } => {
                self.check_folder(folder.as_deref())?;
                // All are checked first, so a refusal never leaves half of them moved.
                for id in &ids {
                    self.check_changeable(id)?;
                    if self.is_inside(folder.as_deref(), id) {
                        return Err("a folder can't go inside itself".into());
                    }
                }
                for id in &ids {
                    self.library.move_document(id, folder.clone());
                    if let Some(moved) = self.library.folders.iter_mut().find(|f| &f.id == id) {
                        moved.parent = folder.clone();
                    }
                }
            }
            Change::Delete { ids } => {
                for id in &ids {
                    self.check_changeable(id)?;
                    if self.open == Some(id.as_str()) {
                        return Err("that document is open on the tablet; close it first".into());
                    }
                }
                for id in &ids {
                    delete_document(self.store, self.library, id);
                    self.library.remove_folder(id);
                }
            }
        }
        Ok(())
    }

    fn check_changeable(&self, id: &str) -> Result<(), String> {
        let fixed = match (self.library.document(id), self.library.folder(id)) {
            (Some(document), _) => self.is_mirrored(document),
            (_, Some(folder)) => is_fixed(folder),
            _ => return Err("that is gone; reload the page".into()),
        };
        if fixed { Err("that is looked after by the tablet and can't be changed here".into()) } else { Ok(()) }
    }

    /// Things can be put in the top level, or in a folder that isn't a mirror of something else.
    fn check_folder(&self, folder: Option<&str>) -> Result<(), String> {
        let Some(id) = folder else { return Ok(()) };
        let folder = self.library.folder(id).ok_or("that folder is gone; reload the page")?;
        if is_fixed(folder) { Err(format!("nothing can be put in {} from here", folder.name)) } else { Ok(()) }
    }

    /// Whether `folder` is `ancestor` or somewhere inside it.
    fn is_inside(&self, folder: Option<&str>, ancestor: &str) -> bool {
        let mut current = folder;
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.library.folder(id).and_then(|f| f.parent.as_deref());
        }
        false
    }
}

fn with_change(result: Result<(), String>) -> (Result<Value, String>, bool) {
    let changed = result.is_ok();
    (result.map(|()| json!({})), changed)
}

fn is_fixed(folder: &Folder) -> bool {
    folder.stock_id.is_some()
}

/// Deletes a document with its notes, and its file if that is Marginalia's own.
/// Left there, the file would be imported again a few seconds later.
pub fn delete_document(store: &Store, library: &mut Library, id: &str) {
    let Some(document) = library.document(id) else { return };
    agents::delete_reply(document);
    if let Some(file) = document.kind.book_file().filter(|file| file.starts_with(store.books_dir())) {
        if let Err(error) = std::fs::remove_file(file) {
            eprintln!("marginalia: could not delete {}: {error}", file.display());
        }
    }
    library.remove_document(id);
    store.delete_document_files(id);
}

fn shortened(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect()
}

fn given_name(name: &str) -> Result<String, String> {
    Some(shortened(name)).filter(|name| !name.is_empty()).ok_or_else(|| "it needs a name".into())
}

/// `name` without anything that could lead out of the books folder or hide the file in it.
fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, extension) = last.rsplit_once('.').unwrap_or((last, ""));
    let stem = shortened(stem.trim_start_matches('.'));
    format!("{}.{}", if stem.is_empty() { "Untitled" } else { &stem }, extension.to_ascii_lowercase())
}

/// Where `name` can go in `dir` without replacing anything: "a.pdf", "a (2).pdf", ….
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let numbered = (2u32..).map(|number| dir.join(format!("{stem} ({number}).{extension}")));
    std::iter::once(dir.join(name)).chain(numbered).find(|path| !path.exists()).expect("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        store: Store,
        library: Library,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("marginalia-files-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            Self { store: Store::open(root).unwrap(), library: Library::default() }
        }

        fn answer(&mut self, open: Option<&str>, request: Request) -> Result<Value, String> {
            Files { store: &self.store, library: &mut self.library, open }.answer(request).0
        }

        fn change(&mut self, change: Value) -> Result<Value, String> {
            self.answer(None, Request::Change(serde_json::from_value(change).unwrap()))
        }

        fn upload(&mut self, name: &str, bytes: &[u8], path: &[&str]) -> Result<Value, String> {
            let file = self.store.root().join("upload.part");
            std::fs::write(&file, bytes).unwrap();
            self.answer(None, Request::Import { file, name: name.into(), folder: None, path: path.iter().map(|p| p.to_string()).collect() })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.store.root());
        }
    }

    #[test]
    fn uploads_keep_their_names_folders_and_each_other() {
        let mut at = Fixture::new("uploads");
        let pdf = crate::pdf::sample::document("Microsoft Word - x", 1);
        at.upload("Report.PDF", &pdf, &["Work", "2026"]).unwrap();
        at.upload("Report.pdf", &pdf, &["Work", "2026"]).unwrap();
        assert_eq!(at.library.folders.len(), 2, "folders are made once");
        assert_eq!(at.library.path_names(at.library.documents[0].parent.as_deref()), ["Work", "2026"]);
        assert!(at.library.documents.iter().all(|d| d.name == "Report"));
        assert_ne!(at.library.documents[0].kind.book_file(), at.library.documents[1].kind.book_file());
        assert_eq!(at.store.import_new_books(&mut at.library), 0, "already listed");
    }

    #[test]
    fn uploads_cannot_leave_the_books_folder_or_pretend() {
        let mut at = Fixture::new("escape");
        let pdf = crate::pdf::sample::document("x", 1);
        at.upload("../../..\\etc/.passwd.pdf", &pdf, &[]).unwrap();
        assert_eq!(at.library.documents[0].kind.book_file().unwrap(), at.store.books_dir().join("passwd.pdf"));
        assert!(at.upload("notes.docx", b"PK\x03\x04", &[]).is_err());
        assert!(at.upload("fake.pdf", b"<html>", &[]).is_err());
    }

    #[test]
    fn deleting_moving_and_renaming() {
        let mut at = Fixture::new("changes");
        at.upload("a.pdf", &crate::pdf::sample::document("x", 1), &["Outer"]).unwrap();
        let (document, outer) = (at.library.documents[0].id.clone(), at.library.folders[0].id.clone());
        at.change(json!({ "action": "folder", "name": "Inner", "parent": outer })).unwrap();
        let inner = at.library.folders[1].id.clone();
        assert!(at.change(json!({ "action": "move", "ids": [outer], "folder": inner })).is_err(), "not into itself");
        at.change(json!({ "action": "move", "ids": [document], "folder": inner })).unwrap();
        at.change(json!({ "action": "rename", "id": document, "name": " B " })).unwrap();
        assert_eq!((at.library.documents[0].name.as_str(), at.library.documents[0].parent.as_ref()), ("B", Some(&inner)));

        at.change(json!({ "action": "delete", "ids": [inner] })).unwrap();
        assert_eq!(at.library.documents[0].parent.as_ref(), Some(&outer), "what was in a deleted folder moves up");
        let delete = || Request::Change(Change::Delete { ids: vec![document.clone()] });
        assert!(at.answer(Some(&document), delete()).is_err(), "not while it is open");
        at.answer(None, delete()).unwrap();
        assert_eq!(at.store.import_new_books(&mut at.library), 0, "its file is gone too");
        assert!(at.library.documents.is_empty());
    }

    #[test]
    fn the_stock_apps_books_are_left_alone() {
        let mut at = Fixture::new("stock");
        let theirs = std::env::temp_dir().join(format!("marginalia-theirs-{}.pdf", std::process::id()));
        std::fs::write(&theirs, b"%PDF").unwrap();
        let id = at.library.create_document("Theirs", DocumentKind::Pdf { file: theirs.clone() }, None);
        assert!(at.change(json!({ "action": "delete", "ids": [id] })).is_err());
        assert!(theirs.exists() && at.library.documents.len() == 1);
        std::fs::remove_file(theirs).unwrap();
    }
}
