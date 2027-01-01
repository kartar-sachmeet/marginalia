//! Rasterises a laid-out page and keeps a small cache of rendered pages.

use super::book::Position;
use super::images::BookImages;
use super::layout::{PageLayout, PlacedImage, PlacedWord};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::Rect;
use crate::gfx::{Canvas, Gray, TextRenderer};
use std::collections::VecDeque;

const MISSING_IMAGE_OUTLINE: f32 = 2.0;

pub fn render_page(page: &PageLayout, text: &mut TextRenderer, images: &mut BookImages) -> Canvas {
    let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
    for PlacedImage { image, x, y, width, height } in &page.images {
        let (left, top) = (x.round().max(0.0) as usize, y.round().max(0.0) as usize);
        let (shown_width, shown_height) = (width.round().max(1.0) as usize, height.round().max(1.0) as usize);
        match images.get(*image, shown_width, shown_height) {
            Some(pixels) => canvas.draw_gray(left, top, pixels.width, pixels.height, &pixels.pixels),
            None => canvas.stroke_rect(Rect::new(*x, *y, *width, *height), Gray::LIGHT, MISSING_IMAGE_OUTLINE),
        }
    }
    for PlacedWord { x, baseline, text: word, face, px, .. } in &page.words {
        text.draw(&mut canvas, *face, *px, *x, *baseline, word, Gray::BLACK);
    }
    canvas
}

/// Most-recently-used cache of rendered pages for the current layout generation.
pub struct PageCache {
    entries: VecDeque<(Position, Canvas)>,
    capacity: usize,
}

impl PageCache {
    pub fn new(capacity: usize) -> Self {
        Self { entries: VecDeque::new(), capacity }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn contains(&self, start: Position) -> bool {
        self.entries.iter().any(|(p, _)| *p == start)
    }

    pub fn get(&mut self, start: Position) -> Option<&Canvas> {
        let index = self.entries.iter().position(|(p, _)| *p == start)?;
        let entry = self.entries.remove(index)?;
        self.entries.push_front(entry);
        self.entries.front().map(|(_, c)| c)
    }

    pub fn insert(&mut self, start: Position, canvas: Canvas) {
        self.entries.retain(|(p, _)| *p != start);
        self.entries.push_front((start, canvas));
        self.entries.truncate(self.capacity);
    }
}
