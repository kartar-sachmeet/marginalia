//! Rendered PDF pages for the open document.
//!
//! A worker thread owns the PDF and renders pages in the order asked for.
//! When you turn the page, the new wishlist replaces the old one, so the page
//! you are on always comes first and pages you skipped past are dropped.
//! Finished pages wait in a small cache; the ones farthest from the current
//! page are let go first.

use super::{PdfFile, RenderCache};
use crate::gfx::image::GrayImage;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};

/// How many rendered pages to keep (each is about 2.6 MB at panel size).
const CACHED_PAGES: usize = 6;
/// Pages rendered ahead, as offsets from the current page, most useful first.
const PREFETCH_OFFSETS: [isize; 3] = [1, -1, 2];

/// A rendered page, or a page the renderer could not draw.
pub enum Rendered {
    Ready(GrayImage),
    Failed,
}

pub struct PageImages {
    page_count: usize,
    wishes: Sender<Vec<usize>>,
    results: Receiver<(usize, Option<GrayImage>)>,
    cache: HashMap<usize, Rendered>,
    current: usize,
}

impl PageImages {
    /// Opens `path` on a new worker thread; pages render at most
    /// `width`×`height`. Waits only for the document to be read.
    pub fn open(path: &Path, width: usize, height: usize) -> anyhow::Result<Self> {
        let (wishes, wishlist) = channel::<Vec<usize>>();
        let (done, results) = channel();
        let (opened, open_result) = channel::<anyhow::Result<usize>>();
        let path = path.to_owned();
        std::thread::spawn(move || {
            let pdf = match PdfFile::open(&path) {
                Ok(pdf) => pdf,
                Err(error) => {
                    let _ = opened.send(Err(error));
                    return;
                }
            };
            if opened.send(Ok(pdf.page_count())).is_err() {
                return;
            }
            render_wishes(&pdf, &wishlist, &done, width, height);
        });
        let page_count = open_result.recv().map_err(|_| anyhow::anyhow!("the PDF reader stopped"))??;
        Ok(Self { page_count, wishes, results, cache: HashMap::new(), current: 0 })
    }

    pub fn page_count(&self) -> usize {
        self.page_count
    }

    /// Makes `index` the current page: asks for it (and the pages around it)
    /// unless they are already rendered.
    pub fn show(&mut self, index: usize) {
        self.current = index;
        let wanted = std::iter::once(index as isize)
            .chain(PREFETCH_OFFSETS.iter().map(|offset| index as isize + offset))
            .filter_map(|page| usize::try_from(page).ok())
            .filter(|&page| page < self.page_count && !self.cache.contains_key(&page))
            .collect();
        let _ = self.wishes.send(wanted);
    }

    /// The current page's image, once rendered.
    pub fn current(&self) -> Option<&Rendered> {
        self.cache.get(&self.current)
    }

    /// Takes in finished pages; true if the current page just arrived.
    pub fn poll(&mut self) -> bool {
        let mut current_arrived = false;
        for (index, image) in self.results.try_iter() {
            current_arrived |= index == self.current;
            self.cache.insert(index, image.map_or(Rendered::Failed, Rendered::Ready));
        }
        self.evict_far_pages();
        current_arrived
    }

    fn evict_far_pages(&mut self) {
        while self.cache.len() > CACHED_PAGES {
            let current = self.current;
            let Some(&farthest) = self.cache.keys().max_by_key(|&&page| page.abs_diff(current)) else { return };
            self.cache.remove(&farthest);
        }
    }
}

/// The worker's loop: always work on the newest wishlist.
fn render_wishes(pdf: &PdfFile, wishlist: &Receiver<Vec<usize>>, done: &Sender<(usize, Option<GrayImage>)>, width: usize, height: usize) {
    let cache = RenderCache::new();
    let mut queue: VecDeque<usize> = VecDeque::new();
    loop {
        if queue.is_empty() {
            match wishlist.recv() {
                Ok(wishes) => queue = wishes.into(),
                Err(_) => return,
            }
        }
        if let Some(newest) = wishlist.try_iter().last() {
            queue = newest.into();
        }
        let Some(index) = queue.pop_front() else { continue };
        let started = std::time::Instant::now();
        let image = pdf.render_to_fit(&cache, index, width, height);
        eprintln!("marginalia: rendered PDF page {} in {} ms", index + 1, started.elapsed().as_millis());
        if done.send((index, image)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const WAIT_LIMIT: Duration = Duration::from_secs(20);

    fn wait_for_current(pages: &mut PageImages) {
        let started = Instant::now();
        while !pages.poll() {
            assert!(started.elapsed() < WAIT_LIMIT, "page never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn renders_the_page_shown_and_keeps_a_bounded_cache() {
        let dir = std::env::temp_dir().join(format!("marginalia-pages-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.pdf");
        std::fs::write(&path, crate::pdf::sample::document("Pages", 12)).unwrap();

        let mut pages = PageImages::open(&path, 300, 400).expect("open");
        assert_eq!(pages.page_count(), 12);
        for index in 0..pages.page_count() {
            pages.show(index);
            if pages.current().is_none() {
                wait_for_current(&mut pages);
            }
            assert!(matches!(pages.current(), Some(Rendered::Ready(image)) if image.width == 300));
            assert!(pages.cache.len() <= CACHED_PAGES);
        }
        assert!(PageImages::open(&dir.join("missing.pdf"), 300, 400).is_err());
    }
}
