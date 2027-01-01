//! The quick menu: opened from anywhere with a three-finger swipe down (M in the
//! emulator). It is the way home, the way back to the stock interface, and where
//! the AI service is switched.

use super::widgets::{draw_menu, menu_rows};
use super::Action;
use crate::ai::provider;
use crate::config::SCREEN_WIDTH;
use crate::geometry::{Point, Rect};
use crate::gfx::{Canvas, TextRenderer};

const MENU_WIDTH: f32 = 620.0;
const MENU_TOP: f32 = 160.0;
const ROW_HEIGHT: f32 = 110.0;
pub const TOUR_LABEL: &str = "Show the tour";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Home,
    TabletMode,
    SwitchAi,
    Tour,
    Exit,
    Close,
}

const CHOICES: [Choice; 6] = [Choice::Home, Choice::TabletMode, Choice::SwitchAi, Choice::Tour, Choice::Exit, Choice::Close];

fn label(choice: Choice) -> String {
    match choice {
        Choice::Home => "Home".into(),
        Choice::TabletMode => "Tablet mode".into(),
        Choice::SwitchAi => match provider::current() {
            Some(current) => format!("AI: {}  (tap to switch)", current.display_name()),
            None => "AI: no key set up".into(),
        },
        Choice::Tour => TOUR_LABEL.into(),
        Choice::Exit => "Exit to reMarkable".into(),
        Choice::Close => "Close menu".into(),
    }
}

/// What the app should do after a press in the menu.
pub enum MenuResult {
    /// Close the menu and carry out the action.
    Close(Action),
    /// Something in the menu changed; keep it open and redraw it.
    Stay,
}

fn rows() -> Vec<Rect> {
    let origin = Point::new((SCREEN_WIDTH as f32 - MENU_WIDTH) / 2.0, MENU_TOP);
    menu_rows(origin, MENU_WIDTH, CHOICES.len(), ROW_HEIGHT)
}

pub fn draw(canvas: &mut Canvas, text: &mut TextRenderer) {
    let labels: Vec<String> = CHOICES.into_iter().map(label).collect();
    draw_menu(canvas, text, &rows(), &labels, None);
}

/// What a press at `pos` does. A press outside the menu closes it.
pub fn press(pos: Point) -> MenuResult {
    let choice = rows().iter().position(|row| row.contains(pos)).map(|i| CHOICES[i]);
    match choice {
        Some(Choice::Home) => MenuResult::Close(Action::Home),
        Some(Choice::TabletMode) => MenuResult::Close(Action::EnterTabletMode),
        Some(Choice::SwitchAi) => {
            provider::switch_to_next();
            MenuResult::Stay
        }
        Some(Choice::Tour) => MenuResult::Close(Action::ShowTour),
        Some(Choice::Exit) => MenuResult::Close(Action::Exit),
        Some(Choice::Close) | None => MenuResult::Close(Action::Redraw),
    }
}
