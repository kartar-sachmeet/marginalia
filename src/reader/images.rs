//! Image pixels for the pages being shown. Books keep only image sizes in
//! memory; a page's images are read from the EPUB and scaled to their box
//! when the page is rendered, and the last few are kept for page turns.

use super::book::Book;
use crate::gfx::image::{self, GrayImage};
use std::collections::VecDeque;
use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;

/// Enough for the current page and its neighbours, even when image-heavy.
const CACHE_CAPACITY: usize = 12;

/// (image index, shown width, shown height)
type Key = (usize, usize, usize);

pub struct BookImages {
    book: Arc<Book>,
    /// Opened on first use; text-only books never open it.
    epub: Option<epub::doc::EpubDoc<BufReader<File>>>,
    decoded: VecDeque<(Key, Option<GrayImage>)>,
}

impl BookImages {
    pub fn new(book: Arc<Book>) -> Self {
        Self { book, epub: None, decoded: VecDeque::new() }
    }

    /// Image `index` scaled to `width`×`height`, or `None` if it can't be read
    /// (the failure is remembered, so it isn't retried on every page turn).
    pub fn get(&mut self, index: usize, width: usize, height: usize) -> Option<&GrayImage> {
        let key = (index, width, height);
        if let Some(position) = self.decoded.iter().position(|(cached, _)| *cached == key) {
            let entry = self.decoded.remove(position)?;
            self.decoded.push_front(entry);
        } else {
            let loaded = self.load(index).map(|full| full.scaled(width, height));
            self.decoded.push_front((key, loaded));
            self.decoded.truncate(CACHE_CAPACITY);
        }
        self.decoded.front().and_then(|(_, image)| image.as_ref())
    }

    fn load(&mut self, index: usize) -> Option<GrayImage> {
        let path = &self.book.images.get(index)?.path;
        if self.epub.is_none() {
            self.epub = epub::doc::EpubDoc::new(&self.book.source)
                .map_err(|error| eprintln!("marginalia: could not reopen {} for images: {error}", self.book.source.display()))
                .ok();
        }
        let bytes = self.epub.as_mut()?.get_resource_by_path(path)?;
        let decoded = image::decode(&bytes);
        if decoded.is_none() {
            eprintln!("marginalia: could not decode image {}", path.display());
        }
        decoded
    }
}
