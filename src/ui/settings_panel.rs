//! The settings panel, opened by tapping the clock and battery at the top of
//! any screen: Wi-Fi (on/off, networks, joining one with a password typed on
//! an on-screen keyboard), how soon the tablet sleeps, which AI answers,
//! whether a computer may send files (and the address and code for that), and the battery,
//! storage, Tailscale and software details the stock app's settings show.
//!
//! Like the permission popups it sits over whatever is open; ✕ or a tap
//! outside closes it. Its layout is fixed, so a list of networks that grows or
//! shrinks never leaves pieces behind on the e-ink screen.

use super::keyboard::{Keyboard, Typed};
use super::theme::*;
use super::widgets::{hline, icon_button, popover, text_button};
use crate::ai::provider::{self, Provider};
use crate::device_settings::{sleep_label, DeviceSettings, SLEEP_CHOICES};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::input::{InputEvent, Phase};
use crate::system_info::SystemInfo;
use crate::wifi::{Command, Connection, Network, Wifi, WifiState, SIGNAL_BARS};
use std::sync::mpsc::Receiver;

const CARD_WIDTH: f32 = 1180.0;
const CARD_TOP: f32 = 90.0;
const PADDING: f32 = 36.0;
const HEADER_HEIGHT: f32 = 80.0;
const CLOSE_BUTTON_SIZE: f32 = 80.0;
const GAP: f32 = 18.0;
const ROW_HEIGHT: f32 = 84.0;
const LINE_HEIGHT: f32 = 48.0;
const INFO_ROW_HEIGHT: f32 = 56.0;
const INFO_LABEL_WIDTH: f32 = 220.0;
const SMALL_BUTTON_WIDTH: f32 = 170.0;
/// Rows kept for networks whether or not there are that many, so the card never changes size.
const NETWORK_ROWS: usize = 6;
const SIGNAL_WIDTH: f32 = 44.0;
const SIGNAL_HEIGHT: f32 = 30.0;
const SIGNAL_BAR_GAP: f32 = 4.0;
const LOCK_WIDTH: f32 = 22.0;
const LOCK_HEIGHT: f32 = 26.0;
const TAG_WIDTH: f32 = 170.0;
const KEYBOARD_HEIGHT: f32 = 540.0;
const PASSWORD_INSET: f32 = 20.0;
const HIDDEN_CHARACTER: &str = "•";

const TITLE: &str = "Settings";
const WIFI_LABEL: &str = "Wi-Fi";
const SLEEP_LABEL: &str = "Sleep after";
const FILES_LABEL: &str = "Files from a computer";
const FILES_OFF_NOTE: &str = "Turn on to drop files here from any computer's browser";
const USB_ADDRESS: &str = "10.11.99.1";
const AI_LABEL: &str = "AI notes use";
const SCAN_LABEL: &str = "Scan";
const SCANNING_LABEL: &str = "Looking for networks…";
const NO_NETWORKS_LABEL: &str = "Tap Scan to look for networks";
const JOIN_LABEL: &str = "Join";
const CANCEL_LABEL: &str = "Cancel";

#[derive(Debug, Clone, PartialEq)]
enum Page {
    Main,
    /// Typing the password for a network.
    Password { ssid: String },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Outside,
    Card,
    Close,
    WifiToggle,
    Scan,
    Network(usize),
    Sleep(usize),
    Ai(usize),
    FilesToggle,
    ShowPassword,
    Join,
    Cancel,
    Keyboard,
}

pub enum SettingsInput {
    /// The panel is closed: let the screen have the event.
    NotOpen,
    /// Taken by the panel, nothing to redraw.
    Consumed,
    /// The panel closed: redraw the screen under it.
    Closed,
    /// Draw the whole panel again.
    Repaint,
    /// The panel drew part of itself already (typing): just show it.
    Painted,
}

pub struct SettingsPanel {
    open: bool,
    page: Page,
    wifi: Wifi,
    /// The Wi-Fi state the panel last drew, to redraw only on a visible change.
    shown_wifi: Option<WifiState>,
    info: SystemInfo,
    info_arriving: Option<Receiver<SystemInfo>>,
    settings: DeviceSettings,
    /// The AI buttons, and which service is in use; read when the panel opens.
    ai_choices: Vec<Provider>,
    ai: Option<Provider>,
    pressed: Option<Target>,
    keyboard: Keyboard,
    password: String,
    show_password: bool,
}

impl SettingsPanel {
    pub fn new() -> Self {
        Self {
            open: false,
            page: Page::Main,
            wifi: Wifi::start(),
            shown_wifi: None,
            info: SystemInfo::default(),
            info_arriving: None,
            settings: DeviceSettings::load(),
            ai_choices: Vec::new(),
            ai: None,
            pressed: None,
            keyboard: Keyboard::new(password_layout().keyboard),
            password: String::new(),
            show_password: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn settings(&self) -> &DeviceSettings {
        &self.settings
    }

    /// Opens on the main page and starts reading the details and scanning.
    pub fn open(&mut self) {
        self.open = true;
        self.page = Page::Main;
        self.pressed = None;
        self.read_ai_choices();
        self.wifi.send(Command::Refresh);
        self.wifi.send(Command::Scan);
        let (sender, receiver) = std::sync::mpsc::channel();
        self.info_arriving = Some(receiver);
        let spawned = std::thread::Builder::new().name("system-info".into()).spawn(move || {
            // The panel may have closed meanwhile; then nobody is listening.
            let _ = sender.send(SystemInfo::read());
        });
        if let Err(error) = spawned {
            eprintln!("marginalia: could not read the system details: {error}");
        }
    }

    /// The owner's plans, then one button for the services with an API key: the
    /// one in use, else the first. Tapping it while in use moves to the next.
    fn read_ai_choices(&mut self) {
        self.ai = provider::current();
        let with_key = provider::with_key();
        let keyed = self.ai.filter(|current| with_key.contains(current)).or_else(|| with_key.first().copied());
        self.ai_choices = provider::PLANS.into_iter().chain(keyed).collect();
    }

    fn choose_ai(&mut self, index: usize) {
        let Some(&tapped) = self.ai_choices.get(index) else { return };
        let with_key = provider::with_key();
        let next = match with_key.iter().position(|&p| p == tapped) {
            Some(position) if self.ai == Some(tapped) => with_key[(position + 1) % with_key.len()],
            _ => tapped,
        };
        provider::remember(next);
        self.read_ai_choices();
    }

    /// Each time it is switched on it gets a new code, which shuts out browsers let in before.
    fn toggle_files_page(&mut self) {
        self.settings.files_page = match self.settings.files_page {
            Some(_) => None,
            None => match crate::web::Access::new() {
                Ok(access) => Some(access),
                Err(error) => {
                    eprintln!("marginalia: could not make a code for the files page: {error}");
                    None
                }
            },
        };
        self.settings.save();
    }

    /// The password page for `ssid`, as tapping a new secured network opens it.
    pub fn show_password_page(&mut self, ssid: &str) {
        self.page = Page::Password { ssid: ssid.to_owned() };
        self.password.clear();
        self.show_password = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.password.clear();
    }

    /// True when something on the open panel changed and it should be drawn again.
    pub fn poll(&mut self) -> bool {
        if !self.open {
            return false;
        }
        let mut changed = false;
        if let Some(info) = self.info_arriving.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            self.info = info;
            self.info_arriving = None;
            changed = true;
        }
        if self.page == Page::Main && self.shown_wifi.as_ref() != Some(&self.wifi.state()) {
            changed = true;
        }
        changed
    }

    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) {
        if !self.open {
            return;
        }
        match self.page.clone() {
            Page::Main => self.draw_main(canvas, text),
            Page::Password { ssid } => self.draw_password(canvas, text, &ssid),
        }
    }

    fn draw_main(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let layout = main_layout();
        let wifi = self.wifi.state();
        popover(canvas, layout.card);
        draw_header(canvas, text, layout.card, TITLE);
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, layout.wifi_label, WIFI_LABEL, Gray::BLACK, Align::Left);
        let on = wifi.connection != Connection::Off;
        text_button(canvas, text, layout.scan, SCAN_LABEL, false);
        text_button(canvas, text, layout.wifi_toggle, if on { "On" } else { "Off" }, on);
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, layout.wifi_status, &describe(&wifi.connection), Gray::DARK, Align::Left);
        let joined = match &wifi.connection {
            Connection::Connected { ssid, .. } | Connection::Connecting(ssid) => Some(ssid.as_str()),
            _ => None,
        };
        for (index, row) in layout.networks.iter().enumerate() {
            hline(canvas, row.x, row.y, row.w, Gray::LIGHT);
            match wifi.networks.get(index) {
                Some(network) if on => draw_network(canvas, text, *row, network, joined == Some(network.ssid.as_str())),
                None if index == 0 && on => {
                    let note = if wifi.scanning { SCANNING_LABEL } else { NO_NETWORKS_LABEL };
                    text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, *row, note, Gray::MID, Align::Left);
                }
                _ => {}
            }
        }
        if let Some(problem) = &wifi.problem {
            text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, layout.problem, problem, Gray::BLACK, Align::Left);
        }
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, layout.sleep_label, SLEEP_LABEL, Gray::BLACK, Align::Left);
        for (rect, choice) in layout.sleep_choices.iter().zip(SLEEP_CHOICES) {
            text_button(canvas, text, *rect, &sleep_label(choice), choice == self.settings.sleep_after_minutes);
        }
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, layout.ai_label, AI_LABEL, Gray::BLACK, Align::Left);
        for (rect, &choice) in layout.ai_choices.iter().zip(&self.ai_choices) {
            text_button(canvas, text, *rect, choice.display_name(), self.ai == Some(choice));
        }
        text.draw_label(canvas, Face::SansBold, UI_FONT_PX, layout.files_label, FILES_LABEL, Gray::BLACK, Align::Left);
        let files_on = self.settings.files_page.is_some();
        text_button(canvas, text, layout.files_toggle, if files_on { "On" } else { "Off" }, files_on);
        let note = self.settings.files_page.as_ref().map_or(FILES_OFF_NOTE.to_owned(), |access| files_note(access, &wifi.connection));
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, layout.files_note, &note, if files_on { Gray::BLACK } else { Gray::DARK }, Align::Left);
        let details = [("Battery", &self.info.battery), ("Storage", &self.info.storage), ("Tailscale", &self.info.tailscale), ("Software", &self.info.software)];
        for (row, (label, value)) in layout.details.iter().zip(details) {
            let label_rect = Rect::new(row.x, row.y, INFO_LABEL_WIDTH, row.h);
            let value_rect = Rect::new(row.x + INFO_LABEL_WIDTH, row.y, row.w - INFO_LABEL_WIDTH, row.h);
            text.draw_label(canvas, Face::SansBold, SMALL_FONT_PX, label_rect, label, Gray::BLACK, Align::Left);
            let value = if value.is_empty() { "…" } else { value.as_str() };
            text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, value_rect, value, Gray::DARK, Align::Left);
        }
        canvas.mark_dirty(layout.card);
        self.shown_wifi = Some(wifi);
    }

    fn draw_password(&mut self, canvas: &mut Canvas, text: &mut TextRenderer, ssid: &str) {
        let layout = password_layout();
        popover(canvas, layout.card);
        draw_header(canvas, text, layout.card, &format!("Join {ssid}"));
        self.draw_password_field(canvas, text);
        text_button(canvas, text, layout.cancel, CANCEL_LABEL, false);
        text_button(canvas, text, layout.join, JOIN_LABEL, true);
        self.keyboard.draw(canvas, text);
        canvas.mark_dirty(layout.card);
    }

    fn draw_password_field(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let layout = password_layout();
        canvas.fill_rect(layout.field, Gray::WHITE);
        canvas.stroke_rounded_rect(layout.field, CORNER_RADIUS, Gray::BLACK, RULE_WIDTH);
        let shown = if self.show_password { self.password.clone() } else { HIDDEN_CHARACTER.repeat(self.password.chars().count()) };
        let typing = Rect::new(layout.field.x + PASSWORD_INSET, layout.field.y, layout.show.x - layout.field.x - 2.0 * PASSWORD_INSET, layout.field.h);
        let (shown, color) = if shown.is_empty() { ("Password".to_owned(), Gray::MID) } else { (shown, Gray::BLACK) };
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, typing, &shown, color, Align::Left);
        text_button(canvas, text, layout.show, if self.show_password { "Hide" } else { "Show" }, false);
        canvas.mark_dirty(layout.field);
    }

    /// While open the panel takes all pen and finger input. A tap (down and up
    /// on the same thing) acts; ✕ or a tap outside closes it.
    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas, text: &mut TextRenderer) -> SettingsInput {
        if !self.open {
            return SettingsInput::NotOpen;
        }
        let InputEvent::Pen { phase, pos, .. } = *event else { return SettingsInput::Consumed };
        let target = self.target_at(pos);
        match phase {
            Phase::Down => {
                self.pressed = Some(target);
                SettingsInput::Consumed
            }
            Phase::Move => SettingsInput::Consumed,
            Phase::Up if self.pressed.take() != Some(target) => SettingsInput::Consumed,
            Phase::Up => self.tap(target, pos, canvas, text),
        }
    }

    fn tap(&mut self, target: Target, pos: Point, canvas: &mut Canvas, text: &mut TextRenderer) -> SettingsInput {
        match target {
            Target::Card => SettingsInput::Consumed,
            Target::Outside if self.page != Page::Main => self.back_to_main(),
            Target::Close if self.page != Page::Main => self.back_to_main(),
            Target::Outside | Target::Close => {
                self.close();
                SettingsInput::Closed
            }
            Target::WifiToggle => {
                let on = self.wifi.state().connection != Connection::Off;
                self.wifi.send(Command::SetEnabled(!on));
                if !on {
                    self.wifi.send(Command::Scan);
                }
                SettingsInput::Consumed
            }
            Target::Scan => {
                self.wifi.send(Command::Scan);
                SettingsInput::Consumed
            }
            Target::Network(index) => {
                let Some(network) = self.wifi.state().networks.get(index).cloned() else { return SettingsInput::Consumed };
                if network.saved || !network.secured {
                    self.wifi.send(Command::Connect { ssid: network.ssid, password: None });
                    return SettingsInput::Consumed;
                }
                self.show_password_page(&network.ssid);
                SettingsInput::Repaint
            }
            Target::Sleep(index) => {
                self.settings.sleep_after_minutes = SLEEP_CHOICES[index];
                self.settings.save();
                SettingsInput::Repaint
            }
            Target::FilesToggle => {
                self.toggle_files_page();
                SettingsInput::Repaint
            }
            Target::Ai(index) => {
                self.choose_ai(index);
                SettingsInput::Repaint
            }
            Target::ShowPassword => {
                self.show_password = !self.show_password;
                self.draw_password_field(canvas, text);
                SettingsInput::Painted
            }
            Target::Join => {
                let Page::Password { ssid } = self.page.clone() else { return SettingsInput::Consumed };
                if self.password.is_empty() {
                    return SettingsInput::Consumed;
                }
                self.wifi.send(Command::Connect { ssid, password: Some(std::mem::take(&mut self.password)) });
                self.back_to_main()
            }
            Target::Cancel => self.back_to_main(),
            Target::Keyboard => match self.keyboard.press(pos, &mut self.password) {
                Typed::Text => {
                    self.draw_password_field(canvas, text);
                    SettingsInput::Painted
                }
                Typed::Keys => {
                    self.keyboard.draw(canvas, text);
                    SettingsInput::Painted
                }
                Typed::Nothing => SettingsInput::Consumed,
            },
        }
    }

    fn back_to_main(&mut self) -> SettingsInput {
        self.page = Page::Main;
        self.password.clear();
        SettingsInput::Repaint
    }

    fn target_at(&self, pos: Point) -> Target {
        let (card, close) = match self.page {
            Page::Main => (main_layout().card, close_button(main_layout().card)),
            Page::Password { .. } => (password_layout().card, close_button(password_layout().card)),
        };
        if !card.contains(pos) {
            return Target::Outside;
        }
        if close.contains(pos) {
            return Target::Close;
        }
        match self.page {
            Page::Main => {
                let layout = main_layout();
                if layout.wifi_toggle.contains(pos) {
                    return Target::WifiToggle;
                }
                if layout.scan.contains(pos) {
                    return Target::Scan;
                }
                if let Some(index) = layout.networks.iter().position(|row| row.contains(pos)) {
                    return Target::Network(index);
                }
                if layout.files_toggle.contains(pos) {
                    return Target::FilesToggle;
                }
                if let Some(index) = layout.ai_choices.iter().take(self.ai_choices.len()).position(|rect| rect.contains(pos)) {
                    return Target::Ai(index);
                }
                layout.sleep_choices.iter().position(|rect| rect.contains(pos)).map_or(Target::Card, Target::Sleep)
            }
            Page::Password { .. } => {
                let layout = password_layout();
                let targets = [(layout.show, Target::ShowPassword), (layout.join, Target::Join), (layout.cancel, Target::Cancel), (layout.keyboard, Target::Keyboard)];
                targets.into_iter().find(|(rect, _)| rect.contains(pos)).map_or(Target::Card, |(_, target)| target)
            }
        }
    }
}

/// "Open 192.168.1.23:8080 in a browser · code 123 456"; the address over the cable without Wi-Fi.
fn files_note(access: &crate::web::Access, connection: &Connection) -> String {
    let address = match connection {
        Connection::Connected { address: Some(address), .. } => address,
        _ => USB_ADDRESS,
    };
    let (first, second) = access.code.split_at(access.code.len() / 2);
    format!("Open http://{address}:{} in a browser  ·  code {first} {second}", crate::web::PORT)
}

fn describe(connection: &Connection) -> String {
    match connection {
        Connection::Off => "Wi-Fi is off".into(),
        Connection::Disconnected => "Not connected".into(),
        Connection::Connecting(ssid) => format!("Connecting to {ssid}…"),
        Connection::Connected { ssid, address: Some(address) } => format!("Connected to {ssid} · {address}"),
        Connection::Connected { ssid, address: None } => format!("Connected to {ssid}"),
    }
}

fn close_button(card: Rect) -> Rect {
    Rect::new(card.right() - PADDING - CLOSE_BUTTON_SIZE, card.y + PADDING, CLOSE_BUTTON_SIZE, CLOSE_BUTTON_SIZE)
}

fn draw_header(canvas: &mut Canvas, text: &mut TextRenderer, card: Rect, title: &str) {
    let close = close_button(card);
    let title_rect = Rect::new(card.x + PADDING, card.y + PADDING, close.x - GAP - card.x - PADDING, HEADER_HEIGHT);
    text.draw_label(canvas, Face::SansBold, TITLE_FONT_PX, title_rect, title, Gray::BLACK, Align::Left);
    icon_button(canvas, close, Icon::Close, false);
}

/// A network's row: its name, then "Connected" or "Saved", a lock if it needs
/// a password, and its signal as bars.
fn draw_network(canvas: &mut Canvas, text: &mut TextRenderer, row: Rect, network: &Network, joined: bool) {
    let signal = Rect::new(row.right() - SIGNAL_WIDTH, row.center().y - SIGNAL_HEIGHT / 2.0, SIGNAL_WIDTH, SIGNAL_HEIGHT);
    draw_signal(canvas, signal, network.bars());
    let lock = Rect::new(signal.x - GAP - LOCK_WIDTH, row.center().y - LOCK_HEIGHT / 2.0, LOCK_WIDTH, LOCK_HEIGHT);
    if network.secured {
        draw_lock(canvas, lock);
    }
    let tag = Rect::new(lock.x - GAP - TAG_WIDTH, row.y, TAG_WIDTH, row.h);
    let tag_text = if joined { "Connected" } else if network.saved { "Saved" } else { "" };
    text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, tag, tag_text, Gray::DARK, Align::Right);
    let face = if joined { Face::SansBold } else { Face::SansRegular };
    text.draw_label(canvas, face, UI_FONT_PX, Rect::new(row.x, row.y, tag.x - GAP - row.x, row.h), &network.ssid, Gray::BLACK, Align::Left);
}

/// Rising bars, `lit` of them filled.
fn draw_signal(canvas: &mut Canvas, area: Rect, lit: u8) {
    let bars = f32::from(SIGNAL_BARS);
    let width = (area.w - SIGNAL_BAR_GAP * (bars - 1.0)) / bars;
    for bar in 0..SIGNAL_BARS {
        let height = area.h * f32::from(bar + 1) / bars;
        let rect = Rect::new(area.x + f32::from(bar) * (width + SIGNAL_BAR_GAP), area.bottom() - height, width, height);
        if bar < lit {
            canvas.fill_rect(rect, Gray::BLACK);
        } else {
            canvas.stroke_rect(rect, Gray::MID, RULE_WIDTH);
        }
    }
}

/// A padlock: a body with a shackle above it.
fn draw_lock(canvas: &mut Canvas, area: Rect) {
    let body = Rect::new(area.x, area.y + area.h * 0.45, area.w, area.h * 0.55);
    canvas.fill_rect(body, Gray::BLACK);
    let shackle = Rect::new(area.x + area.w * 0.2, area.y, area.w * 0.6, area.h * 0.7);
    canvas.stroke_ellipse(shackle, Gray::BLACK, RULE_WIDTH * 1.5);
}

struct MainLayout {
    card: Rect,
    wifi_label: Rect,
    wifi_toggle: Rect,
    scan: Rect,
    wifi_status: Rect,
    networks: Vec<Rect>,
    problem: Rect,
    sleep_label: Rect,
    sleep_choices: Vec<Rect>,
    ai_label: Rect,
    ai_choices: Vec<Rect>,
    files_label: Rect,
    files_toggle: Rect,
    files_note: Rect,
    details: Vec<Rect>,
}

fn card_x() -> f32 {
    (crate::config::SCREEN_WIDTH as f32 - CARD_WIDTH) / 2.0
}

fn main_layout() -> MainLayout {
    const DETAIL_ROWS: usize = 4;
    let x = card_x() + PADDING;
    let width = CARD_WIDTH - 2.0 * PADDING;
    let mut y = CARD_TOP + PADDING + HEADER_HEIGHT + GAP;
    let wifi_label = Rect::new(x, y, width / 2.0, ROW_HEIGHT);
    let wifi_toggle = Rect::new(x + width - SMALL_BUTTON_WIDTH, y, SMALL_BUTTON_WIDTH, ROW_HEIGHT);
    let scan = Rect::new(wifi_toggle.x - GAP - SMALL_BUTTON_WIDTH, y, SMALL_BUTTON_WIDTH, ROW_HEIGHT);
    y += ROW_HEIGHT;
    let wifi_status = Rect::new(x, y, width, LINE_HEIGHT);
    y += LINE_HEIGHT;
    let networks = (0..NETWORK_ROWS)
        .map(|_| {
            let row = Rect::new(x, y, width, ROW_HEIGHT);
            y += ROW_HEIGHT;
            row
        })
        .collect();
    let problem = Rect::new(x, y, width, LINE_HEIGHT);
    y += LINE_HEIGHT + GAP;
    let sleep_label = Rect::new(x, y, width, LINE_HEIGHT);
    y += LINE_HEIGHT;
    let choice_row = |count: usize, y: f32| -> Vec<Rect> {
        let choice_width = (width - GAP * (count as f32 - 1.0)) / count as f32;
        (0..count).map(|index| Rect::new(x + index as f32 * (choice_width + GAP), y, choice_width, ROW_HEIGHT)).collect()
    };
    let sleep_choices = choice_row(SLEEP_CHOICES.len(), y);
    y += ROW_HEIGHT + GAP;
    let ai_label = Rect::new(x, y, width, LINE_HEIGHT);
    y += LINE_HEIGHT;
    let ai_choices = choice_row(provider::PLANS.len() + 1, y);
    y += ROW_HEIGHT + GAP * 2.0;
    let files_label = Rect::new(x, y, width - SMALL_BUTTON_WIDTH - GAP, ROW_HEIGHT);
    let files_toggle = Rect::new(x + width - SMALL_BUTTON_WIDTH, y, SMALL_BUTTON_WIDTH, ROW_HEIGHT);
    y += ROW_HEIGHT;
    let files_note = Rect::new(x, y, width, LINE_HEIGHT);
    y += LINE_HEIGHT + GAP;
    let details = (0..DETAIL_ROWS)
        .map(|_| {
            let row = Rect::new(x, y, width, INFO_ROW_HEIGHT);
            y += INFO_ROW_HEIGHT;
            row
        })
        .collect();
    y += PADDING;
    MainLayout { card: Rect::new(card_x(), CARD_TOP, CARD_WIDTH, y - CARD_TOP), wifi_label, wifi_toggle, scan, wifi_status, networks, problem, sleep_label, sleep_choices, ai_label, ai_choices, files_label, files_toggle, files_note, details }
}

struct PasswordLayout {
    card: Rect,
    field: Rect,
    show: Rect,
    cancel: Rect,
    join: Rect,
    keyboard: Rect,
}

fn password_layout() -> PasswordLayout {
    let x = card_x() + PADDING;
    let width = CARD_WIDTH - 2.0 * PADDING;
    let mut y = CARD_TOP + PADDING + HEADER_HEIGHT + GAP;
    let field = Rect::new(x, y, width, ROW_HEIGHT);
    let show = Rect::new(field.right() - SMALL_BUTTON_WIDTH - PASSWORD_INSET / 2.0, field.y + PASSWORD_INSET / 2.0, SMALL_BUTTON_WIDTH, field.h - PASSWORD_INSET);
    y += ROW_HEIGHT + GAP;
    let join = Rect::new(x + width - SMALL_BUTTON_WIDTH * 1.5, y, SMALL_BUTTON_WIDTH * 1.5, ROW_HEIGHT);
    let cancel = Rect::new(join.x - GAP - SMALL_BUTTON_WIDTH * 1.5, y, SMALL_BUTTON_WIDTH * 1.5, ROW_HEIGHT);
    y += ROW_HEIGHT + GAP * 2.0;
    let keyboard = Rect::new(x, y, width, KEYBOARD_HEIGHT);
    debug_assert!(y + KEYBOARD_HEIGHT + PADDING <= main_layout().card.bottom(), "the password page fits in the main page's card");
    // The same card as the main page, so switching pages covers it exactly.
    PasswordLayout { card: main_layout().card, field, show, cancel, join, keyboard }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_fits_on_the_screen() {
        let screen = crate::config::SCREEN_HEIGHT as f32;
        assert!(main_layout().card.bottom() < screen, "main page: {}", main_layout().card.bottom());
        assert!(password_layout().card.bottom() < screen);
    }
}
