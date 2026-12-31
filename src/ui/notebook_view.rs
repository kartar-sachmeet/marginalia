//! The writing screen for notebooks, quick notes and AI notes. (PDFs open in
//! the reader, like ebooks.)

use super::ai_drawing::{add_coordinate_grid, to_content, Drawn};
use super::ai_panel::{AiPanel, PanelEvent, PanelMode, PanelOutcome, AI_IMAGE_MAX_EDGE};
use super::page_corner::{CornerResult, PageCorner, Side};
use super::page_render::draw_page;
use super::theme::*;
use super::widgets::{draw_menu, icon_button, menu_rows, popover, vline};
use super::{Action, UiContext};
use crate::ai::requests::{AskContext, CanvasImage, CanvasReply};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::ink::eraser::{erase_at, erase_strokes_at};
use crate::ink::history::History;
use crate::ink::lasso::{select, Selection};
use crate::ink::{InkTool, Stroke, StrokePoint};
use crate::input::{classify_swipe, InputEvent, Key, PenEnd, Phase, SwipeDirection};
use crate::library::{DocumentKind, ItemId, NotebookContent, Page, Template};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pen,
    Eraser,
    Lasso,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EraserMode {
    Precise,
    WholeStroke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Popover {
    Pens,
    Eraser,
    Template,
}

enum Gesture {
    Idle,
    Ink(Stroke),
    Erase,
    Lasso(Vec<Point>),
    MoveSelection { last: Point },
    Panel,
    Corner,
    /// A finger is down on the page; on release it may turn out to be a swipe.
    FingerSwipe(Point),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarButton {
    Collapse,
    Home,
    Pen,
    Eraser,
    Lasso,
    Undo,
    Redo,
    Template,
    Ai,
}

const TOOLBAR_BUTTONS: [ToolbarButton; 9] = [
    ToolbarButton::Collapse,
    ToolbarButton::Home,
    ToolbarButton::Pen,
    ToolbarButton::Eraser,
    ToolbarButton::Lasso,
    ToolbarButton::Undo,
    ToolbarButton::Redo,
    ToolbarButton::Template,
    ToolbarButton::Ai,
];

const TOOLBAR_MARGIN: f32 = 12.0;
const TOOLBAR_GAP: f32 = 14.0;
/// Points closer than this to the previous one add nothing but cost.
const DUPLICATE_OFFSET: f32 = 40.0;
const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);
const WIDTH_CHOICES: [(&str, f32); 3] = [("Thin", 0.6), ("Medium", 1.0), ("Thick", 1.8)];
const MENU_ROW_HEIGHT: f32 = 76.0;
const MENU_WIDTH: f32 = 360.0;
const PAGE_INDICATOR_WIDTH: f32 = 300.0;
const SELECTION_BAR_BUTTON: f32 = 72.0;

pub struct NotebookView {
    id: ItemId,
    kind: DocumentKind,
    content: NotebookContent,
    page_index: usize,
    tool: Tool,
    ink_tool: InkTool,
    width_factor: f32,
    eraser_mode: EraserMode,
    history: History<Page>,
    gesture: Gesture,
    selection: Selection,
    toolbar_open: bool,
    popover: Option<Popover>,
    ai: AiPanel,
    corner: PageCorner,
    /// Region of the page the AI should look at instead of the whole page (from a lasso).
    ai_focus: Option<Rect>,
    unsaved_since: Option<Instant>,
    /// Set by the AI panel's send button; handled where the text renderer is available.
    send_requested: bool,
}

impl NotebookView {
    pub fn open(id: ItemId, ctx: &mut UiContext) -> Option<Self> {
        let meta = ctx.library.document(&id)?.clone();
        let mut content = ctx.store.load_notebook(&id).unwrap_or_else(|| NotebookContent::with_one_page(Template::Blank));
        let mode = if meta.kind == DocumentKind::AiNote { PanelMode::Instruct } else { PanelMode::Ask };
        let mut ai = AiPanel::new(mode, ctx.store.load_notes(&id));
        // AI notes exist to talk to the AI, so the panel starts open there.
        ai.visible = meta.kind == DocumentKind::AiNote;
        let page_index = meta.last_page.min(content.pages.len().saturating_sub(1));
        ctx.store.load_page_ink(&id, content.pages.get_mut(page_index)?);
        Some(Self {
            id,
            kind: meta.kind,
            content,
            page_index,
            tool: Tool::Pen,
            ink_tool: InkTool::Ballpoint,
            width_factor: 1.0,
            eraser_mode: EraserMode::Precise,
            history: History::default(),
            gesture: Gesture::Idle,
            selection: Selection::default(),
            // Imported pages are written right up to the edge the toolbar covers.
            toolbar_open: meta.stock.is_none(),
            popover: None,
            ai,
            corner: PageCorner::new(Side::Right),
            ai_focus: None,
            unsaved_since: None,
            send_requested: false,
        })
    }

    fn page(&self) -> &Page {
        &self.content.pages[self.page_index]
    }

    fn page_mut(&mut self) -> &mut Page {
        &mut self.content.pages[self.page_index]
    }

    fn record(&mut self) {
        let snapshot = self.page().clone();
        self.history.record(&snapshot);
        // About to change: from here on the page's ink is saved with the notebook.
        self.page_mut().ink_file = None;
        self.unsaved_since = Some(Instant::now());
    }

    pub fn save(&mut self, ctx: &mut UiContext) {
        if let Err(error) = ctx.store.save_notebook(&self.id, &self.content) {
            eprintln!("marginalia: could not save notebook: {error}");
        }
        let _ = ctx.store.save_notes(&self.id, self.ai.notes());
        if let Some(meta) = ctx.library.document_mut(&self.id) {
            meta.last_page = self.page_index;
        }
        if self.unsaved_since.take().is_some() {
            ctx.library.touch(&self.id);
        }
        ctx.save_library();
    }

    // ----- layout -------------------------------------------------------------

    /// Where `button` sits in the toolbar column.
    fn toolbar_slot(button: ToolbarButton) -> usize {
        TOOLBAR_BUTTONS.iter().position(|b| *b == button).unwrap_or_default()
    }

    fn toolbar_button_rect(index: usize) -> Rect {
        Rect::new(TOOLBAR_MARGIN, TOOLBAR_MARGIN + index as f32 * (TOOL_BUTTON_SIZE + TOOLBAR_GAP), TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn toolbar_hit(&self, pos: Point) -> Option<ToolbarButton> {
        let visible = if self.toolbar_open { TOOLBAR_BUTTONS.len() } else { 1 };
        (0..visible).find(|&i| Self::toolbar_button_rect(i).contains(pos)).map(|i| TOOLBAR_BUTTONS[i])
    }

    fn page_indicator() -> Rect {
        Rect::new(SCREEN_WIDTH as f32 - PAGE_INDICATOR_WIDTH - TOOLBAR_MARGIN, TOOLBAR_MARGIN, PAGE_INDICATOR_WIDTH, TOOL_BUTTON_SIZE)
    }

    fn page_prev_button() -> Rect {
        let r = Self::page_indicator();
        Rect::new(r.x, r.y, TOOL_BUTTON_SIZE, r.h)
    }

    fn page_next_button() -> Rect {
        let r = Self::page_indicator();
        Rect::new(r.right() - TOOL_BUTTON_SIZE, r.y, TOOL_BUTTON_SIZE, r.h)
    }

    fn popover_rows(&self, popover: Popover) -> (Vec<Rect>, Vec<String>) {
        let (button_index, labels): (usize, Vec<String>) = match popover {
            Popover::Pens => (
                Self::toolbar_slot(ToolbarButton::Pen),
                InkTool::ALL
                    .iter()
                    .map(|t| t.label().to_owned())
                    .chain(WIDTH_CHOICES.iter().map(|(label, _)| format!("Width: {label}")))
                    .collect(),
            ),
            Popover::Eraser => (Self::toolbar_slot(ToolbarButton::Eraser), vec!["Precise eraser".into(), "Erase whole strokes".into(), "Clear page".into()]),
            Popover::Template => (Self::toolbar_slot(ToolbarButton::Template), Template::ALL.iter().map(|t| format!("Template: {}", t.label())).collect()),
        };
        let anchor = Self::toolbar_button_rect(button_index);
        let height = labels.len() as f32 * MENU_ROW_HEIGHT;
        let top = anchor.y.min(SCREEN_HEIGHT as f32 - height - TOOLBAR_MARGIN * 3.0);
        let origin = Point::new(anchor.right() + TOOLBAR_GAP * 2.0, top);
        (menu_rows(origin, MENU_WIDTH, labels.len(), MENU_ROW_HEIGHT), labels)
    }

    fn selection_bar(&self) -> Option<[(Rect, Icon); 3]> {
        let bounds = self.selection.bounds(&self.page().strokes)?;
        let above = bounds.y - SELECTION_BAR_BUTTON - TOOLBAR_GAP;
        let y = if above > TOOLBAR_MARGIN { above } else { bounds.bottom() + TOOLBAR_GAP };
        let button = |i: f32| Rect::new(bounds.x + i * (SELECTION_BAR_BUTTON + TOOLBAR_GAP), y, SELECTION_BAR_BUTTON, SELECTION_BAR_BUTTON);
        Some([(button(0.0), Icon::Copy), (button(1.0), Icon::Trash), (button(2.0), Icon::Sparkle)])
    }

    // ----- input --------------------------------------------------------------

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        match *event {
            InputEvent::Key(Key::Right) | InputEvent::Swipe { direction: SwipeDirection::Forward } => self.go_to_page(self.page_index + 1, ctx),
            InputEvent::Key(Key::Left) | InputEvent::Swipe { direction: SwipeDirection::Backward } => match self.page_index.checked_sub(1) {
                Some(previous) => self.go_to_page(previous, ctx),
                None => Action::None,
            },
            InputEvent::Key(Key::Escape) => Action::Back,
            InputEvent::Key(_) | InputEvent::Hover { .. } | InputEvent::Pinch { .. } | InputEvent::PowerButton | InputEvent::Woke => Action::None,
            InputEvent::Pen { phase, pos, pressure, end } => self.handle_pen(phase, pos, pressure, end, canvas, ctx),
        }
    }

    fn handle_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        let action = self.route_pen(phase, pos, pressure, end, canvas, ctx);
        if std::mem::take(&mut self.send_requested) {
            self.send_to_ai(&mut ctx.text);
        }
        match action {
            Action::NextPage => self.go_to_page(self.page_index + 1, ctx),
            Action::PreviousPage => self.page_index.checked_sub(1).map_or(Action::None, |page| self.go_to_page(page, ctx)),
            other => other,
        }
    }

    fn route_pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        if !matches!(self.gesture, Gesture::Idle) {
            return self.continue_gesture(phase, pos, pressure, end, canvas);
        }
        if phase != Phase::Down {
            return Action::None;
        }
        if let Some(popover) = self.popover.take() {
            return self.handle_popover(popover, pos);
        }
        if self.ai.contains(pos) {
            if end == PenEnd::Finger && self.ai.is_writing_area(pos) {
                return Action::None;
            }
            self.gesture = Gesture::Panel;
            return self.continue_gesture(phase, pos, pressure, end, canvas);
        }
        if end == PenEnd::Tip {
            if let CornerResult::Consumed = self.corner.handle(phase, pos, self.ai.top()) {
                self.gesture = Gesture::Corner;
                return Action::None;
            }
        }
        if let Some(button) = self.toolbar_hit(pos) {
            return self.press_toolbar(button, ctx);
        }
        if Self::page_prev_button().contains(pos) {
            return self.page_index.checked_sub(1).map_or(Action::None, |p| self.go_to_page(p, ctx));
        }
        if Self::page_next_button().contains(pos) {
            return self.go_to_page(self.page_index + 1, ctx);
        }
        if end == PenEnd::Finger {
            self.gesture = Gesture::FingerSwipe(pos);
            return Action::None;
        }
        if !self.selection.is_empty() {
            return self.handle_selection_press(pos);
        }
        self.begin_gesture(pos, pressure, end, canvas)
    }

    fn begin_gesture(&mut self, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas) -> Action {
        let tool = if end == PenEnd::Eraser { Tool::Eraser } else { self.tool };
        self.record();
        match tool {
            Tool::Pen => {
                let mut stroke = Stroke::new(self.ink_tool, self.ink_tool.default_width() * self.width_factor);
                stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
                stroke.render(canvas);
                self.gesture = Gesture::Ink(stroke);
                Action::None
            }
            Tool::Eraser => {
                self.gesture = Gesture::Erase;
                self.erase(pos)
            }
            Tool::Lasso => {
                self.gesture = Gesture::Lasso(vec![pos]);
                Action::None
            }
        }
    }

    fn continue_gesture(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas) -> Action {
        let finished = phase == Phase::Up;
        let action = match &mut self.gesture {
            Gesture::Idle => Action::None,
            Gesture::Ink(stroke) => {
                let far_enough = stroke.points.last().is_none_or(|last| last.pos().distance_to(pos) >= MIN_POINT_DISTANCE);
                if far_enough {
                    stroke.points.push(StrokePoint { x: pos.x, y: pos.y, pressure });
                    stroke.render_segment(canvas, stroke.points.len() - 1);
                }
                Action::None
            }
            Gesture::Erase => self.erase(pos),
            Gesture::Lasso(points) => {
                if let Some(&last) = points.last() {
                    canvas.line(last, pos, Gray::DARK, 2.0);
                }
                points.push(pos);
                Action::None
            }
            Gesture::MoveSelection { last } => {
                let (dx, dy) = (pos.x - last.x, pos.y - last.y);
                *last = pos;
                let selection = self.selection.clone();
                selection.translate(&mut self.page_mut().strokes, dx, dy);
                Action::Redraw
            }
            Gesture::Panel => match self.ai.handle_pen(phase, pos, pressure, end) {
                PanelEvent::Redraw if !finished && self.ai.draw_latest_segment(canvas) => Action::None,
                PanelEvent::None => Action::None,
                PanelEvent::SendRequested => {
                    self.send_requested = true;
                    Action::Redraw
                }
                _ => Action::Redraw,
            },
            Gesture::Corner => match self.corner.handle(phase, pos, self.ai.top()) {
                CornerResult::Turn => Action::NextPage,
                _ => Action::None,
            },
            Gesture::FingerSwipe(start) if finished => match classify_swipe(*start, pos) {
                Some(SwipeDirection::Forward) => Action::NextPage,
                Some(SwipeDirection::Backward) => Action::PreviousPage,
                None => Action::None,
            },
            Gesture::FingerSwipe(_) => Action::None,
        };
        if finished {
            return self.finish_gesture(action);
        }
        action
    }

    fn finish_gesture(&mut self, action: Action) -> Action {
        match std::mem::replace(&mut self.gesture, Gesture::Idle) {
            Gesture::Ink(stroke) => {
                self.page_mut().strokes.push(stroke);
                action
            }
            Gesture::Lasso(points) => {
                self.selection = Selection { indices: select(&self.page().strokes, &points) };
                Action::Redraw
            }
            _ => action,
        }
    }

    fn erase(&mut self, pos: Point) -> Action {
        let mode = self.eraser_mode;
        let strokes = &mut self.page_mut().strokes;
        let changed = match mode {
            EraserMode::Precise => erase_at(strokes, pos, ERASER_RADIUS),
            EraserMode::WholeStroke => erase_strokes_at(strokes, pos, ERASER_RADIUS),
        };
        if changed {
            Action::Redraw
        } else {
            Action::None
        }
    }

    fn handle_selection_press(&mut self, pos: Point) -> Action {
        if let Some(bar) = self.selection_bar() {
            if let Some((_, icon)) = bar.iter().find(|(rect, _)| rect.contains(pos)) {
                self.record();
                match icon {
                    Icon::Copy => {
                        let mut selection = std::mem::take(&mut self.selection);
                        selection.duplicate(&mut self.page_mut().strokes, DUPLICATE_OFFSET);
                        self.selection = selection;
                    }
                    Icon::Trash => {
                        let mut selection = std::mem::take(&mut self.selection);
                        selection.delete(&mut self.page_mut().strokes);
                    }
                    _ => {
                        self.ai_focus = self.selection.bounds(&self.page().strokes);
                        self.ai.visible = true;
                        self.selection = Selection::default();
                    }
                }
                return Action::Redraw;
            }
        }
        if self.selection.bounds(&self.page().strokes).is_some_and(|b| b.contains(pos)) {
            self.record();
            self.gesture = Gesture::MoveSelection { last: pos };
            return Action::None;
        }
        self.selection = Selection::default();
        Action::Redraw
    }

    fn press_toolbar(&mut self, button: ToolbarButton, ctx: &mut UiContext) -> Action {
        self.selection = Selection::default();
        match button {
            ToolbarButton::Collapse => self.toolbar_open = !self.toolbar_open,
            ToolbarButton::Home => {
                self.save(ctx);
                return Action::Back;
            }
            ToolbarButton::Pen if self.tool == Tool::Pen => self.popover = Some(Popover::Pens),
            ToolbarButton::Pen => self.tool = Tool::Pen,
            ToolbarButton::Eraser if self.tool == Tool::Eraser => self.popover = Some(Popover::Eraser),
            ToolbarButton::Eraser => self.tool = Tool::Eraser,
            ToolbarButton::Lasso => self.tool = Tool::Lasso,
            ToolbarButton::Undo => {
                let mut page = self.page().clone();
                if self.history.undo(&mut page) {
                    *self.page_mut() = page;
                }
            }
            ToolbarButton::Redo => {
                let mut page = self.page().clone();
                if self.history.redo(&mut page) {
                    *self.page_mut() = page;
                }
            }
            ToolbarButton::Template => self.popover = Some(Popover::Template),
            ToolbarButton::Ai => {
                self.ai.toggle();
                self.ai_focus = None;
            }
        }
        Action::Redraw
    }

    fn handle_popover(&mut self, popover: Popover, pos: Point) -> Action {
        let (rows, _) = self.popover_rows(popover);
        let Some(index) = rows.iter().position(|r| r.contains(pos)) else { return Action::Redraw };
        match popover {
            Popover::Pens if index < InkTool::ALL.len() => self.ink_tool = InkTool::ALL[index],
            Popover::Pens => self.width_factor = WIDTH_CHOICES[index - InkTool::ALL.len()].1,
            Popover::Eraser => match index {
                0 => self.eraser_mode = EraserMode::Precise,
                1 => self.eraser_mode = EraserMode::WholeStroke,
                _ => {
                    self.record();
                    let page = self.page_mut();
                    page.strokes.clear();
                    page.texts.clear();
                }
            },
            Popover::Template => {
                self.record();
                let page = self.page_mut();
                page.template = Template::ALL[index];
                page.ruling = None;
            }
        }
        Action::Redraw
    }

    /// Moves to `index`, creating a fresh page when going past the last one.
    pub fn go_to_page(&mut self, index: usize, ctx: &mut UiContext) -> Action {
        if index >= self.content.pages.len() {
            let (template, ruling) = (self.page().template, self.page().ruling);
            self.content.pages.push(Page { template, ruling, ..Page::default() });
            self.unsaved_since = Some(Instant::now());
        }
        let index = index.min(self.content.pages.len() - 1);
        if index == self.page_index {
            return Action::None;
        }
        self.history.clear();
        self.selection = Selection::default();
        self.save(ctx);
        if self.page().ink_file.is_some() {
            self.page_mut().strokes = Vec::new(); // unchanged, so its file still has it
        }
        self.page_index = index;
        ctx.store.load_page_ink(&self.id, &mut self.content.pages[index]);
        if let Some(meta) = ctx.library.document_mut(&self.id) {
            meta.last_page = index;
        }
        ctx.save_library();
        Action::Redraw
    }

    // ----- AI -----------------------------------------------------------------

    fn send_to_ai(&mut self, text: &mut TextRenderer) {
        match self.kind {
            DocumentKind::AiNote => match self.canvas_for_ai(text) {
                Ok(image) => self.ai.send_instruction(image),
                Err(error) => eprintln!("marginalia: {error}"),
            },
            _ => {
                let png = self.page_png(self.ai_focus, text).unwrap_or_default();
                self.ai.send_ask(if png.is_empty() { AskContext::Nothing } else { AskContext::NotebookPage { png } });
            }
        }
    }

    fn render_page_offscreen(&self, text: &mut TextRenderer) -> Canvas {
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        draw_page(&mut canvas, text, self.page());
        canvas
    }

    fn page_png(&self, region: Option<Rect>, text: &mut TextRenderer) -> anyhow::Result<Vec<u8>> {
        let canvas = self.render_page_offscreen(text);
        let region = region.map(|r| r.inflate(DUPLICATE_OFFSET)).unwrap_or(canvas.bounds());
        Ok(canvas.region_png(region, Some(AI_IMAGE_MAX_EDGE))?.0)
    }

    /// The page with a labelled coordinate grid, so Claude can measure positions.
    fn canvas_for_ai(&self, text: &mut TextRenderer) -> anyhow::Result<CanvasImage> {
        let mut canvas = self.render_page_offscreen(text);
        add_coordinate_grid(&mut canvas, text);
        let (png, width, height) = canvas.region_png(canvas.bounds(), Some(AI_IMAGE_MAX_EDGE))?;
        Ok(CanvasImage { png, width, height })
    }

    fn apply_canvas_reply(&mut self, reply: CanvasReply) {
        self.record();
        let screen = Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        let page = self.page_mut();
        for drawn in reply.items.iter().filter_map(|item| to_content(item, screen)) {
            match drawn {
                Drawn::Stroke(stroke) => page.strokes.push(stroke),
                Drawn::Text(text) => page.texts.push(text),
            }
        }
    }

    pub fn tick(&mut self, ctx: &mut UiContext) -> Action {
        let mut action = Action::None;
        if self.ai.auto_send_due() {
            self.send_to_ai(&mut ctx.text);
            action = Action::Redraw;
        }
        if let Some(outcome) = self.ai.tick() {
            if let PanelOutcome::DrawOnCanvas(reply) = outcome {
                self.apply_canvas_reply(reply);
            }
            let _ = ctx.store.save_notes(&self.id, self.ai.notes());
            action = Action::Redraw;
        }
        let idle = matches!(self.gesture, Gesture::Idle);
        if idle && self.unsaved_since.is_some_and(|t| t.elapsed() > AUTOSAVE_DELAY) {
            self.save(ctx);
        }
        action
    }

    // ----- drawing ------------------------------------------------------------

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        draw_page(canvas, &mut ctx.text, self.page());
        self.draw_selection(canvas);
        self.draw_toolbar(canvas);
        self.draw_page_indicator(canvas, &mut ctx.text);
        self.corner.draw(canvas, self.ai.top());
        self.ai.draw(canvas, &mut ctx.text);
        if let Some(popover) = self.popover {
            let (rows, labels) = self.popover_rows(popover);
            draw_menu(canvas, &mut ctx.text, &rows, &labels, self.popover_selection(popover));
        }
    }


    fn popover_selection(&self, popover: Popover) -> Option<usize> {
        match popover {
            Popover::Pens => InkTool::ALL.iter().position(|t| *t == self.ink_tool),
            Popover::Eraser => Some(if self.eraser_mode == EraserMode::Precise { 0 } else { 1 }),
            Popover::Template => Template::ALL.iter().position(|t| *t == self.page().template),
        }
    }

    fn draw_toolbar(&self, canvas: &mut Canvas) {
        if !self.toolbar_open {
            icon_button(canvas, Self::toolbar_button_rect(0), Icon::Menu, false);
            canvas.stroke_rounded_rect(Self::toolbar_button_rect(0), CORNER_RADIUS, Gray::LIGHT, RULE_WIDTH);
            return;
        }
        let last = Self::toolbar_button_rect(TOOLBAR_BUTTONS.len() - 1);
        let column = Rect::new(0.0, 0.0, TOOLBAR_WIDTH, last.bottom() + TOOLBAR_MARGIN);
        canvas.fill_rect(column, Gray::WHITE);
        vline(canvas, column.right(), 0.0, column.h, Gray::LIGHT);
        for (index, button) in TOOLBAR_BUTTONS.iter().enumerate() {
            let rect = Self::toolbar_button_rect(index);
            let (icon, active) = match button {
                ToolbarButton::Collapse => (Icon::Menu, false),
                ToolbarButton::Home => (Icon::Back, false),
                ToolbarButton::Pen => (if self.ink_tool == InkTool::Highlighter { Icon::Highlighter } else { Icon::Pen }, self.tool == Tool::Pen),
                ToolbarButton::Eraser => (Icon::Eraser, self.tool == Tool::Eraser),
                ToolbarButton::Lasso => (Icon::Lasso, self.tool == Tool::Lasso),
                ToolbarButton::Undo => (Icon::Undo, false),
                ToolbarButton::Redo => (Icon::Redo, false),
                ToolbarButton::Template => (Icon::Page, false),
                ToolbarButton::Ai => (Icon::Sparkle, self.ai.visible),
            };
            icon_button(canvas, rect, icon, active);
        }
    }

    fn draw_page_indicator(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let rect = Self::page_indicator();
        popover(canvas, rect);
        icon_button(canvas, Self::page_prev_button().inflate(-6.0), Icon::ChevronLeft, false);
        let adds_a_page = self.page_index + 1 == self.content.pages.len();
        let next_icon = if adds_a_page { Icon::Plus } else { Icon::ChevronRight };
        icon_button(canvas, Self::page_next_button().inflate(-6.0), next_icon, false);
        let label = format!("{} / {}", self.page_index + 1, self.content.pages.len());
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, rect, &label, Gray::BLACK, Align::Center);
    }

    fn draw_selection(&self, canvas: &mut Canvas) {
        let Some(bounds) = self.selection.bounds(&self.page().strokes) else { return };
        let b = bounds.inflate(8.0);
        let outline = [Point::new(b.x, b.y), Point::new(b.right(), b.y), Point::new(b.right(), b.bottom()), Point::new(b.x, b.bottom())];
        canvas.dashed_polyline(&outline, Gray::BLACK, 2.0, true);
        if let Some(bar) = self.selection_bar() {
            for (rect, icon) in bar {
                popover(canvas, rect);
                icon_button(canvas, rect.inflate(-4.0), icon, false);
            }
        }
    }
}
