//! The reader's "Themes & Settings", a sheet over the bottom of the page so
//! the text above shows each change: text size, themes (ready-made settings),
//! and every setting by itself.

use super::theme::*;
use super::widgets::{hline, icon_button, text_button};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::icons::Icon;
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use crate::reader::layout::{FONT_STEP_PX, MARGIN_STEP, MAX_FONT_PX, MAX_MARGIN, MIN_FONT_PX, MIN_MARGIN};
use crate::reader::{FontFamily, LayoutSettings, Typesetting};

const PADDING: f32 = 48.0;
const GAP: f32 = 16.0;
const STEPPER_GAP: f32 = 72.0;
const HEADER_HEIGHT: f32 = 100.0;
const ROW_HEIGHT: f32 = 84.0;
const CARD_HEIGHT: f32 = 150.0;
const CARD_COLUMNS: usize = 3;
const CARD_NAME_HEIGHT: f32 = 50.0;
const SAMPLE: &str = "Aa";
const SAMPLE_PX: f32 = 60.0;
const CHOSEN_BORDER: f32 = 5.0;
const NOTE_HEIGHT: f32 = 44.0;
const SMALL_LETTER_PX: f32 = 30.0;
const LARGE_LETTER_PX: f32 = 52.0;
const LINE_SPACING_STEP: f32 = 0.1;
const LINE_SPACING_RANGE: (f32, f32) = (1.0, 2.0);
/// Settings closer than this are the same, whatever steps led to them.
const SAME: f32 = 0.01;
const KEPT_PLAIN_NOTE: &str = "You wrote on this book's old layout, so it is kept. With book styles on, notes may not line up.";

/// Ready-made settings. Text size is left as it is.
struct Theme {
    name: &'static str,
    family: FontFamily,
    line_spacing: f32,
    margin: f32,
    justify: bool,
    bold: bool,
}

const THEMES: [Theme; 6] = [
    Theme { name: "Original", family: FontFamily::Classic, line_spacing: 1.2, margin: 120.0, justify: true, bold: false },
    Theme { name: "Quiet", family: FontFamily::Serif, line_spacing: 1.0, margin: 120.0, justify: true, bold: false },
    Theme { name: "Paper", family: FontFamily::Serif, line_spacing: 1.2, margin: 160.0, justify: true, bold: false },
    Theme { name: "Bold", family: FontFamily::Sans, line_spacing: 1.1, margin: 120.0, justify: false, bold: true },
    Theme { name: "Calm", family: FontFamily::Classic, line_spacing: 1.5, margin: 160.0, justify: true, bold: false },
    Theme { name: "Focus", family: FontFamily::Sans, line_spacing: 1.3, margin: 160.0, justify: false, bold: false },
];

impl Theme {
    fn applied_to(&self, settings: LayoutSettings) -> LayoutSettings {
        LayoutSettings { family: self.family, line_spacing: self.line_spacing, margin: self.margin, justify: self.justify, bold: self.bold, ..settings }
    }

    fn is_chosen(&self, settings: LayoutSettings) -> bool {
        let wanted = self.applied_to(settings);
        let close = |a: f32, b: f32| (a - b).abs() < SAME;
        close(wanted.line_spacing, settings.line_spacing)
            && close(wanted.margin, settings.margin)
            && (wanted.family, wanted.justify, wanted.bold) == (settings.family, settings.justify, settings.bold)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Close,
    Smaller,
    Larger,
    Theme(usize),
    Family(usize),
    TighterLines,
    LooserLines,
    NarrowerMargins,
    WiderMargins,
    Justify,
    BoldText,
    BookStyles,
}

pub enum SettingsChoice {
    /// On the sheet, but on nothing in particular.
    Nothing,
    Close,
    Change(LayoutSettings),
    ToggleBookStyles,
}

fn sheet() -> Rect {
    let themes = THEMES.len().div_ceil(CARD_COLUMNS) as f32 * (CARD_HEIGHT + GAP);
    // Text size, font, spacing and margins, switches.
    let rows = 4.0 * (ROW_HEIGHT + GAP);
    let height = HEADER_HEIGHT + rows + themes + NOTE_HEIGHT;
    Rect::new(0.0, SCREEN_HEIGHT as f32 - height, SCREEN_WIDTH as f32, height)
}

/// `count` equal boxes side by side.
fn columns(row: Rect, count: usize) -> Vec<Rect> {
    let width = (row.w - GAP * (count as f32 - 1.0)) / count as f32;
    (0..count).map(|index| Rect::new(row.x + index as f32 * (width + GAP), row.y, width, row.h)).collect()
}

/// Top to bottom: the rows of controls, and the note under them.
struct Rows {
    size: Rect,
    themes: Vec<Rect>,
    families: Vec<Rect>,
    spacing: Rect,
    margins: Rect,
    switches: Vec<Rect>,
    note: Rect,
}

fn rows() -> Rows {
    let sheet = sheet();
    let mut y = sheet.y + HEADER_HEIGHT;
    let mut row = |height: f32| {
        let rect = Rect::new(PADDING, y, sheet.w - 2.0 * PADDING, height);
        y += height + GAP;
        rect
    };
    let size = row(ROW_HEIGHT);
    let themes = (0..THEMES.len().div_ceil(CARD_COLUMNS)).flat_map(|_| columns(row(CARD_HEIGHT), CARD_COLUMNS)).collect();
    let families = columns(row(ROW_HEIGHT), FontFamily::ALL.len());
    let [spacing, margins] = steppers(row(ROW_HEIGHT));
    let switches = columns(row(ROW_HEIGHT), 3);
    Rows { size, themes, families, spacing, margins, switches, note: row(NOTE_HEIGHT - GAP) }
}

/// Two steppers, far enough apart that one's + isn't taken for the other's.
fn steppers(row: Rect) -> [Rect; 2] {
    let width = (row.w - STEPPER_GAP) / 2.0;
    let first = Rect::new(row.x, row.y, width, row.h);
    [first, first.translate(width + STEPPER_GAP, 0.0)]
}

/// The − and + at the ends of a stepper.
fn stepper_buttons(stepper: Rect) -> [Rect; 2] {
    let button = Rect::new(stepper.x, stepper.y, stepper.h, stepper.h);
    [button, button.translate(stepper.w - stepper.h, 0.0)]
}

fn close_button() -> Rect {
    let sheet = sheet();
    Rect::new(sheet.right() - PADDING - TOOL_BUTTON_SIZE, sheet.y + (HEADER_HEIGHT - TOOL_BUTTON_SIZE) / 2.0, TOOL_BUTTON_SIZE, TOOL_BUTTON_SIZE)
}

fn controls() -> Vec<(Rect, Control)> {
    let rows = rows();
    let size = columns(rows.size, 2);
    let [tighter, looser] = stepper_buttons(rows.spacing);
    let [narrower, wider] = stepper_buttons(rows.margins);
    let mut controls = vec![
        (close_button(), Control::Close),
        (size[0], Control::Smaller),
        (size[1], Control::Larger),
        (tighter, Control::TighterLines),
        (looser, Control::LooserLines),
        (narrower, Control::NarrowerMargins),
        (wider, Control::WiderMargins),
        (rows.switches[0], Control::Justify),
        (rows.switches[1], Control::BoldText),
        (rows.switches[2], Control::BookStyles),
    ];
    controls.extend(rows.themes.into_iter().enumerate().map(|(index, rect)| (rect, Control::Theme(index))));
    controls.extend(rows.families.into_iter().enumerate().map(|(index, rect)| (rect, Control::Family(index))));
    controls
}

pub fn press(pos: Point, settings: LayoutSettings) -> SettingsChoice {
    if !sheet().contains(pos) {
        return SettingsChoice::Close;
    }
    let Some(control) = controls().into_iter().find(|(rect, _)| rect.contains(pos)).map(|(_, control)| control) else { return SettingsChoice::Nothing };
    match control {
        Control::Close => SettingsChoice::Close,
        Control::BookStyles => SettingsChoice::ToggleBookStyles,
        _ => SettingsChoice::Change(adjust(settings, control)),
    }
}

fn adjust(mut settings: LayoutSettings, control: Control) -> LayoutSettings {
    match control {
        Control::Smaller => settings.font_px = (settings.font_px - FONT_STEP_PX).max(MIN_FONT_PX),
        Control::Larger => settings.font_px = (settings.font_px + FONT_STEP_PX).min(MAX_FONT_PX),
        Control::Theme(index) => settings = THEMES[index].applied_to(settings),
        Control::Family(index) => settings.family = FontFamily::ALL[index],
        Control::TighterLines => settings.line_spacing = (settings.line_spacing - LINE_SPACING_STEP).max(LINE_SPACING_RANGE.0),
        Control::LooserLines => settings.line_spacing = (settings.line_spacing + LINE_SPACING_STEP).min(LINE_SPACING_RANGE.1),
        Control::NarrowerMargins => settings.margin = (settings.margin - MARGIN_STEP).max(MIN_MARGIN),
        Control::WiderMargins => settings.margin = (settings.margin + MARGIN_STEP).min(MAX_MARGIN),
        Control::Justify => settings.justify = !settings.justify,
        Control::BoldText => settings.bold = !settings.bold,
        Control::Close | Control::BookStyles => {}
    }
    settings
}

pub fn draw(canvas: &mut Canvas, text: &mut TextRenderer, settings: LayoutSettings, typesetting: Typesetting, has_notes: bool) {
    let (sheet, rows) = (sheet(), rows());
    canvas.fill_rect(sheet, Gray::WHITE);
    hline(canvas, 0.0, sheet.y, sheet.w, Gray::BLACK);
    let header = Rect::new(PADDING, sheet.y, close_button().x - PADDING, HEADER_HEIGHT);
    text.draw_label(canvas, Face::SansBold, TITLE_FONT_PX * 0.8, header, "Themes & Settings", Gray::BLACK, Align::Left);
    icon_button(canvas, close_button(), Icon::Close, false);

    for (rect, px) in columns(rows.size, 2).into_iter().zip([SMALL_LETTER_PX, LARGE_LETTER_PX]) {
        canvas.fill_rounded_rect(rect, CORNER_RADIUS, Gray::FAINT);
        text.draw_label(canvas, Face::SerifRegular, px, rect, "A", Gray::BLACK, Align::Center);
    }
    for (theme, rect) in THEMES.iter().zip(&rows.themes) {
        draw_theme(canvas, text, *rect, theme, theme.is_chosen(settings));
    }
    for (family, rect) in FontFamily::ALL.into_iter().zip(&rows.families) {
        text_button(canvas, text, *rect, family.label(), family == settings.family);
    }
    draw_stepper(canvas, text, rows.spacing, &format!("Line spacing {:.1}", settings.line_spacing));
    draw_stepper(canvas, text, rows.margins, &format!("Margins {}", settings.margin as u32));
    let styled = typesetting == Typesetting::Styled;
    for (rect, (label, on)) in rows.switches.iter().zip([("Justify text", settings.justify), ("Bold text", settings.bold), ("Book styles", styled)]) {
        text_button(canvas, text, *rect, label, on);
    }
    if has_notes && !styled {
        text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, rows.note, KEPT_PLAIN_NOTE, Gray::DARK, Align::Left);
    }
    canvas.mark_dirty(sheet);
}

fn draw_theme(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, theme: &Theme, chosen: bool) {
    canvas.fill_rounded_rect(rect, CORNER_RADIUS, if chosen { Gray::WHITE } else { Gray::FAINT });
    if chosen {
        canvas.stroke_rounded_rect(rect.inflate(-CHOSEN_BORDER / 2.0), CORNER_RADIUS, Gray::BLACK, CHOSEN_BORDER);
    }
    let sample = Rect::new(rect.x, rect.y + GAP / 2.0, rect.w, rect.h - CARD_NAME_HEIGHT);
    text.draw_label(canvas, theme.family.face(theme.bold, false), SAMPLE_PX, sample, SAMPLE, Gray::BLACK, Align::Center);
    let name = Rect::new(rect.x, rect.bottom() - CARD_NAME_HEIGHT, rect.w, CARD_NAME_HEIGHT - GAP / 2.0);
    let face = if chosen { Face::SansBold } else { Face::SansRegular };
    text.draw_label(canvas, face, SMALL_FONT_PX, name, theme.name, Gray::BLACK, Align::Center);
}

fn draw_stepper(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, label: &str) {
    text.draw_label(canvas, Face::SansRegular, SMALL_FONT_PX, rect, label, Gray::BLACK, Align::Center);
    for (button, sign) in stepper_buttons(rect).into_iter().zip(["−", "+"]) {
        text_button(canvas, text, button, sign, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(control: Control, settings: LayoutSettings) -> LayoutSettings {
        let (rect, _) = controls().into_iter().find(|(_, each)| *each == control).expect("on the sheet");
        match press(rect.center(), settings) {
            SettingsChoice::Change(changed) => changed,
            _ => panic!("nothing changed"),
        }
    }

    #[test]
    fn a_theme_sets_everything_but_the_text_size() {
        let settings = LayoutSettings { font_px: 46.0, ..LayoutSettings::default() };
        for (index, theme) in THEMES.iter().enumerate() {
            let themed = pressed(Control::Theme(index), settings);
            assert_eq!(themed.font_px, 46.0);
            assert_eq!(THEMES.iter().filter(|other| other.is_chosen(themed)).map(|other| other.name).collect::<Vec<_>>(), [theme.name]);
        }
    }

    #[test]
    fn every_control_is_on_the_sheet_and_none_overlap() {
        let controls = controls();
        for (index, (rect, _)) in controls.iter().enumerate() {
            assert!(rect.y >= sheet().y && rect.bottom() <= SCREEN_HEIGHT as f32);
            assert!(controls[index + 1..].iter().all(|(other, _)| !rect.intersects(other)));
        }
        assert!(matches!(press(Point::new(700.0, 200.0), LayoutSettings::default()), SettingsChoice::Close));
        assert!(pressed(Control::BoldText, LayoutSettings::default()).bold);
    }
}
