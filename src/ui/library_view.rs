//! The home screen, laid out like the stock launcher (firmware 3.x): a top bar
//! with the menu button, the title and the create buttons; folders as a strip
//! of chips, led by an Ebooks chip that holds every book; a row of what was
//! last read or edited, from any folder; and notebooks below as a grid of covers. The collections (favorites, ebooks, …),
//! tablet mode and exit live in a drawer behind the menu button.

use super::page_render::thumbnail;
use super::search_box::{SearchBox, SearchInput};
use crate::board::paint::{Painter, View, PAPER};
use super::theme::*;
use super::widgets::{draw_menu, hline, icon_button, menu_rows, text_button, vline};
use super::{Action, UiContext};
use crate::config::{self, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::input::{classify_swipe, InputEvent, Key, Phase, SwipeDirection};
use crate::library::agents;
use crate::library::covers::Covers;
use crate::library::{DocumentKind, DocumentMeta, ItemId, Library, NotebookContent, Template};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    MyFiles,
    Favorites,
    Notebooks,
    Ebooks,
    AiNotes,
    QuickNotes,
}

const SECTIONS: [(Section, &str, Icon); 6] = [
    (Section::MyFiles, "My files", Icon::Folder),
    (Section::Favorites, "Favorites", Icon::Star),
    (Section::Notebooks, "Notebooks", Icon::Notebook),
    (Section::Ebooks, "Ebooks", Icon::Book),
    (Section::AiNotes, "AI notes", Icon::Sparkle),
    (Section::QuickNotes, "Quick notes", Icon::QuickNote),
];

#[derive(Debug, Clone, PartialEq)]
enum Card {
    Folder(ItemId),
    Document(ItemId),
    /// A collection shown as a folder, like the Ebooks chip at home.
    Collection(Section),
}

#[derive(Debug, Clone, PartialEq)]
enum Menu {
    Create,
    Item(Card),
    MoveTo(ItemId),
    ConfirmDelete(Card),
    /// Ending the agent whose latest reply this is.
    ConfirmEnd(ItemId),
}

const CREATE_OPTIONS: [&str; 6] = ["Notebook", "Quick note", "AI note", "Board", "Agent", "Folder"];
/// The create menu's "Board" row: a board shared live with the computer.
const CREATE_BOARD: usize = 3;
/// The create menu's "Agent" row: a coding agent started on a computer with a handwritten task.
const CREATE_AGENT: usize = 4;

const END_AGENT_LABEL: &str = "End agent";
const ENDING_LABEL: &str = "Ending…";
const RUNNING_LABEL: &str = "Running";
const DOT_COUNT: usize = 3;
const DOT_SIZE: f32 = 14.0;
const DOT_SPACING: f32 = 24.0;
/// How often each card's dots move on, and the least time between any two repaints.
const DOTS_STEP: Duration = Duration::from_millis(1000);
const DOTS_MIN_STEP: Duration = Duration::from_millis(400);

const GRID_COLUMNS: usize = 4;
const GRID_ROWS: usize = 3;
/// Rows of cards above the search keyboard.
const GRID_ROWS_OVER_KEYBOARD: usize = 2;
const GRID_GAP: f32 = 40.0;
/// Added to the gap above a row of cards that has a heading.
const HEADING_ROOM: f32 = 24.0;
const HEADING_HEIGHT: f32 = 36.0;
const RECENTS_HEADING: &str = "Recent";
const CARD_TITLE_HEIGHT: f32 = 76.0;
const PAGER_HEIGHT: f32 = 100.0;
const MENU_WIDTH: f32 = 420.0;
const MENU_ROW_HEIGHT: f32 = 80.0;
const SIDEBAR_TOP: f32 = 180.0;
const SIDEBAR_INSET: f32 = 20.0;
const MAX_MOVE_TARGETS: usize = 14;
const FOLDER_CHIP_HEIGHT: f32 = 84.0;
const FOLDER_CHIP_GAP: f32 = 20.0;
/// Folders beyond these chip rows appear as cards at the start of the grid.
const MAX_FOLDER_CHIP_ROWS: usize = 2;
const FOLDER_CHIP_ICON: f32 = 40.0;
const TOP_BAR_GAP: f32 = 16.0;
const SORT_BUTTON_WIDTH: f32 = 170.0;
/// The reading-progress bar along the bottom of a book's cover.
const PROGRESS_BAR_HEIGHT: f32 = 8.0;
const HOME_TITLE: &str = "Marginalia";
const SEARCH_TITLE: &str = "Search";
/// The black pill counting unread agent replies on a folder, or marking a new one.
const BADGE_HEIGHT: f32 = 40.0;
const BADGE_PADDING: f32 = 14.0;
const BADGE_INSET: f32 = 12.0;
const NEW_BADGE_LABEL: &str = "New";

/// Where things sit for the current folder: chips for its folders, at home a
/// row of recent documents, then the grid.
struct Layout {
    chips: Vec<(Rect, Card)>,
    recents: Vec<(Rect, Card)>,
    /// Where one page's cards go.
    slots: Vec<Rect>,
    /// Every page's cards.
    cards: Vec<Card>,
}

pub struct LibraryView {
    drawer_open: bool,
    section: Section,
    folder: Option<ItemId>,
    page: usize,
    menu: Option<Menu>,
    press: Option<(Point, Instant, Option<Card>)>,
    thumbnails: HashMap<ItemId, (u64, Canvas)>,
    covers: Covers,
    /// Latest replies of agents asked to end, until they move to the archive.
    ending: HashSet<ItemId>,
    running: RunningDots,
    /// Searching the whole library; the folder underneath comes back after it.
    search: Option<SearchBox>,
}

/// The dots on the cards of agents at work. Each step repaints one card's dots
/// only: a bigger area would make the e-ink screen flicker.
struct RunningDots {
    /// Where the shown cards have their dots, and which dot is filled.
    cards: Vec<(Rect, usize)>,
    next: usize,
    stepped: Instant,
}

impl RunningDots {
    fn new() -> Self {
        Self { cards: Vec::new(), next: 0, stepped: Instant::now() }
    }

    fn add(&mut self, canvas: &mut Canvas, area: Rect) {
        draw_dots(canvas, area, 0);
        self.cards.push((area, 0));
    }

    /// Moves the next card's dots on when it's time; true if it did.
    fn step(&mut self, canvas: &mut Canvas) -> bool {
        let Some(count) = std::num::NonZeroUsize::new(self.cards.len()) else { return false };
        let wait = (DOTS_STEP / count.get() as u32).max(DOTS_MIN_STEP);
        if self.stepped.elapsed() < wait {
            return false;
        }
        self.stepped = Instant::now();
        self.next = (self.next + 1) % count;
        let (area, filled) = &mut self.cards[self.next];
        *filled = (*filled + 1) % DOT_COUNT;
        draw_dots(canvas, *area, *filled);
        canvas.mark_dirty(*area);
        true
    }
}

fn draw_dots(canvas: &mut Canvas, area: Rect, filled: usize) {
    canvas.fill_rect(area, Gray::WHITE);
    for dot in 0..DOT_COUNT {
        let rect = Rect::new(area.x + dot as f32 * DOT_SPACING, area.center().y - DOT_SIZE / 2.0, DOT_SIZE, DOT_SIZE);
        canvas.fill_rounded_rect(rect, DOT_SIZE / 2.0, if dot == filled { Gray::BLACK } else { Gray::LIGHT });
    }
}

impl LibraryView {
    pub fn new() -> Self {
        Self { drawer_open: false, section: Section::MyFiles, folder: None, page: 0, menu: None, press: None, thumbnails: HashMap::new(), covers: Covers::new(config::covers_dir()), ending: HashSet::new(), running: RunningDots::new(), search: None }
    }

    /// Back at the library after a document: the folder it showed may have gone
    /// (an agent's folder moves to the archive), in which case it shows home.
    pub fn without_missing_folder(mut self, library: &Library) -> Self {
        self.forget_missing_folder(library);
        self
    }

    pub fn forget_missing_folder(&mut self, library: &Library) {
        if self.folder.as_ref().is_some_and(|id| library.folder(id).is_none()) {
            self.folder = None;
            self.page = 0;
        }
    }

    pub fn show_folder(&mut self, id: ItemId) {
        self.search = None;
        self.section = Section::MyFiles;
        self.folder = Some(id);
        self.page = 0;
    }

    // ----- content ------------------------------------------------------------

    fn cards(&self, library: &Library) -> Vec<Card> {
        if let Some(search) = &self.search {
            let folders = library.folders_named(search.query()).into_iter().map(|f| Card::Folder(f.id.clone()));
            return folders.chain(library.documents_named(search.query()).into_iter().map(|d| Card::Document(d.id.clone()))).collect();
        }
        let documents = |filter: &dyn Fn(&DocumentMeta) -> bool| -> Vec<Card> {
            library.documents_where(filter).into_iter().map(|d| Card::Document(d.id.clone())).collect()
        };
        match self.section {
            Section::MyFiles | Section::QuickNotes => {
                let folder = self.folder.as_deref();
                // At home, books live behind the Ebooks chip rather than among the notebooks.
                let at_home = self.is_home();
                let shown_here = |d: &DocumentMeta| d.parent.as_deref() == folder && !(at_home && is_book(d));
                let ebooks = at_home.then_some(Card::Collection(Section::Ebooks));
                let mut here = documents(&shown_here);
                let stock_id = folder.and_then(|id| library.folder(id)).and_then(|f| f.stock_id.as_deref());
                if agents::is_files_folder(stock_id) {
                    // Files keep the order the reply named them in (their names start 01-, 02-, …).
                    here.sort_by_key(|card| match card {
                        Card::Document(id) => library.document(id).and_then(|d| d.kind.book_file()).map(|file| file.to_owned()),
                        _ => None,
                    });
                } else if agents::is_agent_folder(stock_id) {
                    // An agent's replies read newest first, however they were last opened.
                    here.sort_by_key(|card| match card {
                        Card::Document(id) => std::cmp::Reverse(library.document(id).map_or(0, |d| d.created)),
                        _ => std::cmp::Reverse(0),
                    });
                }
                ebooks
                    .into_iter()
                    .chain(library.subfolders(folder).into_iter().map(|f| Card::Folder(f.id.clone())))
                    .chain(here)
                    .collect()
            }
            Section::Favorites => documents(&|d| d.favorite),
            Section::Notebooks => documents(&|d| matches!(d.kind, DocumentKind::Notebook | DocumentKind::QuickNote)),
            Section::Ebooks => documents(&is_book),
            Section::AiNotes => documents(&|d| d.kind == DocumentKind::AiNote),
        }
    }

    /// Folders get chips in folder views; everything else is a card.
    fn layout(&self, library: &Library) -> Layout {
        let mut cards = self.cards(library);
        if let Some(search) = &self.search {
            let rows = if search.keyboard_open() { GRID_ROWS_OVER_KEYBOARD } else { GRID_ROWS };
            let slots = (0..rows * GRID_COLUMNS).map(|slot| Self::card_rect(search.results_area().y, slot)).collect();
            return Layout { chips: Vec::new(), recents: Vec::new(), slots, cards };
        }
        let chip_slots = if matches!(self.section, Section::MyFiles | Section::QuickNotes) { GRID_COLUMNS * MAX_FOLDER_CHIP_ROWS } else { 0 };
        let folder_count = cards.iter().take_while(|card| !matches!(card, Card::Document(_))).count().min(chip_slots);
        let chips: Vec<(Rect, Card)> = cards.drain(..folder_count).enumerate().map(|(index, card)| (Self::chip_rect(index), card)).collect();
        let chip_rows = chips.len().div_ceil(GRID_COLUMNS);
        let grid_top = TOPBAR_HEIGHT + chip_rows as f32 * (FOLDER_CHIP_HEIGHT + FOLDER_CHIP_GAP);
        let recent = if self.is_home() { library.recent(GRID_COLUMNS) } else { Vec::new() };
        if recent.is_empty() {
            let slots = (0..GRID_ROWS * GRID_COLUMNS).map(|slot| Self::card_rect(grid_top, slot)).collect();
            return Layout { chips, recents: Vec::new(), slots, cards };
        }
        // Both the recent row and the grid under it have a heading.
        let rows_top = grid_top + 2.0 * HEADING_ROOM;
        let recents = recent.into_iter().enumerate().map(|(slot, d)| (Self::card_rect(rows_top, slot).translate(0.0, -HEADING_ROOM), Card::Document(d.id.clone()))).collect();
        let slots = (GRID_COLUMNS..GRID_ROWS * GRID_COLUMNS).map(|slot| Self::card_rect(rows_top, slot)).collect();
        Layout { chips, recents, slots, cards }
    }

    fn page_count(&self, library: &Library) -> usize {
        let layout = self.layout(library);
        layout.cards.len().div_ceil(layout.slots.len()).max(1)
    }

    fn column_width() -> f32 {
        (SCREEN_WIDTH as f32 - (GRID_COLUMNS as f32 + 1.0) * GRID_GAP) / GRID_COLUMNS as f32
    }

    fn chip_rect(index: usize) -> Rect {
        let (col, row) = (index % GRID_COLUMNS, index / GRID_COLUMNS);
        let x = GRID_GAP + col as f32 * (Self::column_width() + GRID_GAP);
        let y = TOPBAR_HEIGHT + FOLDER_CHIP_GAP + row as f32 * (FOLDER_CHIP_HEIGHT + FOLDER_CHIP_GAP);
        Rect::new(x, y, Self::column_width(), FOLDER_CHIP_HEIGHT)
    }

    /// At the top level of My files the screen is titled after the app, as the
    /// stock launcher's home is; elsewhere after the collection or folder.
    fn is_home(&self) -> bool {
        self.search.is_none() && self.section == Section::MyFiles && self.folder.is_none()
    }

    fn title(&self, library: &Library) -> String {
        if self.search.is_some() {
            return SEARCH_TITLE.to_owned();
        }
        if self.is_home() {
            return HOME_TITLE.to_owned();
        }
        let section = section_name(self.section);
        match (self.section, &self.folder) {
            (Section::MyFiles, Some(folder)) => format!("My files › {}", library.path_names(Some(folder)).join(" › ")),
            _ => section.to_owned(),
        }
    }

    // ----- geometry -----------------------------------------------------------

    fn sidebar_item(index: usize) -> Rect {
        Rect::new(SIDEBAR_INSET, SIDEBAR_TOP + index as f32 * SIDEBAR_ITEM_HEIGHT, SIDEBAR_WIDTH - 2.0 * SIDEBAR_INSET, SIDEBAR_ITEM_HEIGHT - 8.0)
    }

    fn tablet_mode_item() -> Rect {
        Self::sidebar_item(SECTIONS.len() + 1)
    }

    fn exit_item() -> Rect {
        Self::sidebar_item(SECTIONS.len() + 2)
    }

    fn drawer_rect() -> Rect {
        Rect::new(0.0, 0.0, SIDEBAR_WIDTH, SCREEN_HEIGHT as f32)
    }

    fn content_area() -> Rect {
        Rect::new(0.0, TOPBAR_HEIGHT, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32 - TOPBAR_HEIGHT)
    }

    fn menu_button() -> Rect {
        Rect::new(TOP_BAR_GAP, (TOPBAR_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn top_button(slot_from_right: usize) -> Rect {
        const GAP: f32 = 16.0;
        let x = SCREEN_WIDTH as f32 - GAP - (slot_from_right as f32 + 1.0) * (TOOL_BUTTON_SIZE + GAP);
        Rect::new(x, (TOPBAR_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn create_button() -> Rect {
        Self::top_button(0)
    }

    fn quick_note_button() -> Rect {
        Self::top_button(1)
    }

    /// Cycles the sort order; left of the quick-note button.
    fn sort_button() -> Rect {
        let quick_note = Self::quick_note_button();
        Rect::new(quick_note.x - TOP_BAR_GAP - SORT_BUTTON_WIDTH, quick_note.y, SORT_BUTTON_WIDTH, quick_note.h)
    }

    fn search_button() -> Rect {
        let sort = Self::sort_button();
        Rect::new(sort.x - TOP_BAR_GAP - TOOL_BUTTON_SIZE, sort.y, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn up_button() -> Rect {
        Self::menu_button().translate(TOOL_BUTTON_SIZE + TOP_BAR_GAP, 0.0)
    }

    fn card_rect(grid_top: f32, slot: usize) -> Rect {
        let available = SCREEN_HEIGHT as f32 - grid_top - PAGER_HEIGHT - GRID_GAP;
        let height = available / GRID_ROWS as f32 - GRID_GAP;
        let (col, row) = (slot % GRID_COLUMNS, slot / GRID_COLUMNS);
        Rect::new(GRID_GAP + col as f32 * (Self::column_width() + GRID_GAP), grid_top + GRID_GAP + row as f32 * (height + GRID_GAP), Self::column_width(), height)
    }

    fn pager_button(&self, next: bool) -> Rect {
        let area = self.search.as_ref().map_or_else(Self::content_area, SearchBox::results_area);
        let y = area.bottom() - PAGER_HEIGHT + (PAGER_HEIGHT - TOOL_BUTTON_SIZE) / 2.0;
        let center = area.center().x;
        let x = if next { center + 120.0 } else { center - 120.0 - TOOL_BUTTON_SIZE };
        Rect::new(x, y, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
    }

    fn menu_origin(&self) -> Point {
        let anchor = Self::create_button();
        Point::new(anchor.right() - MENU_WIDTH, anchor.bottom() + 16.0)
    }

    fn menu_layout(&self, menu: &Menu, library: &Library) -> (Vec<Rect>, Vec<String>) {
        let labels: Vec<String> = match menu {
            Menu::Create => CREATE_OPTIONS.iter().map(|s| s.to_string()).collect(),
            Menu::Item(Card::Folder(_)) => vec!["Open".into(), "Delete folder".into()],
            Menu::Item(Card::Collection(_)) => vec!["Open".into()],
            Menu::Item(Card::Document(id)) => {
                let favorite = library.document(id).is_some_and(|d| d.favorite);
                vec![
                    "Open".into(),
                    if favorite { "Remove from favorites" } else { "Add to favorites" }.into(),
                    "Move to…".into(),
                    // A working agent's card stands for the agent, not just this reply.
                    if agents::working_agent(library, id, &config::agents_dir()).is_some() { END_AGENT_LABEL } else { "Delete" }.into(),
                ]
            }
            Menu::MoveTo(_) => self.move_targets(library).into_iter().map(|(_, name)| name).collect(),
            Menu::ConfirmDelete(_) => vec!["Tap to confirm delete".into(), "Cancel".into()],
            Menu::ConfirmEnd(_) => vec!["Tap to end this agent".into(), "Cancel".into()],
        };
        let origin = match menu {
            Menu::Create => self.menu_origin(),
            _ => {
                let area = Self::content_area();
                let height = labels.len() as f32 * MENU_ROW_HEIGHT;
                Point::new(area.center().x - MENU_WIDTH / 2.0, (area.center().y - height / 2.0).max(TOPBAR_HEIGHT))
            }
        };
        (menu_rows(origin, MENU_WIDTH, labels.len(), MENU_ROW_HEIGHT), labels)
    }

    fn move_targets(&self, library: &Library) -> Vec<(Option<ItemId>, String)> {
        let mut targets = vec![(None, "My files".to_owned())];
        let mut folders: Vec<_> = library.folders.iter().map(|f| (Some(f.id.clone()), library.path_names(Some(&f.id)).join(" › "))).collect();
        folders.sort_by(|a, b| a.1.cmp(&b.1));
        targets.extend(folders.into_iter().take(MAX_MOVE_TARGETS));
        targets
    }

    // ----- input --------------------------------------------------------------

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        match *event {
            InputEvent::Key(Key::Escape) if self.search.is_some() => {
                self.close_search();
                Action::Redraw
            }
            InputEvent::Key(Key::Right) | InputEvent::Swipe { direction: SwipeDirection::Forward } => self.turn_page(SwipeDirection::Forward, ctx),
            InputEvent::Key(Key::Left) | InputEvent::Swipe { direction: SwipeDirection::Backward } => self.turn_page(SwipeDirection::Backward, ctx),
            InputEvent::Pen { phase: Phase::Down, pos, .. } => self.press(pos, canvas, ctx),
            InputEvent::Pen { phase: Phase::Up, pos, .. } => self.release(pos, ctx),
            _ => Action::None,
        }
    }

    fn turn_page(&mut self, direction: SwipeDirection, ctx: &UiContext) -> Action {
        let pages = self.page_count(&ctx.library);
        match direction {
            SwipeDirection::Forward if self.page + 1 < pages => self.page += 1,
            SwipeDirection::Backward if self.page > 0 => self.page -= 1,
            _ => return Action::None,
        }
        Action::Redraw
    }

    /// A folder chip, a recent document or a grid card under `pos`.
    fn card_at(&self, pos: Point, library: &Library) -> Option<Card> {
        let layout = self.layout(library);
        if let Some((_, card)) = layout.chips.iter().chain(&layout.recents).find(|(rect, _)| rect.contains(pos)) {
            return Some(card.clone());
        }
        let first = self.page * layout.slots.len();
        layout.slots.iter().position(|rect| rect.contains(pos)).and_then(|slot| layout.cards.get(first + slot).cloned())
    }

    /// A press while the drawer is open: pick from it, or close it.
    fn press_drawer(&mut self, pos: Point, ctx: &mut UiContext) -> Action {
        self.drawer_open = false;
        for (index, (section, _, _)) in SECTIONS.iter().enumerate() {
            if Self::sidebar_item(index).contains(pos) {
                self.search = None;
                self.section = *section;
                self.folder = (*section == Section::QuickNotes).then(|| ctx.library.quick_notes_folder());
                self.page = 0;
                return Action::Redraw;
            }
        }
        if Self::tablet_mode_item().contains(pos) {
            return Action::EnterTabletMode;
        }
        if Self::exit_item().contains(pos) {
            return Action::Exit;
        }
        Action::Redraw
    }

    fn press(&mut self, pos: Point, canvas: &mut Canvas, ctx: &mut UiContext) -> Action {
        if let Some(menu) = self.menu.take() {
            return self.choose_from_menu(menu, pos, ctx);
        }
        if self.drawer_open {
            return self.press_drawer(pos, ctx);
        }
        if let Some(search) = &mut self.search {
            match search.press(pos, canvas, &mut ctx.text) {
                SearchInput::Missed => {}
                SearchInput::Consumed => return Action::None,
                SearchInput::Painted => return Action::Painted,
                SearchInput::Changed => {
                    self.page = 0;
                    return Action::Redraw;
                }
            }
        }
        if Self::search_button().contains(pos) {
            if self.search.is_some() {
                self.close_search();
            } else {
                self.search = Some(SearchBox::new());
                self.page = 0;
            }
            return Action::Redraw;
        }
        if Self::menu_button().contains(pos) {
            self.drawer_open = true;
            return Action::Redraw;
        }
        if Self::create_button().contains(pos) {
            // In Agents, + can only mean a new agent.
            if self.in_agents(ctx) {
                return Action::NewAgent;
            }
            self.menu = Some(Menu::Create);
            return Action::Redraw;
        }
        if Self::quick_note_button().contains(pos) {
            return self.create(1, ctx);
        }
        if Self::sort_button().contains(pos) {
            ctx.library.sort = ctx.library.sort.next();
            ctx.save_library();
            self.page = 0;
            return Action::Redraw;
        }
        if !self.is_home() && Self::up_button().contains(pos) {
            self.go_up(&ctx.library);
            return Action::Redraw;
        }
        let pages = self.page_count(&ctx.library);
        if self.pager_button(false).contains(pos) && self.page > 0 {
            self.page -= 1;
            return Action::Redraw;
        }
        if self.pager_button(true).contains(pos) && self.page + 1 < pages {
            self.page += 1;
            return Action::Redraw;
        }
        let card = self.card_at(pos, &ctx.library);
        self.press = Some((pos, Instant::now(), card));
        Action::None
    }

    fn release(&mut self, pos: Point, ctx: &mut UiContext) -> Action {
        let Some((start, _, card)) = self.press.take() else { return Action::None };
        if let Some(direction) = classify_swipe(start, pos) {
            return self.turn_page(direction, ctx);
        }
        let Some(card) = card else { return Action::None };
        if start.distance_to(pos) > TAP_SLOP_PX * 2.0 {
            return Action::None;
        }
        self.open(card, ctx)
    }

    /// Back to the folder or collection the search was started from.
    fn close_search(&mut self) {
        self.search = None;
        self.page = 0;
    }

    /// Up one folder in My files; out of a search; from anywhere else, back home.
    fn go_up(&mut self, library: &Library) {
        if self.search.is_some() {
            return self.close_search();
        }
        self.folder = match (self.section, self.folder.as_deref()) {
            (Section::MyFiles, Some(id)) => library.folder(id).and_then(|f| f.parent.clone()),
            _ => None,
        };
        self.section = Section::MyFiles;
        self.page = 0;
    }

    fn open(&mut self, card: Card, ctx: &mut UiContext) -> Action {
        match card {
            Card::Folder(id) => {
                let found_by_search = self.search.take().is_some();
                if found_by_search || self.section != Section::QuickNotes {
                    self.section = Section::MyFiles;
                }
                self.folder = Some(id);
                self.page = 0;
                let _ = ctx;
                Action::Redraw
            }
            Card::Document(id) => Action::Open(id),
            Card::Collection(section) => {
                self.section = section;
                self.folder = None;
                self.page = 0;
                Action::Redraw
            }
        }
    }

    pub fn tick(&mut self, canvas: &mut Canvas) -> Action {
        if self.covers.poll() {
            return Action::Redraw;
        }
        if self.search.as_mut().is_some_and(SearchBox::poll) {
            self.page = 0;
            return Action::Redraw;
        }
        let covered = self.drawer_open || self.menu.is_some();
        if !covered && self.press.is_none() && self.running.step(canvas) {
            return Action::Painted;
        }
        let Some((_, started, Some(card))) = &self.press else { return Action::None };
        if started.elapsed().as_millis() < LONG_PRESS_MS {
            return Action::None;
        }
        self.menu = Some(Menu::Item(card.clone()));
        self.press = None;
        Action::Redraw
    }

    fn choose_from_menu(&mut self, menu: Menu, pos: Point, ctx: &mut UiContext) -> Action {
        let (rows, _) = self.menu_layout(&menu, &ctx.library);
        let Some(index) = rows.iter().position(|r| r.contains(pos)) else { return Action::Redraw };
        match menu {
            Menu::Create => return self.create(index, ctx),
            Menu::Item(card) => match (index, &card) {
                (0, _) => return self.open(card, ctx),
                (3, Card::Document(id)) if agents::working_agent(&ctx.library, id, &config::agents_dir()).is_some() => self.menu = Some(Menu::ConfirmEnd(id.clone())),
                (1, Card::Folder(_)) | (3, Card::Document(_)) => self.menu = Some(Menu::ConfirmDelete(card)),
                (1, Card::Document(id)) => {
                    if let Some(doc) = ctx.library.document_mut(id) {
                        doc.favorite = !doc.favorite;
                    }
                    ctx.save_library();
                }
                (2, Card::Document(id)) => self.menu = Some(Menu::MoveTo(id.clone())),
                _ => {}
            },
            Menu::MoveTo(id) => {
                if let Some((target, _)) = self.move_targets(&ctx.library).into_iter().nth(index) {
                    ctx.library.move_document(&id, target);
                    ctx.save_library();
                }
            }
            Menu::ConfirmDelete(card) if index == 0 => {
                match card {
                    Card::Folder(id) => ctx.library.remove_folder(&id),
                    Card::Document(id) => {
                        crate::web::delete_document(&ctx.store, &mut ctx.library, &id);
                        self.thumbnails.remove(&id);
                    }
                    Card::Collection(_) => {}
                }
                ctx.save_library();
            }
            Menu::ConfirmEnd(id) if index == 0 => self.end_agent(&id, &ctx.library),
            Menu::ConfirmDelete(_) | Menu::ConfirmEnd(_) => {}
        }
        Action::Redraw
    }

    /// The card says "Ending…" until the hub has stopped the agent and its replies move to the archive.
    fn end_agent(&mut self, id: &str, library: &Library) {
        let Some(agent) = agents::working_agent(library, id, &config::agents_dir()) else { return };
        match crate::feedback::ask_to_end(&agent) {
            Ok(()) => {
                self.ending.insert(id.to_owned());
            }
            Err(error) => eprintln!("marginalia: could not ask to end {agent}: {error:#}"),
        }
    }

    /// Showing the Agents folder or one inside it.
    fn in_agents(&self, ctx: &UiContext) -> bool {
        self.section == Section::MyFiles && self.folder.as_ref().and_then(|id| ctx.library.folder(id)).is_some_and(|folder| agents::is_agent_folder(folder.stock_id.as_deref()))
    }

    /// Creates one of `CREATE_OPTIONS` in the current folder and opens it.
    fn create(&mut self, option: usize, ctx: &mut UiContext) -> Action {
        self.search = None;
        let here = if self.section == Section::MyFiles { self.folder.clone() } else { None };
        let (base, kind, template, parent) = match option {
            0 => ("Notebook", DocumentKind::Notebook, Template::Lined, here),
            1 => ("Quick note", DocumentKind::QuickNote, Template::Blank, Some(ctx.library.quick_notes_folder())),
            2 => ("AI note", DocumentKind::AiNote, Template::Blank, here),
            CREATE_AGENT => return Action::NewAgent,
            CREATE_BOARD => {
                let name = ctx.library.next_name("Board");
                let id = ctx.library.create_document(&name, DocumentKind::Board, here);
                ctx.save_library();
                return Action::Open(id);
            }
            _ => {
                let name = format!("Folder {}", ctx.library.folders.len() + 1);
                ctx.library.create_folder(&name, here);
                ctx.save_library();
                return Action::Redraw;
            }
        };
        let name = ctx.library.next_name(base);
        let id = ctx.library.create_document(&name, kind, parent);
        if let Err(error) = ctx.store.save_notebook(&id, &NotebookContent::with_one_page(template)) {
            eprintln!("marginalia: could not create {name}: {error}");
        }
        ctx.save_library();
        Action::Open(id)
    }

    // ----- drawing ------------------------------------------------------------

    pub fn draw(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        canvas.clear(Gray::WHITE);
        self.running.cards.clear();
        self.draw_top_bar(canvas, ctx);
        self.draw_grid(canvas, ctx);
        if let Some(search) = &self.search {
            search.draw(canvas, &mut ctx.text);
        }
        if self.drawer_open {
            self.draw_drawer(canvas, &mut ctx.text);
        }
        if let Some(menu) = &self.menu {
            let (rows, labels) = self.menu_layout(menu, &ctx.library);
            draw_menu(canvas, &mut ctx.text, &rows, &labels, None);
        }
    }

    fn draw_drawer(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        const BRAND_TOP: f32 = 60.0;
        const SHADOW_WIDTH: f32 = 6.0;
        let drawer = Self::drawer_rect();
        canvas.fill_rect(Rect::new(drawer.right(), 0.0, SHADOW_WIDTH, drawer.h), Gray::LIGHT);
        canvas.fill_rect(drawer, Gray::WHITE);
        vline(canvas, drawer.right(), 0.0, drawer.h, Gray::BLACK);
        let brand = Rect::new(SIDEBAR_INSET * 2.0, BRAND_TOP, SIDEBAR_WIDTH, TITLE_FONT_PX * 1.5);
        text.draw_label(canvas, Face::SerifBold, TITLE_FONT_PX, brand, HOME_TITLE, Gray::BLACK, Align::Left);
        let items = SECTIONS.iter().map(|(section, name, icon)| (*section == self.section, *name, *icon));
        for (index, (selected, name, icon)) in items.enumerate() {
            draw_sidebar_entry(canvas, text, Self::sidebar_item(index), icon, name, selected);
        }
        let divider_y = Self::sidebar_item(SECTIONS.len()).center().y;
        hline(canvas, SIDEBAR_INSET, divider_y, SIDEBAR_WIDTH - 2.0 * SIDEBAR_INSET, Gray::LIGHT);
        draw_sidebar_entry(canvas, text, Self::tablet_mode_item(), Icon::Pen, "Tablet mode", false);
        draw_sidebar_entry(canvas, text, Self::exit_item(), Icon::Back, "Exit", false);
    }

    fn draw_top_bar(&self, canvas: &mut Canvas, ctx: &mut UiContext) {
        hline(canvas, 0.0, TOPBAR_HEIGHT, SCREEN_WIDTH as f32, Gray::LIGHT);
        icon_button(canvas, Self::menu_button(), Icon::Menu, self.drawer_open);
        let mut left = Self::menu_button().right() + TOP_BAR_GAP;
        if !self.is_home() {
            icon_button(canvas, Self::up_button(), Icon::Back, false);
            left = Self::up_button().right() + TOP_BAR_GAP;
        }
        let title = Rect::new(left, 0.0, Self::search_button().x - left - TOP_BAR_GAP, TOPBAR_HEIGHT);
        let label = self.title(&ctx.library);
        let (face, size) = if label == HOME_TITLE { (Face::SerifBold, TITLE_FONT_PX) } else { (Face::SansBold, TITLE_FONT_PX * 0.8) };
        ctx.text.draw_label(canvas, face, size, title, &label, Gray::BLACK, Align::Left);
        icon_button(canvas, Self::search_button(), Icon::Magnifier, self.search.is_some());
        text_button(canvas, &mut ctx.text, Self::sort_button(), ctx.library.sort.label(), false);
        icon_button(canvas, Self::quick_note_button(), Icon::QuickNote, false);
        icon_button(canvas, Self::create_button(), Icon::Plus, matches!(self.menu, Some(Menu::Create)));
    }

    fn draw_folder_chip(canvas: &mut Canvas, ctx: &mut UiContext, rect: Rect, card: &Card) {
        let (icon_kind, name) = match card {
            Card::Folder(id) => match ctx.library.folder(id) {
                Some(folder) => (folder_icon(folder), folder.name.clone()),
                None => return,
            },
            Card::Collection(section) => (section_icon(*section), section_name(*section).to_owned()),
            Card::Document(_) => return,
        };
        canvas.fill_rounded_rect(rect, CORNER_RADIUS, Gray::FAINT);
        let icon = Rect::new(rect.x + FOLDER_CHIP_GAP, rect.center().y - FOLDER_CHIP_ICON / 2.0, FOLDER_CHIP_ICON, FOLDER_CHIP_ICON);
        draw_icon(canvas, icon_kind, icon, Gray::DARK);
        let unread = match card {
            Card::Folder(id) => agents::unread_in(&ctx.library, id),
            _ => 0,
        };
        let badge_width = if unread > 0 { draw_badge(canvas, &mut ctx.text, rect, &unread.to_string()) + BADGE_INSET } else { 0.0 };
        let label = Rect::new(icon.right() + FOLDER_CHIP_GAP / 2.0, rect.y, rect.right() - icon.right() - FOLDER_CHIP_GAP - badge_width, rect.h);
        ctx.text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, label, &name, Gray::BLACK, Align::Left);
    }

    fn draw_grid(&mut self, canvas: &mut Canvas, ctx: &mut UiContext) {
        let Layout { chips, recents, slots, cards } = self.layout(&ctx.library);
        for (rect, card) in &chips {
            Self::draw_folder_chip(canvas, ctx, *rect, card);
        }
        for (rect, card) in &recents {
            self.draw_card(canvas, ctx, *rect, card);
        }
        if let Some((first, _)) = recents.first() {
            draw_heading(canvas, &mut ctx.text, *first, RECENTS_HEADING);
            if !cards.is_empty() {
                draw_heading(canvas, &mut ctx.text, slots[0], section_name(Section::MyFiles));
            }
        }
        if cards.is_empty() && chips.is_empty() {
            let message = match self.section {
                _ if self.search.as_ref().is_some_and(|search| search.query().is_empty()) => "Type part of a name to find it in any folder",
                _ if self.search.is_some() => "Nothing has that in its name",
                Section::Ebooks => "Drop .epub or .pdf files into the books folder to read them here",
                Section::Favorites => "Long-press a document to add it to favorites",
                _ => "Nothing here yet. Tap + to create a notebook, quick note or AI note",
            };
            let area = self.search.as_ref().map_or_else(Self::content_area, SearchBox::results_area);
            ctx.text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, area.inflate(-GRID_GAP), message, Gray::MID, Align::Center);
            return;
        }
        let per_page = slots.len();
        let first = self.page * per_page;
        for (rect, card) in slots.iter().zip(cards.iter().skip(first)) {
            self.draw_card(canvas, ctx, *rect, card);
        }
        let pages = cards.len().div_ceil(per_page);
        if pages > 1 {
            icon_button(canvas, self.pager_button(false), Icon::ChevronLeft, false);
            icon_button(canvas, self.pager_button(true), Icon::ChevronRight, false);
            let between = Rect::new(self.pager_button(false).right(), self.pager_button(false).y, self.pager_button(true).x - self.pager_button(false).right(), TOOL_BUTTON_SIZE);
            ctx.text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, between, &format!("{} / {pages}", self.page + 1), Gray::BLACK, Align::Center);
        }
    }

    fn draw_card(&mut self, canvas: &mut Canvas, ctx: &mut UiContext, rect: Rect, card: &Card) {
        let preview = Rect::new(rect.x, rect.y, rect.w, rect.h - CARD_TITLE_HEIGHT);
        let title_rect = Rect::new(rect.x, preview.bottom() + 8.0, rect.w, CARD_TITLE_HEIGHT / 2.0);
        let subtitle_rect = Rect::new(rect.x, title_rect.bottom(), rect.w, CARD_TITLE_HEIGHT / 2.0 - 8.0);
        match card {
            Card::Folder(id) => {
                let Some(folder) = ctx.library.folder(id).cloned() else { return };
                canvas.fill_rounded_rect(preview, CORNER_RADIUS, Gray::FAINT);
                let icon_size = preview.w * 0.4;
                let icon = folder_icon(&folder);
                draw_icon(canvas, icon, Rect::new(preview.center().x - icon_size / 2.0, preview.center().y - icon_size / 2.0, icon_size, icon_size), Gray::DARK);
                let count = ctx.library.documents_in(Some(id)).len() + ctx.library.subfolders(Some(id)).len();
                ctx.text.draw_label(canvas, Face::SansBold, UI_FONT_PX, title_rect, &folder.name, Gray::BLACK, Align::Left);
                ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, subtitle_rect, &format!("{count} items"), Gray::MID, Align::Left);
                let unread = agents::unread_in(&ctx.library, id);
                if unread > 0 {
                    draw_badge(canvas, &mut ctx.text, Rect::new(preview.x, preview.y, preview.w, BADGE_HEIGHT + 2.0 * BADGE_INSET), &unread.to_string());
                }
            }
            // Collections are always chips; they never reach the grid.
            Card::Collection(_) => {}
            Card::Document(id) => {
                let Some(doc) = ctx.library.document(id).cloned() else { return };
                self.draw_document_preview(canvas, ctx, preview, &doc);
                canvas.stroke_rect(preview, Gray::LIGHT, RULE_WIDTH);
                let star = if doc.favorite { "★ " } else { "" };
                let title_rect = match &doc.agent {
                    Some(agent) => draw_title_icon(canvas, title_rect, Icon::for_agent(&agent.tool)),
                    None => title_rect,
                };
                let ending = self.ending.contains(id) && agents::working_agent(&ctx.library, id, &config::agents_dir()).is_some();
                // Notes still on their way matter more than the agent being busy with something else.
                let notes_waiting = doc.feedback.is_some_and(|sent| sent.delivered_at.is_none());
                let running = !ending && !notes_waiting && doc.agent.as_ref().is_some_and(|agent| agent.working);
                let status = match (ending, running) {
                    (true, _) => ENDING_LABEL.to_owned(),
                    (_, true) => RUNNING_LABEL.to_owned(),
                    _ if self.search.is_some() => location(&ctx.library, doc.parent.as_deref()),
                    _ => describe(&doc),
                };
                let title = format!("{star}{}", doc.name);
                let subtitle_rect = if doc.agent.is_some() && ctx.text.width(Face::SansBold, UI_FONT_PX, &title) > title_rect.w {
                    let bottom = draw_long_title(canvas, &mut ctx.text, title_rect, &title);
                    Rect::new(subtitle_rect.x, bottom, subtitle_rect.w, subtitle_rect.h)
                } else {
                    ctx.text.draw_label(canvas, Face::SansBold, UI_FONT_PX, title_rect, &title, Gray::BLACK, Align::Left);
                    subtitle_rect
                };
                let status_colour = if running { Gray::BLACK } else { Gray::MID };
                ctx.text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, subtitle_rect, &status, status_colour, Align::Left);
                if running {
                    let x = subtitle_rect.x + ctx.text.width(Face::SansRegular, SMALL_FONT_PX, &status) + DOT_SIZE;
                    self.running.add(canvas, Rect::new(x, subtitle_rect.center().y - DOT_SPACING / 2.0, DOT_COUNT as f32 * DOT_SPACING, DOT_SPACING));
                }
                if doc.unread {
                    draw_badge(canvas, &mut ctx.text, Rect::new(preview.x, preview.y, preview.w, BADGE_HEIGHT + 2.0 * BADGE_INSET), NEW_BADGE_LABEL);
                }
            }
        }
    }

    fn draw_document_preview(&mut self, canvas: &mut Canvas, ctx: &mut UiContext, preview: Rect, doc: &DocumentMeta) {
        if doc.kind.book_file().is_some() {
            let (left, top) = (preview.x.round() as usize, preview.y.round() as usize);
            if let Some(cover) = self.covers.get(&doc.id, &doc.kind, preview.w as usize, preview.h as usize) {
                canvas.draw_gray(left, top, cover.width, cover.height, &cover.pixels);
                draw_progress_bar(canvas, preview, doc);
                return;
            }
            canvas.fill_rect(preview, Gray::WHITE);
            let inner = preview.inflate(-preview.w * 0.12);
            canvas.stroke_rect(inner, Gray::BLACK, RULE_WIDTH * 2.0);
            let title_area = Rect::new(inner.x + 16.0, inner.y + inner.h * 0.2, inner.w - 32.0, inner.h * 0.6);
            ctx.text.draw_paragraph(canvas, Face::SerifBold, UI_FONT_PX, title_area, &doc.name, Gray::BLACK);
            draw_progress_bar(canvas, preview, doc);
            return;
        }
        let stale = self.thumbnails.get(&doc.id).is_none_or(|(modified, _)| *modified != doc.modified);
        if stale {
            let small = if doc.kind == DocumentKind::Board {
                board_thumbnail(&ctx.store.load_board(&doc.id), preview.w as u32, preview.h as u32)
            } else {
                let content = ctx.store.load_notebook(&doc.id).unwrap_or_default();
                let mut first_page = content.pages.into_iter().next().unwrap_or_default();
                ctx.store.load_page_ink(&doc.id, &mut first_page);
                thumbnail(&mut ctx.text, &first_page, preview.w as u32, preview.h as u32)
            };
            self.thumbnails.insert(doc.id.clone(), (doc.modified, small));
        }
        if let Some((_, small)) = self.thumbnails.get(&doc.id) {
            canvas.draw_pixmap_scaled(small.pixmap(), preview);
        }
        if doc.kind == DocumentKind::AiNote {
            let badge = Rect::new(preview.right() - 64.0, preview.y + 12.0, 52.0, 52.0);
            icon_button(canvas, badge, Icon::Sparkle, true);
        }
    }
}

/// A heading over the row of cards that starts with `first_card`.
fn draw_heading(canvas: &mut Canvas, text: &mut TextRenderer, first_card: Rect, heading: &str) {
    let row = Rect::new(first_card.x, first_card.y - HEADING_HEIGHT, SCREEN_WIDTH as f32 - 2.0 * GRID_GAP, HEADING_HEIGHT);
    text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, row, heading, Gray::DARK, Align::Left);
}

fn draw_sidebar_entry(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, icon: Icon, name: &str, selected: bool) {
    const ICON_SIZE: f32 = 44.0;
    let (background, foreground) = if selected { (Gray::BLACK, Gray::WHITE) } else { (Gray::WHITE, Gray::BLACK) };
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, background);
    let icon_rect = Rect::new(rect.x + 18.0, rect.center().y - ICON_SIZE / 2.0, ICON_SIZE, ICON_SIZE);
    draw_icon(canvas, icon, icon_rect, foreground);
    let label = Rect::new(icon_rect.right() + 18.0, rect.y, rect.right() - icon_rect.right() - 24.0, rect.h);
    text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, label, name, foreground, Align::Left);
}

/// A thin bar along the bottom of a book's cover, filled as far as it has been read.
fn draw_progress_bar(canvas: &mut Canvas, preview: Rect, doc: &DocumentMeta) {
    let Some(progress) = doc.reading_progress.filter(|p| p.pages > 0) else { return };
    let track = Rect::new(preview.x, preview.bottom() - PROGRESS_BAR_HEIGHT, preview.w, PROGRESS_BAR_HEIGHT);
    canvas.fill_rect(track, Gray::LIGHT);
    let read = (progress.page as f32 / progress.pages as f32).clamp(0.0, 1.0);
    canvas.fill_rect(Rect::new(track.x, track.y, track.w * read, track.h), Gray::BLACK);
}

/// The board's first screen, small.
fn board_thumbnail(board: &crate::board::Board, width: u32, height: u32) -> Canvas {
    let mut small = Canvas::new(width.max(1), height.max(1));
    let view = View { top: 0.0, scale: width as f32 / crate::board::BOARD_WIDTH };
    Painter::new(PAPER).paint_board(small.pixmap_mut(), board, view);
    small
}

/// EPUBs and PDFs, which live behind the Ebooks chip.
/// Agents' folders show their tool; every other folder is a folder.
fn folder_icon(folder: &crate::library::model::Folder) -> Icon {
    let stock_id = folder.stock_id.as_deref();
    let top_level_named = |name: &str| folder.parent.is_none() && folder.stock_id.is_none() && folder.name == name;
    if agents::is_agents_root(stock_id) {
        return Icon::Robot;
    }
    if top_level_named(crate::library::store::ARTICLES_FOLDER_NAME) {
        return Icon::Web;
    }
    if top_level_named(crate::library::model::QUICK_NOTES_FOLDER) {
        return Icon::QuickNote;
    }
    Icon::Folder
}

/// An agent's title says what it is working on, so a long one takes a second,
/// slightly smaller line, using some of the gap below the card. Returns where it ends.
fn draw_long_title(canvas: &mut Canvas, text: &mut TextRenderer, first_line: Rect, title: &str) -> f32 {
    const LINE_HEIGHT: f32 = 32.0;
    let lines = text.wrap(Face::SansBold, SMALL_FONT_PX, title, first_line.w);
    let rest = lines[1..].join(" ");
    let line = |index: f32| Rect::new(first_line.x, first_line.y + index * LINE_HEIGHT, first_line.w, LINE_HEIGHT);
    text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, line(0.0), &lines[0], Gray::BLACK, Align::Left);
    text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, line(1.0), &rest, Gray::BLACK, Align::Left);
    line(1.0).bottom()
}

/// An icon at the start of a card's title (an agent's tool); returns the room left for the title.
fn draw_title_icon(canvas: &mut Canvas, title: Rect, icon: Icon) -> Rect {
    const ICON_GAP: f32 = 10.0;
    let size = title.h;
    draw_icon(canvas, icon, Rect::new(title.x, title.y, size, size), Gray::BLACK);
    Rect::new(title.x + size + ICON_GAP, title.y, title.w - size - ICON_GAP, title.h)
}

fn is_book(doc: &DocumentMeta) -> bool {
    matches!(doc.kind, DocumentKind::Ebook { .. } | DocumentKind::Pdf { .. })
}

/// A black pill with `label` in white at the right end of `row`, centred
/// vertically; returns its width.
fn draw_badge(canvas: &mut Canvas, text: &mut TextRenderer, row: Rect, label: &str) -> f32 {
    let width = text.width(Face::SansBold, SMALL_FONT_PX, label) + 2.0 * BADGE_PADDING;
    let pill = Rect::new(row.right() - BADGE_INSET - width, row.center().y - BADGE_HEIGHT / 2.0, width, BADGE_HEIGHT);
    canvas.fill_rounded_rect(pill, BADGE_HEIGHT / 2.0, Gray::BLACK);
    text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, pill, label, Gray::WHITE, Align::Center);
    width
}

fn section_entry(section: Section) -> Option<&'static (Section, &'static str, Icon)> {
    SECTIONS.iter().find(|(s, _, _)| *s == section)
}

fn section_name(section: Section) -> &'static str {
    section_entry(section).map(|(_, name, _)| *name).unwrap_or_default()
}

fn section_icon(section: Section) -> Icon {
    section_entry(section).map(|(_, _, icon)| *icon).unwrap_or(Icon::Folder)
}

/// Where a search result is: "Projects › Ideas".
fn location(library: &Library, folder: Option<&str>) -> String {
    match folder {
        Some(_) => library.path_names(folder).join(" › "),
        None => section_name(Section::MyFiles).to_owned(),
    }
}

fn describe(doc: &DocumentMeta) -> String {
    const SECONDS_PER_MINUTE: u64 = 60;
    const SECONDS_PER_HOUR: u64 = 3600;
    const SECONDS_PER_DAY: u64 = 86_400;
    let age = crate::library::model::now_seconds().saturating_sub(doc.modified);
    let when = match age {
        a if a < SECONDS_PER_MINUTE => "just now".to_owned(),
        a if a < SECONDS_PER_HOUR => format!("{} min ago", a / SECONDS_PER_MINUTE),
        a if a < SECONDS_PER_DAY => format!("{} h ago", a / SECONDS_PER_HOUR),
        a => format!("{} days ago", a / SECONDS_PER_DAY),
    };
    if let Some(sent) = doc.feedback {
        return match sent.delivered_at {
            Some(at) => format!("Sent · {}", crate::device_status::clock_label_at(at)),
            None => "Waiting on the agent".to_owned(),
        };
    }
    match doc.reading_progress {
        Some(progress) => format!("Page {} of {} · {when}", progress.page, progress.pages),
        None => format!("{} · {when}", doc.kind.label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_dots_move_on_and_repaint_only_their_own_card() {
        let mut canvas = Canvas::new(400, 200);
        let mut dots = RunningDots::new();
        let areas = [Rect::new(10.0, 10.0, 72.0, 24.0), Rect::new(10.0, 110.0, 72.0, 24.0)];
        areas.into_iter().for_each(|area| dots.add(&mut canvas, area));
        canvas.take_dirty();
        assert!(!dots.step(&mut canvas), "not yet time");
        dots.stepped = Instant::now() - DOTS_STEP;
        assert!(dots.step(&mut canvas));
        assert_eq!(dots.cards.iter().map(|(_, filled)| *filled).collect::<Vec<_>>(), [0, 1]);
        let painted = canvas.take_dirty().expect("something was painted");
        assert!(painted.y >= areas[1].y - 2.0 && painted.bottom() <= areas[1].bottom() + 2.0, "{painted:?}");
    }
}
