//! Permission prompts and questions from coding agents, as popups over whatever
//! screen is open.
//!
//! The agent hub writes `<data>/agents/prompts.json` with every dialog an agent
//! is waiting on. A prompt pops up only while the tablet is awake and the pen
//! has been still for a moment, so it never lands mid-stroke. The ✕ or a tap
//! anywhere outside dismisses it (it stays dismissed). Tapping a choice, or
//! writing an answer in the space below the choices and tapping Send, goes to
//! the hub, which answers only if the same dialog is still on the agent's screen.

use super::theme::*;
use super::widgets::{icon_button, popover, text_button};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::input::{InputEvent, PenEnd, Phase};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

const PROMPTS_FILE: &str = "prompts.json";
const DISMISSED_FILE: &str = "agents-dismissed.json";
const ANSWER_KIND: &str = "answer";
const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

const CARD_WIDTH: f32 = 1180.0;
const CARD_TOP: f32 = 170.0;
const PADDING: f32 = 36.0;
const HEADER_HEIGHT: f32 = 80.0;
const HEADER_ICON_SIZE: f32 = 52.0;
const CLOSE_BUTTON_SIZE: f32 = 80.0;
const GAP: f32 = 18.0;
const CONTEXT_MAX_LINES: usize = 12;
const CONTEXT_INSET: f32 = 18.0;
const OPTION_HEIGHT: f32 = 84.0;
const HINT_HEIGHT: f32 = 44.0;
const WRITING_LABEL_HEIGHT: f32 = 40.0;
const WRITING_HEIGHT: f32 = 340.0;
const WRITING_RULE_SPACING: f32 = 68.0;
const WRITING_BUTTON_WIDTH: f32 = 220.0;
const INK_WIDTH: f32 = 3.0;
const WRITING_LABEL: &str = "Or write your answer";
const SEND_LABEL: &str = "Send";
const CLEAR_LABEL: &str = "Clear";
const DISMISS_HINT: &str = "Tap outside to dismiss";
const PERMISSION_KIND: &str = "permission";

#[derive(Debug, Clone, Deserialize)]
pub struct Prompt {
    id: String,
    #[serde(default)]
    agent_key: Option<String>,
    address: String,
    name: String,
    agent: String,
    title: String,
    /// "permission", or what else the agent is blocked on (a question).
    #[serde(default)]
    kind: String,
    #[serde(default)]
    context: Vec<String>,
    #[serde(default)]
    options: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct PromptsFile {
    prompts: Vec<Prompt>,
}

/// What the tablet puts in the outbox when a choice is tapped.
#[derive(Debug, Serialize)]
struct Answer<'a> {
    kind: &'a str,
    prompt: &'a str,
    address: &'a str,
    agent_key: Option<&'a str>,
    /// The choice tapped, or none when the answer is handwriting.
    option: Option<usize>,
    /// The handwritten answer as a PNG, base64.
    writing_png: Option<String>,
    sent_at: u64,
}

/// Where everything on the card sits, worked out once when it is shown.
struct Layout {
    card: Rect,
    close: Rect,
    context_box: Option<Rect>,
    context_lines: Vec<String>,
    options: Vec<Rect>,
    writing: Rect,
    send: Rect,
    clear: Rect,
    hint: Rect,
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Outside,
    Card,
    Close,
    Option(usize),
    Writing,
    Send,
    Clear,
}

pub enum PopupInput {
    /// The popup is closed: let the screen have the event.
    NotShown,
    /// Taken by the popup, which is still up.
    Consumed,
    /// The popup closed: redraw the screen under it.
    Closed,
    /// The popup changed (its writing was cleared): draw it again.
    Repaint,
}

pub struct PermissionPopups {
    prompts: Vec<Prompt>,
    dismissed: HashSet<String>,
    modified: Option<SystemTime>,
    checked: Instant,
    shown: Option<(Prompt, Layout)>,
    pressed: Option<Target>,
    /// The handwritten answer, in screen coordinates.
    strokes: Vec<Vec<Point>>,
}

impl PermissionPopups {
    pub fn load() -> Self {
        let dismissed = std::fs::read_to_string(dismissed_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Self { prompts: Vec::new(), dismissed, modified: None, checked: Instant::now() - CHECK_INTERVAL, shown: None, pressed: None, strokes: Vec::new() }
    }

    /// Rereads the prompts when the hub changed them. Returns true when the
    /// prompt on screen went away (answered on the computer): redraw under it.
    pub fn poll(&mut self) -> bool {
        if self.checked.elapsed() < CHECK_INTERVAL {
            return false;
        }
        self.checked = Instant::now();
        let path = prompts_path();
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if modified == self.modified {
            return false;
        }
        let file = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<PromptsFile>(&text).ok());
        if file.is_none() && modified.is_some() {
            return false; // still being copied in: read it at the next look
        }
        self.modified = modified;
        self.prompts = file.map(|file| file.prompts).unwrap_or_default();
        let still_waiting = |id: &str| self.prompts.iter().any(|prompt| prompt.id == id);
        if self.shown.as_ref().is_some_and(|(prompt, _)| !still_waiting(&prompt.id)) {
            self.shown = None;
            return true;
        }
        false
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// A prompt is waiting that hasn't been shown or dismissed yet.
    pub fn wants_to_show(&self) -> bool {
        self.shown.is_none() && self.next_waiting().is_some()
    }

    pub fn show(&mut self, text: &mut TextRenderer) {
        if let Some(prompt) = self.next_waiting().cloned() {
            let layout = layout(&prompt, text);
            self.shown = Some((prompt, layout));
            self.pressed = None;
            self.strokes.clear();
        }
    }

    fn next_waiting(&self) -> Option<&Prompt> {
        self.prompts.iter().find(|prompt| !self.dismissed.contains(&prompt.id))
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let Some((prompt, layout)) = &self.shown else { return };
        popover(canvas, layout.card);
        let header = Rect::new(layout.card.x + PADDING, layout.card.y + PADDING, layout.card.w - 2.0 * PADDING, HEADER_HEIGHT);
        let icon_rect = Rect::new(header.x, header.y + (HEADER_HEIGHT - HEADER_ICON_SIZE) / 2.0, HEADER_ICON_SIZE, HEADER_ICON_SIZE);
        draw_icon(canvas, Icon::for_agent(&prompt.agent), icon_rect, Gray::BLACK);
        let title_x = icon_rect.right() + GAP;
        let title_width = layout.close.x - GAP - title_x;
        let half = HEADER_HEIGHT / 2.0;
        let asks = if prompt.kind == PERMISSION_KIND { "needs permission" } else { "is asking" };
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, Rect::new(title_x, header.y, title_width, half), &format!("{} {asks}", prompt.name), Gray::BLACK, Align::Left);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, Rect::new(title_x, header.y + half, title_width, half), &prompt.title, Gray::DARK, Align::Left);
        icon_button(canvas, layout.close, Icon::Close, false);
        if let Some(context_box) = layout.context_box {
            canvas.fill_rounded_rect(context_box, CORNER_RADIUS, Gray::FAINT);
            let line_height = text.line_height(Face::SansRegular, SMALL_FONT_PX);
            for (index, line) in layout.context_lines.iter().enumerate() {
                let row = Rect::new(context_box.x + CONTEXT_INSET, context_box.y + CONTEXT_INSET + index as f32 * line_height, context_box.w - 2.0 * CONTEXT_INSET, line_height);
                text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, row, line, Gray::BLACK, Align::Left);
            }
        }
        for (rect, label) in layout.options.iter().zip(&prompt.options) {
            text_button(canvas, text, *rect, label, false);
        }
        let label = Rect::new(layout.writing.x, layout.writing.y - WRITING_LABEL_HEIGHT, layout.writing.w, WRITING_LABEL_HEIGHT);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, label, WRITING_LABEL, Gray::DARK, Align::Left);
        draw_writing_space(canvas, layout.writing);
        for stroke in &self.strokes {
            canvas.polyline(stroke, Gray::BLACK, INK_WIDTH, u8::MAX);
        }
        text_button(canvas, text, layout.clear, CLEAR_LABEL, false);
        text_button(canvas, text, layout.send, SEND_LABEL, true);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, layout.hint, DISMISS_HINT, Gray::MID, Align::Center);
    }

    /// While a prompt is up it takes all pen and finger input: a tap (down and up
    /// on the same thing) on a choice answers, on ✕ or outside dismisses.
    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas) -> PopupInput {
        let Some((_, layout)) = &self.shown else { return PopupInput::NotShown };
        let InputEvent::Pen { phase, pos, end, .. } = *event else { return PopupInput::Consumed };
        let writing = layout.writing;
        // The pen tip writes in the writing space; fingers and the eraser end only tap.
        if end == PenEnd::Tip && (self.pressed == Some(Target::Writing) || (phase == Phase::Down && writing.contains(pos))) {
            return self.write(phase, clamp_into(writing, pos), canvas);
        }
        let target = target_at(layout, pos);
        match phase {
            Phase::Down => self.pressed = Some(target),
            Phase::Move => {}
            Phase::Up => {
                let pressed = self.pressed.take();
                if pressed != Some(target) {
                    return PopupInput::Consumed;
                }
                match target {
                    Target::Card | Target::Writing => return PopupInput::Consumed,
                    Target::Clear => {
                        self.strokes.clear();
                        return PopupInput::Repaint;
                    }
                    Target::Send if self.strokes.is_empty() => return PopupInput::Consumed,
                    Target::Send => self.send_writing(),
                    Target::Outside | Target::Close => self.dismiss(),
                    Target::Option(option) => self.send(Some(option), None),
                }
                return PopupInput::Closed;
            }
        }
        PopupInput::Consumed
    }

    /// Ink in the writing space, drawn straight onto the screen as it comes.
    fn write(&mut self, phase: Phase, pos: Point, canvas: &mut Canvas) -> PopupInput {
        match phase {
            Phase::Down => {
                self.pressed = Some(Target::Writing);
                self.strokes.push(vec![pos]);
            }
            Phase::Move | Phase::Up => {
                if let Some(stroke) = self.strokes.last_mut() {
                    if let Some(&last) = stroke.last() {
                        canvas.line(last, pos, Gray::BLACK, INK_WIDTH);
                    }
                    stroke.push(pos);
                }
                if phase == Phase::Up {
                    self.pressed = None;
                }
            }
        }
        PopupInput::Consumed
    }

    /// The handwriting, cut out of the writing space as a PNG.
    fn send_writing(&mut self) {
        let Some((_, layout)) = &self.shown else { return };
        let area = layout.writing;
        let mut page = Canvas::new(area.w as u32, area.h as u32);
        page.fill_rect(Rect::new(0.0, 0.0, area.w, area.h), Gray::WHITE);
        for stroke in &self.strokes {
            let moved: Vec<Point> = stroke.iter().map(|p| Point::new(p.x - area.x, p.y - area.y)).collect();
            page.polyline(&moved, Gray::BLACK, INK_WIDTH, u8::MAX);
        }
        match page.encode_png() {
            Ok(png) => {
                use base64::Engine;
                self.send(None, Some(base64::engine::general_purpose::STANDARD.encode(png)));
            }
            Err(error) => eprintln!("marginalia: could not save the handwritten answer: {error}"),
        }
    }

    fn dismiss(&mut self) {
        if let Some((prompt, _)) = self.shown.take() {
            self.dismissed.insert(prompt.id);
            // Only prompts still waiting are worth remembering.
            let waiting: HashSet<&str> = self.prompts.iter().map(|prompt| prompt.id.as_str()).collect();
            self.dismissed.retain(|id| waiting.contains(id.as_str()));
            if let Err(error) = serde_json::to_vec(&self.dismissed).map_err(anyhow::Error::from).and_then(|json| Ok(std::fs::write(dismissed_path(), json)?)) {
                eprintln!("marginalia: could not remember the dismissed prompt: {error}");
            }
        }
    }

    fn send(&mut self, option: Option<usize>, writing_png: Option<String>) {
        let Some((prompt, _)) = &self.shown else { return };
        let answer = Answer {
            kind: ANSWER_KIND,
            prompt: &prompt.id,
            address: &prompt.address,
            agent_key: prompt.agent_key.as_deref(),
            option,
            writing_png,
            sent_at: crate::library::model::now_seconds(),
        };
        let result = serde_json::to_vec(&answer)
            .map_err(anyhow::Error::from)
            .and_then(|json| crate::feedback::put_json_in_outbox(&json, &format!("{}-answer-{}", answer.sent_at, prompt.id)));
        match result {
            Ok(()) => eprintln!("marginalia: answered {} ({})", prompt.address, option.map_or("in writing".to_owned(), |option| format!("choice {}", option + 1))),
            Err(error) => eprintln!("marginalia: could not send the answer: {error}"),
        }
        // Answered: like a dismissal, it doesn't come back while the hub presses it.
        self.dismiss();
    }
}

fn prompts_path() -> PathBuf {
    crate::config::agents_dir().join(PROMPTS_FILE)
}

fn dismissed_path() -> PathBuf {
    crate::config::data_dir().join(DISMISSED_FILE)
}

fn layout(prompt: &Prompt, text: &mut TextRenderer) -> Layout {
    let x = (crate::config::SCREEN_WIDTH as f32 - CARD_WIDTH) / 2.0;
    let inner_width = CARD_WIDTH - 2.0 * PADDING;
    let close = Rect::new(x + CARD_WIDTH - PADDING - CLOSE_BUTTON_SIZE, CARD_TOP + PADDING, CLOSE_BUTTON_SIZE, CLOSE_BUTTON_SIZE);
    let mut y = CARD_TOP + PADDING + HEADER_HEIGHT + GAP;

    let mut context_lines: Vec<String> = prompt.context.iter().flat_map(|line| text.wrap(Face::SansRegular, SMALL_FONT_PX, line, inner_width - 2.0 * CONTEXT_INSET)).collect();
    if context_lines.len() > CONTEXT_MAX_LINES {
        // The end is nearest the question, so it is what's kept.
        context_lines.drain(..context_lines.len() - CONTEXT_MAX_LINES);
        context_lines[0] = "…".to_owned();
    }
    let context_box = (!context_lines.is_empty()).then(|| {
        let height = context_lines.len() as f32 * text.line_height(Face::SansRegular, SMALL_FONT_PX) + 2.0 * CONTEXT_INSET;
        let rect = Rect::new(x + PADDING, y, inner_width, height);
        y += height + GAP;
        rect
    });
    let options = prompt
        .options
        .iter()
        .map(|_| {
            let rect = Rect::new(x + PADDING, y, inner_width, OPTION_HEIGHT);
            y += OPTION_HEIGHT + GAP;
            rect
        })
        .collect();
    y += WRITING_LABEL_HEIGHT;
    let writing = Rect::new(x + PADDING, y, inner_width, WRITING_HEIGHT);
    y += WRITING_HEIGHT + GAP;
    let send = Rect::new(writing.right() - WRITING_BUTTON_WIDTH, y, WRITING_BUTTON_WIDTH, OPTION_HEIGHT);
    let clear = Rect::new(send.x - GAP - WRITING_BUTTON_WIDTH, y, WRITING_BUTTON_WIDTH, OPTION_HEIGHT);
    y += OPTION_HEIGHT + GAP;
    let hint = Rect::new(x + PADDING, y, inner_width, HINT_HEIGHT);
    y += HINT_HEIGHT + PADDING;
    Layout { card: Rect::new(x, CARD_TOP, CARD_WIDTH, y - CARD_TOP), close, context_box, context_lines, options, writing, send, clear, hint }
}

/// A ruled box to write in.
fn draw_writing_space(canvas: &mut Canvas, area: Rect) {
    canvas.fill_rect(area, Gray::WHITE);
    canvas.stroke_rounded_rect(area, CORNER_RADIUS, Gray::MID, RULE_WIDTH);
    let mut y = area.y + WRITING_RULE_SPACING;
    while y < area.bottom() - WRITING_RULE_SPACING / 3.0 {
        canvas.line(Point::new(area.x + CONTEXT_INSET, y), Point::new(area.right() - CONTEXT_INSET, y), Gray::LIGHT, RULE_WIDTH);
        y += WRITING_RULE_SPACING;
    }
}

/// Keeps a stroke inside the writing space when the pen strays past its edge.
fn clamp_into(area: Rect, pos: Point) -> Point {
    Point::new(pos.x.clamp(area.x, area.right()), pos.y.clamp(area.y, area.bottom()))
}

fn target_at(layout: &Layout, pos: Point) -> Target {
    if !layout.card.contains(pos) {
        return Target::Outside;
    }
    if layout.close.contains(pos) {
        return Target::Close;
    }
    for (rect, target) in [(layout.writing, Target::Writing), (layout.send, Target::Send), (layout.clear, Target::Clear)] {
        if rect.contains(pos) {
            return target;
        }
    }
    layout.options.iter().position(|rect| rect.contains(pos)).map_or(Target::Card, Target::Option)
}
