//! The ebook reader: instant page turns, instant reflow after font changes,
//! a linked table of contents, pen notes written straight onto pages, the
//! next-page pen corner and the AI panel.
//!
//! The pen only writes, and never turns the page by itself: pages turn with the
//! pen through the dog-ear corners (bottom-left back, bottom-right forward),
//! and tapping the page number shows the bars. The eraser end erases notes.
//! Fingers tap and swipe to turn pages but never write.
//!
//! Beside the page number sit the lasso and the AI button. The lasso hides the
//! AI panel; after a loop you write the request right on the page and tap the
//! "To AI" flag (see `lasso_context`). The helper's marks land on the page as
//! AI ink and text, its worked answer on the helper sheet.

use super::ai_drawing::{add_coordinate_grid, text_hit, to_content, Drawn};
use super::ai_drawing::handwriting_png;
use super::ai_panel::{AiPanel, PanelEvent, PanelMode, PanelOutcome, AI_IMAGE_MAX_EDGE};
use super::lasso_context::{ContextAction, ContextPart, LassoContext};
use super::page_render::draw_text_item;
use super::page_corner::{CornerResult, PageCorner, Side};
use super::theme::*;
use super::widgets::{hline, icon_button, popover, text_button};
use super::{Action, UiContext};
use crate::ai::requests::{CanvasImage, HelpRequest, HelperReply, Selection};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::eraser::erase_at;
use crate::ink::lasso::point_in_polygon;
use crate::ink::{InkTool, Stroke, StrokePoint};
use crate::input::{classify_swipe, InputEvent, Key, PenEnd, Phase, SwipeDirection};
use crate::library::{BookAnnotations, DocumentKind, ItemId, ReadingProgress};
use crate::reader::layout::{FONT_STEP_PX, MARGIN_STEP, MAX_FONT_PX, MAX_MARGIN, MIN_FONT_PX, MIN_MARGIN};
use crate::reader::images::BookImages;
use crate::reader::render::{render_page, PageCache};
use crate::reader::{Book, FontFamily, LayoutSettings, PageLayout, Paginator, Position};
use std::sync::Arc;
use std::time::Instant;

const RENDERED_PAGE_CACHE: usize = 6;
const CONTENTS_ROW_HEIGHT: f32 = 96.0;
const CONTENTS_SIDE_PADDING: f32 = 48.0;
/// Extra indent per nesting level of the table of contents.
const CONTENTS_INDENT: f32 = 44.0;
const CONTENTS_PAGER_HEIGHT: f32 = 120.0;
/// Width of the bar marking the chapter you are reading.
const CURRENT_MARKER_WIDTH: f32 = 8.0;
const ANNOTATION_TOOL: InkTool = InkTool::Fineliner;
const MIN_STROKE_POINTS: usize = 2;
/// Fingers wobble more than a pen tip while tapping.
const FINGER_TAP_SLOP_PX: f32 = 30.0;
const SETTINGS_ROW_HEIGHT: f32 = 96.0;
const SETTINGS_WIDTH: f32 = 680.0;
const SETTINGS_LABEL_WIDTH: f32 = 170.0;
const LINE_SPACING_STEP: f32 = 0.1;
const LINE_SPACING_RANGE: (f32, f32) = (1.0, 2.0);
const FOOTER_BASELINE_FROM_BOTTOM: f32 = 40.0;
/// Fraction of the screen width on each side that turns pages when tapped.
const TURN_ZONE_FRACTION: f32 = 0.3;
/// A lasso loop needs at least this many points, and this size, to select anything.
const MIN_LASSO_POINTS: usize = 3;
const MIN_LASSO_EDGE: f32 = 20.0;
/// Margin kept around the lassoed region in the crop sent to the AI.
const SELECTION_CROP_MARGIN: f32 = 16.0;
const LASSO_LINE_WIDTH: f32 = 2.0;
/// The lasso and AI buttons beside the page number.
const FOOTER_BUTTON: f32 = 64.0;
const FOOTER_BUTTON_GAP: f32 = 20.0;

enum Gesture {
    Idle,
    /// A finger is down (or the pen, on the contents list): a tap or a swipe.
    Tap(Point),
    Ink(Stroke),
    Erase,
    Panel,
    Corner(Side),
    /// Drawing a lasso loop for the AI helper.
    Lasso(Vec<Point>),
}

/// The table of contents overlay; `first` is the first entry shown.
struct ContentsList {
    first: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsControl {
    Family(usize),
    SizeDown,
    SizeUp,
    SpacingDown,
    SpacingUp,
    MarginDown,
    MarginUp,
    Justify,
}

pub struct ReaderView {
    id: ItemId,
    paginator: Paginator,
    position: Position,
    page: PageLayout,
    cache: PageCache,
    images: BookImages,
    chrome: bool,
    settings_open: bool,
    contents: Option<ContentsList>,
    annotations: BookAnnotations,
    ai: AiPanel,
    previous_corner: PageCorner,
    next_corner: PageCorner,
    gesture: Gesture,
    send_requested: bool,
    last_progress: (usize, usize),
    /// How long the last reflow took to show the first page, shown briefly in the footer.
    last_reflow_ms: Option<u128>,
    lasso: LassoContext,
    /// Whether the AI panel was open when the lasso hid it.
    panel_hidden_for_lasso: bool,
    /// The page a helper request is about, so its marks land there even after a page turn.
    help_page: Option<Position>,
}

impl ReaderView {
    pub fn open(id: ItemId, ctx: &mut UiContext) -> Result<Self, String> {
        let meta = ctx.library.document(&id).ok_or("document not found")?.clone();
        let DocumentKind::Ebook { file } = &meta.kind else { return Err("not an ebook".into()) };
        let book = Arc::new(Book::load(file).map_err(|e| e.to_string())?);
        let mut position = meta.position.unwrap_or_default();
        if position.chapter >= book.chapters.len() {
            position = Position::default();
        }
        let images = BookImages::new(book.clone());
        let mut paginator = Paginator::new(book, ctx.text.fonts().clone(), ctx.library.reader_settings, position);
        let page = paginator.page_at(position);
        Ok(Self {
            id: id.clone(),
            paginator,
            position,
            page,
            cache: PageCache::new(RENDERED_PAGE_CACHE),
            images,
            chrome: false,
            settings_open: false,
            contents: None,
            annotations: ctx.store.load_annotations(&id),
            ai: AiPanel::new(PanelMode::Ask, ctx.store.load_notes(&id)).with_helper(ctx.store.load_helper_sheet(&id)),
            previous_corner: PageCorner::new(Side::Left),
            next_corner: PageCorner::new(Side::Right),
            gesture: Gesture::Idle,
            send_requested: false,
            last_progress: (0, 0),
            last_reflow_ms: None,
            lasso: LassoContext::new(),
            panel_hidden_for_lasso: false,
            help_page: None,
        })
    }

    pub fn save(&mut self, ctx: &mut UiContext) {
        let progress = self.paginator.page_number(self.position).map(|(page, pages)| ReadingProgress { page, pages });
        if let Some(meta) = ctx.library.document_mut(&self.id) {
            meta.position = Some(self.position);
            // Still laying out: keep the last known page rather than none.
            meta.reading_progress = progress.or(meta.reading_progress);
        }
        ctx.library.touch(&self.id);
        let _ = ctx.store.save_notes(&self.id, self.ai.notes());
        self.save_annotations(ctx);
        if let Some(sheet) = self.ai.sheet() {
            let _ = ctx.store.save_helper_sheet(&self.id, sheet);
        }
        ctx.save_library();
    }

    fn save_sheet_if_changed(&mut self, ctx: &UiContext) {
        if let Some(sheet) = self.ai.unsaved_sheet() {
            if let Err(error) = ctx.store.save_helper_sheet(&self.id, sheet) {
                eprintln!("marginalia: could not save the helper sheet: {error}");
            }
        }
    }

    fn save_annotations(&mut self, ctx: &UiContext) {
        self.annotations.prune();
        if let Err(error) = ctx.store.save_annotations(&self.id, &self.annotations) {
            eprintln!("marginalia: could not save book notes: {error}");
        }
    }

    fn go_to(&mut self, position: Position) {
        self.position = position;
        self.page = self.paginator.page_at(position);
    }

    fn next_page(&mut self) -> Action {
        if !self.lasso.allows_page_turns() {
            return Action::None;
        }
        match self.paginator.next_start(&self.page) {
            Some(next) => {
                self.go_to(next);
                Action::TurnedPage
            }
            None => Action::None,
        }
    }

    fn previous_page(&mut self) -> Action {
        if !self.lasso.allows_page_turns() {
            return Action::None;
        }
        match self.paginator.previous_start(self.position) {
            Some(previous) => {
                self.go_to(previous);
                Action::TurnedPage
            }
            None => Action::None,
        }
    }

    fn apply_settings(&mut self, settings: LayoutSettings, ctx: &mut UiContext) {
        let started = Instant::now();
        self.paginator.reflow(settings, self.position);
        self.cache.clear();
        self.contents = None;
        self.page = self.paginator.page_at(self.position);
        self.last_reflow_ms = Some(started.elapsed().as_millis());
        ctx.library.reader_settings = settings;
        ctx.save_library();
    }

    // ----- layout of chrome ---------------------------------------------------

    fn top_button(slot_from_right: usize) -> Rect {
        const GAP: f32 = 16.0;
        let x = SCREEN_WIDTH as f32 - GAP - (slot_from_right as f32 + 1.0) * (TOOL_BUTTON_SIZE + GAP);
        Rect::new(x, (TOPBAR_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn back_button() -> Rect {
        Rect::new(16.0, (TOPBAR_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn settings_rect() -> Rect {
        const SETTINGS_ROWS: f32 = 5.0;
        Rect::new(SCREEN_WIDTH as f32 - SETTINGS_WIDTH - 24.0, TOPBAR_HEIGHT + 12.0, SETTINGS_WIDTH, SETTINGS_ROWS * SETTINGS_ROW_HEIGHT + 24.0)
    }

    fn settings_controls() -> Vec<(Rect, SettingsControl)> {
        const BUTTON: f32 = 76.0;
        let area = Self::settings_rect().inflate(-12.0);
        let row = |i: usize| area.y + i as f32 * SETTINGS_ROW_HEIGHT + (SETTINGS_ROW_HEIGHT - BUTTON) / 2.0;
        let controls_x = area.x + SETTINGS_LABEL_WIDTH;
        let controls_w = area.right() - controls_x;
        let family_w = (controls_w - 2.0 * 12.0) / 3.0;
        let mut out: Vec<(Rect, SettingsControl)> = (0..FontFamily::ALL.len())
            .map(|i| (Rect::new(controls_x + i as f32 * (family_w + 12.0), row(0), family_w, BUTTON), SettingsControl::Family(i)))
            .collect();
        let stepper = |i: usize, down: SettingsControl, up: SettingsControl| {
            [(Rect::new(controls_x, row(i), BUTTON, BUTTON), down), (Rect::new(area.right() - BUTTON, row(i), BUTTON, BUTTON), up)]
        };
        out.extend(stepper(1, SettingsControl::SizeDown, SettingsControl::SizeUp));
        out.extend(stepper(2, SettingsControl::SpacingDown, SettingsControl::SpacingUp));
        out.extend(stepper(3, SettingsControl::MarginDown, SettingsControl::MarginUp));
        out.push((Rect::new(controls_x, row(4), controls_w, BUTTON), SettingsControl::Justify));
        out
    }

    fn contents_area() -> Rect {
        Rect::new(0.0, TOPBAR_HEIGHT + RULE_WIDTH, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32 - TOPBAR_HEIGHT - RULE_WIDTH)
    }

    fn contents_rows_per_screen() -> usize {
        ((Self::contents_area().h - CONTENTS_PAGER_HEIGHT) / CONTENTS_ROW_HEIGHT) as usize
    }

    fn contents_row(slot: usize) -> Rect {
        let area = Self::contents_area();
        Rect::new(0.0, area.y + slot as f32 * CONTENTS_ROW_HEIGHT, area.w, CONTENTS_ROW_HEIGHT)
    }

    fn contents_pager(forward: bool) -> Rect {
        const BUTTON: f32 = 96.0;
        let area = Self::contents_area();
        let y = area.bottom() - CONTENTS_PAGER_HEIGHT + (CONTENTS_PAGER_HEIGHT - BUTTON) / 2.0;
        let x = if forward { area.right() - CONTENTS_SIDE_PADDING - BUTTON } else { CONTENTS_SIDE_PADDING };
        Rect::new(x, y, BUTTON, BUTTON)
    }

    fn open_contents(&mut self) {
        let per_screen = Self::contents_rows_per_screen().max(1);
        let current = self.paginator.book().contents_index_at(self.position).unwrap_or(0);
        self.contents = Some(ContentsList { first: current / per_screen * per_screen });
    }

    // ----- input --------------------------------------------------------------

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let action = match *event {
            InputEvent::Key(Key::Right | Key::Down) | InputEvent::Swipe { direction: SwipeDirection::Forward } => self.next_page(),
            InputEvent::Key(Key::Left | Key::Up) | InputEvent::Swipe { direction: SwipeDirection::Backward } => self.previous_page(),
            InputEvent::Key(Key::Escape) => {
                self.save(ctx);
                Action::Home
            }
            InputEvent::Pen { phase, pos, pressure, end } => self.handle_pen(phase, pos, pressure, end, canvas, ctx),
            // Handled by the app before it reaches any screen.
            InputEvent::Key(Key::Menu) => Action::None,
        };
        if std::mem::take(&mut self.send_requested) && self.send_to_ai(ctx) {
            return Action::TurnedPage;
        }
        action
    }

    /// Asks the helper about this page, with whatever the lasso collected and
    /// the instruction written beside it. Returns whether it went back to the
    /// page the lasso started on.
    fn send_to_ai(&mut self, ctx: &mut UiContext) -> bool {
        if !self.ai.can_send_selection() {
            return false;
        }
        let page_text = self.paginator.book().text_between(self.page.start, self.page.end);
        let book_title = self.paginator.book().title.clone();
        let mut gridded = self.page_with_notes(ctx);
        add_coordinate_grid(&mut gridded, &mut ctx.text);
        let page_image = match gridded.region_png(gridded.bounds(), Some(AI_IMAGE_MAX_EDGE)) {
            Ok((png, width, height)) => CanvasImage { png, width, height },
            Err(error) => {
                eprintln!("marginalia: could not prepare the page for the AI: {error}");
                return false;
            }
        };
        let current_page = self.page.start;
        let selections = self
            .lasso
            .parts()
            .iter()
            .map(|part| Selection {
                png: part.png.clone(),
                page: part.page_number,
                on_current_page: part.page_start == current_page,
                bounds: [part.bounds.x, part.bounds.y, part.bounds.w, part.bounds.h],
                text: part.text.clone(),
            })
            .collect();
        let request = HelpRequest {
            instruction_png: handwriting_png(self.lasso.instruction(), AI_IMAGE_MAX_EDGE),
            book_title,
            page_text,
            page: page_image,
            selections,
            sheet_png: None,
            sheet_width: 0,
        };
        self.help_page = Some(current_page);
        let from_lasso = self.lasso.is_active();
        self.ai.send_help(request, &mut ctx.text);
        from_lasso && self.finish_lasso_send(ctx)
    }

    /// The request is out: keep the handwriting where it was asked, show
    /// "Thinking…", and go back to the page the lasso started on. The panel
    /// opens when the answer arrives.
    fn finish_lasso_send(&mut self, ctx: &mut UiContext) -> bool {
        let asked_on = self.page.start;
        let sent = self.lasso.sent(asked_on);
        for stroke in sent.instruction {
            self.annotations.add(asked_on, stroke);
        }
        self.save_annotations(ctx);
        if sent.origin == asked_on {
            return false;
        }
        self.go_to(sent.origin);
        true
    }

    /// The page as the user sees it: the book's text and pictures plus their notes.
    fn page_with_notes(&mut self, ctx: &mut UiContext) -> Canvas {
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        self.draw_page_and_notes(&mut canvas, ctx);
        canvas
    }

    /// The circled part of this page: a sharp crop and the book text inside the loop.
    fn context_part(&mut self, polygon: Vec<Point>, bounds: Rect, ctx: &mut UiContext) -> Option<ContextPart> {
        let page = self.page_with_notes(ctx);
        let (png, _, _) = page.region_png(bounds.inflate(SELECTION_CROP_MARGIN), Some(AI_IMAGE_MAX_EDGE)).ok()?;
        let words: Vec<&str> = self
            .page
            .words
            .iter()
            // A point inside the word's first letter, halfway up the x-height.
            .filter(|word| point_in_polygon(Point::new(word.x + word.px * 0.3, word.baseline - word.px * 0.3), &polygon))
            .map(|word| word.text.as_str())
            .collect();
        Some(ContextPart {
            page_start: self.page.start,
            page_number: self.paginator.page_number(self.position).map(|(page, _)| page),
            polygon,
            bounds,
            png,
            text: words.join(" "),
        })
    }

    fn handle_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        match self.gesture {
            Gesture::Panel => return self.panel_event(phase, pos, pressure, end, canvas),
            Gesture::Corner(side) => {
                let corner = match side {
                    Side::Left => &mut self.previous_corner,
                    Side::Right => &mut self.next_corner,
                };
                let result = corner.handle(phase, pos, self.ai.top());
                if phase == Phase::Up {
                    self.gesture = Gesture::Idle;
                }
                return match (result, side) {
                    (CornerResult::Turn, Side::Left) => self.previous_page(),
                    (CornerResult::Turn, Side::Right) => self.next_page(),
                    _ => Action::None,
                };
            }
            Gesture::Tap(start) => {
                if phase != Phase::Up {
                    return Action::None;
                }
                self.gesture = Gesture::Idle;
                return if start.distance_to(pos) <= FINGER_TAP_SLOP_PX { self.tap(pos) } else { self.swipe(start, pos) };
            }
            Gesture::Ink(_) => return self.continue_ink(phase, pos, pressure, canvas, ctx),
            Gesture::Lasso(_) => return self.continue_lasso(phase, pos, canvas, ctx),
            Gesture::Erase => {
                let action = self.erase(pos, &mut ctx.text);
                if phase == Phase::Up {
                    self.gesture = Gesture::Idle;
                    self.save_annotations(ctx);
                }
                return action;
            }
            Gesture::Idle => {}
        }
        if phase != Phase::Down {
            return Action::None;
        }
        if self.ai.contains(pos) {
            if end == PenEnd::Finger && self.ai.is_writing_area(pos) {
                return Action::None;
            }
            self.gesture = Gesture::Panel;
            return self.panel_event(phase, pos, pressure, end, canvas);
        }
        if matches!(end, PenEnd::Tip | PenEnd::Finger) {
            if let Some(action) = self.press_footer(pos) {
                return action;
            }
            if let Some(action) = self.lasso.press(pos, self.page.start) {
                return self.lasso_action(action);
            }
        }
        if end == PenEnd::Tip && self.contents.is_none() && self.lasso.allows_page_turns() {
            for side in [Side::Left, Side::Right] {
                let corner = if side == Side::Left { &mut self.previous_corner } else { &mut self.next_corner };
                if let CornerResult::Consumed = corner.handle(phase, pos, self.ai.top()) {
                    self.gesture = Gesture::Corner(side);
                    return Action::None;
                }
            }
        }
        if self.chrome {
            if let Some(action) = self.press_chrome(pos, ctx) {
                return action;
            }
        }
        self.gesture = match end {
            _ if self.contents.is_some() => Gesture::Tap(pos),
            PenEnd::Tip if Self::page_number_button().contains(pos) && !self.lasso.is_active() => {
                self.chrome = !self.chrome;
                self.settings_open = false;
                return Action::Redraw;
            }
            PenEnd::Tip if self.lasso.wants_loop() => Gesture::Lasso(vec![pos]),
            PenEnd::Tip => Gesture::Ink(Self::start_stroke(pos, pressure)),
            PenEnd::Eraser => {
                self.gesture = Gesture::Erase;
                return self.erase(pos, &mut ctx.text);
            }
            PenEnd::Finger => Gesture::Tap(pos),
        };
        Action::None
    }

    fn start_stroke(pos: Point, pressure: f32) -> Stroke {
        let mut stroke = Stroke::new(ANNOTATION_TOOL, ANNOTATION_TOOL.default_width());
        stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
        stroke
    }

    /// The page number at the bottom: tapping it with the pen shows the bars.
    fn page_number_button() -> Rect {
        const WIDTH: f32 = 420.0;
        let height = FOOTER_BASELINE_FROM_BOTTOM * 2.0;
        Rect::new((SCREEN_WIDTH as f32 - WIDTH) / 2.0, SCREEN_HEIGHT as f32 - height, WIDTH, height)
    }

    fn footer_button(left_of_page_number: bool) -> Rect {
        let number = Self::page_number_button();
        let x = if left_of_page_number { number.x - FOOTER_BUTTON_GAP - FOOTER_BUTTON } else { number.right() + FOOTER_BUTTON_GAP };
        Rect::new(x, number.y + (number.h - FOOTER_BUTTON) / 2.0, FOOTER_BUTTON, FOOTER_BUTTON)
    }

    fn lasso_button() -> Rect {
        Self::footer_button(true)
    }

    fn ai_button() -> Rect {
        Self::footer_button(false)
    }

    /// The lasso and AI buttons, with pen or finger.
    fn press_footer(&mut self, pos: Point) -> Option<Action> {
        if Self::lasso_button().contains(pos) {
            let was_active = self.lasso.is_active();
            self.lasso.button_tapped(self.page.start);
            match (was_active, self.lasso.is_active()) {
                (false, true) => self.hide_panel_for_lasso(),
                (true, false) => self.restore_panel_after_lasso(),
                _ => {}
            }
            return Some(Action::Redraw);
        }
        if Self::ai_button().contains(pos) {
            self.lasso.reset();
            self.panel_hidden_for_lasso = false;
            self.ai.toggle();
            return Some(Action::Redraw);
        }
        None
    }

    fn lasso_action(&mut self, action: ContextAction) -> Action {
        match action {
            ContextAction::Redraw => {}
            ContextAction::Send => self.send_requested = true,
            ContextAction::Cancelled => self.restore_panel_after_lasso(),
            ContextAction::GoToPage(number) => {
                if let Some(start) = self.paginator.start_of_page(number) {
                    self.go_to(start);
                    return Action::TurnedPage;
                }
            }
        }
        Action::Redraw
    }

    /// Clears the page for circling: the AI panel and the bars go away.
    fn hide_panel_for_lasso(&mut self) {
        self.panel_hidden_for_lasso = self.ai.visible;
        self.ai.visible = false;
        self.chrome = false;
        self.settings_open = false;
    }

    fn restore_panel_after_lasso(&mut self) {
        if std::mem::take(&mut self.panel_hidden_for_lasso) {
            self.ai.visible = true;
        }
    }

    fn continue_ink(&mut self, phase: Phase, pos: Point, pressure: f32, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let Gesture::Ink(stroke) = &mut self.gesture else { return Action::None };
        let far_enough = stroke.points.last().is_none_or(|last| last.pos().distance_to(pos) >= MIN_POINT_DISTANCE);
        if far_enough {
            stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
            stroke.render_segment(canvas, stroke.points.len() - 1);
        }
        if phase == Phase::Up {
            if let Gesture::Ink(stroke) = std::mem::replace(&mut self.gesture, Gesture::Idle) {
                // A touch without movement leaves no mark worth keeping.
                if stroke.points.len() < MIN_STROKE_POINTS {
                    return Action::None;
                }
                if self.lasso.takes_writing() {
                    self.lasso.add_instruction(stroke);
                } else {
                    self.annotations.add(self.page.start, stroke);
                    self.save_annotations(ctx);
                }
            }
        }
        Action::None
    }

    /// Draws the lasso loop as it goes; on lift, keeps what it circled.
    fn continue_lasso(&mut self, phase: Phase, pos: Point, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let Gesture::Lasso(points) = &mut self.gesture else { return Action::None };
        if let Some(&last) = points.last() {
            if last.distance_to(pos) >= MIN_POINT_DISTANCE {
                canvas.line(last, pos, Gray::DARK, LASSO_LINE_WIDTH);
                points.push(pos);
            }
        }
        if phase != Phase::Up {
            return Action::None;
        }
        let Gesture::Lasso(polygon) = std::mem::replace(&mut self.gesture, Gesture::Idle) else { return Action::None };
        let bounds = Rect::bounding(polygon.iter().copied()).filter(|b| b.w.min(b.h) >= MIN_LASSO_EDGE && polygon.len() >= MIN_LASSO_POINTS);
        // A stray scribble is ignored; the lasso stays ready for a real loop.
        if let Some(part) = bounds.and_then(|bounds| self.context_part(polygon, bounds, ctx)) {
            self.lasso.add_part(part);
        }
        Action::Redraw
    }

    fn erase(&mut self, pos: Point, text: &mut TextRenderer) -> Action {
        let mut changed = self.lasso.erase_instruction(pos);
        for strokes in self.annotations.on_page_mut(self.page.start, self.page.end) {
            changed |= erase_at(strokes, pos, ERASER_RADIUS);
        }
        for texts in self.annotations.texts_on_page_mut(self.page.start, self.page.end) {
            let before = texts.len();
            texts.retain(|item| !text_hit(text, item, pos, ERASER_RADIUS));
            changed |= texts.len() != before;
        }
        if changed {
            Action::Redraw
        } else {
            Action::None
        }
    }

    fn panel_event(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas) -> Action {
        if phase == Phase::Up {
            self.gesture = Gesture::Idle;
        }
        match self.ai.handle_pen(phase, pos, pressure, end) {
            PanelEvent::LassoRequested => {
                self.lasso.start_single(self.page.start);
                self.hide_panel_for_lasso();
                // The panel already hid itself; it reopens if the lasso is cancelled.
                self.panel_hidden_for_lasso = true;
                Action::Redraw
            }
            PanelEvent::Redraw if phase != Phase::Up && self.ai.draw_latest_segment(canvas) => Action::None,
            PanelEvent::None => Action::None,
            PanelEvent::SendRequested => {
                self.send_requested = true;
                Action::Redraw
            }
            _ => Action::Redraw,
        }
    }

    fn tap(&mut self, pos: Point) -> Action {
        if self.contents.is_some() {
            return self.tap_contents(pos);
        }
        let width = SCREEN_WIDTH as f32;
        if pos.x < width * TURN_ZONE_FRACTION {
            self.previous_page()
        } else if pos.x > width * (1.0 - TURN_ZONE_FRACTION) {
            self.next_page()
        } else if self.lasso.is_active() {
            Action::None
        } else {
            self.chrome = !self.chrome;
            self.settings_open = false;
            Action::Redraw
        }
    }

    /// A tap on the table of contents: page through it, or jump to a chapter.
    fn tap_contents(&mut self, pos: Point) -> Action {
        let Some(list) = self.contents.as_mut() else { return Action::None };
        let per_screen = Self::contents_rows_per_screen().max(1);
        let total = self.paginator.book().contents.len();
        if Self::contents_pager(false).contains(pos) {
            list.first = list.first.saturating_sub(per_screen);
            return Action::Redraw;
        }
        if Self::contents_pager(true).contains(pos) {
            if list.first + per_screen < total {
                list.first += per_screen;
            }
            return Action::Redraw;
        }
        let slot = (0..per_screen).find(|&slot| Self::contents_row(slot).contains(pos));
        let chapter = slot.and_then(|slot| self.paginator.book().contents.get(list.first + slot)).map(|entry| entry.chapter);
        if let Some(chapter) = chapter {
            self.go_to(Position::chapter_start(chapter));
            self.contents = None;
            self.chrome = false;
        }
        Action::Redraw
    }

    fn swipe(&mut self, start: Point, end: Point) -> Action {
        match classify_swipe(start, end) {
            Some(SwipeDirection::Forward) => self.next_page(),
            Some(SwipeDirection::Backward) => self.previous_page(),
            None => Action::None,
        }
    }

    /// Handles a press on the top bar or settings; `None` if it hit neither.
    fn press_chrome(&mut self, pos: Point, ctx: &mut UiContext) -> Option<Action> {
        if Self::back_button().contains(pos) {
            self.save(ctx);
            return Some(Action::Home);
        }
        if Self::top_button(0).contains(pos) {
            self.settings_open = false;
            if self.contents.take().is_none() {
                self.open_contents();
            }
            return Some(Action::Redraw);
        }
        if Self::top_button(1).contains(pos) {
            self.settings_open = !self.settings_open;
            self.contents = None;
            return Some(Action::Redraw);
        }
        if self.settings_open && Self::settings_rect().contains(pos) {
            if let Some((_, control)) = Self::settings_controls().into_iter().find(|(r, _)| r.contains(pos)) {
                let settings = adjust(self.paginator.settings(), control);
                if settings != self.paginator.settings() {
                    self.apply_settings(settings, ctx);
                }
            }
            return Some(Action::Redraw);
        }
        if pos.y < TOPBAR_HEIGHT {
            return Some(Action::None);
        }
        None
    }

    // ----- background work ----------------------------------------------------

    pub fn tick(&mut self, ctx: &mut UiContext) -> Action {
        let mut action = Action::None;
        if self.ai.auto_send_due() {
            self.send_to_ai(ctx);
            action = Action::Redraw;
        }
        if let Some(outcome) = self.ai.tick() {
            if let PanelOutcome::Helped(reply) = outcome {
                self.apply_help(&reply, ctx);
            }
            let _ = ctx.store.save_notes(&self.id, self.ai.notes());
            action = Action::Redraw;
        }
        // Answered or failed: the panel opens with the answer (or the error).
        if self.lasso.is_waiting() && !self.ai.is_waiting_for_reply() {
            self.lasso.answered();
            self.panel_hidden_for_lasso = false;
            self.ai.show_helper();
            action = Action::Redraw;
        }
        self.save_sheet_if_changed(ctx);
        let progress = self.paginator.progress();
        if progress != self.last_progress {
            self.last_progress = progress;
            action = Action::Redraw;
        }
        self.prefetch_neighbour(ctx);
        action
    }

    /// The helper's marks go on the page it was asked about; its worked answer on the sheet.
    fn apply_help(&mut self, reply: &HelperReply, ctx: &mut UiContext) {
        let page = self.help_page.take().unwrap_or(self.page.start);
        let screen = Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        for drawn in reply.page_items.iter().filter_map(|item| to_content(item, screen)) {
            match drawn {
                Drawn::Stroke(stroke) => self.annotations.add(page, stroke),
                Drawn::Text(text) => self.annotations.add_text(page, text),
            }
        }
        self.save_annotations(ctx);
        self.ai.add_to_sheet(reply, &mut ctx.text);
    }

    /// Renders the next (then previous) page while idle, so turning is a blit.
    fn prefetch_neighbour(&mut self, ctx: &mut UiContext) {
        let next = self.paginator.next_start(&self.page);
        let previous = (self.position != Position::default()).then(|| self.paginator.previous_start(self.position)).flatten();
        for start in [next, previous].into_iter().flatten() {
            if !self.cache.contains(start) {
                let layout = self.paginator.page_at(start);
                let rendered = render_page(&layout, &mut ctx.text, &mut self.images);
                self.cache.insert(start, rendered);
                return;
            }
        }
    }

    // ----- drawing ------------------------------------------------------------

    fn draw_page_and_notes(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        if self.cache.get(self.position).is_none() {
            let rendered = render_page(&self.page, &mut ctx.text, &mut self.images);
            self.cache.insert(self.position, rendered);
        }
        let page = self.cache.get(self.position).expect("just inserted");
        canvas.draw_pixmap_scaled(page.pixmap(), canvas.bounds());
        for stroke in self.annotations.on_page(self.page.start, self.page.end) {
            stroke.render(canvas);
        }
        for item in self.annotations.texts_on_page(self.page.start, self.page.end) {
            draw_text_item(canvas, &mut ctx.text, item);
        }
    }

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        self.draw_page_and_notes(canvas, ctx);
        self.draw_footer(canvas, ctx);
        // The corners stay with the bars shown, so pages still turn.
        if self.contents.is_none() && self.lasso.allows_page_turns() {
            self.previous_corner.draw(canvas, self.ai.top());
            self.next_corner.draw(canvas, self.ai.top());
        }
        if self.chrome {
            self.draw_top_bar(canvas, ctx);
        }
        if let Some(list) = &self.contents {
            self.draw_contents(canvas, ctx, list.first);
            self.draw_top_bar(canvas, ctx);
        }
        if self.settings_open {
            self.draw_settings(canvas, ctx);
        }
        let page_count = self.paginator.page_number(self.position).map(|(_, pages)| pages);
        self.lasso.draw(canvas, &mut ctx.text, self.page.start, page_count);
        self.ai.draw(canvas, &mut ctx.text);
    }

    fn draw_footer(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let (done, total) = self.last_progress;
        let mut label = match self.paginator.page_number(self.position) {
            Some((page, pages)) => format!("{page} of {pages}"),
            None => format!("Laying out… {done}/{total} chapters"),
        };
        if let Some(ms) = self.last_reflow_ms.filter(|_| done < total) {
            label.push_str(&format!("  ·  page ready in {ms} ms"));
        }
        let baseline_area = Rect::new(0.0, SCREEN_HEIGHT as f32 - FOOTER_BASELINE_FROM_BOTTOM * 2.0, SCREEN_WIDTH as f32, FOOTER_BASELINE_FROM_BOTTOM * 2.0);
        canvas.fill_rect(baseline_area.inflate(-4.0), Gray::WHITE);
        ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, baseline_area, &label, Gray::MID, Align::Center);
        icon_button(canvas, Self::lasso_button(), Icon::Lasso, self.lasso.is_active());
        icon_button(canvas, Self::ai_button(), Icon::Sparkle, self.ai.visible);
    }

    fn draw_top_bar(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let bar = Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, TOPBAR_HEIGHT);
        canvas.fill_rect(bar, Gray::WHITE);
        hline(canvas, 0.0, TOPBAR_HEIGHT, SCREEN_WIDTH as f32, Gray::BLACK);
        icon_button(canvas, Self::back_button(), Icon::Back, false);
        icon_button(canvas, Self::top_button(0), Icon::Menu, self.contents.is_some());
        icon_button(canvas, Self::top_button(1), Icon::TextSize, self.settings_open);
        let title_left = Self::back_button().right() + 24.0;
        let title = Rect::new(title_left, 0.0, Self::top_button(1).x - title_left - 24.0, TOPBAR_HEIGHT);
        ctx.text.draw_label(canvas, Face::SansBold, UI_FONT_PX, title, &self.paginator.book().title, Gray::BLACK, Align::Left);
    }

    fn draw_contents(&self, canvas: &mut Canvas, ctx: &mut UiContext, first: usize) {
        let area = Self::contents_area();
        canvas.fill_rect(area, Gray::WHITE);
        let book = self.paginator.book();
        let current = book.contents_index_at(self.position);
        let per_screen = Self::contents_rows_per_screen().max(1);
        for (slot, (index, entry)) in book.contents.iter().enumerate().skip(first).take(per_screen).enumerate() {
            let row = Self::contents_row(slot);
            let indent = CONTENTS_SIDE_PADDING + entry.depth as f32 * CONTENTS_INDENT;
            let label = Rect::new(indent, row.y, row.w - indent - CONTENTS_SIDE_PADDING, row.h);
            let reading_here = current == Some(index);
            if reading_here {
                canvas.fill_rect(Rect::new(0.0, row.y + 16.0, CURRENT_MARKER_WIDTH, row.h - 32.0), Gray::BLACK);
            }
            let face = if reading_here { Face::SansBold } else { Face::SansRegular };
            ctx.text.draw_label(canvas, face, UI_FONT_PX, label, &entry.label, Gray::BLACK, Align::Left);
            hline(canvas, CONTENTS_SIDE_PADDING, row.bottom(), row.w - 2.0 * CONTENTS_SIDE_PADDING, Gray::LIGHT);
        }
        let total = book.contents.len();
        let pages = total.div_ceil(per_screen).max(1);
        icon_button(canvas, Self::contents_pager(false), Icon::ChevronLeft, false);
        icon_button(canvas, Self::contents_pager(true), Icon::ChevronRight, false);
        let pager_label = Rect::new(0.0, Self::contents_pager(false).y, area.w, Self::contents_pager(false).h);
        let label = format!("Contents · {} of {pages}", first / per_screen + 1);
        ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, pager_label, &label, Gray::MID, Align::Center);
    }

    fn draw_settings(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let settings = self.paginator.settings();
        let area = Self::settings_rect();
        popover(canvas, area);
        let labels = [
            "Font".to_owned(),
            format!("Size {}", settings.font_px as u32),
            format!("Spacing {:.1}", settings.line_spacing),
            format!("Margins {}", settings.margin as u32),
            "Align".to_owned(),
        ];
        for (row, label) in labels.iter().enumerate() {
            let rect = Rect::new(area.x + 24.0, area.y + 12.0 + row as f32 * SETTINGS_ROW_HEIGHT, SETTINGS_LABEL_WIDTH, SETTINGS_ROW_HEIGHT);
            ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, rect, label, Gray::BLACK, Align::Left);
        }
        for (rect, control) in Self::settings_controls() {
            match control {
                SettingsControl::Family(i) => {
                    let family = FontFamily::ALL[i];
                    text_button(canvas, &mut ctx.text, rect, family.label(), family == settings.family);
                }
                SettingsControl::SizeDown | SettingsControl::SpacingDown | SettingsControl::MarginDown => {
                    text_button(canvas, &mut ctx.text, rect, "−", false)
                }
                SettingsControl::SizeUp | SettingsControl::SpacingUp | SettingsControl::MarginUp => text_button(canvas, &mut ctx.text, rect, "+", false),
                SettingsControl::Justify => {
                    let label = if settings.justify { "Justified" } else { "Ragged right" };
                    text_button(canvas, &mut ctx.text, rect, label, false);
                }
            }
        }
    }
}

fn adjust(mut settings: LayoutSettings, control: SettingsControl) -> LayoutSettings {
    match control {
        SettingsControl::Family(i) => settings.family = FontFamily::ALL[i],
        SettingsControl::SizeDown => settings.font_px = (settings.font_px - FONT_STEP_PX).max(MIN_FONT_PX),
        SettingsControl::SizeUp => settings.font_px = (settings.font_px + FONT_STEP_PX).min(MAX_FONT_PX),
        SettingsControl::SpacingDown => settings.line_spacing = (settings.line_spacing - LINE_SPACING_STEP).max(LINE_SPACING_RANGE.0),
        SettingsControl::SpacingUp => settings.line_spacing = (settings.line_spacing + LINE_SPACING_STEP).min(LINE_SPACING_RANGE.1),
        SettingsControl::MarginDown => settings.margin = (settings.margin - MARGIN_STEP).max(MIN_MARGIN),
        SettingsControl::MarginUp => settings.margin = (settings.margin + MARGIN_STEP).min(MAX_MARGIN),
        SettingsControl::Justify => settings.justify = !settings.justify,
    }
    settings
}
