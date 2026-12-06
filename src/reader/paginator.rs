//! Phased pagination.
//!
//! After a font change the reader must show the right page *now*, not after the
//! whole book is re-laid out. The work is split into phases:
//!
//! 1. **Instant**: the UI thread lays out just the visible page, starting at the
//!    exact reading position (a single page costs a few milliseconds).
//! 2. **Nearby**: a background worker lays out the reading chapter, split at the
//!    reading position so the visible page never jumps, then the chapters nearest it.
//! 3. **Everything else**, spreading outward, so page numbers become exact.
//!
//! Turning to a page the worker hasn't reached is answered immediately by laying
//! out just that page on the UI thread, and the chapter jumps the worker's queue.
//! Every reflow bumps a generation counter; stale work is discarded.

use super::book::{Book, Position};
use super::layout::{layout_chapter, layout_page, LayoutSettings, PageLayout};
use crate::gfx::text::TextMeasurer;
use crate::gfx::Fonts;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

type ChapterPages = Arc<Vec<PageLayout>>;

struct Shared {
    generation: u64,
    chapters: Vec<Option<ChapterPages>>,
    priority: VecDeque<usize>,
}

struct Job {
    generation: u64,
    settings: LayoutSettings,
    anchor: Position,
}

pub struct Paginator {
    book: Arc<Book>,
    shared: Arc<Mutex<Shared>>,
    generation: Arc<AtomicU64>,
    jobs: Sender<Job>,
    settings: LayoutSettings,
    anchor: Position,
    measurer: TextMeasurer,
}

/// Generation used to tell the worker to stop for good.
const SHUTDOWN_GENERATION: u64 = u64::MAX;

impl Paginator {
    pub fn new(book: Arc<Book>, fonts: Arc<Fonts>, settings: LayoutSettings, anchor: Position) -> Self {
        let shared = Arc::new(Mutex::new(Shared { generation: 0, chapters: vec![None; book.chapters.len()], priority: VecDeque::new() }));
        let generation = Arc::new(AtomicU64::new(0));
        let (jobs, receiver) = channel();
        {
            let (book, fonts, shared, generation) = (book.clone(), fonts.clone(), shared.clone(), generation.clone());
            std::thread::Builder::new()
                .name("paginator".into())
                .spawn(move || worker(receiver, book, fonts, shared, generation))
                .expect("spawn pagination worker");
        }
        let mut paginator = Self { book, shared, generation, jobs, settings, anchor, measurer: TextMeasurer::new(fonts) };
        paginator.reflow(settings, anchor);
        paginator
    }

    pub fn book(&self) -> &Arc<Book> {
        &self.book
    }

    pub fn settings(&self) -> LayoutSettings {
        self.settings
    }

    /// Starts a new layout generation anchored at the reading position.
    pub fn reflow(&mut self, settings: LayoutSettings, anchor: Position) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut shared = self.shared.lock().expect("paginator lock");
            shared.generation = generation;
            shared.chapters.iter_mut().for_each(|c| *c = None);
            shared.priority.clear();
        }
        self.settings = settings;
        self.anchor = anchor;
        let _ = self.jobs.send(Job { generation, settings, anchor });
    }

    fn split_for(&self, chapter: usize) -> Option<Position> {
        (self.anchor.chapter == chapter).then_some(self.anchor)
    }

    fn published(&self, chapter: usize) -> Option<ChapterPages> {
        self.shared.lock().expect("paginator lock").chapters.get(chapter).cloned().flatten()
    }

    /// The page starting at `position`. Never waits for the worker.
    pub fn page_at(&mut self, position: Position) -> PageLayout {
        if let Some(pages) = self.published(position.chapter) {
            if let Ok(index) = pages.binary_search_by(|p| p.start.cmp(&position)) {
                return pages[index].clone();
            }
        }
        let stop = self.split_for(position.chapter).filter(|split| position < *split);
        layout_page(&self.book, position, stop, &self.settings, &mut self.measurer)
    }

    pub fn next_start(&self, page: &PageLayout) -> Option<Position> {
        if !page.chapter_end {
            return Some(page.end);
        }
        let next = page.start.chapter + 1;
        if next < self.book.chapters.len() {
            self.prioritize(next);
            Some(Position::chapter_start(next))
        } else {
            None
        }
    }

    pub fn previous_start(&mut self, position: Position) -> Option<Position> {
        if position == Position::chapter_start(position.chapter) {
            let previous = position.chapter.checked_sub(1)?;
            return self.chapter_now(previous).last().map(|p| p.start);
        }
        let pages = self.chapter_now(position.chapter);
        pages.iter().rev().find(|p| p.start < position).map(|p| p.start)
    }

    /// A full chapter layout, computing it here if the worker hasn't yet.
    fn chapter_now(&mut self, chapter: usize) -> ChapterPages {
        if let Some(pages) = self.published(chapter) {
            return pages;
        }
        let pages = Arc::new(layout_chapter(&self.book, chapter, self.split_for(chapter), &self.settings, &mut self.measurer));
        let mut shared = self.shared.lock().expect("paginator lock");
        if shared.generation == self.generation.load(Ordering::SeqCst) {
            shared.chapters[chapter] = Some(pages.clone());
        }
        pages
    }

    pub fn prioritize(&self, chapter: usize) {
        let mut shared = self.shared.lock().expect("paginator lock");
        if shared.chapters.get(chapter).is_some_and(Option::is_none) {
            shared.priority.push_front(chapter);
        }
    }

    /// (chapters laid out, total chapters).
    pub fn progress(&self) -> (usize, usize) {
        let shared = self.shared.lock().expect("paginator lock");
        (shared.chapters.iter().filter(|c| c.is_some()).count(), shared.chapters.len())
    }

    /// Exact (page number, total pages) once the whole book is laid out.
    pub fn page_number(&self, position: Position) -> Option<(usize, usize)> {
        let shared = self.shared.lock().expect("paginator lock");
        let chapters: Option<Vec<&ChapterPages>> = shared.chapters.iter().map(Option::as_ref).collect();
        let chapters = chapters?;
        let before: usize = chapters[..position.chapter].iter().map(|c| c.len()).sum();
        let total = chapters.iter().map(|c| c.len()).sum();
        let index = chapters[position.chapter].iter().rposition(|p| p.start <= position).unwrap_or(0);
        Some((before + index + 1, total))
    }

    /// Where page `number` (counting from 1) starts, once the whole book is laid out.
    pub fn start_of_page(&self, number: usize) -> Option<Position> {
        let shared = self.shared.lock().expect("paginator lock");
        let chapters: Option<Vec<&ChapterPages>> = shared.chapters.iter().map(Option::as_ref).collect();
        let mut remaining = number.checked_sub(1)?;
        for pages in chapters? {
            match pages.get(remaining) {
                Some(page) => return Some(page.start),
                None => remaining -= pages.len(),
            }
        }
        None
    }
}

impl Drop for Paginator {
    fn drop(&mut self) {
        self.generation.store(SHUTDOWN_GENERATION, Ordering::SeqCst);
    }
}

fn worker(jobs: Receiver<Job>, book: Arc<Book>, fonts: Arc<Fonts>, shared: Arc<Mutex<Shared>>, generation: Arc<AtomicU64>) {
    let mut measurer = TextMeasurer::new(fonts);
    while let Ok(mut job) = jobs.recv() {
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        run_job(&job, &book, &shared, &generation, &mut measurer);
    }
}

/// Chapters ordered by distance from the reading chapter: 4, 5, 3, 6, 2, ...
fn outward_order(anchor_chapter: usize, total: usize) -> Vec<usize> {
    let mut order = vec![anchor_chapter];
    for distance in 1..total {
        if anchor_chapter + distance < total {
            order.push(anchor_chapter + distance);
        }
        if let Some(before) = anchor_chapter.checked_sub(distance) {
            order.push(before);
        }
    }
    order
}

/// User-requested chapters first, then the outward queue; skips finished chapters.
fn next_chapter(state: &mut Shared, queue: &mut VecDeque<usize>) -> Option<usize> {
    while let Some(chapter) = state.priority.pop_front() {
        if state.chapters[chapter].is_none() {
            return Some(chapter);
        }
    }
    while let Some(chapter) = queue.pop_front() {
        if state.chapters[chapter].is_none() {
            return Some(chapter);
        }
    }
    None
}

fn run_job(job: &Job, book: &Book, shared: &Mutex<Shared>, generation: &AtomicU64, measurer: &mut TextMeasurer) {
    let mut queue: VecDeque<usize> = outward_order(job.anchor.chapter, book.chapters.len()).into();
    loop {
        if generation.load(Ordering::SeqCst) != job.generation {
            return;
        }
        let next = {
            let mut state = shared.lock().expect("paginator lock");
            next_chapter(&mut state, &mut queue)
        };
        let Some(chapter) = next else { return };
        let split = (job.anchor.chapter == chapter).then_some(job.anchor);
        let pages = Arc::new(layout_chapter(book, chapter, split, &job.settings, measurer));
        let mut state = shared.lock().expect("paginator lock");
        if state.generation == job.generation && state.chapters[chapter].is_none() {
            state.chapters[chapter] = Some(pages);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::book::html_to_blocks;
    use crate::reader::book::Chapter;
    use std::time::{Duration, Instant};

    fn sample_book(chapters: usize, paragraphs: usize) -> Arc<Book> {
        let paragraph = "The quick brown fox jumps over the lazy dog while the reader turns pages. ".repeat(6);
        let html: String = (0..paragraphs).map(|i| format!("<p>{i} {paragraph}</p>")).collect();
        let chapters = (0..chapters).map(|c| Chapter { blocks: html_to_blocks(&format!("<h1>Chapter {c}</h1>{html}")) }).collect();
        Arc::new(Book { title: "Sample".into(), chapters, ..Default::default() })
    }

    fn wait_until_complete(paginator: &Paginator) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while paginator.progress().0 < paginator.progress().1 {
            assert!(Instant::now() < deadline, "pagination did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn outward_order_visits_every_chapter_once() {
        assert_eq!(outward_order(2, 5), vec![2, 3, 1, 4, 0]);
    }

    #[test]
    fn walking_forward_visits_every_page_in_order() {
        let book = sample_book(3, 30);
        let mut paginator = Paginator::new(book, Fonts::load(), LayoutSettings::default(), Position::default());
        wait_until_complete(&paginator);
        let (_, total) = paginator.page_number(Position::default()).unwrap();
        let mut position = Position::default();
        let mut visited = 1;
        loop {
            let page = paginator.page_at(position);
            match paginator.next_start(&page) {
                Some(next) => {
                    assert!(next > position);
                    position = next;
                    visited += 1;
                }
                None => break,
            }
        }
        assert_eq!(visited, total);
    }

    #[test]
    fn page_numbers_and_page_starts_agree() {
        let book = sample_book(3, 30);
        let paginator = Paginator::new(book, Fonts::load(), LayoutSettings::default(), Position::default());
        wait_until_complete(&paginator);
        let (_, total) = paginator.page_number(Position::default()).unwrap();
        for number in [1, total / 2, total] {
            let start = paginator.start_of_page(number).unwrap();
            assert_eq!(paginator.page_number(start).unwrap().0, number);
        }
        assert_eq!(paginator.start_of_page(0), None);
        assert_eq!(paginator.start_of_page(total + 1), None);
    }

    #[test]
    fn reflow_keeps_the_reading_position_as_a_page_start() {
        let book = sample_book(4, 40);
        let mut paginator = Paginator::new(book, Fonts::load(), LayoutSettings::default(), Position::default());
        let mut position = Position::default();
        for _ in 0..7 {
            let page = paginator.page_at(position);
            position = paginator.next_start(&page).unwrap();
        }
        let bigger = LayoutSettings { font_px: 50.0, ..LayoutSettings::default() };
        paginator.reflow(bigger, position);
        // The visible page is available instantly and starts exactly where we were.
        assert_eq!(paginator.page_at(position).start, position);
        wait_until_complete(&paginator);
        // And after the background pass it is still a page boundary.
        let previous = paginator.previous_start(position).unwrap();
        let page = paginator.page_at(previous);
        assert_eq!(page.end, position);
    }

    #[test]
    fn going_back_from_a_chapter_start_reaches_the_previous_chapter() {
        let book = sample_book(2, 10);
        let mut paginator = Paginator::new(book, Fonts::load(), LayoutSettings::default(), Position::default());
        let previous = paginator.previous_start(Position::chapter_start(1)).unwrap();
        assert_eq!(previous.chapter, 0);
    }

    /// Prints reflow timings on a novel-sized book. Run with:
    /// cargo test --release reflow_timing -- --ignored --nocapture
    #[test]
    #[ignore]
    fn reflow_timing() {
        const CHAPTERS: usize = 40;
        const PARAGRAPHS: usize = 60;
        let book = sample_book(CHAPTERS, PARAGRAPHS);
        let mut paginator = Paginator::new(book, Fonts::load(), LayoutSettings::default(), Position::default());
        wait_until_complete(&paginator);
        let deep = Position { chapter: CHAPTERS / 2, block: PARAGRAPHS / 2, offset: 0 };
        let bigger = LayoutSettings { font_px: 46.0, ..LayoutSettings::default() };

        let started = Instant::now();
        paginator.reflow(bigger, deep);
        let page = paginator.page_at(deep);
        let first_page = started.elapsed();
        let next = paginator.next_start(&page).unwrap();
        let _ = paginator.page_at(next);
        let next_page = started.elapsed() - first_page;
        while paginator.published(deep.chapter).is_none() {
            std::thread::sleep(Duration::from_micros(200));
        }
        let chapter = started.elapsed();
        wait_until_complete(&paginator);
        let whole_book = started.elapsed();
        let (_, total) = paginator.page_number(deep).unwrap();
        println!(
            "book: {CHAPTERS} chapters, {total} pages at 46px\n\
             visible page ready: {first_page:?}\n\
             next page (on demand): {next_page:?}\n\
             reading chapter laid out: {chapter:?}\n\
             whole book laid out (background): {whole_book:?}"
        );
    }
}
