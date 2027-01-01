//! The welcome tour: a few pages on what Marginalia does and the gestures that
//! can't be guessed. Shown once, on the first start, and again from the quick
//! menu. Its first page is for trying the pen.

use super::theme::*;
use super::widgets::{draw_menu, hline, menu_rows, text_button};
use super::Action;
use crate::config::{welcome_tour_seen_file, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::{draw_icon, Icon};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::input::{InputEvent, Key, PenEnd, Phase, SwipeDirection};

const SIDE_MARGIN: f32 = 110.0;
const CONTENT_WIDTH: f32 = SCREEN_WIDTH as f32 - 2.0 * SIDE_MARGIN;
const PICTURE: Rect = Rect { x: SIDE_MARGIN, y: 190.0, w: CONTENT_WIDTH, h: 800.0 };
const TITLE_TOP: f32 = 1050.0;
const TITLE_PX: f32 = 68.0;
const SUMMARY_TOP: f32 = 1160.0;
const SUMMARY_PX: f32 = 36.0;
const SUMMARY_HEIGHT: f32 = 130.0;
const TIPS_TOP: f32 = 1310.0;
const TIP_HEIGHT: f32 = 104.0;
const TIP_ICON_SIZE: f32 = 56.0;
const TIP_GAP: f32 = 32.0;
const TIP_PX: f32 = 32.0;
const BUTTON_TOP: f32 = 1710.0;
const BUTTON_WIDTH: f32 = 280.0;
const BUTTON_HEIGHT: f32 = 96.0;
const SKIP: Rect = Rect { x: SCREEN_WIDTH as f32 - SIDE_MARGIN - 160.0, y: 70.0, w: 160.0, h: 80.0 };
const DOT_RADIUS: f32 = 9.0;
const DOT_SPACING: f32 = 44.0;
const PICTURE_LINE: f32 = 4.0;
const HAND_LINE: f32 = 6.0;
/// The try-it ink, from the lightest touch to the hardest.
const INK_WIDTH: (f32, f32) = (3.0, 7.0);
const OPAQUE: u8 = 255;

struct Tip {
    icon: Icon,
    text: &'static str,
}

struct Page {
    title: &'static str,
    summary: &'static str,
    tips: [Tip; 3],
    picture: fn(&mut Canvas, &mut TextRenderer),
}

const PAGES: [Page; 5] = [
    Page {
        title: "Write anywhere",
        summary: "Notebooks, books and PDFs all take ink. Try it in the box above.",
        tips: [
            Tip { icon: Icon::Plus, text: "Tap + on the home screen for a new notebook or quick note." },
            Tip { icon: Icon::Eraser, text: "Erase with the eraser tool, or the back of a Marker Plus." },
            Tip { icon: Icon::Lasso, text: "Draw a loop with the lasso to move or copy ink." },
        ],
        picture: draw_writing_space,
    },
    Page {
        title: "Read, and answer back",
        summary: "Books keep their own look, and your notes stay beside the words.",
        tips: [
            Tip { icon: Icon::Page, text: "Tap a bottom corner, or swipe, to turn the page." },
            Tip { icon: Icon::TextSize, text: "Tap the page number for themes, text size and contents." },
            Tip { icon: Icon::Magnifier, text: "Small print? Pinch a PDF to zoom in, or open the magnifier." },
        ],
        picture: draw_book_page,
    },
    Page {
        title: "Circle it, ask AI",
        summary: "Stuck on a passage or a problem? Ask by hand, on the page.",
        tips: [
            Tip { icon: Icon::Lasso, text: "In a book, tap the lasso by the page number and circle it." },
            Tip { icon: Icon::Pen, text: "Write your question, then tap “To AI”." },
            Tip { icon: Icon::Sparkle, text: "The answer opens below the page. Needs an AI key, set up once." },
        ],
        picture: draw_question,
    },
    Page {
        title: "Better with a computer",
        summary: "Share a whiteboard live, and send over things to read.",
        tips: [
            Tip { icon: Icon::Pen, text: "Tap +, then Board: write on either, see it on both." },
            Tip { icon: Icon::Book, text: "Add books from a browser: Settings, Files from a computer." },
            Tip { icon: Icon::Robot, text: "Web articles and AI agents’ replies get their own folders." },
        ],
        picture: draw_shared_board,
    },
    Page {
        title: "Find your way",
        summary: "One gesture works everywhere: swipe down with three fingers.",
        tips: [
            Tip { icon: Icon::Menu, text: "The menu has Home, the way back to reMarkable, and this tour." },
            Tip { icon: Icon::Clock, text: "Tap the clock for Wi-Fi, sleep and other settings." },
            Tip { icon: Icon::Magnifier, text: "On the home screen, search finds anything by name." },
        ],
        picture: draw_menu_gesture,
    },
];
/// The page whose picture is a space to write in.
const WRITING_PAGE: usize = 0;

pub struct WelcomeTour {
    page: usize,
    /// What was written in the try-it box, each point with its pressure.
    strokes: Vec<Vec<(Point, f32)>>,
    writing: bool,
}

/// Whether the tour still has to be shown on this tablet.
pub fn is_due() -> bool {
    !welcome_tour_seen_file().exists()
}

/// Remembers that the tour was seen, so it doesn't come up by itself again.
pub fn mark_seen() {
    if let Err(error) = std::fs::write(welcome_tour_seen_file(), "") {
        eprintln!("marginalia: could not remember that the tour was seen: {error}");
    }
}

fn next_button() -> Rect {
    Rect::new(SCREEN_WIDTH as f32 - SIDE_MARGIN - BUTTON_WIDTH, BUTTON_TOP, BUTTON_WIDTH, BUTTON_HEIGHT)
}

fn back_button() -> Rect {
    Rect::new(SIDE_MARGIN, BUTTON_TOP, BUTTON_WIDTH, BUTTON_HEIGHT)
}

impl WelcomeTour {
    pub fn new() -> Self {
        Self { page: 0, strokes: Vec::new(), writing: false }
    }

    pub fn handle(&mut self, event: &InputEvent, canvas: &mut Canvas) -> Action {
        match *event {
            InputEvent::Pen { phase, pos, pressure, end } => self.pen(phase, pos, pressure, end, canvas),
            InputEvent::Swipe { direction: SwipeDirection::Forward } | InputEvent::Key(Key::Right) => self.forward(),
            InputEvent::Swipe { direction: SwipeDirection::Backward } | InputEvent::Key(Key::Left) => self.backward(),
            InputEvent::Key(Key::Escape) => finish(),
            _ => Action::None,
        }
    }

    fn pen(&mut self, phase: Phase, pos: Point, pressure: f32, end: PenEnd, canvas: &mut Canvas) -> Action {
        match phase {
            Phase::Down if next_button().contains(pos) => return self.forward(),
            Phase::Down if back_button().contains(pos) => return self.backward(),
            Phase::Down if SKIP.contains(pos) && !self.is_last_page() => return finish(),
            Phase::Down if self.page == WRITING_PAGE && PICTURE.contains(pos) => match end {
                PenEnd::Tip => {
                    self.writing = true;
                    self.strokes.push(vec![(pos, pressure)]);
                }
                // One touch of the eraser clears the whole box.
                PenEnd::Eraser if !self.strokes.is_empty() => {
                    self.strokes.clear();
                    return Action::Redraw;
                }
                _ => {}
            },
            Phase::Move if self.writing && PICTURE.contains(pos) => {
                if let Some(stroke) = self.strokes.last_mut() {
                    let last = stroke.last().map_or(pos, |(point, _)| *point);
                    draw_ink(canvas, last, pos, pressure);
                    stroke.push((pos, pressure));
                }
            }
            Phase::Up => self.writing = false,
            _ => {}
        }
        Action::None
    }

    fn is_last_page(&self) -> bool {
        self.page + 1 == PAGES.len()
    }

    fn forward(&mut self) -> Action {
        if self.is_last_page() {
            return finish();
        }
        self.page += 1;
        Action::TurnedPage
    }

    fn backward(&mut self) -> Action {
        if self.page == 0 {
            return Action::None;
        }
        self.page -= 1;
        Action::TurnedPage
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let page = &PAGES[self.page];
        canvas.clear(Gray::WHITE);
        if !self.is_last_page() {
            text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, SKIP, "Skip", Gray::DARK, Align::Right);
        }
        canvas.stroke_rounded_rect(PICTURE, CORNER_RADIUS, Gray::MID, RULE_WIDTH);
        if self.page != WRITING_PAGE || self.strokes.is_empty() {
            (page.picture)(canvas, text);
        }
        if self.page == WRITING_PAGE {
            for pair in self.strokes.iter().flat_map(|stroke| stroke.windows(2)) {
                draw_ink(canvas, pair[0].0, pair[1].0, pair[1].1);
            }
        }

        text.draw_label(canvas, Face::SerifBold, TITLE_PX, Rect::new(SIDE_MARGIN, TITLE_TOP, CONTENT_WIDTH, TITLE_PX * 1.3), page.title, Gray::BLACK, Align::Left);
        text.draw_paragraph(canvas, Face::SansRegular, SUMMARY_PX, Rect::new(SIDE_MARGIN, SUMMARY_TOP, CONTENT_WIDTH, SUMMARY_HEIGHT), page.summary, Gray::DARK);
        for (index, tip) in page.tips.iter().enumerate() {
            let row = Rect::new(SIDE_MARGIN, TIPS_TOP + index as f32 * TIP_HEIGHT, CONTENT_WIDTH, TIP_HEIGHT);
            hline(canvas, row.x, row.y, row.w, Gray::LIGHT);
            draw_icon(canvas, tip.icon, Rect::new(row.x, row.center().y - TIP_ICON_SIZE / 2.0, TIP_ICON_SIZE, TIP_ICON_SIZE), Gray::BLACK);
            let beside_icon = TIP_ICON_SIZE + TIP_GAP;
            text.draw_label(canvas, Face::SansRegular, TIP_PX, Rect::new(row.x + beside_icon, row.y, row.w - beside_icon, row.h), tip.text, Gray::BLACK, Align::Left);
        }
        self.draw_navigation(canvas, text);
    }

    fn draw_navigation(&self, canvas: &mut Canvas, text: &mut TextRenderer) {
        if self.page > 0 {
            text_button(canvas, text, back_button(), "Back", false);
        }
        text_button(canvas, text, next_button(), if self.is_last_page() { "Get started" } else { "Next" }, true);
        let first = SCREEN_WIDTH as f32 / 2.0 - DOT_SPACING * (PAGES.len() - 1) as f32 / 2.0;
        for index in 0..PAGES.len() {
            let center = Point::new(first + index as f32 * DOT_SPACING, next_button().center().y);
            canvas.fill_circle(center, DOT_RADIUS, if index == self.page { Gray::BLACK } else { Gray::LIGHT });
        }
    }
}

fn finish() -> Action {
    mark_seen();
    Action::Home
}

fn draw_ink(canvas: &mut Canvas, from: Point, to: Point, pressure: f32) {
    let width = INK_WIDTH.0 + (INK_WIDTH.1 - INK_WIDTH.0) * pressure.clamp(0.0, 1.0);
    canvas.ink_segment(from, to, width, Gray::BLACK, OPAQUE, true);
}

// ----- pictures -----------------------------------------------------------

/// A place on the picture, as shares of its width and height.
fn at(x: f32, y: f32) -> Point {
    within(PICTURE, x, y)
}

fn within(area: Rect, x: f32, y: f32) -> Point {
    Point::new(area.x + x * area.w, area.y + y * area.h)
}

/// A line that wavers a little, as if drawn by hand.
fn hand_line(canvas: &mut Canvas, from: Point, to: Point) {
    const STEPS: usize = 24;
    const WAVER: f32 = 3.0;
    let points: Vec<Point> = (0..=STEPS)
        .map(|step| {
            let along = step as f32 / STEPS as f32;
            let waver = WAVER * (along * 9.0).sin();
            Point::new(from.x + (to.x - from.x) * along, from.y + (to.y - from.y) * along + waver)
        })
        .collect();
    canvas.polyline(&points, Gray::BLACK, HAND_LINE, OPAQUE);
}

fn ellipse_points(area: Rect) -> Vec<Point> {
    const STEPS: usize = 72;
    (0..=STEPS)
        .map(|step| {
            let angle = step as f32 / STEPS as f32 * std::f32::consts::TAU;
            within(area, 0.5 + 0.5 * angle.cos(), 0.5 + 0.5 * angle.sin())
        })
        .collect()
}

/// An arrow with its head at `to`.
fn arrow(canvas: &mut Canvas, from: Point, to: Point, color: Gray) {
    const HEAD: f32 = 22.0;
    let length = from.distance_to(to).max(1.0);
    let (dx, dy) = ((to.x - from.x) / length * HEAD, (to.y - from.y) / length * HEAD);
    canvas.polyline(&[from, to], color, PICTURE_LINE, OPAQUE);
    let sides = [Point::new(to.x - dx - dy, to.y - dy + dx), to, Point::new(to.x - dx + dy, to.y - dy - dx)];
    canvas.polyline(&sides, color, PICTURE_LINE, OPAQUE);
}

fn draw_writing_space(canvas: &mut Canvas, text: &mut TextRenderer) {
    const RULES: usize = 7;
    for rule in 1..=RULES {
        let y = at(0.0, rule as f32 / (RULES + 1) as f32).y;
        hline(canvas, PICTURE.x + 60.0, y, PICTURE.w - 120.0, Gray::FAINT);
    }
    text.draw_label(canvas, Face::SerifItalic, 48.0, PICTURE, "Write something here", Gray::MID, Align::Center);
}

fn draw_book_page(canvas: &mut Canvas, text: &mut TextRenderer) {
    const BODY_PX: f32 = 38.0;
    const LINE: f32 = 58.0;
    let left = at(0.1, 0.0).x;
    let width = PICTURE.w * 0.62;
    let center = |y: f32, height: f32| Rect::new(PICTURE.x, at(0.0, y).y, PICTURE.w, height);
    text.draw_label(canvas, Face::ClassicBold, 30.0, center(0.07, 40.0), "CHAPTER ONE", Gray::BLACK, Align::Center);
    text.draw_label(canvas, Face::ClassicBoldItalic, 56.0, center(0.13, 72.0), "The Quiet Archive", Gray::BLACK, Align::Center);
    let lines = ["The archive kept its quiet the way", "a lake keeps its cold, deep down and", "all year round. The cataloguer worked", "slowly, because a misplaced book", "was a lost one. Every shelf had a", "smell of its own: dust, cedar, rain,", "and something like oranges."];
    let top = at(0.0, 0.33).y;
    for (index, line) in lines.iter().enumerate() {
        text.draw(canvas, Face::Classic, BODY_PX, left, top + index as f32 * LINE, line, Gray::BLACK);
    }
    // Underlined by hand, with a note in the margin.
    let underlined = top + 3.0 * LINE + 12.0;
    hand_line(canvas, Point::new(left + 100.0, underlined), Point::new(left + width * 0.72, underlined + 2.0));
    let note = Point::new(at(0.86, 0.0).x, top + 2.6 * LINE);
    arrow(canvas, Point::new(note.x - 60.0, note.y + 10.0), Point::new(left + width * 0.78, underlined - 10.0), Gray::BLACK);
    let star: Vec<Point> = [(0.0, -1.0), (0.59, 0.81), (-0.95, -0.31), (0.95, -0.31), (-0.59, 0.81), (0.0, -1.0)].iter().map(|(x, y)| Point::new(note.x + x * 42.0, note.y + y * 42.0)).collect();
    canvas.polyline(&star, Gray::BLACK, HAND_LINE, OPAQUE);
    // The corners that turn the page.
    const FOLD: f32 = 62.0;
    let inset = CORNER_RADIUS;
    for (corner, inward) in [(Point::new(PICTURE.x + inset, PICTURE.bottom() - inset), FOLD), (Point::new(PICTURE.right() - inset, PICTURE.bottom() - inset), -FOLD)] {
        canvas.fill_polygon(&[corner, Point::new(corner.x + inward, corner.y), Point::new(corner.x, corner.y - FOLD)], Gray::LIGHT);
    }
    text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, center(0.92, 40.0), "28", Gray::MID, Align::Center);
}

fn draw_question(canvas: &mut Canvas, text: &mut TextRenderer) {
    let label = |x: f32, y: f32, w: f32, h: f32| Rect::new(at(x, y).x, at(x, y).y, PICTURE.w * w, PICTURE.h * h);
    text.draw_label(canvas, Face::Classic, 38.0, label(0.1, 0.06, 0.8, 0.08), "Exercise 4. Solve for x.", Gray::BLACK, Align::Left);
    let problem = label(0.14, 0.18, 0.42, 0.2);
    text.draw_label(canvas, Face::ClassicItalic, 72.0, problem, "3x + 5 = 20", Gray::BLACK, Align::Center);
    canvas.dashed_polyline(&ellipse_points(problem.inflate(14.0)), Gray::BLACK, PICTURE_LINE, true);
    text_button(canvas, text, label(0.66, 0.235, 0.2, 0.095), "To AI", true);

    let answer = label(0.06, 0.5, 0.88, 0.44);
    canvas.fill_rounded_rect(answer, CORNER_RADIUS, Gray::FAINT);
    arrow(canvas, at(0.76, 0.35), at(0.76, 0.48), Gray::BLACK);
    draw_icon(canvas, Icon::Sparkle, Rect::new(answer.x + 32.0, answer.y + 28.0, 56.0, 56.0), Gray::BLACK);
    for (index, (step, why)) in [("3x = 15", "take 5 from both sides"), ("x = 5", "divide both by 3")].into_iter().enumerate() {
        let y = answer.y + answer.h * (0.16 + 0.37 * index as f32);
        text.draw_label(canvas, Face::ClassicItalic, 60.0, Rect::new(answer.x + 130.0, y, 260.0, 90.0), step, Gray::BLACK, Align::Left);
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, Rect::new(answer.x + 430.0, y, answer.w - 460.0, 90.0), why, Gray::DARK, Align::Left);
    }
    let result = Rect::new(answer.x + 105.0, answer.y + answer.h * 0.53 - 8.0, 200.0, 106.0);
    canvas.polyline(&ellipse_points(result), Gray::BLACK, HAND_LINE, OPAQUE);
}

/// A tablet and a laptop showing the same drawing, in ink on one and chalk on the other.
fn draw_shared_board(canvas: &mut Canvas, text: &mut TextRenderer) {
    let size = |x: f32, y: f32, w: f32, h: f32| Rect::new(at(x, y).x, at(x, y).y, PICTURE.w * w, PICTURE.h * h);
    let tablet = size(0.07, 0.16, 0.29, 0.6);
    canvas.stroke_rounded_rect(tablet, CORNER_RADIUS * 1.5, Gray::BLACK, PICTURE_LINE);
    draw_triangle(canvas, tablet.inflate(-46.0), Gray::BLACK);
    let laptop = size(0.5, 0.2, 0.43, 0.46);
    canvas.fill_rounded_rect(laptop, CORNER_RADIUS, Gray::BLACK);
    draw_triangle(canvas, Rect::new(laptop.center().x - 130.0, laptop.y + 50.0, 260.0, laptop.h - 100.0), Gray::WHITE);
    let base = [Point::new(laptop.x, laptop.bottom() + 12.0), Point::new(laptop.right(), laptop.bottom() + 12.0), Point::new(laptop.right() + 40.0, laptop.bottom() + 52.0), Point::new(laptop.x - 40.0, laptop.bottom() + 52.0)];
    canvas.fill_polygon(&base, Gray::MID);
    arrow(canvas, at(0.38, 0.4), at(0.475, 0.4), Gray::BLACK);
    arrow(canvas, at(0.475, 0.48), at(0.38, 0.48), Gray::BLACK);
    for (device, name) in [(tablet, "Tablet"), (laptop, "Computer")] {
        text.draw_label(canvas, Face::SansRegular, UI_FONT_PX, Rect::new(device.x, at(0.0, 0.82).y, device.w, 50.0), name, Gray::DARK, Align::Center);
    }
}

/// A right triangle with its right angle marked.
fn draw_triangle(canvas: &mut Canvas, area: Rect, color: Gray) {
    const ANGLE_MARK: f32 = 30.0;
    let (top, corner, far) = (within(area, 0.08, 0.1), within(area, 0.08, 0.9), within(area, 0.95, 0.9));
    canvas.polyline(&[top, corner, far, top], color, HAND_LINE, OPAQUE);
    canvas.polyline(&[Point::new(corner.x, corner.y - ANGLE_MARK), Point::new(corner.x + ANGLE_MARK, corner.y - ANGLE_MARK), Point::new(corner.x + ANGLE_MARK, corner.y)], color, PICTURE_LINE, OPAQUE);
}

/// Three fingertips moving down, and the menu they bring.
fn draw_menu_gesture(canvas: &mut Canvas, text: &mut TextRenderer) {
    const FINGERS: [(f32, f32); 3] = [(0.12, 0.27), (0.215, 0.22), (0.31, 0.27)];
    const FINGERTIP: f32 = 38.0;
    const TRAVEL: f32 = 0.42;
    for (x, y) in FINGERS {
        canvas.fill_circle(at(x, y), FINGERTIP, Gray::LIGHT);
        canvas.stroke_circle(at(x, y), FINGERTIP, Gray::BLACK, PICTURE_LINE);
        let start = at(x, y);
        arrow(canvas, Point::new(start.x, start.y + FINGERTIP + 18.0), at(x, y + TRAVEL), Gray::BLACK);
    }
    const ROW: f32 = 96.0;
    let labels = ["Home", "Tablet mode", super::quick_menu::TOUR_LABEL, "Exit to reMarkable"].map(str::to_owned);
    let origin = Point::new(at(0.47, 0.0).x, PICTURE.center().y - ROW * labels.len() as f32 / 2.0);
    draw_menu(canvas, text, &menu_rows(origin, PICTURE.w * 0.44, labels.len(), ROW), &labels, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SCREEN_HEIGHT;
    use crate::gfx::Fonts;

    fn pen(phase: Phase, pos: Point) -> InputEvent {
        InputEvent::Pen { phase, pos, pressure: 0.5, end: PenEnd::Tip }
    }

    #[test]
    fn next_goes_through_every_page_and_back_returns() {
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        let mut tour = WelcomeTour::new();
        assert_eq!(tour.handle(&pen(Phase::Down, back_button().center()), &mut canvas), Action::None, "nothing before the first page");
        for page in 1..PAGES.len() {
            assert_eq!(tour.handle(&pen(Phase::Down, next_button().center()), &mut canvas), Action::TurnedPage);
            assert_eq!(tour.page, page);
        }
        assert_eq!(tour.handle(&pen(Phase::Down, SKIP.center()), &mut canvas), Action::None, "the last page has no Skip");
        assert_eq!(tour.handle(&pen(Phase::Down, back_button().center()), &mut canvas), Action::TurnedPage);
    }

    #[test]
    fn the_first_page_takes_ink_inside_its_box_only() {
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        let mut tour = WelcomeTour::new();
        tour.handle(&pen(Phase::Down, at(0.4, 0.5)), &mut canvas);
        tour.handle(&pen(Phase::Move, at(0.6, 0.5)), &mut canvas);
        tour.handle(&pen(Phase::Move, Point::new(at(0.6, 0.5).x, TITLE_TOP)), &mut canvas);
        tour.handle(&pen(Phase::Up, at(0.6, 0.5)), &mut canvas);
        assert_eq!(tour.strokes.iter().map(Vec::len).collect::<Vec<_>>(), [2]);
        tour.forward();
        tour.handle(&pen(Phase::Down, at(0.4, 0.5)), &mut canvas);
        assert_eq!(tour.strokes.len(), 1, "other pages take no ink");
    }

    #[test]
    fn every_line_of_text_fits() {
        let mut text = TextRenderer::new(Fonts::load());
        let tip_width = CONTENT_WIDTH - TIP_ICON_SIZE - TIP_GAP;
        for page in &PAGES {
            for tip in &page.tips {
                assert!(text.width(Face::SansRegular, TIP_PX, tip.text) <= tip_width, "too long: {}", tip.text);
            }
            let lines = text.wrap(Face::SansRegular, SUMMARY_PX, page.summary, CONTENT_WIDTH).len() as f32;
            assert!(lines * text.line_height(Face::SansRegular, SUMMARY_PX) <= SUMMARY_HEIGHT, "too long: {}", page.summary);
        }
        assert!(TIPS_TOP + 3.0 * TIP_HEIGHT < BUTTON_TOP);
    }
}
