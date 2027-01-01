//! The screen shown while the tablet sleeps: a piece of Indian art with a
//! museum-style label underneath.
//!
//! The artworks and their details live in `assets/lockscreen` (`art.json` plus
//! grayscale JPEGs, fetched by `tools/fetch-lockscreen-art`); the tablet keeps a
//! copy beside the binary. Each lock picks one at random, never the same twice
//! in a row.

use super::theme::{RULE_WIDTH, SMALL_FONT_PX, UI_FONT_PX};
use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::geometry::{Point, Rect};
use crate::gfx::image::{self, GrayImage};
use crate::gfx::text::Align;
use crate::gfx::{Canvas, Face, Gray, TextRenderer};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MANIFEST: &str = "art.json";

const SIDE_MARGIN: f32 = 72.0;
const TOP_MARGIN: f32 = 96.0;
/// `tools/fetch-lockscreen-art` stores images no bigger than this box.
const ART_HEIGHT: f32 = 1440.0;
/// Space between the art box and the short rule that starts the label.
const LABEL_GAP: f32 = 56.0;
const LABEL_RULE_WIDTH: f32 = 120.0;
const LABEL_RULE_GAP: f32 = 28.0;
const TITLE_PX: f32 = 40.0;
const TITLE_MAX_LINES: usize = 2;
const LINE_SPACING: f32 = 1.25;
const CREDIT_PX: f32 = SMALL_FONT_PX;
/// Shown when there is no art to show.
const FALLBACK_TITLE: &str = "Marginalia";
const FALLBACK_LINE: &str = "Asleep. Press the power button to wake.";
/// Licences that ask for the photographer and the licence to be named.
const ATTRIBUTION_LICENCE_PREFIX: &str = "CC BY";

/// One artwork and the label printed under it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Artwork {
    pub file: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub date: String,
    /// Who photographed a sculpture or wall; paintings are reproduced without one.
    #[serde(default)]
    pub photo: Option<String>,
    #[serde(default)]
    pub licence: Option<String>,
}

impl Artwork {
    /// "Raja Ravi Varma, 1890"; your own pictures may have neither.
    fn byline(&self) -> String {
        [self.artist.as_str(), self.date.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// "Photo: Yann · CC BY-SA 4.0"; empty for public-domain reproductions.
    fn credit(&self) -> String {
        let licence = self.licence.as_deref().filter(|licence| licence.starts_with(ATTRIBUTION_LICENCE_PREFIX));
        let photo = self.photo.as_deref().map(|name| format!("Photo: {name}"));
        photo.into_iter().chain(licence.map(str::to_owned)).collect::<Vec<_>>().join(" · ")
    }
}

pub struct LockScreen {
    dir: PathBuf,
    art: Vec<Artwork>,
    last_shown: Option<usize>,
}

impl LockScreen {
    /// Reads the art list from `dir`; with none, the lock screen is plain text.
    pub fn load(dir: &Path) -> Self {
        let art = match std::fs::read_to_string(dir.join(MANIFEST)).map(|text| serde_json::from_str::<Vec<Artwork>>(&text)) {
            Ok(Ok(art)) => art,
            Ok(Err(error)) => {
                eprintln!("marginalia: ignoring {}: {error}", dir.join(MANIFEST).display());
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
        Self { dir: dir.to_path_buf(), art, last_shown: None }
    }

    /// Draws a freshly picked artwork over the whole screen.
    pub fn draw(&mut self, canvas: &mut Canvas, text: &mut TextRenderer) {
        let picked = self.pick();
        self.draw_artwork(canvas, text, picked);
    }

    /// Draws artwork `index` (or the plain text screen for `None` or a missing image).
    pub fn draw_artwork(&self, canvas: &mut Canvas, text: &mut TextRenderer, index: Option<usize>) {
        canvas.clear(Gray::WHITE);
        let shown = index.and_then(|index| {
            let artwork = self.art.get(index)?;
            let picture = load_picture(&self.dir.join(&artwork.file))?;
            Some((artwork, picture))
        });
        match shown {
            Some((artwork, picture)) => {
                let picture = fit_to_art_box(&picture);
                let label = Label::new(text, artwork);
                // Centre picture and label together, so a wide picture keeps its label close.
                let height = picture.height as f32 + LABEL_GAP + label.height();
                let top = ((SCREEN_HEIGHT as f32 - height) / 2.0).max(TOP_MARGIN);
                let left = (SCREEN_WIDTH as f32 - picture.width as f32) / 2.0;
                canvas.draw_gray(left as usize, top as usize, picture.width, picture.height, &picture.pixels);
                label.draw(canvas, text, top + picture.height as f32 + LABEL_GAP);
            }
            None => draw_fallback(canvas, text),
        }
    }

    pub fn artwork_count(&self) -> usize {
        self.art.len()
    }

    /// A random artwork, never the one shown last time.
    fn pick(&mut self) -> Option<usize> {
        let count = self.art.len();
        if count == 0 {
            return None;
        }
        let mut index = random_below(count);
        if Some(index) == self.last_shown && count > 1 {
            index = (index + 1) % count;
        }
        self.last_shown = Some(index);
        Some(index)
    }
}

/// Makes the pictures in `from` ready for the tablet's lock screen in `to`: gray,
/// no bigger than the art box (a phone's photo takes the tablet seconds to read),
/// and titled after their files. A folder with its own `art.json` keeps its labels.
pub fn prepare_art(from: &Path, to: &Path) -> anyhow::Result<usize> {
    let labels = LockScreen::load(from).art;
    let mut files: Vec<PathBuf> = std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))?.flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect();
    files.sort();
    std::fs::create_dir_all(to)?;
    let mut art = Vec::new();
    for path in files {
        let Some(picture) = std::fs::read(&path).ok().and_then(|bytes| image::decode(&bytes)) else { continue };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = labels.iter().find(|label| label.file == name).cloned();
        let title = path.file_stem().unwrap_or_default().to_string_lossy().replace(['_', '-'], " ");
        let file = format!("{:03}.png", art.len() + 1);
        fit_to_art_box(&picture).save_png(&to.join(&file))?;
        art.push(Artwork { file, ..label.unwrap_or(Artwork { title, ..Artwork::default() }) });
    }
    anyhow::ensure!(!art.is_empty(), "no JPEG or PNG pictures in {}", from.display());
    std::fs::write(to.join(MANIFEST), serde_json::to_vec_pretty(&art)?)?;
    Ok(art.len())
}

/// Good enough randomness for choosing a picture: the clock's nanoseconds.
fn random_below(count: usize) -> usize {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.subsec_nanos()).unwrap_or_default();
    nanos as usize % count
}

fn load_picture(path: &Path) -> Option<GrayImage> {
    let bytes = std::fs::read(path).map_err(|error| eprintln!("marginalia: lock screen art {}: {error}", path.display())).ok()?;
    image::decode(&bytes)
}

fn art_box() -> Rect {
    Rect::new(SIDE_MARGIN, TOP_MARGIN, SCREEN_WIDTH as f32 - 2.0 * SIDE_MARGIN, ART_HEIGHT)
}

/// Shrinks a picture stored bigger than the art box; most already fit.
fn fit_to_art_box(picture: &GrayImage) -> GrayImage {
    let area = art_box();
    let scale = (area.w / picture.width as f32).min(area.h / picture.height as f32);
    if scale >= 1.0 {
        return picture.clone();
    }
    picture.scaled((picture.width as f32 * scale).round() as usize, (picture.height as f32 * scale).round() as usize)
}

/// The museum label: a short rule, the title in italics (up to two lines),
/// artist and date, then any photo credit.
struct Label {
    title: Vec<String>,
    byline: String,
    credit: String,
}

impl Label {
    fn new(text: &mut TextRenderer, artwork: &Artwork) -> Self {
        let mut title = text.wrap(Face::SerifItalic, TITLE_PX, &artwork.title, art_box().w);
        title.truncate(TITLE_MAX_LINES);
        Self { title, byline: artwork.byline(), credit: artwork.credit() }
    }

    fn height(&self) -> f32 {
        let credit = if self.credit.is_empty() { 0.0 } else { CREDIT_PX * LINE_SPACING };
        LABEL_RULE_GAP + self.title.len() as f32 * TITLE_PX * LINE_SPACING + UI_FONT_PX * LINE_SPACING + credit
    }

    /// Draws the label with its rule at `rule_y`.
    fn draw(&self, canvas: &mut Canvas, text: &mut TextRenderer, rule_y: f32) {
        let center_x = SCREEN_WIDTH as f32 / 2.0;
        canvas.line(Point::new(center_x - LABEL_RULE_WIDTH / 2.0, rule_y), Point::new(center_x + LABEL_RULE_WIDTH / 2.0, rule_y), Gray::MID, RULE_WIDTH);
        let mut top = rule_y + LABEL_RULE_GAP;
        for line in &self.title {
            top = centred_line(canvas, text, Face::SerifItalic, TITLE_PX, top, line, Gray::BLACK);
        }
        top = centred_line(canvas, text, Face::SerifRegular, UI_FONT_PX, top, &self.byline, Gray::DARK);
        if !self.credit.is_empty() {
            centred_line(canvas, text, Face::SansRegular, CREDIT_PX, top, &self.credit, Gray::MID);
        }
    }
}

fn draw_fallback(canvas: &mut Canvas, text: &mut TextRenderer) {
    let middle = SCREEN_HEIGHT as f32 / 2.0;
    let below = centred_line(canvas, text, Face::SerifItalic, TITLE_PX, middle - TITLE_PX * LINE_SPACING, FALLBACK_TITLE, Gray::BLACK);
    centred_line(canvas, text, Face::SansRegular, UI_FONT_PX, below, FALLBACK_LINE, Gray::DARK);
}

/// Draws one centred line whose top is `top`; returns where the next line starts.
fn centred_line(canvas: &mut Canvas, text: &mut TextRenderer, face: Face, px: f32, top: f32, line: &str, color: Gray) -> f32 {
    let height = px * LINE_SPACING;
    text.draw_label(canvas, face, px, Rect::new(SIDE_MARGIN, top, art_box().w, height), line, color, Align::Center);
    top + height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artwork(photo: Option<&str>, licence: Option<&str>) -> Artwork {
        Artwork {
            file: "art.jpg".into(),
            title: "Title".into(),
            artist: "Artist".into(),
            date: "1900".into(),
            photo: photo.map(Into::into),
            licence: licence.map(Into::into),
        }
    }

    #[test]
    fn credits_name_photographers_and_licences_that_require_it() {
        assert_eq!(artwork(Some("Yann"), Some("CC BY-SA 4.0")).credit(), "Photo: Yann · CC BY-SA 4.0");
        assert_eq!(artwork(Some("Gary Todd"), Some("CC0")).credit(), "Photo: Gary Todd");
        assert_eq!(artwork(None, Some("Public domain")).credit(), "");
    }

    #[test]
    fn the_shipped_art_list_parses_and_every_image_exists() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/lockscreen");
        let screen = LockScreen::load(&dir);
        assert!(!screen.art.is_empty());
        for artwork in &screen.art {
            assert!(dir.join(&artwork.file).is_file(), "{} is missing", artwork.file);
            assert!(artwork.licence.is_some(), "{} has no licence recorded", artwork.file);
        }
    }

    #[test]
    fn your_own_pictures_become_titled_art_that_fits() {
        let folder = std::env::temp_dir().join(format!("marginalia-own-art-{}", std::process::id()));
        let (from, to) = (folder.join("from"), folder.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        let photo = GrayImage { width: 3000, height: 1000, pixels: vec![128; 3000 * 1000] };
        photo.save_png(&from.join("Summer_at_the-lake.png")).unwrap();
        std::fs::write(from.join("notes.txt"), "not a picture").unwrap();
        assert_eq!(prepare_art(&from, &to).unwrap(), 1);
        let screen = LockScreen::load(&to);
        assert_eq!((screen.art[0].title.as_str(), screen.art[0].byline().as_str()), ("Summer at the lake", ""));
        assert_eq!(load_picture(&to.join(&screen.art[0].file)).unwrap().width as f32, art_box().w);
        std::fs::remove_file(from.join("Summer_at_the-lake.png")).unwrap();
        assert!(prepare_art(&from, &to).is_err(), "an empty folder is a mistake worth hearing about");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn never_shows_the_same_artwork_twice_in_a_row() {
        let mut screen = LockScreen { dir: PathBuf::new(), art: vec![artwork(None, None), artwork(None, None)], last_shown: None };
        let mut previous = screen.pick();
        for _ in 0..20 {
            let next = screen.pick();
            assert_ne!(next, previous);
            previous = next;
        }
    }
}
