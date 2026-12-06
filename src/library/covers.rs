//! Book covers for the library grid.
//!
//! Decoding a full-size cover takes a noticeable moment on the tablet, so it
//! happens on a background thread: a card shows its plain placeholder until
//! the cover is ready. Each cover is then saved, already cropped and shrunk to
//! card size, as a small grayscale PNG, so later launches load it instantly.

use super::ItemId;
use crate::gfx::image::{self, GrayImage};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

struct Request {
    id: ItemId,
    epub: PathBuf,
    cached: PathBuf,
    width: usize,
    height: usize,
}

enum Slot {
    Loading,
    /// The book has no usable cover; keep the placeholder.
    Missing,
    Ready(GrayImage),
}

pub struct Covers {
    cache_dir: PathBuf,
    requests: Sender<Request>,
    results: Receiver<(ItemId, Option<GrayImage>)>,
    slots: HashMap<ItemId, Slot>,
}

impl Covers {
    pub fn new(cache_dir: PathBuf) -> Self {
        let (requests, jobs) = channel::<Request>();
        let (done, results) = channel();
        std::thread::spawn(move || {
            for job in jobs {
                let cover = load(&job);
                if done.send((job.id, cover)).is_err() {
                    break;
                }
            }
        });
        Self { cache_dir, requests, results, slots: HashMap::new() }
    }

    /// The cover of book `id`, sized `width`×`height`, or `None` while it loads
    /// (or if the book has none).
    pub fn get(&mut self, id: &ItemId, epub: &Path, width: usize, height: usize) -> Option<&GrayImage> {
        if !self.slots.contains_key(id) {
            let cached = self.cache_dir.join(format!("{id}-{width}x{height}.png"));
            let request = Request { id: id.clone(), epub: epub.to_owned(), cached, width, height };
            let slot = if self.requests.send(request).is_ok() { Slot::Loading } else { Slot::Missing };
            self.slots.insert(id.clone(), slot);
        }
        match self.slots.get(id) {
            Some(Slot::Ready(image)) => Some(image),
            _ => None,
        }
    }

    /// Takes in finished covers; true if any arrived (the grid should redraw).
    pub fn poll(&mut self) -> bool {
        let mut arrived = false;
        for (id, cover) in self.results.try_iter() {
            arrived |= cover.is_some();
            self.slots.insert(id, cover.map_or(Slot::Missing, Slot::Ready));
        }
        arrived
    }
}

fn load(request: &Request) -> Option<GrayImage> {
    if let Some(image) = std::fs::read(&request.cached).ok().and_then(|bytes| image::decode(&bytes)) {
        return Some(image);
    }
    let mut book = epub::doc::EpubDoc::new(&request.epub).ok()?;
    let (bytes, _mime) = book.get_cover().or_else(|| fallback_cover(&mut book))?;
    let full = image::decode(&bytes)?;
    let card = full.cropped_to_fill(request.width, request.height);
    if let Err(error) = card.save_png(&request.cached) {
        eprintln!("marginalia: could not cache cover {}: {error}", request.cached.display());
    }
    Some(card)
}

/// Many books declare their cover in ways the epub crate doesn't follow; take
/// the image marked as the cover, else an image whose id or file says "cover".
fn fallback_cover<R: std::io::Read + std::io::Seek>(book: &mut epub::doc::EpubDoc<R>) -> Option<(Vec<u8>, String)> {
    const COVER_PROPERTY: &str = "cover-image";
    const COVER_WORD: &str = "cover";
    let images = book.resources.iter().filter(|(_, item)| item.mime.starts_with("image/"));
    let marked = images.clone().find(|(_, item)| item.properties.as_deref().is_some_and(|p| p.contains(COVER_PROPERTY)));
    let named = || {
        images.clone().find(|(id, item)| {
            id.to_lowercase().contains(COVER_WORD) || item.path.to_string_lossy().to_lowercase().contains(COVER_WORD)
        })
    };
    let id = marked.or_else(named)?.0.clone();
    book.get_resource(&id)
}
