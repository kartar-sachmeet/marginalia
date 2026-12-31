//! The New agent page: write a task by hand, pick the computer, the coding
//! agent, the space it goes in and the folder it starts in, and tap Start. The agent hub on the laptop
//! starts that agent there and hands it a picture of the handwriting once it's
//! ready; it then shows up in Agents like any other.
//!
//! What can be picked comes from the hub's `<data>/agents/launch.json`, which
//! it refreshes every few minutes: each machine, whether it can be reached,
//! the agents installed on it, its spaces in the Herdr app and the folders new
//! work is kept in. The last choices are remembered.

use super::theme::*;
use super::widgets::{hline, icon_button, text_button};
use super::Action;
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::input::{InputEvent, PenEnd, Phase};
use serde::{Deserialize, Serialize};

const LAUNCH_FILE: &str = "launch.json";
const CHOICES_FILE: &str = "new-agent.json";
const LAUNCH_KIND: &str = "launch";

const MARGIN: f32 = 48.0;
const TOP_BUTTON_SIZE: f32 = 80.0;
const TOP_BUTTON_Y: f32 = 20.0;
const START_WIDTH: f32 = 200.0;
const SECTION_TOP: f32 = TOPBAR_HEIGHT + 20.0;
const LABEL_HEIGHT: f32 = 44.0;
const CHIP_HEIGHT: f32 = 76.0;
const CHIP_GAP: f32 = 16.0;
const SECTION_GAP: f32 = 24.0;
const MACHINE_CHIP_WIDTH: f32 = 400.0;
const CHIP_ICON_SIZE: f32 = 40.0;
const CHIP_INSET: f32 = 16.0;
const SPACE_COLUMNS: usize = 3;
const SPACE_ROWS: usize = 3;
const PAGE_BUTTON_SIZE: f32 = 60.0;
const CLEAR_WIDTH: f32 = 180.0;
const RULE_SPACING: f32 = 80.0;
const INK_WIDTH: f32 = 3.0;
/// The eraser end rubs out whole strokes it comes this close to.
const ERASE_REACH: f32 = ERASER_RADIUS * 2.0;

const TITLE: &str = "New agent";
const START_LABEL: &str = "Start";
const NO_OPTIONS: &str = "Waiting for the agent hub on your computer to say where agents can start…";
const WRITE_FIRST: &str = "Write the task first";
const PICK_FIRST: &str = "Pick a computer, an agent, a space and a folder";
const OFFLINE_SUFFIX: &str = " · offline";

#[derive(Debug, Clone, Default, Deserialize)]
struct LaunchOptions {
    machines: Vec<Machine>,
}

#[derive(Debug, Clone, Deserialize)]
struct Machine {
    name: String,
    reachable: bool,
    #[serde(default)]
    agents: Vec<String>,
    #[serde(default)]
    spaces: Vec<Space>,
    #[serde(default)]
    folders: Vec<Folder>,
}

/// One of the Herdr app's spaces; a new agent becomes a tab in it.
#[derive(Debug, Clone, Deserialize)]
struct Space {
    id: String,
    name: String,
}

/// Where a new agent starts and keeps its work.
#[derive(Debug, Clone, Deserialize)]
struct Folder {
    path: String,
    name: String,
}

/// The last choices, so the next task starts where the last one did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Choices {
    machine: Option<String>,
    agent: Option<String>,
    space: Option<String>,
    folder: Option<String>,
}

/// What the tablet puts in the outbox for the hub.
#[derive(Serialize)]
struct Launch<'a> {
    kind: &'a str,
    machine: &'a str,
    agent: &'a str,
    space: &'a str,
    folder: &'a str,
    /// The handwritten task as a PNG, base64.
    writing_png: String,
    sent_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Back,
    Start,
    Machine(usize),
    Agent(usize),
    Space(usize),
    PreviousSpaces,
    NextSpaces,
    Folder(usize),
    Clear,
    Writing,
    Nothing,
}

pub struct NewAgentView {
    options: LaunchOptions,
    choices: Choices,
    space_page: usize,
    strokes: Vec<Vec<Point>>,
    pressed: Option<Target>,
    /// Why Start did nothing, shown beside the Task label.
    problem: Option<&'static str>,
}

impl NewAgentView {
    pub fn load() -> Self {
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).ok();
        let options = read(crate::config::agents_dir().join(LAUNCH_FILE)).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let choices = read(crate::config::data_dir().join(CHOICES_FILE)).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let mut view = Self { options, choices, space_page: 0, strokes: Vec::new(), pressed: None, problem: None };
        view.settle_choices();
        view
    }

    /// Keeps the choices to what the chosen machine offers, falling back to its first.
    fn settle_choices(&mut self) {
        let reachable = |machine: &&Machine| machine.reachable;
        let machine = self
            .options
            .machines
            .iter()
            .filter(reachable)
            .find(|machine| Some(&machine.name) == self.choices.machine.as_ref())
            .or_else(|| self.options.machines.iter().find(reachable))
            .cloned();
        let Some(machine) = machine else { return };
        if !self.choices.agent.as_ref().is_some_and(|agent| machine.agents.contains(agent)) {
            self.choices.agent = machine.agents.first().cloned();
        }
        if !self.choices.space.as_ref().is_some_and(|chosen| machine.spaces.iter().any(|space| &space.id == chosen)) {
            self.choices.space = machine.spaces.first().map(|space| space.id.clone());
        }
        if !self.choices.folder.as_ref().is_some_and(|chosen| machine.folders.iter().any(|folder| &folder.path == chosen)) {
            self.choices.folder = machine.folders.first().map(|folder| folder.path.clone());
        }
        self.choices.machine = Some(machine.name);
    }

    fn machine(&self) -> Option<&Machine> {
        self.options.machines.iter().find(|machine| Some(&machine.name) == self.choices.machine.as_ref())
    }

    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) {
        canvas.clear(Gray::WHITE);
        icon_button(canvas, back_button(), Icon::Back, false);
        let title = Rect::new(back_button().right() + CHIP_GAP, 0.0, start_button().x - back_button().right(), TOPBAR_HEIGHT);
        text.draw_label(canvas, Face::SansBold, TITLE_FONT_PX, title, TITLE, Gray::BLACK, Align::Left);
        text_button(canvas, text, start_button(), START_LABEL, true);
        hline(canvas, 0.0, TOPBAR_HEIGHT, SCREEN_WIDTH as f32, Gray::LIGHT);
        self.draw_choices(canvas, text);
        self.draw_writing(canvas, text);
        canvas.mark_dirty(canvas.bounds());
    }

    fn draw_choices(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let layout = layout();
        canvas.fill_rect(layout.choices, Gray::WHITE);
        if self.options.machines.is_empty() {
            let note = Rect::new(MARGIN, layout.choices.y, layout.choices.w - 2.0 * MARGIN, LABEL_HEIGHT * 2.0);
            text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, note, NO_OPTIONS, Gray::DARK, Align::Left);
            canvas.mark_dirty(layout.choices);
            return;
        }
        label(canvas, text, layout.machine_label, "Computer");
        for (rect, machine) in layout.machines.iter().zip(&self.options.machines) {
            let name = if machine.reachable { machine.name.clone() } else { format!("{}{OFFLINE_SUFFIX}", machine.name) };
            let chosen = Some(&machine.name) == self.choices.machine.as_ref();
            chip(canvas, text, *rect, None, &name, chosen, machine.reachable);
        }
        let machine = self.machine();
        label(canvas, text, layout.agent_label, "Agent");
        for (rect, agent) in layout.agents.iter().zip(machine.map(|m| m.agents.as_slice()).unwrap_or_default()) {
            let chosen = Some(agent) == self.choices.agent.as_ref();
            chip(canvas, text, *rect, Some(Icon::for_agent(agent)), agent_label(agent), chosen, true);
        }
        let spaces = machine.map(|m| m.spaces.as_slice()).unwrap_or_default();
        let per_page = layout.spaces.len();
        let pages = spaces.len().div_ceil(per_page).max(1);
        let page_note = if pages > 1 { format!("Space  ·  {} of {pages}", self.space_page + 1) } else { "Space".to_owned() };
        label(canvas, text, layout.space_label, &page_note);
        if pages > 1 {
            icon_button(canvas, layout.previous_spaces, Icon::ChevronLeft, false);
            icon_button(canvas, layout.next_spaces, Icon::ChevronRight, false);
        }
        for (rect, space) in layout.spaces.iter().zip(spaces.iter().skip(self.space_page * per_page)) {
            let chosen = Some(&space.id) == self.choices.space.as_ref();
            chip(canvas, text, *rect, None, &space.name, chosen, true);
        }
        label(canvas, text, layout.folder_label, "Keep it in");
        for (rect, folder) in layout.folders.iter().zip(machine.map(|m| m.folders.as_slice()).unwrap_or_default()) {
            let chosen = Some(&folder.path) == self.choices.folder.as_ref();
            chip(canvas, text, *rect, Some(Icon::Folder), &folder.name, chosen, true);
        }
        canvas.mark_dirty(layout.choices);
    }

    fn draw_writing(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let layout = layout();
        let area = Rect::new(0.0, layout.task_label.y, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32 - layout.task_label.y);
        canvas.fill_rect(area, Gray::WHITE);
        label(canvas, text, layout.task_label, "Task");
        if let Some(problem) = self.problem {
            let note = Rect::new(layout.task_label.x, layout.task_label.y, layout.clear.x - CHIP_GAP - layout.task_label.x, LABEL_HEIGHT);
            text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, note, problem, Gray::BLACK, Align::Right);
        }
        text_button(canvas, text, layout.clear, "Clear", false);
        let writing = layout.writing;
        canvas.stroke_rounded_rect(writing, CORNER_RADIUS, Gray::MID, RULE_WIDTH);
        let mut y = writing.y + RULE_SPACING;
        while y < writing.bottom() - RULE_SPACING / 3.0 {
            hline(canvas, writing.x + CHIP_INSET, y, writing.w - 2.0 * CHIP_INSET, Gray::LIGHT);
            y += RULE_SPACING;
        }
        for stroke in &self.strokes {
            canvas.polyline(stroke, Gray::BLACK, INK_WIDTH, u8::MAX);
        }
        canvas.mark_dirty(area);
    }

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        let InputEvent::Pen { phase, pos, end, .. } = *event else { return Action::None };
        let writing = layout().writing;
        if end != PenEnd::Finger && (self.pressed == Some(Target::Writing) || (phase == Phase::Down && writing.contains(pos))) {
            return self.write(phase, clamp_into(writing, pos), end, canvas, text);
        }
        let target = self.target_at(pos);
        match phase {
            Phase::Down => {
                self.pressed = Some(target);
                Action::None
            }
            Phase::Move => Action::None,
            Phase::Up if self.pressed.take() != Some(target) => Action::None,
            Phase::Up => self.tap(target, canvas, text),
        }
    }

    /// Ink in the writing space, drawn straight onto the screen; the eraser
    /// end rubs out strokes.
    fn write(&mut self, phase: Phase, pos: Point, end: PenEnd, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        self.pressed = (phase != Phase::Up).then_some(Target::Writing);
        if end == PenEnd::Eraser {
            let before = self.strokes.len();
            self.strokes.retain(|stroke| !stroke.iter().any(|point| point.distance_to(pos) < ERASE_REACH));
            if self.strokes.len() == before {
                return Action::None;
            }
            self.draw_writing(canvas, text);
            return Action::Painted;
        }
        match phase {
            Phase::Down => self.strokes.push(vec![pos]),
            Phase::Move | Phase::Up => {
                if let Some(stroke) = self.strokes.last_mut() {
                    if let Some(&last) = stroke.last() {
                        canvas.line(last, pos, Gray::BLACK, INK_WIDTH);
                    }
                    stroke.push(pos);
                }
            }
        }
        if self.problem == Some(WRITE_FIRST) {
            self.problem = None;
        }
        Action::None
    }

    fn tap(&mut self, target: Target, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        match target {
            Target::Back => return Action::Back,
            Target::Start => return self.start(canvas, text),
            Target::Machine(index) => {
                let Some(machine) = self.options.machines.get(index).filter(|machine| machine.reachable) else { return Action::None };
                self.choices.machine = Some(machine.name.clone());
                self.space_page = 0;
                self.settle_choices();
            }
            Target::Agent(index) => {
                let Some(agent) = self.machine().and_then(|machine| machine.agents.get(index)).cloned() else { return Action::None };
                self.choices.agent = Some(agent);
            }
            Target::Space(index) => {
                let index = self.space_page * layout().spaces.len() + index;
                let Some(space) = self.machine().and_then(|machine| machine.spaces.get(index)).map(|space| space.id.clone()) else { return Action::None };
                self.choices.space = Some(space);
            }
            Target::PreviousSpaces | Target::NextSpaces => {
                let count = self.machine().map_or(0, |machine| machine.spaces.len());
                let pages = count.div_ceil(layout().spaces.len()).max(1);
                self.space_page = if target == Target::NextSpaces { (self.space_page + 1) % pages } else { (self.space_page + pages - 1) % pages };
            }
            Target::Folder(index) => {
                let Some(folder) = self.machine().and_then(|machine| machine.folders.get(index)).map(|folder| folder.path.clone()) else { return Action::None };
                self.choices.folder = Some(folder);
            }
            Target::Clear => {
                self.strokes.clear();
                self.draw_writing(canvas, text);
                return Action::Painted;
            }
            Target::Writing | Target::Nothing => return Action::None,
        }
        self.draw_choices(canvas, text);
        Action::Painted
    }

    /// Puts the task in the outbox for the hub, then goes back.
    fn start(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) -> Action {
        let problem = match (&self.choices.machine, &self.choices.agent, &self.choices.space, &self.choices.folder) {
            _ if self.strokes.is_empty() => Some(WRITE_FIRST),
            (Some(machine), Some(agent), Some(space), Some(folder)) => match self.send(machine, agent, space, folder) {
                Ok(()) => None,
                Err(error) => {
                    eprintln!("marginalia: could not send the new task: {error:#}");
                    Some("Couldn't save the task; see the log")
                }
            },
            _ => Some(PICK_FIRST),
        };
        if problem.is_none() {
            self.remember_choices();
            return Action::Back;
        }
        self.problem = problem;
        self.draw_writing(canvas, text);
        Action::Painted
    }

    fn send(&self, machine: &str, agent: &str, space: &str, folder: &str) -> anyhow::Result<()> {
        use base64::Engine;
        let area = layout().writing;
        let mut page = Canvas::new(area.w as u32, area.h as u32);
        page.fill_rect(Rect::new(0.0, 0.0, area.w, area.h), Gray::WHITE);
        for stroke in &self.strokes {
            let moved: Vec<Point> = stroke.iter().map(|p| Point::new(p.x - area.x, p.y - area.y)).collect();
            page.polyline(&moved, Gray::BLACK, INK_WIDTH, u8::MAX);
        }
        let sent_at = crate::library::model::now_seconds();
        let launch = Launch { kind: LAUNCH_KIND, machine, agent, space, folder, writing_png: base64::engine::general_purpose::STANDARD.encode(page.encode_png()?), sent_at };
        crate::feedback::put_json_in_outbox(&serde_json::to_vec(&launch)?, &format!("{sent_at}-launch"))?;
        eprintln!("marginalia: asked for a new {agent} in {folder} on {machine}");
        Ok(())
    }

    fn remember_choices(&self) {
        let result = serde_json::to_vec(&self.choices).map_err(anyhow::Error::from).and_then(|json| Ok(std::fs::write(crate::config::data_dir().join(CHOICES_FILE), json)?));
        if let Err(error) = result {
            eprintln!("marginalia: could not remember the new agent's choices: {error}");
        }
    }

    fn target_at(&self, pos: Point) -> Target {
        let layout = layout();
        let in_list = |rects: &[Rect], count: usize| rects.iter().take(count).position(|rect| rect.contains(pos));
        let machine = self.machine();
        let spaces_here = machine.map_or(0, |m| m.spaces.len().saturating_sub(self.space_page * layout.spaces.len()));
        if back_button().contains(pos) {
            Target::Back
        } else if start_button().contains(pos) {
            Target::Start
        } else if layout.clear.contains(pos) {
            Target::Clear
        } else if layout.writing.contains(pos) {
            Target::Writing
        } else if layout.previous_spaces.contains(pos) {
            Target::PreviousSpaces
        } else if layout.next_spaces.contains(pos) {
            Target::NextSpaces
        } else if let Some(index) = in_list(&layout.machines, self.options.machines.len()) {
            Target::Machine(index)
        } else if let Some(index) = in_list(&layout.agents, machine.map_or(0, |m| m.agents.len())) {
            Target::Agent(index)
        } else if let Some(index) = in_list(&layout.spaces, spaces_here) {
            Target::Space(index)
        } else if let Some(index) = in_list(&layout.folders, machine.map_or(0, |m| m.folders.len())) {
            Target::Folder(index)
        } else {
            Target::Nothing
        }
    }
}

fn agent_label(agent: &str) -> &str {
    match agent {
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "grok" => "Grok",
        other => other,
    }
}

fn label(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, label: &str) {
    text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, rect, label, Gray::DARK, Align::Left);
}

/// A choice: outlined, or filled black when chosen; grayed out when it can't be picked.
fn chip(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, icon: Option<Icon>, label: &str, chosen: bool, enabled: bool) {
    let (fill, ink) = match (chosen, enabled) {
        (true, _) => (Gray::BLACK, Gray::WHITE),
        (false, true) => (Gray::WHITE, Gray::BLACK),
        (false, false) => (Gray::FAINT, Gray::MID),
    };
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, fill);
    canvas.stroke_rounded_rect(rect, CORNER_RADIUS, if enabled { Gray::BLACK } else { Gray::LIGHT }, RULE_WIDTH);
    let mut text_rect = rect.inflate(-CHIP_INSET);
    if let Some(icon) = icon {
        draw_icon(canvas, icon, Rect::new(text_rect.x, rect.center().y - CHIP_ICON_SIZE / 2.0, CHIP_ICON_SIZE, CHIP_ICON_SIZE), ink);
        text_rect = Rect::new(text_rect.x + CHIP_ICON_SIZE + CHIP_INSET, text_rect.y, text_rect.w - CHIP_ICON_SIZE - CHIP_INSET, text_rect.h);
    }
    text.draw_label(canvas, Face::SansBold, UI_FONT_PX, text_rect, label, ink, Align::Left);
}

fn back_button() -> Rect {
    Rect::new(MARGIN / 2.0, TOP_BUTTON_Y, TOP_BUTTON_SIZE, TOP_BUTTON_SIZE)
}

fn start_button() -> Rect {
    Rect::new(SCREEN_WIDTH as f32 - MARGIN - START_WIDTH, TOP_BUTTON_Y, START_WIDTH, TOP_BUTTON_SIZE)
}

fn clamp_into(area: Rect, pos: Point) -> Point {
    Point::new(pos.x.clamp(area.x, area.right()), pos.y.clamp(area.y, area.bottom()))
}

struct Layout {
    /// Everything between the top bar and the Task label, redrawn when a choice changes.
    choices: Rect,
    machine_label: Rect,
    machines: Vec<Rect>,
    agent_label: Rect,
    agents: Vec<Rect>,
    space_label: Rect,
    previous_spaces: Rect,
    next_spaces: Rect,
    spaces: Vec<Rect>,
    folder_label: Rect,
    folders: Vec<Rect>,
    task_label: Rect,
    clear: Rect,
    writing: Rect,
}

fn layout() -> Layout {
    const MACHINE_SLOTS: usize = 3;
    const AGENT_SLOTS: usize = 4;
    const FOLDER_SLOTS: usize = 2;
    let width = SCREEN_WIDTH as f32 - 2.0 * MARGIN;
    let row = |y: f32, count: usize, chip_width: f32| -> Vec<Rect> { (0..count).map(|i| Rect::new(MARGIN + i as f32 * (chip_width + CHIP_GAP), y, chip_width, CHIP_HEIGHT)).collect() };
    let across = |count: usize| (width - CHIP_GAP * (count as f32 - 1.0)) / count as f32;
    let mut y = SECTION_TOP;
    let machine_label = Rect::new(MARGIN, y, width, LABEL_HEIGHT);
    y += LABEL_HEIGHT;
    let machines = row(y, MACHINE_SLOTS, MACHINE_CHIP_WIDTH.min(across(MACHINE_SLOTS)));
    y += CHIP_HEIGHT + SECTION_GAP;
    let agent_label = Rect::new(MARGIN, y, width, LABEL_HEIGHT);
    y += LABEL_HEIGHT;
    let agents = row(y, AGENT_SLOTS, across(AGENT_SLOTS));
    y += CHIP_HEIGHT + SECTION_GAP;
    let space_label = Rect::new(MARGIN, y, width, LABEL_HEIGHT);
    let next_spaces = Rect::new(MARGIN + width - PAGE_BUTTON_SIZE, y - (PAGE_BUTTON_SIZE - LABEL_HEIGHT), PAGE_BUTTON_SIZE, PAGE_BUTTON_SIZE);
    let previous_spaces = Rect::new(next_spaces.x - CHIP_GAP - PAGE_BUTTON_SIZE, next_spaces.y, PAGE_BUTTON_SIZE, PAGE_BUTTON_SIZE);
    y += LABEL_HEIGHT;
    let mut spaces = Vec::new();
    for _ in 0..SPACE_ROWS {
        spaces.extend(row(y, SPACE_COLUMNS, across(SPACE_COLUMNS)));
        y += CHIP_HEIGHT + CHIP_GAP;
    }
    y += SECTION_GAP - CHIP_GAP;
    let folder_label = Rect::new(MARGIN, y, width, LABEL_HEIGHT);
    y += LABEL_HEIGHT;
    let folders = row(y, FOLDER_SLOTS, across(FOLDER_SLOTS));
    y += CHIP_HEIGHT + SECTION_GAP;
    let choices = Rect::new(0.0, TOPBAR_HEIGHT + RULE_WIDTH, SCREEN_WIDTH as f32, y - TOPBAR_HEIGHT - RULE_WIDTH);
    let task_label = Rect::new(MARGIN, y, width, LABEL_HEIGHT);
    let clear = Rect::new(MARGIN + width - CLEAR_WIDTH, y - (CHIP_HEIGHT - LABEL_HEIGHT) / 2.0, CLEAR_WIDTH, CHIP_HEIGHT * 0.8);
    y += LABEL_HEIGHT + CHIP_GAP;
    let writing = Rect::new(MARGIN, y, width, SCREEN_HEIGHT as f32 - MARGIN - y);
    Layout { choices, machine_label, machines, agent_label, agents, space_label, previous_spaces, next_spaces, spaces, folder_label, folders, task_label, clear, writing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        let layout = layout();
        let screen = Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        assert!(layout.writing.h > 600.0, "room to write: {}", layout.writing.h);
        assert!(layout.writing.bottom() <= screen.bottom());
        assert!(layout.spaces.iter().chain(&layout.folders).chain(&layout.agents).chain(&layout.machines).all(|rect| rect.right() <= screen.right() - MARGIN + 0.5));
        assert!(layout.spaces.last().unwrap().bottom() < layout.folder_label.y);
        assert!(layout.folders.last().unwrap().bottom() < layout.task_label.y);
    }
}
