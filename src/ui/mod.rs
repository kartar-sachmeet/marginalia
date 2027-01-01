//! Screens and the app shell that routes input between them.

mod ai_drawing;
mod ai_panel;
mod board_view;
mod helper_sheet;
mod keyboard;
mod lasso_context;
mod library_view;
pub mod lock_screen;
mod magnifier;
mod new_agent_view;
mod notebook_view;
mod page_corner;
pub mod page_render;
mod pdf_zoom;
mod permission_popup;
mod quick_menu;
mod reader_pages;
mod reader_settings;
mod reader_view;
mod search_box;
mod settings_panel;
mod status_bar;
mod tablet_link;
mod tablet_view;
mod theme;
mod welcome_tour;
mod widgets;

use crate::web::{Files, WebServer};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, TextRenderer};
use crate::input::{InputEvent, Key, Phase};
use crate::library::{DocumentKind, ItemId, Library, Store};
use board_view::BoardView;
use library_view::LibraryView;
use permission_popup::{PermissionPopups, PopupInput};
use lock_screen::LockScreen;
use notebook_view::NotebookView;
use reader_view::ReaderView;
use tablet_view::TabletView;
use welcome_tour::WelcomeTour;
pub use welcome_tour::mark_seen as mark_tour_seen;
use new_agent_view::NewAgentView;
use settings_panel::{SettingsInput, SettingsPanel};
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
    /// The library's home screen (the quick menu's Home).
    Home,
    /// Back to the library as it was when the open screen was opened (its folder).
    Back,
    EnterTabletMode,
    /// The New agent page: start a coding agent with a handwritten task.
    NewAgent,
    /// The welcome tour, again.
    ShowTour,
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
    NewAgent(Box<NewAgentView>),
    Tour(WelcomeTour),
}

/// How often to look for books and articles copied in while running.
const IMPORT_CHECK_INTERVAL: Duration = Duration::from_secs(4);
/// The hub touches a file after copying replies in; looking at it costs nothing.
const ARRIVAL_CHECK_INTERVAL: Duration = Duration::from_millis(250);
/// Even with no arrivals, replies are sorted again this often (old ones move to the
/// archive). Rereading thousands of files is too slow to do all the time.
const REPLIES_RESYNC_INTERVAL: Duration = Duration::from_secs(300);
/// How long the lock screen stays up before the tablet sleeps: long enough for
/// the panel to finish its full refresh of the artwork.
const SLEEP_AFTER_LOCK: Duration = Duration::from_secs(3);
/// After waking, ignore the power button this long: the press that woke the
/// tablet can arrive late and would lock it again straight away.
const WAKE_PRESS_GRACE: Duration = Duration::from_secs(2);
/// A permission prompt waits until the pen has been still this long, so it
/// never covers the screen mid-stroke.
const POPUP_AFTER_STILL: Duration = Duration::from_millis(1500);

/// Inside the data directory; holds files still on their way from a computer.
const UPLOADS_DIR: &str = "uploads";

/// The tablet is locked: the lock screen is up, and the tablet sleeps soon after.
struct Locked {
    since: Instant,
    drawn: bool,
    sleep_requested: bool,
}

pub struct App {
    ctx: UiContext,
    import_checked: Instant,
    arrival_checked: Instant,
    /// When the hub last copied something in, as of the last look.
    arrived: Option<std::time::SystemTime>,
    replies_synced: Instant,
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
    popups: PermissionPopups,
    /// The library as it was when a document was opened from it, for Back.
    previous_library: Option<LibraryView>,
    /// The popup was just put up: draw it over the screen without redrawing the screen.
    popup_to_draw: bool,
    settings: SettingsPanel,
    /// Like `popup_to_draw`, for the settings panel.
    settings_to_draw: bool,
    /// The pen went down on the clock: lifting it there opens the settings.
    status_pressed: bool,
    files_page: FilesPage,
    /// The document opened last; on the screen while the route is one that shows documents.
    open_document: Option<ItemId>,
}

/// The page for files from a computer, kept in step with its setting.
#[derive(Default)]
struct FilesPage {
    server: Option<WebServer>,
    /// The code it was last started with, or tried to be.
    code: Option<String>,
}

impl App {
    pub fn new(ctx: UiContext) -> Self {
        Self {
            ctx,
            import_checked: Instant::now(),
            arrival_checked: Instant::now(),
            arrived: crate::library::agents::last_arrival(&crate::config::agents_dir()),
            replies_synced: Instant::now(),
            canvas: Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT),
            route: if welcome_tour::is_due() { Route::Tour(WelcomeTour::new()) } else { Route::Library(LibraryView::new()) },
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
            popups: PermissionPopups::load(),
            previous_library: None,
            popup_to_draw: false,
            settings: SettingsPanel::new(),
            settings_to_draw: false,
            status_pressed: false,
            files_page: FilesPage::default(),
            open_document: None,
        }
    }

    /// Shows `status` instead of the real clock and battery (for screenshot scenes).
    pub fn freeze_status(&mut self, status: crate::device_status::DeviceStatus) {
        self.status = StatusBar::fixed(status);
        self.status.set_unread_replies(crate::library::agents::any_unread(&self.ctx.library));
        self.needs_redraw = true;
    }

    /// Opens a document directly, as tapping its card would (used by screenshot scenes).
    pub fn open_document(&mut self, id: ItemId) {
        self.apply(Action::Open(id));
    }

    /// Shows a folder in the library, as tapping it would (used by screenshot scenes).
    pub fn open_folder(&mut self, id: ItemId) {
        if let Route::Library(view) = &mut self.route {
            view.show_folder(id);
            self.needs_redraw = true;
        }
    }

    /// Puts up a waiting permission prompt now, without waiting for the pen to
    /// be still (used by screenshot scenes).
    pub fn show_waiting_prompt(&mut self) {
        self.popups.poll();
        self.popups.show(&mut self.ctx.text);
        self.popup_to_draw = true;
    }

    /// Opens the New agent page, as the + menu would (used by screenshot scenes).
    pub fn start_new_agent(&mut self) {
        self.apply(Action::NewAgent);
    }

    /// Shows the settings' password page for `ssid` (used by screenshot scenes).
    pub fn show_settings_password(&mut self, ssid: &str) {
        self.settings.show_password_page(ssid);
        self.settings_to_draw = true;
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
        match self.settings.handle(&event, &mut self.canvas, &mut self.ctx.text) {
            SettingsInput::NotOpen => {}
            SettingsInput::Consumed => return,
            SettingsInput::Painted => {
                self.painted = true;
                return;
            }
            SettingsInput::Repaint => {
                self.settings_to_draw = true;
                return;
            }
            SettingsInput::Closed => {
                self.needs_redraw = true;
                return;
            }
        }
        match self.popups.handle(&event, &mut self.canvas) {
            PopupInput::NotShown => {}
            PopupInput::Consumed => return,
            PopupInput::Repaint => {
                self.popup_to_draw = true;
                return;
            }
            PopupInput::Closed => {
                self.needs_redraw = true;
                return;
            }
        }
        if self.tap_on_status(&event) {
            return;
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
            Route::Library(view) => view.handle(&event, &mut self.canvas, &mut self.ctx),
            Route::Notebook(view) => view.handle(&event, &mut self.canvas, &mut self.ctx),
            Route::Reader(view) => view.handle(&event, &mut self.canvas, &mut self.ctx),
            Route::Tablet(view) => view.handle(&event),
            Route::Board(view) => view.handle(&event, &mut self.canvas),
            Route::NewAgent(view) => view.handle(&event, &mut self.canvas, &mut self.ctx.text),
            Route::Tour(view) => view.handle(&event, &mut self.canvas),
        };
        self.apply(action);
    }

    /// A tap on the clock and battery opens the settings. Takes the pen from
    /// the screen below while it's down there. Not in tablet mode, where the pen
    /// belongs to the computer.
    fn tap_on_status(&mut self, event: &InputEvent) -> bool {
        let InputEvent::Pen { phase, pos, .. } = *event else { return false };
        if matches!(self.route, Route::Tablet(_)) || self.menu_open {
            return false;
        }
        let area = StatusBar::tap_area(self.status_center());
        match phase {
            Phase::Down if area.contains(pos) => self.status_pressed = true,
            Phase::Up if self.status_pressed => {
                self.status_pressed = false;
                if area.contains(pos) {
                    self.settings.open();
                    self.settings_to_draw = true;
                }
                return true;
            }
            _ => {}
        }
        self.status_pressed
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
            Route::Library(_) | Route::Tablet(_) | Route::Board(_) | Route::NewAgent(_) | Route::Tour(_) => {}
        }
    }

    /// Background work between input events (AI replies, pagination progress, prefetch).
    /// Paused while locked, so nothing draws over the lock screen.
    pub fn tick(&mut self) {
        self.serve_files_page();
        if let Some(locked) = &mut self.locked {
            if locked.drawn && !locked.sleep_requested && locked.since.elapsed() >= SLEEP_AFTER_LOCK {
                locked.sleep_requested = true;
                self.sleep_wanted = true;
            }
            return;
        }
        if self.settings.settings().sleep_after().is_some_and(|after| self.last_input.elapsed() >= after) {
            self.lock();
            return;
        }
        self.import_new_books();
        self.status.poll();
        if self.settings.poll() {
            self.settings_to_draw = true;
        }
        if self.settings.is_open() {
            return; // the screen under the settings waits
        }
        if self.show_permission_prompts() {
            return; // the screen under a prompt waits
        }
        let action = match &mut self.route {
            Route::Library(_) if self.menu_open => Action::None, // it would draw over the menu
            Route::Library(view) => view.tick(&mut self.canvas),
            Route::Notebook(view) => view.tick(&mut self.ctx),
            Route::Reader(view) => view.tick(&mut self.canvas, &mut self.ctx),
            Route::Tablet(view) => view.tick(),
            Route::Board(view) => view.tick(&mut self.canvas, &mut self.ctx),
            Route::NewAgent(_) | Route::Tour(_) => Action::None,
        };
        self.apply(action);
    }

    /// Starts or stops the page for files from a computer as the settings say,
    /// and answers what it asked for. It works while locked too, until the tablet sleeps.
    fn serve_files_page(&mut self) {
        let access = self.settings.settings().files_page.clone();
        let code = access.as_ref().map(|access| access.code.clone());
        if code != self.files_page.code {
            self.files_page = FilesPage { server: None, code };
            let uploads = crate::config::data_dir().join(UPLOADS_DIR);
            match access.map(|access| WebServer::start(access, uploads, crate::web::PORT)) {
                Some(Ok(server)) => self.files_page.server = Some(server),
                Some(Err(error)) => eprintln!("marginalia: could not serve the files page: {error}"),
                None => {}
            }
        }
        let Some(server) = &self.files_page.server else { return };
        if server.is_transferring() {
            self.last_input = Instant::now();
        }
        let Some(asked) = server.asked() else { return };
        let open = match &self.route {
            Route::Library(_) | Route::Tablet(_) | Route::NewAgent(_) | Route::Tour(_) => None,
            _ => self.open_document.as_deref(),
        };
        let (answer, changed) = Files { store: &self.ctx.store, library: &mut self.ctx.library, open }.answer(asked.request);
        if changed {
            self.ctx.save_library();
            if let Route::Library(view) = &mut self.route {
                view.forget_missing_folder(&self.ctx.library);
                self.needs_redraw = true;
            }
        }
        // The browser may have given up waiting; then nobody is listening.
        let _ = asked.answer.send(answer);
    }

    /// Puts up a waiting permission prompt once the pen is still, and takes one
    /// down that was answered on the computer. True while a prompt is up.
    fn show_permission_prompts(&mut self) -> bool {
        if self.popups.poll() {
            self.needs_redraw = true;
        }
        // Tablet mode lends the pen to the computer, where the agent is anyway.
        let can_show = !matches!(self.route, Route::Tablet(_)) && !self.menu_open && !self.canvas.is_dirty();
        if self.popups.wants_to_show() && can_show && self.last_input.elapsed() >= POPUP_AFTER_STILL {
            self.popups.show(&mut self.ctx.text);
            self.popup_to_draw = true;
        }
        self.popups.is_shown()
    }

    /// Picks up EPUBs copied in while Marginalia runs, e.g. by `marginalia-send`,
    /// and agents' replies copied in by the agent hub.
    fn import_new_books(&mut self) {
        let replies_due = self.replies_due();
        let books_due = self.import_checked.elapsed() >= IMPORT_CHECK_INTERVAL;
        if !replies_due && !books_due {
            return;
        }
        let mut books = 0;
        if books_due {
            self.import_checked = Instant::now();
            books = self.ctx.store.import_new_books(&mut self.ctx.library);
        }
        let mut replies = 0;
        if replies_due {
            self.replies_synced = Instant::now();
            replies = crate::library::agents::sync(&mut self.ctx.library, &crate::config::agents_dir());
        }
        self.status.set_unread_replies(crate::library::agents::any_unread(&self.ctx.library));
        if books + replies > 0 {
            self.ctx.save_library();
            if matches!(self.route, Route::Library(_)) {
                self.needs_redraw = true;
            }
        }
    }

    /// Whether the hub copied something in since the last look, or it has been long enough.
    fn replies_due(&mut self) -> bool {
        if self.arrival_checked.elapsed() < ARRIVAL_CHECK_INTERVAL {
            return false;
        }
        self.arrival_checked = Instant::now();
        let arrived = crate::library::agents::last_arrival(&crate::config::agents_dir());
        let is_new = arrived != self.arrived;
        self.arrived = arrived;
        is_new || self.replies_synced.elapsed() >= REPLIES_RESYNC_INTERVAL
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
                self.previous_library = None;
                self.route = Route::Library(LibraryView::new());
                self.needs_redraw = true;
            }
            Action::Back => {
                self.close_current();
                let view = self.previous_library.take().map(|view| view.without_missing_folder(&self.ctx.library));
                self.route = Route::Library(view.unwrap_or_else(LibraryView::new));
                self.needs_redraw = true;
            }
            Action::Open(id) => self.open(id),
            Action::EnterTabletMode => self.show(Route::Tablet(TabletView::enter())),
            Action::ShowTour => {
                self.close_current();
                self.show(Route::Tour(WelcomeTour::new()));
            }
            Action::NewAgent => self.show(Route::NewAgent(Box::new(NewAgentView::load()))),
        }
    }

    /// Switches to `route`, remembering the library it left for Back.
    fn show(&mut self, route: Route) {
        if let Route::Library(view) = std::mem::replace(&mut self.route, route) {
            self.previous_library = Some(view);
        }
        self.needs_redraw = true;
    }

    fn open(&mut self, id: ItemId) {
        let Some(kind) = self.ctx.library.document(&id).map(|d| d.kind.clone()) else { return };
        self.close_current();
        self.open_document = Some(id.clone());
        let route = match kind {
            DocumentKind::Board => Route::Board(Box::new(BoardView::open(id, &mut self.ctx))),
            DocumentKind::Ebook { .. } | DocumentKind::Pdf { .. } | DocumentKind::AgentReply { .. } => match ReaderView::open(id, &mut self.ctx) {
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
        self.show(route);
    }

    fn close_current(&mut self) {
        match &mut self.route {
            Route::Notebook(view) => view.save(&mut self.ctx),
            Route::Reader(view) => view.save(&mut self.ctx),
            Route::Tablet(view) => view.leave(),
            Route::Board(view) => view.close(&mut self.ctx),
            Route::Library(_) | Route::NewAgent(_) | Route::Tour(_) => {}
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
                Route::NewAgent(view) => view.draw(&mut self.canvas, &mut self.ctx.text),
                Route::Tour(view) => view.draw(&mut self.canvas, &mut self.ctx.text),
            }
            self.draw_status();
            if self.menu_open {
                quick_menu::draw(&mut self.canvas, &mut self.ctx.text);
            }
        }
        let popup_only = std::mem::take(&mut self.popup_to_draw) && !full_redraw;
        if full_redraw || popup_only {
            self.popups.draw(&mut self.canvas, &mut self.ctx.text);
        }
        let settings_only = std::mem::take(&mut self.settings_to_draw) && !full_redraw;
        if full_redraw || settings_only {
            self.settings.draw(&mut self.canvas, &mut self.ctx.text);
        }
        let status_only = !full_redraw && self.status_wants_redraw();
        if status_only {
            self.draw_status();
        }
        let painted = std::mem::take(&mut self.painted);
        let refresh = match (page_turned, full_redraw || status_only || painted || popup_only || settings_only) {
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

    fn status_center(&self) -> Point {
        match &self.route {
            Route::Board(_) => BoardView::status_center(),
            _ => StatusBar::default_center(),
        }
    }

    fn draw_status(&mut self) {
        let center = self.status_center();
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
