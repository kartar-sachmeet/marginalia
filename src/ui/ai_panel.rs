//! The toggleable AI drawer at the bottom of the screen.
//!
//! "Ask" tab: write a question by hand, tap send; Claude reads the handwriting
//! plus whatever you're looking at, answers, and files a note.
//! "AI notes" tab: the running notes Claude has taken for this document.
//! In AI notes (the document kind), the first tab becomes "Instruct": Claude
//! follows the handwritten instruction by drawing on the canvas.
//! "AI helper" tab (books, where it replaces "Ask"): write a request, or lasso
//! part of the page, and the AI marks up the page and works the answer out on a
//! scrollable sheet below (`helper_sheet`). The panel grows taller in this tab.
//!
//! Handwriting here is drawn incrementally like notebook ink, never with a full
//! redraw: a UI update takes the panel out of the display's fast pen mode, which
//! is what made writing in the panel slow and flashy.

use super::ai_drawing::handwriting_png;
use super::helper_sheet::{SheetButton, SheetView};
use super::theme::*;
use super::widgets::{hline, icon_button, text_button};
use crate::ai::requests::{self, AskContext, AskReply, CanvasImage, CanvasReply, HelpRequest, HelperReply};
use crate::ai::{NoteEntry, Pending, Poll};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::{InkTool, Stroke, StrokePoint};
use crate::input::{PenEnd, Phase};
use crate::library::model::now_seconds;
use crate::library::HelperSheet;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelMode {
    Ask,
    Instruct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Write,
    Helper,
    Notes,
}

/// Where the stroke being written goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InkTarget {
    Handwriting,
    Sheet,
}

enum Status {
    Idle,
    Waiting,
    Answer(String),
    Error(String),
}

enum InFlight {
    Ask(Pending<AskReply>),
    Canvas(Pending<CanvasReply>),
    Help(Pending<HelperReply>),
}

/// What the host view must do after a panel interaction.
pub enum PanelEvent {
    None,
    Redraw,
    /// The user tapped send; the host supplies context and calls `send_*`.
    SendRequested,
    /// The lasso button was tapped: the host hides the panel so the page can be circled.
    LassoRequested,
    Closed,
}

pub enum PanelOutcome {
    NotesChanged,
    DrawOnCanvas(CanvasReply),
    /// The helper answered: the host draws `page_items` and calls `add_to_sheet`.
    Helped(HelperReply),
}

const HEADER_HEIGHT: f32 = 96.0;
const WRITING_HEIGHT: f32 = 280.0;
const PANEL_PADDING: f32 = 24.0;
const TAB_WIDTH: f32 = 220.0;
const HEADER_BUTTON: f32 = 72.0;
const WRITING_LINE_GAP: f32 = 70.0;
const PANEL_PEN_WIDTH: f32 = 3.0;
const NOTES_PER_SCREEN: usize = 4;
const AUTO_SEND_WIDTH: f32 = 200.0;
const HEADER_GAP: f32 = 12.0;
/// With auto send on, this long without new handwriting sends it.
const AUTO_SEND_DELAY: Duration = Duration::from_secs(3);
/// The helper tab needs room for worked answers.
const HELPER_PANEL_HEIGHT: f32 = 1000.0;
/// Taller still on request: everything below the reader's top bar.
const HELPER_EXPANDED_HEIGHT: f32 = SCREEN_HEIGHT as f32 - TOPBAR_HEIGHT;
const HELPER_WRITING_HEIGHT: f32 = 190.0;
const HELPER_STATUS_HEIGHT: f32 = 76.0;
const HELPER_GAP: f32 = 10.0;
/// Long edge of images sent to Claude; larger ones are downscaled server-side anyway,
/// so we downscale ourselves and state the exact scale.
pub const AI_IMAGE_MAX_EDGE: u32 = 1568;

pub struct AiPanel {
    pub visible: bool,
    mode: PanelMode,
    tab: Tab,
    ink: Vec<Stroke>,
    drawing: Option<Stroke>,
    status: Status,
    in_flight: Option<InFlight>,
    notes: Vec<NoteEntry>,
    notes_page: usize,
    auto_send: bool,
    /// When the last handwriting stroke ended; cleared once it's sent or cleared.
    last_stroke_end: Option<Instant>,
    drawing_target: InkTarget,
    /// Books only: the helper tab's sheet.
    sheet: Option<SheetView>,
    expanded: bool,
}

impl AiPanel {
    pub fn new(mode: PanelMode, notes: Vec<NoteEntry>) -> Self {
        Self {
            visible: false,
            mode,
            tab: Tab::Write,
            ink: Vec::new(),
            drawing: None,
            status: Status::Idle,
            in_flight: None,
            notes,
            notes_page: 0,
            auto_send: crate::config::ai_auto_send_file().exists(),
            last_stroke_end: None,
            drawing_target: InkTarget::Handwriting,
            sheet: None,
            expanded: false,
        }
    }

    /// Books: the "AI helper" tab, with the book's sheet, takes the place of "Ask".
    pub fn with_helper(mut self, sheet: HelperSheet) -> Self {
        self.sheet = Some(SheetView::new(sheet));
        self.tab = Tab::Helper;
        self
    }

    /// Shows the helper tab, e.g. to follow a lasso request as it is answered.
    pub fn show_helper(&mut self) {
        self.visible = true;
        self.tab = Tab::Helper;
    }

    /// The sheet, once after each change, for the host to save.
    pub fn unsaved_sheet(&mut self) -> Option<&HelperSheet> {
        let sheet = self.sheet.as_mut()?;
        if sheet.take_unsaved() {
            Some(sheet.sheet())
        } else {
            None
        }
    }

    pub fn sheet(&self) -> Option<&HelperSheet> {
        self.sheet.as_ref().map(SheetView::sheet)
    }

    fn tabs(&self) -> &'static [Tab] {
        if self.sheet.is_some() {
            &[Tab::Helper, Tab::Notes]
        } else {
            &[Tab::Write, Tab::Notes]
        }
    }

    fn tab_label(&self, tab: Tab) -> &'static str {
        match tab {
            Tab::Write => self.write_tab_label(),
            Tab::Helper => "AI helper",
            Tab::Notes => "AI notes",
        }
    }

    /// The tabs where the user writes a request.
    fn writing_tab(&self) -> bool {
        matches!(self.tab, Tab::Write | Tab::Helper)
    }

    pub fn notes(&self) -> &[NoteEntry] {
        &self.notes
    }

    fn height(&self) -> f32 {
        match (self.tab, self.expanded) {
            (Tab::Helper, true) => HELPER_EXPANDED_HEIGHT,
            (Tab::Helper, false) => HELPER_PANEL_HEIGHT,
            _ => AI_PANEL_HEIGHT,
        }
    }

    pub fn rect(&self) -> Rect {
        let height = self.height();
        Rect::new(0.0, SCREEN_HEIGHT as f32 - height, SCREEN_WIDTH as f32, height)
    }

    /// Top edge of the panel when visible, else the screen bottom.
    pub fn top(&self) -> f32 {
        if self.visible {
            self.rect().y
        } else {
            SCREEN_HEIGHT as f32
        }
    }

    pub fn contains(&self, pos: Point) -> bool {
        self.visible && self.rect().contains(pos)
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    fn header_rect(&self) -> Rect {
        let panel = self.rect();
        Rect::new(panel.x, panel.y, panel.w, HEADER_HEIGHT)
    }

    fn tab_rect(&self, index: usize) -> Rect {
        let header = self.header_rect();
        Rect::new(header.x + PANEL_PADDING + index as f32 * TAB_WIDTH, header.y + 12.0, TAB_WIDTH, HEADER_HEIGHT - 24.0)
    }

    fn header_button(&self, slot_from_right: usize) -> Rect {
        let header = self.header_rect();
        let x = header.right() - PANEL_PADDING - (slot_from_right as f32 + 1.0) * (HEADER_BUTTON + HEADER_GAP);
        Rect::new(x, header.y + (HEADER_HEIGHT - HEADER_BUTTON) / 2.0, HEADER_BUTTON, HEADER_BUTTON)
    }

    fn close_button(&self) -> Rect {
        self.header_button(0)
    }

    fn send_button(&self) -> Rect {
        self.header_button(1)
    }

    fn clear_button(&self) -> Rect {
        self.header_button(2)
    }

    fn auto_send_button(&self) -> Rect {
        let clear = self.clear_button();
        Rect::new(clear.x - HEADER_GAP - AUTO_SEND_WIDTH, clear.y, AUTO_SEND_WIDTH, clear.h)
    }

    /// Helper tab only, left of Auto send.
    fn lasso_button(&self) -> Rect {
        let auto_send = self.auto_send_button();
        Rect::new(auto_send.x - HEADER_GAP - HEADER_BUTTON, auto_send.y, HEADER_BUTTON, HEADER_BUTTON)
    }

    fn set_auto_send(&mut self, on: bool) {
        self.auto_send = on;
        let flag = crate::config::ai_auto_send_file();
        let result = if on { std::fs::write(&flag, "on\n") } else { std::fs::remove_file(&flag) };
        if let Err(error) = result {
            eprintln!("marginalia: could not remember the auto-send setting: {error}");
        }
    }

    /// Auto send is on and the handwriting has rested for `AUTO_SEND_DELAY`.
    pub fn auto_send_due(&self) -> bool {
        let rested = self.last_stroke_end.is_some_and(|end| end.elapsed() >= AUTO_SEND_DELAY);
        self.visible && self.writing_tab() && self.auto_send && rested && self.ready_to_send()
    }

    fn ready_to_send(&self) -> bool {
        !self.ink.is_empty() && self.drawing.is_none() && self.in_flight.is_none()
    }

    /// A lassoed selection can go even without handwriting.
    /// A request is out and its answer hasn't arrived.
    pub fn is_waiting_for_reply(&self) -> bool {
        self.in_flight.is_some()
    }

    pub fn can_send_selection(&self) -> bool {
        self.drawing.is_none() && self.in_flight.is_none()
    }

    /// Whether `pos` is on the handwriting area, where only the pen may write.
    pub fn is_writing_area(&self, pos: Point) -> bool {
        self.writing_tab() && self.writing_rect().contains(pos)
    }

    fn writing_rect(&self) -> Rect {
        let panel = self.rect();
        let height = if self.tab == Tab::Helper { HELPER_WRITING_HEIGHT } else { WRITING_HEIGHT };
        Rect::new(PANEL_PADDING, panel.y + HEADER_HEIGHT, panel.w - 2.0 * PANEL_PADDING, height)
    }

    fn answer_rect(&self) -> Rect {
        let writing = self.writing_rect();
        let panel = self.rect();
        Rect::new(writing.x, writing.bottom() + PANEL_PADDING, writing.w, panel.bottom() - writing.bottom() - 2.0 * PANEL_PADDING)
    }

    /// Helper tab: one or two lines of status between the writing and the sheet.
    fn helper_status_rect(&self) -> Rect {
        let writing = self.writing_rect();
        Rect::new(writing.x, writing.bottom() + HELPER_GAP, writing.w, HELPER_STATUS_HEIGHT)
    }

    fn sheet_rect(&self) -> Rect {
        let status = self.helper_status_rect();
        let bottom = self.rect().bottom() - PANEL_PADDING;
        Rect::new(status.x, status.bottom() + HELPER_GAP, status.w, bottom - status.bottom() - HELPER_GAP)
    }

    fn notes_rect(&self) -> Rect {
        let panel = self.rect();
        Rect::new(PANEL_PADDING, panel.y + HEADER_HEIGHT, panel.w - 2.0 * PANEL_PADDING - HEADER_BUTTON - PANEL_PADDING, panel.h - HEADER_HEIGHT - PANEL_PADDING)
    }

    fn notes_pager(&self, up: bool) -> Rect {
        let notes = self.notes_rect();
        let y = if up { notes.y } else { notes.bottom() - HEADER_BUTTON };
        Rect::new(notes.right() + PANEL_PADDING, y, HEADER_BUTTON, HEADER_BUTTON)
    }

    fn write_tab_label(&self) -> &'static str {
        match self.mode {
            PanelMode::Ask => "Ask AI",
            PanelMode::Instruct => "Instruct AI",
        }
    }

    pub fn handle_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd) -> PanelEvent {
        if self.drawing.is_some() {
            return self.continue_stroke(phase, pos, pressure);
        }
        if self.tab == Tab::Helper && self.sheet_rect().contains(pos) {
            return self.handle_sheet(phase, pos, pressure, end);
        }
        if phase != Phase::Down {
            return PanelEvent::None;
        }
        if self.close_button().contains(pos) {
            self.visible = false;
            return PanelEvent::Closed;
        }
        if let Some(index) = (0..self.tabs().len()).find(|&index| self.tab_rect(index).contains(pos)) {
            self.tab = self.tabs()[index];
            return PanelEvent::Redraw;
        }
        match self.tab {
            Tab::Write | Tab::Helper => self.handle_write_tab(pos, pressure),
            Tab::Notes => self.handle_notes_tab(pos),
        }
    }

    fn start_stroke(&mut self, pos: Point, pressure: f32, target: InkTarget) -> PanelEvent {
        let mut stroke = Stroke::new(InkTool::Fineliner, PANEL_PEN_WIDTH);
        stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
        self.drawing = Some(stroke);
        self.drawing_target = target;
        PanelEvent::Redraw
    }

    fn continue_stroke(&mut self, phase: Phase, pos: Point, pressure: f32) -> PanelEvent {
        let Some(stroke) = self.drawing.as_mut() else { return PanelEvent::None };
        stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
        if phase != Phase::Up {
            return PanelEvent::Redraw;
        }
        let finished = self.drawing.take().expect("checked above");
        match self.drawing_target {
            InkTarget::Handwriting => {
                self.ink.push(finished);
                self.last_stroke_end = Some(Instant::now());
            }
            InkTarget::Sheet => {
                let view = self.sheet_rect();
                if let Some(sheet) = self.sheet.as_mut() {
                    sheet.add_user_stroke(view, finished);
                }
            }
        }
        // Already on screen, segment by segment.
        PanelEvent::None
    }

    /// The sheet: floating buttons, pen ink, eraser, and finger scrolling.
    fn handle_sheet(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd) -> PanelEvent {
        let view = self.sheet_rect();
        let Some(sheet) = self.sheet.as_mut() else { return PanelEvent::None };
        let changed = match end {
            PenEnd::Finger => sheet.finger(view, pos, phase == Phase::Up),
            PenEnd::Eraser => sheet.erase(view, pos),
            PenEnd::Tip if phase != Phase::Down => false,
            PenEnd::Tip => match SheetView::button_at(view, pos) {
                Some(SheetButton::Expand) => {
                    self.expanded = !self.expanded;
                    let view = self.sheet_rect();
                    if let Some(sheet) = self.sheet.as_mut() {
                        sheet.fit(view);
                    }
                    true
                }
                Some(button) => sheet.press(view, button),
                None => return self.start_stroke(pos, pressure, InkTarget::Sheet),
            },
        };
        if changed {
            PanelEvent::Redraw
        } else {
            PanelEvent::None
        }
    }

    fn handle_write_tab(&mut self, pos: Point, pressure: f32) -> PanelEvent {
        if self.clear_button().contains(pos) {
            self.ink.clear();
            self.last_stroke_end = None;
            self.status = Status::Idle;
            return PanelEvent::Redraw;
        }
        if self.send_button().contains(pos) {
            return if self.ready_to_send() { PanelEvent::SendRequested } else { PanelEvent::None };
        }
        if self.auto_send_button().contains(pos) {
            self.set_auto_send(!self.auto_send);
            return PanelEvent::Redraw;
        }
        if self.tab == Tab::Helper && self.lasso_button().contains(pos) {
            self.visible = false;
            return PanelEvent::LassoRequested;
        }
        if self.writing_rect().contains(pos) {
            return self.start_stroke(pos, pressure, InkTarget::Handwriting);
        }
        PanelEvent::None
    }

    fn handle_notes_tab(&mut self, pos: Point) -> PanelEvent {
        let pages = self.notes.len().div_ceil(NOTES_PER_SCREEN).max(1);
        if self.notes_pager(true).contains(pos) && self.notes_page > 0 {
            self.notes_page -= 1;
            return PanelEvent::Redraw;
        }
        if self.notes_pager(false).contains(pos) && self.notes_page + 1 < pages {
            self.notes_page += 1;
            return PanelEvent::Redraw;
        }
        PanelEvent::None
    }

    /// The handwriting, cropped to its bounds on a white background.
    fn handwriting_png(&self) -> Result<Vec<u8>, String> {
        handwriting_png(&self.ink, AI_IMAGE_MAX_EDGE).ok_or_else(|| "write something first".to_owned())
    }

    pub fn send_ask(&mut self, context: AskContext) {
        match self.handwriting_png() {
            Ok(png) => {
                self.in_flight = Some(InFlight::Ask(Pending::spawn(move || requests::ask(png, context))));
                self.status = Status::Waiting;
                self.last_stroke_end = None;
            }
            Err(error) => self.status = Status::Error(error),
        }
    }

    /// Sends a helper request; the host fills in the page (and any instruction
    /// written on it), the panel its own handwriting and the sheet's earlier work.
    pub fn send_help(&mut self, mut request: HelpRequest, text: &mut TextRenderer) {
        let view = self.sheet_rect();
        if request.instruction_png.is_none() {
            request.instruction_png = self.handwriting_png().ok();
        }
        request.sheet_png = self.sheet.as_ref().and_then(|sheet| sheet.context_png(view, text, AI_IMAGE_MAX_EDGE));
        request.sheet_width = SheetView::drawing_width(view) as u32;
        self.in_flight = Some(InFlight::Help(Pending::spawn(move || requests::help_with_page(request))));
        self.status = Status::Waiting;
        self.last_stroke_end = None;
    }

    /// Puts the helper's worked answer on the sheet.
    pub fn add_to_sheet(&mut self, reply: &HelperReply, text: &mut TextRenderer) {
        let view = self.sheet_rect();
        if let Some(sheet) = self.sheet.as_mut() {
            sheet.add_answer(view, &reply.instruction, &reply.sheet_items, text);
        }
    }

    pub fn send_instruction(&mut self, canvas: CanvasImage) {
        match self.handwriting_png() {
            Ok(png) => {
                self.in_flight = Some(InFlight::Canvas(Pending::spawn(move || requests::draw_on_canvas(png, canvas))));
                self.status = Status::Waiting;
                self.last_stroke_end = None;
            }
            Err(error) => self.status = Status::Error(error),
        }
    }

    /// Polls the in-flight request; returns what the host must act on.
    pub fn tick(&mut self) -> Option<PanelOutcome> {
        let outcome = match self.in_flight.as_ref()? {
            InFlight::Ask(pending) => match pending.poll() {
                Poll::Waiting => return None,
                Poll::Done(Ok(reply)) => {
                    self.notes.insert(0, NoteEntry { created: now_seconds(), question: reply.question.clone(), note: reply.note.clone() });
                    self.status = Status::Answer(reply.answer);
                    self.ink.clear();
                    Some(PanelOutcome::NotesChanged)
                }
                Poll::Done(Err(error)) => {
                    self.status = Status::Error(error);
                    None
                }
            },
            InFlight::Canvas(pending) => match pending.poll() {
                Poll::Waiting => return None,
                Poll::Done(Ok(reply)) => {
                    self.status = Status::Answer(reply.reply.clone());
                    self.notes.insert(0, NoteEntry { created: now_seconds(), question: reply.instruction.clone(), note: reply.reply.clone() });
                    self.ink.clear();
                    Some(PanelOutcome::DrawOnCanvas(reply))
                }
                Poll::Done(Err(error)) => {
                    self.status = Status::Error(error);
                    None
                }
            },
            InFlight::Help(pending) => match pending.poll() {
                Poll::Waiting => return None,
                Poll::Done(Ok(reply)) => {
                    self.status = Status::Answer(reply.reply.clone());
                    self.notes.insert(0, NoteEntry { created: now_seconds(), question: reply.instruction.clone(), note: reply.reply.clone() });
                    self.ink.clear();
                    Some(PanelOutcome::Helped(reply))
                }
                Poll::Done(Err(error)) => {
                    self.status = Status::Error(error);
                    None
                }
            },
        };
        self.in_flight = None;
        // A finished request always changes what the panel shows.
        Some(outcome.unwrap_or(PanelOutcome::NotesChanged))
    }

    /// Incrementally draws the latest handwriting segment (low-latency path).
    pub fn draw_latest_segment(&self, canvas: &mut Canvas) -> bool {
        match &self.drawing {
            Some(stroke) => {
                stroke.render_segment(canvas, stroke.points.len().saturating_sub(1));
                true
            }
            None => false,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        if !self.visible {
            return;
        }
        let panel = self.rect();
        canvas.fill_rect(panel, Gray::WHITE);
        hline(canvas, panel.x, panel.y, panel.w, Gray::BLACK);
        canvas.line(Point::new(panel.x, panel.y + 4.0), Point::new(panel.right(), panel.y + 4.0), Gray::BLACK, 2.0);
        self.draw_header(canvas, text);
        match self.tab {
            Tab::Write => self.draw_write_tab(canvas, text),
            Tab::Helper => self.draw_helper_tab(canvas, text),
            Tab::Notes => self.draw_notes_tab(canvas, text),
        }
    }

    fn draw_header(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        for (index, tab) in self.tabs().iter().enumerate() {
            let rect = self.tab_rect(index);
            let label = self.tab_label(*tab);
            let active = *tab == self.tab;
            if active {
                canvas.fill_rounded_rect(rect, CORNER_RADIUS, Gray::BLACK);
            }
            let color = if active { Gray::WHITE } else { Gray::BLACK };
            text.draw_label(canvas, Face::SansBold, UI_FONT_PX, rect, label, color, Align::Center);
        }
        if self.writing_tab() {
            icon_button(canvas, self.clear_button(), Icon::Trash, false);
            // Doesn't depend on the handwriting, so the first stroke needs no redraw.
            icon_button(canvas, self.send_button(), Icon::Send, self.in_flight.is_none());
            text_button(canvas, text, self.auto_send_button(), "Auto send", self.auto_send);
        }
        if self.tab == Tab::Helper {
            icon_button(canvas, self.lasso_button(), Icon::Lasso, false);
        }
        icon_button(canvas, self.close_button(), Icon::ChevronDown, false);
        let header = self.header_rect();
        hline(canvas, header.x + PANEL_PADDING, header.bottom(), header.w - 2.0 * PANEL_PADDING, Gray::LIGHT);
    }

    fn draw_writing_area(&self, canvas: &mut Canvas) {
        let writing = self.writing_rect();
        let mut y = writing.y + WRITING_LINE_GAP;
        while y < writing.bottom() {
            canvas.line(Point::new(writing.x, y), Point::new(writing.right(), y), Gray::FAINT, 1.5);
            y += WRITING_LINE_GAP;
        }
        let handwriting = self.ink.iter().chain(self.drawing.iter().filter(|_| self.drawing_target == InkTarget::Handwriting));
        for stroke in handwriting {
            stroke.render(canvas);
        }
    }

    fn status_message(&self) -> (String, Gray) {
        match &self.status {
            // Below the writing area rather than on it, so handwriting never has to erase it.
            Status::Idle => (self.hint(), Gray::MID),
            Status::Waiting => ("Thinking…".to_owned(), Gray::DARK),
            Status::Answer(answer) => (answer.clone(), Gray::BLACK),
            Status::Error(error) => (format!("Couldn't reach the AI: {error}"), Gray::DARK),
        }
    }

    fn draw_write_tab(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        self.draw_writing_area(canvas);
        let writing = self.writing_rect();
        hline(canvas, writing.x, writing.bottom() + PANEL_PADDING / 2.0, writing.w, Gray::LIGHT);
        let (message, color) = self.status_message();
        text.draw_paragraph(canvas, Face::SansRegular, ANSWER_FONT_PX, self.answer_rect(), &message, color);
    }

    fn draw_helper_tab(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        self.draw_writing_area(canvas);
        let status = self.helper_status_rect();
        hline(canvas, status.x, status.y - HELPER_GAP / 2.0, status.w, Gray::LIGHT);
        let (message, color) = self.status_message();
        text.draw_paragraph(canvas, Face::SansRegular, SMALL_FONT_PX, status, &message, color);
        if let Some(sheet) = &self.sheet {
            sheet.draw(canvas, text, self.sheet_rect());
        }
    }

    fn hint(&self) -> String {
        let what = match (self.mode, self.tab) {
            (_, Tab::Helper) => "Write what you need help with, or use the lasso to circle a problem on the page",
            (PanelMode::Ask, _) => "Write your question above",
            (PanelMode::Instruct, _) => "Write what the AI should do on this page",
        };
        if self.auto_send {
            format!("{what}; it sends itself {} seconds after you stop.", AUTO_SEND_DELAY.as_secs())
        } else {
            format!("{what}, then tap send.")
        }
    }

    fn draw_notes_tab(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        const NOTE_GAP: f32 = 16.0;
        let area = self.notes_rect();
        if self.notes.is_empty() {
            text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, area, "Notes appear here as you ask questions", Gray::MID, Align::Center);
            return;
        }
        let slot_height = area.h / NOTES_PER_SCREEN as f32;
        let first = self.notes_page * NOTES_PER_SCREEN;
        for (slot, note) in self.notes.iter().skip(first).take(NOTES_PER_SCREEN).enumerate() {
            let slot_rect = Rect::new(area.x, area.y + NOTE_GAP + slot as f32 * slot_height, area.w, slot_height - NOTE_GAP);
            let below_question = text.draw_paragraph(canvas, Face::SansBold, SMALL_FONT_PX, slot_rect, &note.question, Gray::DARK);
            let body = Rect::new(slot_rect.x, below_question, slot_rect.w, slot_rect.bottom() - below_question);
            text.draw_paragraph(canvas, Face::SansRegular, ANSWER_FONT_PX, body, &note.note, Gray::BLACK);
        }
        icon_button(canvas, self.notes_pager(true), Icon::ChevronLeft, false);
        icon_button(canvas, self.notes_pager(false), Icon::ChevronRight, false);
    }
}
