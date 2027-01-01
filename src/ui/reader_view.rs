//! The reader, for ebooks and PDFs: pen notes written straight onto pages, the
//! next-page pen corners, the lasso, the AI panel and the magnifier. Ebooks
//! also get instant reflow after font changes and a linked table of contents.
//!
//! The pen only writes, and never turns the page by itself: pages turn with the
//! pen through the dog-ear corners (bottom-left back, bottom-right forward),
//! and tapping the page number shows the bars. The eraser end erases notes.
//! Fingers tap and swipe to turn pages but never write.
//!
//! Beside the page number sit the lasso, the AI button and the magnifier. The
//! magnifier docks a pane at the bottom, like the AI panel, and draws the page
//! smaller above it; the pane shows whatever the pen hovers over enlarged. The
//! lasso hides the
//! AI panel; after a loop you write the request right on the page and tap the
//! "To AI" flag (see `lasso_context`). The helper's marks land on the page as
//! AI ink and text, its worked answer on the helper sheet.

use super::ai_drawing::{add_coordinate_grid, text_hit, to_content, Drawn};
use super::ai_drawing::handwriting_png;
use super::ai_panel::{AiPanel, PanelEvent, PanelMode, PanelOutcome, AI_IMAGE_MAX_EDGE};
use super::lasso_context::{ContextAction, ContextPart, LassoContext};
use super::page_render::draw_text_item;
use super::pdf_zoom::{PageMapping, PageZoom};
use super::magnifier::{Magnifier, ZOOM};
use super::page_corner::{CornerResult, PageCorner, Side};
use super::reader_pages::{BookPages, Pages, PdfPages};
use super::reader_settings::{self, SettingsChoice};
use super::theme::*;
use super::widgets::{hline, icon_button, popover};
use super::{Action, UiContext};
use crate::ai::requests::{CanvasImage, HelpRequest, HelperReply, Selection};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::eraser::erase_at;
use crate::ink::{InkTool, Stroke, StrokePoint};
use crate::input::{classify_swipe, InputEvent, Key, PenEnd, Phase, SwipeDirection};
use crate::library::{BookAnnotations, DocumentKind, ItemId, NotebookContent, ReadingProgress, TextItem};
use crate::reader::images::BookImages;
use crate::reader::{Book, LayoutSettings, Paginator, Position, Typesetting};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONTENTS_ROW_HEIGHT: f32 = 96.0;
const CONTENTS_SIDE_PADDING: f32 = 48.0;
/// Extra indent per nesting level of the table of contents.
const CONTENTS_INDENT: f32 = 44.0;
const CONTENTS_PAGER_HEIGHT: f32 = 120.0;
/// The chapter you are reading is on a grey band this far inside its row.
const CURRENT_ROW_INSET: f32 = 8.0;
const ANNOTATION_TOOL: InkTool = InkTool::Fineliner;
const MIN_STROKE_POINTS: usize = 2;
/// Fingers wobble more than a pen tip while tapping.
const FINGER_TAP_SLOP_PX: f32 = 30.0;
/// The chapter's name at the top of each page.
const CHAPTER_NAME_CENTER: f32 = 66.0;
const CHAPTER_NAME_PX: f32 = 22.0;
const PAGE_NUMBER_WIDTH: f32 = 120.0;
const FOOTER_BASELINE_FROM_BOTTOM: f32 = 40.0;
/// Fraction of the screen width on each side that turns pages when tapped.
const TURN_ZONE_FRACTION: f32 = 0.3;
/// A lasso loop needs at least this many points, and this size, to select anything.
const MIN_LASSO_POINTS: usize = 3;
const MIN_LASSO_EDGE: f32 = 20.0;
/// Margin kept around the lassoed region in the crop sent to the AI.
const SELECTION_CROP_MARGIN: f32 = 16.0;
const LASSO_LINE_WIDTH: f32 = 2.0;
/// The lasso, AI and magnifier buttons beside the page number.
const FOOTER_BUTTON: f32 = 64.0;
const FOOTER_BUTTON_GAP: f32 = 20.0;
/// How long the footer says what happened to feedback sent to an agent.
const FEEDBACK_NOTE_DURATION: Duration = Duration::from_secs(6);
const FEEDBACK_EMPTY_NOTE: &str = "Write on the reply first, then tap Send";
const FEEDBACK_ALREADY_SENT_NOTE: &str = "Already sent · write more to send again";
const FEEDBACK_FAILED_NOTE: &str = "Could not send: see the log";
/// How often an open reply looks for the hub's receipt while its notes are on the way.
const RECEIPT_CHECK_INTERVAL: Duration = Duration::from_millis(500);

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

pub struct ReaderView {
    id: ItemId,
    pages: Pages,
    /// Where you are: the start of the page shown (for an ebook, possibly
    /// inside it, after a reflow moved the page breaks).
    position: Position,
    chrome: bool,
    settings_open: bool,
    contents: Option<ContentsList>,
    annotations: BookAnnotations,
    ai: AiPanel,
    previous_corner: PageCorner,
    next_corner: PageCorner,
    gesture: Gesture,
    send_requested: bool,
    /// For an agent's reply: its PDF relative to the agents folder, which the
    /// hub uses to find the agent. Shows the Send button.
    agent_reply: Option<String>,
    feedback_requested: bool,
    feedback_note: Option<(Instant, String)>,
    receipt_checked: Instant,
    last_progress: (usize, usize),
    /// How long the last reflow took to show the first page, shown briefly in the footer.
    last_reflow_ms: Option<u128>,
    lasso: LassoContext,
    /// Whether the AI panel was open when the lasso hid it.
    panel_hidden_for_lasso: bool,
    /// The page a helper request is about, so its marks land there even after a page turn.
    help_page: Option<Position>,
    magnifier: Magnifier,
    /// The full-size page with its notes, while the magnifier shows it smaller.
    page_image: Option<Canvas>,
    /// The PDF page shown arrived while the pen was busy; show it once it lifts.
    page_arrived: bool,
    /// How far a PDF is zoomed in, and where.
    zoom: PageZoom,
    /// The zoom and finger midpoint when the current pinch began.
    pinch: Option<(PageZoom, Point)>,
    /// The zoom level on the badge shown while pinching, in steps.
    zoom_badge: Option<u32>,
    /// What to show once the sharp zoomed view arrives (a redraw or a page turn).
    after_view: Option<Action>,
}

impl ReaderView {
    pub fn open(id: ItemId, ctx: &mut UiContext) -> Result<Self, String> {
        let meta = ctx.library.document(&id).ok_or("document not found")?.clone();
        let saved = meta.position.unwrap_or_default();
        let mut annotations = ctx.store.load_annotations(&id);
        let (pages, position) = match &meta.kind {
            DocumentKind::Ebook { file } => {
                let typesetting = typesetting_for(&annotations);
                let book = Arc::new(Book::load(file, typesetting).map_err(|e| e.to_string())?);
                let position = if saved.chapter < book.chapters.len() { saved } else { Position::default() };
                let images = BookImages::new(book.clone());
                let paginator = Paginator::new(book, ctx.text.fonts().clone(), ctx.library.reader_settings, position);
                (Pages::Book(BookPages::new(paginator, images, position)), position)
            }
            DocumentKind::Pdf { file } => {
                // PDFs used to open as notebooks, which kept the page in `last_page`.
                let saved = meta.position.unwrap_or(Position::chapter_start(meta.last_page));
                let (pdf, position) = PdfPages::open(file, meta.name.clone(), saved).map_err(|e| e.to_string())?;
                (Pages::Pdf(pdf), position)
            }
            DocumentKind::AgentReply { file } => {
                // Always at the owner's last prompt, to read on from what they asked.
                let last_prompt = Position::chapter_start(crate::library::agents::opening_page(file));
                let (pdf, position) = PdfPages::open(file, meta.name.clone(), last_prompt).map_err(|e| e.to_string())?;
                (Pages::Pdf(pdf), position)
            }
            _ => return Err("not a book".into()),
        };
        if matches!(pages, Pages::Pdf(_)) && annotations.pages.is_empty() {
            annotations = notes_from_pdf_notebook(ctx.store.load_notebook(&id));
        }
        annotations.typesetting = pages.as_book().map(|book| book.paginator.book().typesetting);
        Ok(Self {
            id: id.clone(),
            pages,
            position,
            chrome: false,
            settings_open: false,
            contents: None,
            annotations,
            ai: AiPanel::new(PanelMode::Ask, ctx.store.load_notes(&id)).with_helper(ctx.store.load_helper_sheet(&id)),
            previous_corner: PageCorner::new(Side::Left),
            next_corner: PageCorner::new(Side::Right),
            gesture: Gesture::Idle,
            send_requested: false,
            agent_reply: match &meta.kind {
                DocumentKind::AgentReply { file } => file.strip_prefix(crate::config::agents_dir()).ok().map(|path| path.to_string_lossy().into_owned()),
                _ => None,
            },
            feedback_requested: false,
            feedback_note: None,
            receipt_checked: Instant::now() - RECEIPT_CHECK_INTERVAL,
            last_progress: (0, 0),
            last_reflow_ms: None,
            lasso: LassoContext::new(),
            panel_hidden_for_lasso: false,
            help_page: None,
            magnifier: Magnifier::default(),
            page_image: None,
            page_arrived: false,
            zoom: PageZoom::FIT,
            pinch: None,
            zoom_badge: None,
            after_view: None,
        })
    }

    pub fn save(&mut self, ctx: &mut UiContext) {
        let progress = self.pages.page_number(self.position).map(|(page, pages)| ReadingProgress { page, pages });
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
        self.pages.go_to(position);
        self.pages.request_view(self.zoom);
    }

    /// Shows the page just turned to: with the page refresh if it is ready,
    /// otherwise "Loading page…" in a normal update until it arrives. Zoomed in,
    /// the old page stays until the sharp zoomed view is drawn: one update, not two.
    fn turned(&mut self) -> Action {
        if !self.zoom.is_fit() {
            return self.when_view_ready(Action::TurnedPage);
        }
        if self.pages.is_ready() {
            Action::TurnedPage
        } else {
            Action::Redraw
        }
    }

    fn next_page(&mut self) -> Action {
        if !self.lasso.allows_page_turns() {
            return Action::None;
        }
        match self.pages.next_start() {
            Some(next) => {
                self.zoom = self.zoom.at_top();
                self.go_to(next);
                self.turned()
            }
            None => Action::None,
        }
    }

    fn previous_page(&mut self) -> Action {
        if !self.lasso.allows_page_turns() {
            return Action::None;
        }
        match self.pages.previous_start(self.position) {
            Some(previous) => {
                self.zoom = self.zoom.at_bottom();
                self.go_to(previous);
                self.turned()
            }
            None => Action::None,
        }
    }

    fn apply_settings(&mut self, settings: LayoutSettings, ctx: &mut UiContext) {
        let Some(book) = self.pages.as_book_mut() else { return };
        let started = Instant::now();
        book.paginator.reflow(settings, self.position);
        book.cache.clear();
        book.page = book.paginator.page_at(self.position);
        self.contents = None;
        self.last_reflow_ms = Some(started.elapsed().as_millis());
        ctx.library.reader_settings = settings;
        ctx.save_library();
    }

    /// Lays the book out again with or without its own styles. Notes stay where
    /// they are on the page, so their text may move out from under them.
    fn set_typesetting(&mut self, typesetting: Typesetting, ctx: &mut UiContext) {
        let Some(current) = self.pages.as_book() else { return };
        let (source, settings) = (current.paginator.book().source.clone(), current.paginator.settings());
        let book = match Book::load(&source, typesetting) {
            Ok(book) => Arc::new(book),
            Err(error) => {
                eprintln!("marginalia: could not lay the book out again: {error:#}");
                return;
            }
        };
        let images = BookImages::new(book.clone());
        let paginator = Paginator::new(book, ctx.text.fonts().clone(), settings, self.position);
        self.pages = Pages::Book(BookPages::new(paginator, images, self.position));
        self.annotations.typesetting = Some(typesetting);
        self.save_annotations(ctx);
    }

    /// The Themes & Settings sheet takes the bottom of the screen, as the AI
    /// panel and the magnifier do, so those make way.
    fn open_settings(&mut self) {
        self.settings_open = true;
        self.contents = None;
        self.ai.visible = false;
        self.lasso.reset();
        self.panel_hidden_for_lasso = false;
        if self.magnifier.is_on() {
            self.magnifier.toggle();
        }
    }

    /// A press while the sheet is up: a choice on it, or beside it to close it.
    fn press_settings(&mut self, pos: Point, ctx: &mut UiContext) -> Action {
        let Some(settings) = self.pages.as_book().map(|book| book.paginator.settings()) else { return Action::None };
        match reader_settings::press(pos, settings) {
            SettingsChoice::Nothing => return Action::None,
            SettingsChoice::Close => self.settings_open = false,
            SettingsChoice::Change(changed) if changed == settings => return Action::None,
            SettingsChoice::Change(changed) => self.apply_settings(changed, ctx),
            SettingsChoice::ToggleBookStyles => {
                let other = match self.annotations.typesetting {
                    Some(Typesetting::Plain) => Typesetting::Styled,
                    _ => Typesetting::Plain,
                };
                self.set_typesetting(other, ctx);
            }
        }
        Action::Redraw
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
        let Some(book) = self.pages.as_book() else { return };
        let current = book.paginator.book().contents_index_at(self.position).unwrap_or(0);
        self.contents = Some(ContentsList { first: current / per_screen * per_screen });
    }

    // ----- input --------------------------------------------------------------

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let action = match *event {
            InputEvent::Key(Key::Right | Key::Down) | InputEvent::Swipe { direction: SwipeDirection::Forward } => self.next_page(),
            InputEvent::Key(Key::Left | Key::Up) | InputEvent::Swipe { direction: SwipeDirection::Backward } => self.previous_page(),
            InputEvent::Key(Key::Escape) => {
                self.save(ctx);
                Action::Back
            }
            InputEvent::Hover { pos } => self.hover(pos, canvas),
            InputEvent::Pen { phase, pos, pressure, end } => self.handle_pen(phase, pos, pressure, end, canvas, ctx),
            InputEvent::Pinch { phase, center, scale } => self.pinch(phase, center, scale, canvas, &mut ctx.text),
            // Handled by the app before it reaches any screen.
            InputEvent::Key(Key::Menu) | InputEvent::PowerButton | InputEvent::Woke => Action::None,
        };
        // The lasso and the magnifier work on the whole page.
        let action = if !self.zoom.is_fit() && (self.lasso.is_active() || self.magnifier.is_on()) {
            self.zoom = PageZoom::FIT;
            self.pages.request_view(self.zoom);
            Action::Redraw
        } else {
            action
        };
        if std::mem::take(&mut self.send_requested) && self.send_to_ai(ctx) {
            return Action::TurnedPage;
        }
        if std::mem::take(&mut self.feedback_requested) {
            // Sent: back to where the reply was opened from; its card says it's waiting on the agent until it's handed over.
            return if self.send_feedback(ctx) { Action::Back } else { Action::Redraw };
        }
        action
    }

    /// Puts this reply's notes in the outbox; the agent hub on the computer
    /// draws the pages written on and gives them to the agent.
    /// Returns true when the notes went into the outbox.
    fn send_feedback(&mut self, ctx: &mut UiContext) -> bool {
        let Some(reply) = self.agent_reply.clone() else { return false };
        self.save_annotations(ctx);
        let has_ink = self.annotations.pages.iter().any(|page| !page.strokes.is_empty() || !page.texts.is_empty());
        let ink = crate::feedback::ink_fingerprint(&self.annotations);
        let already_sent = self.sent_feedback(ctx).is_some_and(|sent| sent.ink == ink);
        let note = if !has_ink {
            FEEDBACK_EMPTY_NOTE.to_owned()
        } else if already_sent {
            FEEDBACK_ALREADY_SENT_NOTE.to_owned()
        } else {
            let sent_at = crate::library::model::now_seconds();
            let item = crate::feedback::OutboxItem { reply, annotations: self.annotations.clone(), sent_at };
            match crate::feedback::put_in_outbox(&item, &self.id) {
                Ok(()) => {
                    if let Some(meta) = ctx.library.document_mut(&self.id) {
                        meta.feedback = Some(crate::library::model::SentFeedback { ink, sent_at, delivered_at: None });
                    }
                    ctx.save_library();
                    return true;
                }
                Err(error) => {
                    eprintln!("marginalia: could not send feedback: {error}");
                    FEEDBACK_FAILED_NOTE.to_owned()
                }
            }
        };
        self.feedback_note = Some((Instant::now(), note));
        false
    }

    fn sent_feedback(&self, ctx: &UiContext) -> Option<crate::library::model::SentFeedback> {
        ctx.library.document(&self.id).and_then(|meta| meta.feedback)
    }

    /// Notes on their way to the agent: looks for the hub's receipt now and then.
    /// Returns true when it just arrived.
    fn check_receipt(&mut self, ctx: &mut UiContext) -> bool {
        let Some(reply) = self.agent_reply.as_deref() else { return false };
        let Some(sent) = self.sent_feedback(ctx).filter(|sent| sent.delivered_at.is_none()) else { return false };
        if self.receipt_checked.elapsed() < RECEIPT_CHECK_INTERVAL {
            return false;
        }
        self.receipt_checked = Instant::now();
        let Some(receipt) = crate::feedback::read_receipt(reply).filter(|receipt| receipt.sent_at.unwrap_or(0) >= sent.sent_at) else { return false };
        if let Some(meta) = ctx.library.document_mut(&self.id) {
            meta.feedback = Some(crate::library::model::SentFeedback { delivered_at: Some(receipt.delivered_epoch), ..sent });
        }
        ctx.save_library();
        true
    }

    /// The pen hovering over the page: the magnifier shows what is under it,
    /// and a PDF is asked for a sharp picture of the same area.
    fn hover(&mut self, pos: Option<Point>, canvas: &mut Canvas) -> Action {
        let Some(source) = pos.and_then(|pos| self.magnifier.follow(pos)) else { return Action::None };
        self.refresh_magnifier(canvas, source)
    }

    /// Shows `source` in the magnifier. PDFs wait for the sharp picture and show
    /// only that: a blurry copy first would mean two e-ink updates per move.
    fn refresh_magnifier(&mut self, canvas: &mut Canvas, source: Rect) -> Action {
        if self.pages.magnify(source, ZOOM) {
            return Action::None;
        }
        let Some(page) = &self.page_image else { return Action::None };
        self.magnifier.show(canvas, page.pixmap());
        Action::Painted
    }

    /// Opens or closes the magnifier. It takes the AI panel's place at the
    /// bottom, so the panel and the lasso make way.
    fn toggle_magnifier(&mut self) -> Action {
        self.magnifier.toggle();
        if self.magnifier.is_on() {
            self.lasso.reset();
            self.panel_hidden_for_lasso = false;
            self.ai.visible = false;
        }
        Action::Redraw
    }

    /// Where the page area ends: above the AI panel or the magnifier, if open.
    fn page_bottom(&self) -> f32 {
        self.ai.top().min(self.magnifier.page_bottom())
    }

    /// Where the page is on screen: smaller above the magnifier, larger when
    /// zoomed in, or filling it.
    fn mapping(&self) -> PageMapping {
        if self.magnifier.is_on() {
            let page = self.magnifier.page_rect();
            return PageMapping { scale: self.magnifier.page_scale(), shift: Point::new(page.x, page.y) };
        }
        self.zoom.mapping()
    }

    /// A stroke drawn on the page as shown, as it would be on the full-size page.
    fn to_page_stroke(&self, mut stroke: Stroke) -> Stroke {
        let mapping = self.mapping();
        for point in &mut stroke.points {
            let page = mapping.to_page(point.pos());
            (point.x, point.y) = (page.x, page.y);
        }
        stroke.width /= mapping.scale;
        stroke
    }

    // ----- pinch to zoom (PDFs) ---------------------------------------------------

    fn can_zoom(&self) -> bool {
        self.pages.as_book().is_none() && !self.magnifier.is_on() && !self.lasso.is_active() && self.contents.is_none()
    }

    /// Two fingers zoom and move the page. While they move only a small badge
    /// with the zoom level changes (redrawing the page each time would flash
    /// the e-ink); the page is drawn sharp at the new zoom once they lift.
    fn pinch(&mut self, phase: Phase, center: Point, scale: f32, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        if !self.can_zoom() {
            return Action::None;
        }
        if phase == Phase::Down {
            self.pinch = Some((self.zoom, center));
            return Action::None;
        }
        let Some((start, from)) = self.pinch else { return Action::None };
        let zoom = PageZoom::pinched(start, from, center, scale);
        if phase == Phase::Move {
            self.zoom = zoom;
            return self.draw_zoom_badge(canvas, text);
        }
        self.pinch = None;
        self.set_zoom(zoom.settled())
    }

    /// Shows the page at `zoom` once its sharp picture is ready.
    fn set_zoom(&mut self, zoom: PageZoom) -> Action {
        self.zoom = zoom;
        self.pages.request_view(zoom);
        if zoom.is_fit() {
            self.after_view = None;
            return Action::Redraw;
        }
        self.when_view_ready(Action::Redraw)
    }

    /// `action` now if the zoomed view is drawn, otherwise once it arrives.
    fn when_view_ready(&mut self, action: Action) -> Action {
        if self.pages.view_image(self.zoom).is_some() {
            return action;
        }
        // A page turn waiting stays a page turn.
        if self.after_view != Some(Action::TurnedPage) {
            self.after_view = Some(action);
        }
        Action::None
    }

    /// The zoom level, in a small box under the clock, while fingers pinch.
    fn draw_zoom_badge(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        const BADGE: (f32, f32) = (180.0, 64.0);
        const BADGE_TOP: f32 = 56.0;
        const STEP_PERCENT: u32 = 10;
        let percent = (self.zoom.percent() + STEP_PERCENT / 2) / STEP_PERCENT * STEP_PERCENT;
        if self.zoom_badge == Some(percent) {
            return Action::None;
        }
        self.zoom_badge = Some(percent);
        let rect = Rect::new((SCREEN_WIDTH as f32 - BADGE.0) / 2.0, BADGE_TOP, BADGE.0, BADGE.1);
        popover(canvas, rect);
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, rect, &format!("{percent}%"), Gray::BLACK, Align::Center);
        Action::Painted
    }

    /// The page as zoomed: the sharp picture with the notes enlarged over it,
    /// or until that arrives, the page as drawn blown up.
    fn draw_zoomed_page(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let (visible, scale) = (self.zoom.visible(), self.zoom.scale());
        if let Some(Some(image)) = self.pages.view_image(self.zoom) {
            canvas.clear(Gray::WHITE);
            canvas.draw_gray(0, 0, image.width, image.height, &image.pixels);
            let (start, end) = self.pages.span();
            for stroke in self.annotations.on_page(start, end) {
                enlarged_stroke(stroke, visible, scale).render(canvas);
            }
            for item in self.annotations.texts_on_page(start, end) {
                draw_text_item(canvas, &mut ctx.text, &enlarged_text(item, visible, scale));
            }
            return;
        }
        if self.pages.view_image(self.zoom).is_none() && self.after_view.is_none() {
            self.pages.request_view(self.zoom);
            self.after_view = Some(Action::Redraw);
        }
        if !self.pages.is_ready() {
            self.pages.draw(canvas, &mut ctx.text, self.position);
            return;
        }
        let page = self.page_with_notes(ctx);
        canvas.clear(Gray::WHITE);
        if let Ok(part) = page.crop(visible) {
            canvas.draw_pixmap_scaled(&part, canvas.bounds());
        }
    }

    /// Puts a sharp picture into the magnifier once it arrives, with the
    /// page's notes drawn over it at the same size.
    /// Returns whether the pane changed.
    fn sharpen_magnifier(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) -> bool {
        let Some((source, image)) = self.pages.take_magnified() else { return false };
        let mut picture = Canvas::new(image.width as u32, image.height as u32);
        picture.draw_gray(0, 0, image.width, image.height, &image.pixels);
        let scale = image.width as f32 / source.w;
        let (start, end) = self.pages.span();
        for stroke in self.annotations.on_page(start, end) {
            enlarged_stroke(stroke, source, scale).render(&mut picture);
        }
        for item in self.annotations.texts_on_page(start, end) {
            draw_text_item(&mut picture, &mut ctx.text, &enlarged_text(item, source, scale));
        }
        self.magnifier.sharpen(canvas, source, picture.pixmap())
    }

    /// Asks the helper about this page, with whatever the lasso collected and
    /// the instruction written beside it. Returns whether it went back to the
    /// page the lasso started on.
    fn send_to_ai(&mut self, ctx: &mut UiContext) -> bool {
        if !self.ai.can_send_selection() {
            return false;
        }
        let page_text = self.pages.text();
        let book_title = self.pages.title().to_owned();
        let mut gridded = self.page_with_notes(ctx);
        add_coordinate_grid(&mut gridded, &mut ctx.text);
        let page_image = match gridded.region_png(gridded.bounds(), Some(AI_IMAGE_MAX_EDGE)) {
            Ok((png, width, height)) => CanvasImage { png, width, height },
            Err(error) => {
                eprintln!("marginalia: could not prepare the page for the AI: {error}");
                return false;
            }
        };
        let current_page = self.pages.start();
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
        let asked_on = self.pages.start();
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
        Some(ContextPart {
            page_start: self.pages.start(),
            page_number: self.pages.page_number(self.position).map(|(page, _)| page),
            text: self.pages.words_inside(&polygon),
            polygon,
            bounds,
            png,
        })
    }

    fn handle_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        match self.gesture {
            Gesture::Panel => return self.panel_event(phase, pos, pressure, end, canvas),
            Gesture::Corner(side) => {
                let bottom = self.page_bottom();
                let corner = match side {
                    Side::Left => &mut self.previous_corner,
                    Side::Right => &mut self.next_corner,
                };
                let result = corner.handle(phase, pos, bottom);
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
        if self.settings_open {
            return self.press_settings(pos, ctx);
        }
        if self.magnifier.contains(pos) {
            return if self.magnifier.is_close_button(pos) { self.toggle_magnifier() } else { Action::None };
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
            if let Some(action) = self.lasso.press(pos, self.pages.start()) {
                return self.lasso_action(action);
            }
        }
        if end == PenEnd::Tip && self.contents.is_none() && self.lasso.allows_page_turns() {
            let bottom = self.page_bottom();
            for side in [Side::Left, Side::Right] {
                let corner = if side == Side::Left { &mut self.previous_corner } else { &mut self.next_corner };
                if let CornerResult::Consumed = corner.handle(phase, pos, bottom) {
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
            PenEnd::Tip => Gesture::Ink(Self::start_stroke(pos, pressure, self.mapping().scale)),
            PenEnd::Eraser => {
                self.gesture = Gesture::Erase;
                return self.erase(pos, &mut ctx.text);
            }
            PenEnd::Finger => Gesture::Tap(pos),
        };
        Action::None
    }

    /// A new note stroke, drawn `scale` times its size (the page is smaller
    /// while the magnifier is open, larger when zoomed in).
    fn start_stroke(pos: Point, pressure: f32, scale: f32) -> Stroke {
        let mut stroke = Stroke::new(ANNOTATION_TOOL, ANNOTATION_TOOL.default_width() * scale);
        stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
        stroke
    }

    /// The page number at the bottom: tapping it with the pen shows the bars.
    fn page_number_button() -> Rect {
        const WIDTH: f32 = 420.0;
        let height = FOOTER_BASELINE_FROM_BOTTOM * 2.0;
        Rect::new((SCREEN_WIDTH as f32 - WIDTH) / 2.0, SCREEN_HEIGHT as f32 - height, WIDTH, height)
    }

    /// A footer button `slot` places from the page number: negative to its
    /// left, positive to its right.
    fn footer_button(slot: isize) -> Rect {
        let number = Self::page_number_button();
        let step = (FOOTER_BUTTON_GAP + FOOTER_BUTTON) * (slot.unsigned_abs() - 1) as f32;
        let x = if slot < 0 { number.x - FOOTER_BUTTON_GAP - FOOTER_BUTTON - step } else { number.right() + FOOTER_BUTTON_GAP + step };
        Rect::new(x, number.y + (number.h - FOOTER_BUTTON) / 2.0, FOOTER_BUTTON, FOOTER_BUTTON)
    }

    fn lasso_button() -> Rect {
        Self::footer_button(-1)
    }

    fn ai_button() -> Rect {
        Self::footer_button(1)
    }

    fn magnifier_button() -> Rect {
        Self::footer_button(2)
    }

    /// Left of the lasso, on agents' replies only.
    fn send_feedback_button() -> Rect {
        Self::footer_button(-2)
    }

    /// The lasso, AI and magnifier buttons, with pen or finger.
    fn press_footer(&mut self, pos: Point) -> Option<Action> {
        if self.agent_reply.is_some() && Self::send_feedback_button().contains(pos) {
            self.feedback_requested = true;
            return Some(Action::Redraw);
        }
        if Self::magnifier_button().contains(pos) {
            return Some(self.toggle_magnifier());
        }
        if Self::lasso_button().contains(pos) {
            let was_active = self.lasso.is_active();
            self.lasso.button_tapped(self.pages.start());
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
                if let Some(start) = self.pages.start_of_page(number) {
                    self.go_to(start);
                    return self.turned();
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
                    let stroke = self.to_page_stroke(stroke);
                    let mut action = Action::None;
                    if let Some(page) = &mut self.page_image {
                        stroke.render(page);
                        let source = self.magnifier.source();
                        action = self.refresh_magnifier(canvas, source);
                    }
                    self.annotations.add(self.pages.start(), stroke);
                    self.save_annotations(ctx);
                    return action;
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
        // On a smaller or zoomed page the eraser covers the same spot on screen.
        let mapping = self.mapping();
        let (page_pos, radius) = (mapping.to_page(pos), ERASER_RADIUS / mapping.scale);
        let (start, end) = self.pages.span();
        for strokes in self.annotations.on_page_mut(start, end) {
            changed |= erase_at(strokes, page_pos, radius);
        }
        for texts in self.annotations.texts_on_page_mut(start, end) {
            let before = texts.len();
            texts.retain(|item| !text_hit(text, item, page_pos, radius));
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
                self.lasso.start_single(self.pages.start());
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
        let (Some(list), Some(book)) = (self.contents.as_mut(), self.pages.as_book()) else { return Action::None };
        let per_screen = Self::contents_rows_per_screen().max(1);
        let total = book.paginator.book().contents.len();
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
        let chapter = slot.and_then(|slot| book.paginator.book().contents.get(list.first + slot)).map(|entry| entry.chapter);
        if let Some(chapter) = chapter {
            self.go_to(Position::chapter_start(chapter));
            self.contents = None;
            self.chrome = false;
        }
        Action::Redraw
    }

    /// Zoomed in, a finger drag moves the page; otherwise a sideways one turns it.
    fn swipe(&mut self, start: Point, end: Point) -> Action {
        if !self.zoom.is_fit() && self.can_zoom() {
            return self.set_zoom(self.zoom.dragged(Point::new(end.x - start.x, end.y - start.y)));
        }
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
            return Some(Action::Back);
        }
        let is_book = self.pages.as_book().is_some();
        if is_book && Self::top_button(0).contains(pos) {
            self.settings_open = false;
            if self.contents.take().is_none() {
                self.open_contents();
            }
            return Some(Action::Redraw);
        }
        if is_book && Self::top_button(1).contains(pos) {
            self.open_settings();
            return Some(Action::Redraw);
        }
        if pos.y < TOPBAR_HEIGHT {
            return Some(Action::None);
        }
        None
    }

    // ----- background work ----------------------------------------------------

    pub fn tick(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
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
        if self.feedback_note.as_ref().is_some_and(|(shown, _)| shown.elapsed() >= FEEDBACK_NOTE_DURATION) {
            self.feedback_note = None;
            action = Action::Redraw;
        }
        if self.check_receipt(ctx) {
            action = Action::Redraw;
        }
        // The footer shows pagination progress; don't redraw the screen for it
        // mid-stroke or while the AI panel or magnifier covers the footer.
        let footer_visible = !self.ai.visible && !self.magnifier.is_on() && matches!(self.gesture, Gesture::Idle);
        if let Some(progress) = self.pages.as_book().map(|book| book.paginator.progress()).filter(|_| footer_visible) {
            if progress != self.last_progress {
                self.last_progress = progress;
                action = Action::Redraw;
            }
        }
        self.page_arrived |= self.pages.tick(&mut ctx.text, self.position);
        if self.pages.take_view_arrived() {
            if let Some(waiting) = self.after_view.take() {
                action = waiting;
            }
        }
        // Zoomed in, the page is drawn from its zoomed view, not the whole page.
        if !self.zoom.is_fit() {
            self.page_arrived = false;
        }
        // A page arriving mid-stroke would wipe the stroke from the screen.
        if self.page_arrived && matches!(self.gesture, Gesture::Idle) {
            self.page_arrived = false;
            action = Action::TurnedPage;
        }
        if self.sharpen_magnifier(canvas, ctx) && action == Action::None {
            action = Action::Painted;
        }
        action
    }

    /// The helper's marks go on the page it was asked about; its worked answer on the sheet.
    fn apply_help(&mut self, reply: &HelperReply, ctx: &mut UiContext) {
        let page = self.help_page.take().unwrap_or(self.pages.start());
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

    // ----- drawing ------------------------------------------------------------

    fn draw_page_and_notes(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        self.pages.draw(canvas, &mut ctx.text, self.position);
        self.draw_chapter_name(canvas, &mut ctx.text);
        let (start, end) = self.pages.span();
        for stroke in self.annotations.on_page(start, end) {
            stroke.render(canvas);
        }
        for item in self.annotations.texts_on_page(start, end) {
            draw_text_item(canvas, &mut ctx.text, item);
        }
    }

    /// The chapter's name over each page but its first, which has its title.
    fn draw_chapter_name(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let Some(book) = self.pages.as_book().map(|book| book.paginator.book()) else { return };
        // Plain pages have no room kept for it.
        if book.typesetting == Typesetting::Plain || self.position == Position::chapter_start(self.position.chapter) {
            return;
        }
        let Some(name) = book.chapter_name(self.position) else { return };
        let row = Rect::new(CONTENTS_SIDE_PADDING * 2.0, CHAPTER_NAME_CENTER - CHAPTER_NAME_PX, SCREEN_WIDTH as f32 - CONTENTS_SIDE_PADDING * 4.0, CHAPTER_NAME_PX * 2.0);
        text.draw_label(canvas, Face::SansRegular, CHAPTER_NAME_PX, row, name, Gray::DARK, Align::Center);
    }

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        self.zoom_badge = None;
        if self.magnifier.is_on() {
            self.draw_smaller_page(canvas, ctx);
        } else {
            self.page_image = None;
            if self.zoom.is_fit() {
                self.draw_page_and_notes(canvas, ctx);
            } else {
                self.draw_zoomed_page(canvas, ctx);
            }
            self.draw_footer(canvas, ctx);
        }
        // The corners stay with the bars shown, so pages still turn.
        if self.contents.is_none() && self.lasso.allows_page_turns() {
            self.previous_corner.draw(canvas, self.page_bottom());
            self.next_corner.draw(canvas, self.page_bottom());
        }
        self.draw_magnifier(canvas, ctx);
        if self.chrome {
            self.draw_top_bar(canvas, ctx);
        }
        if let Some(list) = &self.contents {
            self.draw_contents(canvas, ctx, list.first);
            self.draw_top_bar(canvas, ctx);
        }
        if let Some(settings) = self.pages.as_book().map(|book| book.paginator.settings()).filter(|_| self.settings_open) {
            let typesetting = self.annotations.typesetting.unwrap_or_default();
            reader_settings::draw(canvas, &mut ctx.text, settings, typesetting, !self.annotations.pages.is_empty());
            return;
        }
        let page_count = self.pages.page_number(self.position).map(|(_, pages)| pages);
        self.lasso.draw(canvas, &mut ctx.text, self.pages.start(), page_count);
        self.ai.draw(canvas, &mut ctx.text);
    }

    /// The page made smaller, fitted above the magnifier pane.
    fn draw_smaller_page(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let page = self.page_with_notes(ctx);
        canvas.clear(Gray::WHITE);
        canvas.draw_pixmap_scaled(page.pixmap(), self.magnifier.page_rect());
        self.page_image = Some(page);
    }

    /// The pane showing part of the page enlarged; it covers the footer, so
    /// it carries the page number.
    fn draw_magnifier(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let Some(page) = &self.page_image else { return };
        let label = self.pages.page_number(self.position).map(|(page, pages)| format!("{page} of {pages}")).unwrap_or_default();
        self.magnifier.draw(canvas, &mut ctx.text, page.pixmap(), &label);
        let source = self.magnifier.source();
        self.pages.magnify(source, ZOOM);
    }

    fn draw_footer(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let (done, total) = self.last_progress;
        let mut label = match self.pages.page_number(self.position) {
            // Just the page, like a printed book; the bars tell the rest.
            Some((page, _)) if self.pages.as_book().is_some() && !self.chrome => page.to_string(),
            Some((page, pages)) => format!("{page} of {pages}"),
            None => format!("Laying out… {done}/{total} chapters"),
        };
        if let Some(ms) = self.last_reflow_ms.filter(|_| done < total) {
            label.push_str(&format!("  ·  page ready in {ms} ms"));
        }
        let sent = self.sent_feedback(ctx).filter(|_| self.agent_reply.is_some());
        match sent.map(|sent| sent.delivered_at) {
            Some(Some(at)) => label.push_str(&format!("  ·  notes sent {}", crate::device_status::clock_label_at(at))),
            Some(None) => label.push_str("  ·  waiting on the agent"),
            None => {}
        }
        // What Send just did stands out: black and bold, where the page number was.
        let (face, colour) = match &self.feedback_note {
            Some((_, note)) => {
                label = note.clone();
                (Face::SansBold, Gray::BLACK)
            }
            None => (Face::SansRegular, Gray::MID),
        };
        let baseline_area = Rect::new(0.0, SCREEN_HEIGHT as f32 - FOOTER_BASELINE_FROM_BOTTOM * 2.0, SCREEN_WIDTH as f32, FOOTER_BASELINE_FROM_BOTTOM * 2.0);
        canvas.fill_rect(baseline_area.inflate(-4.0), Gray::WHITE);
        ctx.text.draw_label(canvas, face, SMALL_FONT_PX, baseline_area, &label, colour, Align::Center);
        icon_button(canvas, Self::lasso_button(), Icon::Lasso, self.lasso.is_active());
        icon_button(canvas, Self::ai_button(), Icon::Sparkle, self.ai.visible);
        icon_button(canvas, Self::magnifier_button(), Icon::Magnifier, self.magnifier.is_on());
        if self.agent_reply.is_some() {
            // Filled while the notes are waiting for the agent.
            let waiting = sent.is_some_and(|sent| sent.delivered_at.is_none());
            icon_button(canvas, Self::send_feedback_button(), Icon::Send, waiting || self.feedback_note.is_some());
        }
    }

    fn draw_top_bar(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let bar = Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, TOPBAR_HEIGHT);
        canvas.fill_rect(bar, Gray::WHITE);
        hline(canvas, 0.0, TOPBAR_HEIGHT, SCREEN_WIDTH as f32, Gray::BLACK);
        icon_button(canvas, Self::back_button(), Icon::Back, false);
        // Ebooks have contents and type settings; a PDF's pages are fixed.
        let title_end = if self.pages.as_book().is_some() {
            icon_button(canvas, Self::top_button(0), Icon::Menu, self.contents.is_some());
            icon_button(canvas, Self::top_button(1), Icon::TextSize, self.settings_open);
            Self::top_button(1).x
        } else {
            SCREEN_WIDTH as f32
        };
        let title_left = Self::back_button().right() + 24.0;
        let title = Rect::new(title_left, 0.0, title_end - title_left - 24.0, TOPBAR_HEIGHT);
        let Some(left) = self.pages.pages_left_in_chapter(self.position) else {
            ctx.text.draw_label(canvas, Face::SansBold, UI_FONT_PX, title, self.pages.title(), Gray::BLACK, Align::Left);
            return;
        };
        let left = match left {
            0 => "Last page of this chapter".to_owned(),
            1 => "1 page left in this chapter".to_owned(),
            left => format!("{left} pages left in this chapter"),
        };
        // Under the clock, in two lines.
        const LINE_HEIGHT: f32 = 36.0;
        const FIRST_LINE: f32 = 40.0;
        let line = |index: f32| Rect::new(title.x, FIRST_LINE + index * LINE_HEIGHT, title.w, LINE_HEIGHT);
        ctx.text.draw_label(canvas, Face::SansBold, UI_FONT_PX, line(0.0), self.pages.title(), Gray::BLACK, Align::Left);
        ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, line(1.0), &left, Gray::DARK, Align::Left);
    }

    fn draw_contents(&self, canvas: &mut Canvas, ctx: &mut UiContext, first: usize) {
        let area = Self::contents_area();
        canvas.fill_rect(area, Gray::WHITE);
        let Some(paginator) = self.pages.as_book().map(|pages| &pages.paginator) else { return };
        let book = paginator.book();
        let current = book.contents_index_at(self.position);
        let per_screen = Self::contents_rows_per_screen().max(1);
        for (slot, (index, entry)) in book.contents.iter().enumerate().skip(first).take(per_screen).enumerate() {
            let row = Self::contents_row(slot);
            let indent = CONTENTS_SIDE_PADDING + entry.depth as f32 * CONTENTS_INDENT;
            let label = Rect::new(indent, row.y, row.w - indent - CONTENTS_SIDE_PADDING - PAGE_NUMBER_WIDTH, row.h);
            let reading_here = current == Some(index);
            if reading_here {
                let highlight = Rect::new(CONTENTS_SIDE_PADDING / 2.0, row.y + CURRENT_ROW_INSET, row.w - CONTENTS_SIDE_PADDING, row.h - 2.0 * CURRENT_ROW_INSET);
                canvas.fill_rounded_rect(highlight, CORNER_RADIUS, Gray::LIGHT);
            }
            let face = if reading_here { Face::SansBold } else { Face::SansRegular };
            ctx.text.draw_label(canvas, face, UI_FONT_PX, label, &entry.label, Gray::BLACK, Align::Left);
            if let Some((page, _)) = paginator.page_number(Position::chapter_start(entry.chapter)) {
                let number = Rect::new(row.right() - CONTENTS_SIDE_PADDING - PAGE_NUMBER_WIDTH, row.y, PAGE_NUMBER_WIDTH, row.h);
                ctx.text.draw_label(canvas, face, SMALL_FONT_PX, number, &page.to_string(), Gray::DARK, Align::Right);
            }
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
}

/// Notes stay on pages laid out the way they were when written on.
fn typesetting_for(annotations: &BookAnnotations) -> Typesetting {
    let usual = if annotations.pages.is_empty() { Typesetting::Styled } else { Typesetting::Plain };
    annotations.typesetting.unwrap_or(usual)
}

/// A stroke moved and scaled into a picture of `source` (screen area) drawn
/// `scale` times larger.
fn enlarged_stroke(stroke: &Stroke, source: Rect, scale: f32) -> Stroke {
    let mut enlarged = stroke.clone();
    enlarged.width *= scale;
    for point in &mut enlarged.points {
        point.x = (point.x - source.x) * scale;
        point.y = (point.y - source.y) * scale;
    }
    enlarged
}

fn enlarged_text(item: &TextItem, source: Rect, scale: f32) -> TextItem {
    TextItem { x: (item.x - source.x) * scale, y: (item.y - source.y) * scale, width: item.width * scale, size: item.size * scale, ..item.clone() }
}

/// PDFs used to open as notebooks, one ink page per PDF page; their ink
/// becomes notes on the same pages.
fn notes_from_pdf_notebook(notebook: Option<NotebookContent>) -> BookAnnotations {
    let mut annotations = BookAnnotations::default();
    for (index, page) in notebook.into_iter().flat_map(|content| content.pages).enumerate() {
        let anchor = Position::chapter_start(index);
        for stroke in page.strokes {
            annotations.add(anchor, stroke);
        }
        for text in page.texts {
            annotations.add_text(anchor, text);
        }
    }
    annotations.prune();
    annotations
}

#[cfg(test)]
mod typesetting_tests {
    use super::*;

    const OLD_NOTES: &str = r#"{"pages":[{"anchor":{"chapter":0,"block":0,"offset":0},"strokes":[]}]}"#;

    #[test]
    fn notes_from_before_book_styles_stay_on_plain_pages() {
        let old: BookAnnotations = serde_json::from_str(OLD_NOTES).unwrap();
        assert_eq!(typesetting_for(&old), Typesetting::Plain);
        assert_eq!(typesetting_for(&BookAnnotations::default()), Typesetting::Styled);
        let chosen = BookAnnotations { typesetting: Some(Typesetting::Styled), ..old.clone() };
        let saved = serde_json::to_string(&chosen).unwrap();
        assert_eq!(typesetting_for(&serde_json::from_str(&saved).unwrap()), Typesetting::Styled);
        assert!(!serde_json::to_string(&old).unwrap().contains("typesetting"), "what PDFs save, and their fingerprint, is unchanged");
    }
}
