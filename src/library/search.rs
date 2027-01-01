//! Finding folders and documents by name, wherever they are in the library.

use super::model::{DocumentMeta, Folder};
use super::Library;

/// Words that must all be in a name, in any order and any case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameQuery {
    words: Vec<String>,
}

impl NameQuery {
    pub fn new(typed: &str) -> Self {
        Self { words: typed.split_whitespace().map(str::to_lowercase).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// An empty query matches nothing.
    fn matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        !self.is_empty() && self.words.iter().all(|word| name.contains(word.as_str()))
    }
}

impl Library {
    /// Folders matching `query`, by name.
    pub fn folders_named(&self, query: &NameQuery) -> Vec<&Folder> {
        let mut folders: Vec<&Folder> = self.folders.iter().filter(|folder| query.matches(&folder.name)).collect();
        folders.sort_by_cached_key(|folder| folder.name.to_lowercase());
        folders
    }

    /// Documents matching `query`, in the library's sort order.
    pub fn documents_named(&self, query: &NameQuery) -> Vec<&DocumentMeta> {
        self.documents_where(|document| query.matches(&document.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::DocumentKind;

    #[test]
    fn finds_names_in_any_folder_by_all_their_words() {
        let mut library = Library::default();
        let outer = library.create_folder("Physics", None);
        let inner = library.create_folder("Lecture notes", Some(outer));
        library.create_document("Notes on Quantum Physics", DocumentKind::Notebook, Some(inner));
        library.create_document("Garden plan", DocumentKind::AiNote, None);
        let found = |typed: &str| {
            let query = NameQuery::new(typed);
            let folders = library.folders_named(&query).into_iter().map(|f| f.name.as_str());
            folders.chain(library.documents_named(&query).into_iter().map(|d| d.name.as_str())).collect::<Vec<_>>()
        };
        assert_eq!(found("physics  NOTE"), ["Notes on Quantum Physics"], "any order, any case, parts of words");
        assert_eq!(found("note"), ["Lecture notes", "Notes on Quantum Physics"], "folders come first");
        assert!(found("garden physics").is_empty(), "every word has to match");
        assert!(found("  ").is_empty());
    }
}
