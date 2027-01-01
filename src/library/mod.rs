//! The document library: folders, notebooks, quick notes, AI notes and ebooks,
//! and how they are stored on disk.

pub mod agents;
pub mod import_notes;
pub mod model;
pub mod covers;
mod page_ink;
pub mod search;
pub mod stock;
mod stock_ink;
pub mod store;

pub use model::{BookAnnotations, DocumentKind, DocumentMeta, HelperSheet, ItemId, Library, NotebookContent, Page, ReadingProgress, Template, TextItem};
pub use store::Store;
