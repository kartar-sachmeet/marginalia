//! Screens and the app shell that routes input between them.

mod ai_drawing;
mod ai_panel;
mod board_view;
mod helper_sheet;
mod lasso_context;
mod library_view;
pub mod lock_screen;
mod magnifier;
mod notebook_view;
mod page_corner;
mod page_render;
mod pdf_zoom;
mod quick_menu;
mod reader_pages;
mod reader_view;
mod status_bar;
mod tablet_link;
mod tablet_view;
mod theme;
mod widgets;

use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::Rect;
use crate::gfx::{Canvas, TextRenderer};
use crate::input::{InputEvent, Key, Phase};
use crate::library::{DocumentKind, ItemId, Library, Store};
use board_view::BoardView;
use library_view::LibraryView;
use lock_screen::LockScreen;
use notebook_view::NotebookView;
use reader_view::ReaderView;
use tablet_view::TabletView;
use status_bar::StatusBar;
use std::time::{Duration, Instant};

/// Clears the flags the computer watches (tablet mode, an open board), in
/// case Marginalia stopped while one was up.
pub fn clear_computer_flags() {
    tablet_view::clear_stale_state();
    board_view::clear_open_flag();
}
pub use tablet_view::link_file as tablet_link_file;

/// Shared state every screen can use.
pub struct UiContext {
    pub text: TextRenderer,
    pub store: Store,
    pub library: Library,
}

impl UiContext {
    pub fn save_library(&self) {
        if let Err(error) = self.store.save_library(&self.library) {
            eprintln!("marginalia: could not save library: {error}");
        }
    }
}

/// What a screen asks the shell to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    Redraw,
    Open(ItemId),
    Home,
    EnterTabletMode,
    /// Internal to views: the page corner was tapped or a finger swiped forward.
    NextPage,
    /// Internal to views: a finger swiped backward.
    PreviousPage,
    /// A book page was turned: redraw everything with the page refresh.
    TurnedPage,
    /// The view drew straight onto the canvas (not ink): show just that, in gray,
    /// without the black-and-white pass ink gets first.
    Painted,
    /// Leave Marginalia (on the tablet, the stock interface comes back).
    Exit,
}

/// How the e-ink panel should refresh the changed region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Fastest black/white waveform, for ink following the pen.
    Ink,
    /// Normal grayscale update for UI changes.
    Ui,
    /// A new book page: the display's mode for document content.
    Page,
}

enum Route {
    Library(LibraryView),
    Notebook(Box<NotebookView>),
    Reader(Box<ReaderView>),
    Tablet(TabletView),
    Board(Box<BoardView>),
}

/// How often to look for books and articles copied in while running.
const IMPORT_CHECK_INTERVAL: Duration = Duration::from_secs(4);
/// How long the lock screen stays up before the tablet sleeps: long enough for
/// the panel to finish its full refresh of the artwork.
const SLEEP_AFTER_LOCK: Duration = Duration::from_secs(3);
/// With no pen, touch or button input for this long, the tablet locks and sleeps.
const AUTO_LOCK_AFTER: Duration = Duration::from_secs(20 * 60);
/// After waking, ignore the power button this long: the press that woke the
/// tablet can arrive late and would lock it again straight away.
const WAKE_PRESS_GRACE: Duration = Duration::from_secs(2);

/// The tablet is locked: the lock screen is up, and the tablet sleeps soon after.
struct Locked {
    since: Instant,
    drawn: bool,
    sleep_requested: bool,
}

pub struct App {
    ctx: UiContext,
    import_checked: Instant,
    canvas: Canvas,
    route: Route,
    needs_redraw: bool,
    /// The next frame shows a turned book page.
    page_turned: bool,
    exit_requested: bool,
    menu_open: bool,
    /// The next frame shows something a view painted itself.
    painted: bool,
    status: StatusBar,
    lock_screen: LockScreen,
    locked: Option<Locked>,
    /// Set when the tablet should go to sleep; the run loop takes it.
    sleep_wanted: bool,
    woke_at: Option<Instant>,
    last_input: Instant,
}

impl App {
    pub fn new(ctx: UiContext) -> Self {
        Self {
            ctx,
            import_checked: Instant::now(),
            canvas: Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT),
            route: Route::Library(LibraryView::new()),
            needs_redraw: true,
            page_turned: false,
            exit_requested: false,
            menu_open: false,
            painted: false,
            status: StatusBar::live(),
            lock_screen: LockScreen::load(&crate::config::lock_screen_art_dir()),
            locked: None,
            sleep_wanted: false,
            woke_at: None,
            last_input: Instant::now(),
        }
    }

    /// Shows `status` instead of the real clock and battery (for screenshot scenes).
    pub fn freeze_status(&mut self, status: crate::device_status::DeviceStatus) {
        self.status = StatusBar::fixed(status);
        self.needs_redraw = true;
    }

    /// Opens a document directly, as tapping its card would (used by screenshot scenes).
    pub fn open_document(&mut self, id: ItemId) {
        self.apply(Action::Open(id));
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    pub fn handle(&mut self, event: InputEvent) {
        self.last_input = Instant::now();
        match event {
            InputEvent::PowerButton => return self.power_button(),
            InputEvent::Woke => return self.wake(),
            _ if self.locked.is_some() => return,
            _ => {}
        }
        if event == InputEvent::Key(Key::Menu) {
            self.menu_open = !self.menu_open;
            self.needs_redraw = true;
            return;
        }
        if self.menu_open {
            if let InputEvent::Pen { phase: Phase::Down, pos, .. } = event {
                if let quick_menu::MenuResult::Close(action) = quick_menu::press(pos) {
                    self.menu_open = false;
                    self.apply(action);
                }
                self.needs_redraw = true;
            }
            return;
        }
        let action = match &mut self.route {
            Route::Library(view) => view.handle(&event, &mut self.ctx),
            Route::Notebook(view) => view.handle(&event, &mut self.canvas, &mut self.ctx),
            Route::Reader(view) => view.handle(&event, &mut self.canvas, &mut self.ctx),
            Route::Tablet(view) => view.handle(&event),
            Route::Board(view) => view.handle(&event, &mut self.canvas),
        };
        self.apply(action);
    }

    fn power_button(&mut self) {
        if self.woke_at.is_some_and(|woke| woke.elapsed() < WAKE_PRESS_GRACE) {
            return;
        }
        if self.locked.is_some() {
            self.unlock();
        } else {
            self.lock();
        }
    }

    /// Saves what is open, then shows the lock screen; `tick` asks for sleep.
    fn lock(&mut self) {
        self.save_current();
        self.locked = Some(Locked { since: Instant::now(), drawn: false, sleep_requested: false });
    }

    fn wake(&mut self) {
        self.woke_at = Some(Instant::now());
        self.unlock();
    }

    /// Brings back the screen that was open, with a full refresh to clear the art.
    fn unlock(&mut self) {
        if self.locked.take().is_some() {
            self.needs_redraw = true;
            self.page_turned = true;
        }
    }

    /// True once per lock, when the lock screen has been up long enough to sleep.
    pub fn take_sleep_request(&mut self) -> bool {
        std::mem::take(&mut self.sleep_wanted)
    }

    fn save_current(&mut self) {
        match &mut self.route {
            Route::Notebook(view) => view.save(&mut self.ctx),
            Route::Reader(view) => view.save(&mut self.ctx),
            Route::Library(_) | Route::Tablet(_) | Route::Board(_) => {}
        }
    }

    /// Background work between input events (AI replies, pagination progress, prefetch).
    /// Paused while locked, so nothing draws over the lock screen.
    pub fn tick(&mut self) {
        if let Some(locked) = &mut self.locked {
            if locked.drawn && !locked.sleep_requested && locked.since.elapsed() >= SLEEP_AFTER_LOCK {
                locked.sleep_requested = true;
                self.sleep_wanted = true;
            }
            return;
        }
        if self.last_input.elapsed() >= AUTO_LOCK_AFTER {
            self.lock();
            return;
        }
        self.import_new_books();
        self.status.poll();
        let action = match &mut self.route {
            Route::Library(view) => view.tick(),
            Route::Notebook(view) => view.tick(&mut self.ctx),
            Route::Reader(view) => view.tick(&mut self.canvas, &mut self.ctx),
            Route::Tablet(view) => view.tick(),
            Route::Board(view) => view.tick(&mut self.canvas, &mut self.ctx),
        };
        self.apply(action);
    }

    /// Picks up EPUBs copied in while Marginalia runs, e.g. by `marginalia-send`.
    fn import_new_books(&mut self) {
        if self.import_checked.elapsed() < IMPORT_CHECK_INTERVAL {
            return;
        }
        self.import_checked = Instant::now();
        if self.ctx.store.import_new_books(&mut self.ctx.library) > 0 {
            self.ctx.save_library();
            if matches!(self.route, Route::Library(_)) {
                self.needs_redraw = true;
            }
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::None | Action::NextPage | Action::PreviousPage => {}
            Action::Exit => {
                self.close_current();
                self.exit_requested = true;
            }
            Action::Redraw => self.needs_redraw = true,
            Action::Painted => self.painted = true,
            Action::TurnedPage => {
                self.needs_redraw = true;
                self.page_turned = true;
            }
            Action::Home => {
                self.close_current();
                self.route = Route::Library(LibraryView::new());
                self.needs_redraw = true;
            }
            Action::Open(id) => self.open(id),
            Action::EnterTabletMode => {
                self.route = Route::Tablet(TabletView::enter());
                self.needs_redraw = true;
            }
        }
    }

    fn open(&mut self, id: ItemId) {
        let Some(kind) = self.ctx.library.document(&id).map(|d| d.kind.clone()) else { return };
        self.close_current();
        let route = match kind {
            DocumentKind::Board => Route::Board(Box::new(BoardView::open(id, &mut self.ctx))),
            DocumentKind::Ebook { .. } | DocumentKind::Pdf { .. } => match ReaderView::open(id, &mut self.ctx) {
                Ok(view) => Route::Reader(Box::new(view)),
                Err(error) => {
                    eprintln!("marginalia: could not open book: {error}");
                    return;
                }
            },
            _ => match NotebookView::open(id, &mut self.ctx) {
                Some(view) => Route::Notebook(Box::new(view)),
                None => return,
            },
        };
        self.route = route;
        self.needs_redraw = true;
    }

    fn close_current(&mut self) {
        match &mut self.route {
            Route::Notebook(view) => view.save(&mut self.ctx),
            Route::Reader(view) => view.save(&mut self.ctx),
            Route::Tablet(view) => view.leave(),
            Route::Board(view) => view.close(&mut self.ctx),
            Route::Library(_) => {}
        }
    }

    /// Redraws if needed and returns the changed region with a refresh hint.
    pub fn frame(&mut self) -> Option<(Rect, Refresh)> {
        if let Some(locked) = &mut self.locked {
            if locked.drawn {
                return None;
            }
            locked.drawn = true;
            locked.since = Instant::now();
            self.lock_screen.draw(&mut self.canvas, &mut self.ctx.text);
            return self.canvas.take_dirty().map(|rect| (rect, Refresh::Page));
        }
        let page_turned = std::mem::take(&mut self.page_turned);
        let full_redraw = std::mem::take(&mut self.needs_redraw);
        if full_redraw {
            match &mut self.route {
                Route::Library(view) => view.draw(&mut self.canvas, &mut self.ctx),
                Route::Notebook(view) => view.draw(&mut self.canvas, &mut self.ctx),
                Route::Reader(view) => view.draw(&mut self.canvas, &mut self.ctx),
                Route::Tablet(view) => view.draw(&mut self.canvas, &mut self.ctx),
                Route::Board(view) => view.draw(&mut self.canvas, &mut self.ctx),
            }
            self.draw_status();
            if self.menu_open {
                quick_menu::draw(&mut self.canvas, &mut self.ctx.text);
            }
        }
        let status_only = !full_redraw && self.status_wants_redraw();
        if status_only {
            self.draw_status();
        }
        let painted = std::mem::take(&mut self.painted);
        let refresh = match (page_turned, full_redraw || status_only || painted) {
            (true, _) => Refresh::Page,
            (false, true) => Refresh::Ui,
            (false, false) => Refresh::Ink,
        };
        self.canvas.take_dirty().map(|rect| (rect, refresh))
    }

    /// The clock or battery changed. Wait while the menu covers the screen or ink is
    /// on its way to the panel, so the pen keeps its fast refresh.
    fn status_wants_redraw(&self) -> bool {
        self.status.is_stale() && !self.menu_open && !self.canvas.is_dirty()
    }

    fn draw_status(&mut self) {
        let center = match &self.route {
            Route::Board(_) => BoardView::status_center(),
            _ => StatusBar::default_center(),
        };
        self.status.draw(&mut self.canvas, &mut self.ctx.text, center);
    }

    /// Saves whatever is open; call before exiting.
    /// The user chose to leave Marginalia.
    pub fn wants_exit(&self) -> bool {
        self.exit_requested
    }

    pub fn shutdown(&mut self) {
        self.close_current();
        self.ctx.save_library();
    }
}
