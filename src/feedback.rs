//! Feedback for coding agents: the pages of an agent's reply the owner wrote
//! on, drawn with their ink exactly as the tablet shows them.
//!
//! The tablet's Send button drops the reply's notes into the outbox; the agent
//! hub on the computer pulls them and runs
//! `marginalia --feedback-pages <reply.pdf> <notes.json> <out dir>`, which
//! writes one PNG per page with ink (`page-03.png`) and prints their paths.
//! Rendering here rather than on the tablet keeps the Send button instant and
//! needs no extra page renders on the tablet's slow CPU.

use crate::config::{SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::gfx::{Canvas, Gray, TextRenderer};
use crate::library::BookAnnotations;
use crate::pdf::{PdfFile, RenderCache};
use crate::reader::Position;
use crate::ui::page_render::draw_text_item;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What the tablet puts in the outbox when Send is tapped on a reply.
#[derive(Debug, Serialize, Deserialize)]
pub struct OutboxItem {
    /// The reply's PDF, relative to the agents folder (`<agent key>/replies/<id>.pdf`).
    pub reply: String,
    pub annotations: BookAnnotations,
    /// Seconds since 1970.
    pub sent_at: u64,
}

/// Where Send puts feedback until the agent hub collects it.
pub fn outbox_dir() -> PathBuf {
    crate::config::data_dir().join(OUTBOX_DIR)
}

const OUTBOX_DIR: &str = "agents-outbox";
const OUTBOX_EXTENSION: &str = "json";
/// The hub writes `<reply>.delivered.json` beside a reply once the agent has the notes.
pub const RECEIPT_SUFFIX: &str = ".delivered.json";
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// What the hub reports after handing notes to the agent.
#[derive(Debug, Deserialize)]
pub struct Receipt {
    /// The `sent_at` of the notes delivered.
    pub sent_at: Option<u64>,
    pub delivered_epoch: u64,
}

/// Identifies a set of notes, to tell whether they were sent already. FNV-1a,
/// so the value stays the same across builds (unlike std's hasher).
pub fn ink_fingerprint(annotations: &BookAnnotations) -> u64 {
    let bytes = serde_json::to_vec(annotations).unwrap_or_default();
    bytes.iter().fold(FNV_OFFSET_BASIS, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME))
}

/// The hub's receipt for `reply` (relative to the agents folder), if the agent got its notes.
pub fn read_receipt(reply: &str) -> Option<Receipt> {
    read_receipt_beside(&crate::config::agents_dir().join(reply))
}

/// The hub's receipt beside the reply (or file) `pdf`.
pub fn read_receipt_beside(pdf: &Path) -> Option<Receipt> {
    let stem = pdf.file_stem()?.to_string_lossy().into_owned();
    let text = std::fs::read_to_string(pdf.with_file_name(format!("{stem}{RECEIPT_SUFFIX}"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Adds feedback on document `id` to the outbox. Written whole and then
/// renamed, so the hub never collects half a file.
pub fn put_in_outbox(item: &OutboxItem, id: &str) -> anyhow::Result<()> {
    put_json_in_outbox(&serde_json::to_vec(item)?, &format!("{}-{id}", item.sent_at))
}

/// Asks the hub to end an agent: stop its program and close its tab.
#[derive(Serialize)]
struct EndRequest<'a> {
    kind: &'a str,
    /// The agent's key, its folder in the inbox.
    agent: &'a str,
    sent_at: u64,
}

const END_KIND: &str = "end";

pub fn ask_to_end(agent: &str) -> anyhow::Result<()> {
    let sent_at = crate::library::model::now_seconds();
    put_json_in_outbox(&serde_json::to_vec(&EndRequest { kind: END_KIND, agent, sent_at })?, &format!("{sent_at}-end-{agent}"))
}

/// Where `put_json_in_outbox` leaves `name` until the hub collects it.
pub fn outbox_file(name: &str) -> PathBuf {
    outbox_dir().join(format!("{name}.{OUTBOX_EXTENSION}"))
}

/// Puts `json` in the outbox as `<name>.json`, written whole and then renamed.
pub fn put_json_in_outbox(json: &[u8], name: &str) -> anyhow::Result<()> {
    let dir = outbox_dir();
    std::fs::create_dir_all(&dir)?;
    let temporary = dir.join(format!("{name}.tmp"));
    std::fs::write(&temporary, json)?;
    std::fs::rename(&temporary, outbox_file(name))?;
    Ok(())
}

/// Writes the inked pages of `pdf` as PNGs into `out_dir`; returns their paths in page order.
pub fn render_pages(pdf: &Path, annotations: &BookAnnotations, out_dir: &Path, text: &mut TextRenderer) -> anyhow::Result<Vec<PathBuf>> {
    let file = PdfFile::open(pdf).with_context(|| format!("opening {}", pdf.display()))?;
    let cache = RenderCache::new();
    std::fs::create_dir_all(out_dir)?;
    let mut written = Vec::new();
    for index in 0..file.page_count() {
        let (start, end) = (Position::chapter_start(index), Position::chapter_start(index + 1));
        if annotations.on_page(start, end).next().is_none() && annotations.texts_on_page(start, end).next().is_none() {
            continue;
        }
        let mut canvas = Canvas::new(SCREEN_WIDTH, SCREEN_HEIGHT);
        canvas.clear(Gray::WHITE);
        if let Some(image) = file.render_to_fit(&cache, index, SCREEN_WIDTH as usize, SCREEN_HEIGHT as usize) {
            // Centred, as the reader places a page that doesn't fill the screen.
            let left = (SCREEN_WIDTH as usize - image.width) / 2;
            let top = (SCREEN_HEIGHT as usize - image.height) / 2;
            canvas.draw_gray(left, top, image.width, image.height, &image.pixels);
        }
        for stroke in annotations.on_page(start, end) {
            stroke.render(&mut canvas);
        }
        for item in annotations.texts_on_page(start, end) {
            draw_text_item(&mut canvas, text, item);
        }
        let path = out_dir.join(format!("page-{:02}.png", index + 1));
        canvas.save_png(&path)?;
        written.push(path);
    }
    Ok(written)
}

/// `marginalia --feedback-pages`: prints the written PNGs' paths, one per line.
pub fn run(pdf: &Path, item_or_notes: &Path, out_dir: &Path) -> anyhow::Result<()> {
    let json = std::fs::read_to_string(item_or_notes).with_context(|| format!("reading {}", item_or_notes.display()))?;
    // Either a whole outbox item or just the notes.
    let annotations = match serde_json::from_str::<OutboxItem>(&json) {
        Ok(item) => item.annotations,
        Err(item_error) => serde_json::from_str(&json).with_context(|| format!("neither an outbox item ({item_error}) nor notes"))?,
    };
    let mut text = TextRenderer::new(crate::gfx::Fonts::load());
    for path in render_pages(pdf, &annotations, out_dir, &mut text)? {
        println!("{}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;
    use crate::ink::{Author, InkTool, Stroke};

    #[test]
    fn writes_only_the_pages_with_ink() {
        let dir = std::env::temp_dir().join(format!("marginalia-feedback-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("reply.pdf");
        std::fs::write(&pdf, crate::pdf::sample::document("Reply", 3)).unwrap();
        let mut annotations = BookAnnotations::default();
        let line: Vec<Point> = (0..20).map(|x| Point::new(1100.0 + x as f32 * 5.0, 600.0)).collect();
        annotations.add(Position::chapter_start(1), Stroke::from_points(InkTool::Fineliner, 3.0, &line, Author::User));

        let mut text = TextRenderer::new(crate::gfx::Fonts::load());
        let pages = render_pages(&pdf, &annotations, &dir.join("out"), &mut text).unwrap();
        assert_eq!(pages, vec![dir.join("out").join("page-02.png")], "only the second page has ink");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
