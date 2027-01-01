//! What the reader shows: an EPUB laid out into pages, or a PDF's own pages.
//!
//! Both are addressed by `Position`, so notes, the lasso, the AI helper and
//! the magnifier work the same on either. A PDF's page `n` (from 0) is
//! `Position::chapter_start(n)`; its notes are anchored there.

use super::theme::*;
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::image::GrayImage;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::lasso::point_in_polygon;
use super::pdf_zoom::PageZoom;
use crate::pdf::pages::{PageImages, Rendered, ZoomRequest};
use crate::reader::images::BookImages;
use crate::reader::render::{render_page, PageCache};
use crate::reader::{PageLayout, Paginator, Position};
use std::path::Path;

const RENDERED_PAGE_CACHE: usize = 6;

pub enum Pages {
    Book(BookPages),
    Pdf(PdfPages),
}

/// An EPUB: pages laid out from its text, at the reader's font settings.
pub struct BookPages {
    pub paginator: Paginator,
    pub page: PageLayout,
    pub cache: PageCache,
    images: BookImages,
}

/// A PDF: its pages, rendered to fit the screen on a background thread.
pub struct PdfPages {
    images: PageImages,
    title: String,
    index: usize,
    /// The zoomed-in view asked for and not yet arrived.
    wanted_view: Option<ZoomRequest>,
    /// The newest sharp zoomed-in view, or None if the renderer failed on it.
    view: Option<(ZoomRequest, Option<GrayImage>)>,
    view_arrived: bool,
    /// The magnifier's newest enlargement.
    magnified: Option<(ZoomRequest, GrayImage)>,
}

impl BookPages {
    pub fn new(paginator: Paginator, images: BookImages, position: Position) -> Self {
        let mut paginator = paginator;
        let page = paginator.page_at(position);
        Self { paginator, page, cache: PageCache::new(RENDERED_PAGE_CACHE), images }
    }

    /// Renders the next (then previous) page while idle, so turning is a blit.
    fn prefetch_neighbour(&mut self, position: Position, text: &mut TextRenderer) {
        let next = self.paginator.next_start(&self.page);
        let previous = (position != Position::default()).then(|| self.paginator.previous_start(position)).flatten();
        for start in [next, previous].into_iter().flatten() {
            if !self.cache.contains(start) {
                let layout = self.paginator.page_at(start);
                let rendered = render_page(&layout, text, &mut self.images);
                self.cache.insert(start, rendered);
                return;
            }
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer, position: Position) {
        if self.cache.get(position).is_none() {
            let rendered = render_page(&self.page, text, &mut self.images);
            self.cache.insert(position, rendered);
        }
        let page = self.cache.get(position).expect("just inserted");
        canvas.draw_pixmap_scaled(page.pixmap(), canvas.bounds());
    }
}

impl PdfPages {
    /// Opens the PDF at `file`; returns it with the page to start on, which
    /// `position` names unless the file has fewer pages now.
    pub fn open(file: &Path, title: String, position: Position) -> anyhow::Result<(Self, Position)> {
        let mut images = PageImages::open(file, SCREEN_WIDTH as usize, SCREEN_HEIGHT as usize)?;
        let index = position.chapter.min(images.page_count().saturating_sub(1));
        images.show(index);
        let pages = Self { images, title, index, wanted_view: None, view: None, view_arrived: false, magnified: None };
        Ok((pages, Position::chapter_start(index)))
    }

    fn view_request(page: usize, zoom: PageZoom) -> ZoomRequest {
        ZoomRequest { page, region: zoom.visible(), zoom: zoom.scale() }
    }

    /// An enlargement that came in goes to the zoomed view if it is the one
    /// asked for, otherwise to the magnifier.
    fn sort_enlargement(&mut self) {
        let Some((request, image)) = self.images.take_zoomed() else { return };
        if Some(request) == self.wanted_view {
            self.wanted_view = None;
            self.view = Some((request, image));
            self.view_arrived = true;
        } else if let Some(image) = image {
            self.magnified = Some((request, image));
        }
    }

    /// Where the page image's top-left corner sits: centred on the screen.
    fn image_origin(image: &GrayImage) -> Point {
        Point::new(((SCREEN_WIDTH as usize - image.width) / 2) as f32, ((SCREEN_HEIGHT as usize - image.height) / 2) as f32)
    }

    fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        canvas.clear(Gray::WHITE);
        match self.images.current() {
            Some(Rendered::Ready(image)) => {
                let origin = Self::image_origin(image);
                canvas.draw_gray(origin.x as usize, origin.y as usize, image.width, image.height, &image.pixels);
            }
            Some(Rendered::Failed) => Self::draw_status(canvas, text, "This page could not be shown"),
            None => Self::draw_status(canvas, text, "Loading page…"),
        }
    }

    fn draw_status(canvas: &mut Canvas, text: &mut TextRenderer, message: &str) {
        let band = Rect::new(0.0, SCREEN_HEIGHT as f32 / 2.0 - UI_FONT_PX, SCREEN_WIDTH as f32, UI_FONT_PX * 2.0);
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, band, message, Gray::MID, Align::Center);
    }
}

impl Pages {
    pub fn as_book(&self) -> Option<&BookPages> {
        match self {
            Pages::Book(book) => Some(book),
            Pages::Pdf(_) => None,
        }
    }

    pub fn as_book_mut(&mut self) -> Option<&mut BookPages> {
        match self {
            Pages::Book(book) => Some(book),
            Pages::Pdf(_) => None,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Pages::Book(book) => &book.paginator.book().title,
            Pages::Pdf(pdf) => &pdf.title,
        }
    }

    pub fn go_to(&mut self, position: Position) {
        match self {
            Pages::Book(book) => book.page = book.paginator.page_at(position),
            Pages::Pdf(pdf) => {
                pdf.index = position.chapter;
                pdf.images.show(pdf.index);
            }
        }
    }

    /// The first and the following page's start of the page shown: notes
    /// anchored in between belong to it.
    pub fn span(&self) -> (Position, Position) {
        match self {
            Pages::Book(book) => (book.page.start, book.page.end),
            Pages::Pdf(pdf) => (Position::chapter_start(pdf.index), Position::chapter_start(pdf.index + 1)),
        }
    }

    pub fn start(&self) -> Position {
        self.span().0
    }

    pub fn next_start(&self) -> Option<Position> {
        match self {
            Pages::Book(book) => book.paginator.next_start(&book.page),
            Pages::Pdf(pdf) => (pdf.index + 1 < pdf.images.page_count()).then(|| Position::chapter_start(pdf.index + 1)),
        }
    }

    pub fn previous_start(&mut self, position: Position) -> Option<Position> {
        match self {
            Pages::Book(book) => book.paginator.previous_start(position),
            Pages::Pdf(pdf) => pdf.index.checked_sub(1).map(Position::chapter_start),
        }
    }

    /// "Page n of m", once known (an EPUB is still being laid out at first).
    pub fn page_number(&self, position: Position) -> Option<(usize, usize)> {
        match self {
            Pages::Book(book) => book.paginator.page_number(position),
            Pages::Pdf(pdf) => Some((pdf.index + 1, pdf.images.page_count())),
        }
    }

    /// Pages after this one in the book's current chapter, once known. A PDF has none to count.
    pub fn pages_left_in_chapter(&self, position: Position) -> Option<usize> {
        let paginator = &self.as_book()?.paginator;
        let (page, pages) = paginator.page_number(position)?;
        let next = paginator.book().next_contents_chapter(position).and_then(|chapter| paginator.page_number(Position::chapter_start(chapter)));
        Some(next.map_or(pages + 1, |(first, _)| first).saturating_sub(page + 1))
    }

    pub fn start_of_page(&self, number: usize) -> Option<Position> {
        match self {
            Pages::Book(book) => book.paginator.start_of_page(number),
            Pages::Pdf(pdf) => (1..=pdf.images.page_count()).contains(&number).then(|| Position::chapter_start(number - 1)),
        }
    }

    /// The page's text, for the AI. PDFs give none: the AI reads the page image.
    pub fn text(&self) -> String {
        match self {
            Pages::Book(book) => book.paginator.book().text_between(book.page.start, book.page.end),
            Pages::Pdf(_) => String::new(),
        }
    }

    /// The words a lasso loop went round (none for PDFs).
    pub fn words_inside(&self, polygon: &[Point]) -> String {
        let Pages::Book(book) = self else { return String::new() };
        let words = book
            .page
            .words
            .iter()
            // A point inside the word's first letter, halfway up the x-height.
            .filter(|word| point_in_polygon(Point::new(word.x + word.px * 0.3, word.baseline - word.px * 0.3), polygon));
        let mut inside = String::new();
        for word in words {
            match word.hyphenated {
                true => inside.push_str(word.text.trim_end_matches('-')),
                false => inside.extend([word.text.as_str(), " "]),
            }
        }
        inside.trim_end().to_owned()
    }

    /// Whether the page shown can be drawn now (a PDF page may still be rendering).
    pub fn is_ready(&self) -> bool {
        match self {
            Pages::Book(_) => true,
            Pages::Pdf(pdf) => pdf.images.current().is_some(),
        }
    }

    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer, position: Position) {
        match self {
            Pages::Book(book) => book.draw(canvas, text, position),
            Pages::Pdf(pdf) => pdf.draw(canvas, text),
        }
    }

    /// Background work; true if the page shown just arrived (PDF).
    pub fn tick(&mut self, text: &mut TextRenderer, position: Position) -> bool {
        match self {
            Pages::Book(book) => {
                book.prefetch_neighbour(position, text);
                false
            }
            Pages::Pdf(pdf) => {
                let arrived = pdf.images.poll();
                pdf.sort_enlargement();
                arrived
            }
        }
    }

    /// Asks for a sharp picture of the page zoomed as `zoom` (PDFs only).
    pub fn request_view(&mut self, zoom: PageZoom) {
        let Pages::Pdf(pdf) = self else { return };
        let request = (!zoom.is_fit()).then(|| PdfPages::view_request(pdf.index, zoom));
        let have = pdf.view.as_ref().map(|(have, _)| *have);
        if request.is_some() && request != have && request != pdf.wanted_view {
            pdf.images.zoom(request.expect("checked"));
        }
        pdf.wanted_view = request.filter(|request| Some(*request) != have);
    }

    /// The sharp zoomed view for `zoom`: None while it is drawn, Some(None) if
    /// it could not be.
    pub fn view_image(&self, zoom: PageZoom) -> Option<Option<&GrayImage>> {
        let Pages::Pdf(pdf) = self else { return None };
        let request = PdfPages::view_request(pdf.index, zoom);
        pdf.view.as_ref().filter(|(have, _)| *have == request).map(|(_, image)| image.as_ref())
    }

    /// Whether a zoomed view asked for has come in since the last call.
    pub fn take_view_arrived(&mut self) -> bool {
        match self {
            Pages::Pdf(pdf) => std::mem::take(&mut pdf.view_arrived),
            Pages::Book(_) => false,
        }
    }

    /// Asks for a sharp picture of `source` (in page points). Only PDFs have one
    /// to give: they can be drawn again at any size.
    /// Asks for a sharp picture of `source`; false when none is coming (ebooks,
    /// or a PDF page still loading).
    pub fn magnify(&mut self, source: Rect, zoom: f32) -> bool {
        let Pages::Pdf(pdf) = self else { return false };
        pdf.images.zoom(ZoomRequest { page: pdf.index, region: source, zoom });
        true
    }

    /// A sharp picture asked for with `magnify` that has arrived: the screen
    /// area it shows, and the picture.
    pub fn take_magnified(&mut self) -> Option<(Rect, GrayImage)> {
        let Pages::Pdf(pdf) = self else { return None };
        let (request, image) = pdf.magnified.take()?;
        (request.page == pdf.index).then_some((request.region, image))
    }
}
