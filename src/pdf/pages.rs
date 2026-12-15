//! Rendered PDF pages for the open document.
//!
//! A worker thread owns the PDF and renders pages in the order asked for.
//! When you turn the page, the new wishlist replaces the old one, so the page
//! you are on always comes first and pages you skipped past are dropped.
//! Finished pages wait in a small cache; the ones farthest from the current
//! page are let go first. The magnifier's enlargements jump the queue (you are
//! waiting on them), and only the newest one is drawn.

use super::{PdfFile, RenderCache};
use crate::geometry::Rect;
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

/// Part of a page to draw enlarged: `region` is in screen pixels, with the
/// page centred on the screen as shown, and the image comes back `zoom` times
/// its size. Needs no rendered page first, so a zoomed view of a page just
/// turned to can be drawn straight away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomRequest {
    pub page: usize,
    pub region: Rect,
    pub zoom: f32,
}

enum Job {
    /// Pages to render, most wanted first; replaces the previous list.
    Pages(Vec<usize>),
    Zoom(ZoomRequest),
}

impl Job {
    /// Newer wishes replace older ones of the same kind.
    fn merge_into(self, pages: &mut VecDeque<usize>, zoom: &mut Option<ZoomRequest>) {
        match self {
            Job::Pages(wanted) => *pages = wanted.into(),
            Job::Zoom(request) => *zoom = Some(request),
        }
    }
}

enum Done {
    Page(usize, Option<GrayImage>),
    /// None when the renderer could not draw it.
    Zoom(ZoomRequest, Option<GrayImage>),
}

pub struct PageImages {
    page_count: usize,
    jobs: Sender<Job>,
    results: Receiver<Done>,
    cache: HashMap<usize, Rendered>,
    current: usize,
    zoomed: Option<(ZoomRequest, Option<GrayImage>)>,
}

impl PageImages {
    /// Opens `path` on a new worker thread; pages render at most
    /// `width`×`height`. Waits only for the document to be read.
    pub fn open(path: &Path, width: usize, height: usize) -> anyhow::Result<Self> {
        let (jobs, job_queue) = channel::<Job>();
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
            Worker { pdf: &pdf, fit: (width, height) }.run(&job_queue, &done);
        });
        let page_count = open_result.recv().map_err(|_| anyhow::anyhow!("the PDF reader stopped"))??;
        Ok(Self { page_count, jobs, results, cache: HashMap::new(), current: 0, zoomed: None })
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
        let _ = self.jobs.send(Job::Pages(wanted));
    }

    /// The current page's image, once rendered.
    pub fn current(&self) -> Option<&Rendered> {
        self.cache.get(&self.current)
    }

    /// Asks for a sharp enlargement; it arrives through `take_zoomed`.
    pub fn zoom(&mut self, request: ZoomRequest) {
        let _ = self.jobs.send(Job::Zoom(request));
    }

    /// The newest enlargement that has arrived, if any since the last call;
    /// its image is None if the page could not be drawn.
    pub fn take_zoomed(&mut self) -> Option<(ZoomRequest, Option<GrayImage>)> {
        self.zoomed.take()
    }

    /// Takes in finished work; true if the current page just arrived.
    pub fn poll(&mut self) -> bool {
        let mut current_arrived = false;
        for done in self.results.try_iter() {
            match done {
                Done::Page(index, image) => {
                    current_arrived |= index == self.current;
                    self.cache.insert(index, image.map_or(Rendered::Failed, Rendered::Ready));
                }
                Done::Zoom(request, image) => self.zoomed = Some((request, image)),
            }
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

/// The worker thread's side: always work on the newest wishes.
struct Worker<'a> {
    pdf: &'a PdfFile,
    fit: (usize, usize),
}

impl Worker<'_> {
    fn run(&self, jobs: &Receiver<Job>, done: &Sender<Done>) {
        let cache = RenderCache::new();
        let mut pages: VecDeque<usize> = VecDeque::new();
        let mut zoom: Option<ZoomRequest> = None;
        loop {
            if pages.is_empty() && zoom.is_none() {
                match jobs.recv() {
                    Ok(job) => job.merge_into(&mut pages, &mut zoom),
                    Err(_) => return,
                }
            }
            for job in jobs.try_iter() {
                job.merge_into(&mut pages, &mut zoom);
            }
            let result = match zoom.take() {
                Some(request) => Some(Done::Zoom(request, self.enlarge(&cache, request))),
                None => pages.pop_front().map(|index| Done::Page(index, self.page(&cache, index))),
            };
            if let Some(result) = result {
                if done.send(result).is_err() {
                    return;
                }
            }
        }
    }

    fn page<'a>(&'a self, cache: &RenderCache<'a>, index: usize) -> Option<GrayImage> {
        let started = std::time::Instant::now();
        let image = self.pdf.render_to_fit(cache, index, self.fit.0, self.fit.1);
        eprintln!("marginalia: rendered PDF page {} in {} ms", index + 1, started.elapsed().as_millis());
        image
    }

    fn enlarge<'a>(&'a self, cache: &RenderCache<'a>, request: ZoomRequest) -> Option<GrayImage> {
        let started = std::time::Instant::now();
        let image = self.pdf.render_region(cache, request.page, self.fit, request.region, request.zoom);
        eprintln!("marginalia: magnified PDF page {} in {} ms", request.page + 1, started.elapsed().as_millis());
        image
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
        let request = ZoomRequest { page: 3, region: Rect::new(20.0, 30.0, 100.0, 50.0), zoom: 2.0 };
        pages.zoom(request);
        let started = Instant::now();
        let (arrived, image) = loop {
            pages.poll();
            if let Some(zoomed) = pages.take_zoomed() {
                break zoomed;
            }
            assert!(started.elapsed() < WAIT_LIMIT, "enlargement never arrived");
            std::thread::sleep(Duration::from_millis(5));
        };
        let image = image.expect("drawn");
        assert_eq!((arrived, image.width, image.height), (request, 200, 100));
        assert!(PageImages::open(&dir.join("missing.pdf"), 300, 400).is_err());
    }
}
