//! The two kinds of AI request the launcher makes, with their prompts and schemas.

use super::client::{Client, Effort, Part, Prompt};
use crate::config::{screen_height_mm, screen_width_mm, SCREEN_DPI, SCREEN_HEIGHT, SCREEN_WIDTH};
use serde::Deserialize;
use serde_json::{json, Value};

/// What the user was looking at when they asked.
pub enum AskContext {
    NotebookPage { png: Vec<u8> },
    Nothing,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AskReply {
    /// What the user asked, transcribed from their handwriting.
    pub question: String,
    pub answer: String,
    /// A compact note worth keeping in the document's AI notes tab.
    pub note: String,
}

const ASK_SYSTEM: &str = "You are the assistant built into an e-ink tablet. The user writes questions by hand; \
the first image is their handwriting. Transcribe the question, then answer it using the context provided \
(the page they are reading or writing on). The answer is shown in a small panel on a grayscale screen: \
plain text, no markdown, at most about 120 words unless the question needs more. Also write a one or two \
sentence note capturing what is worth remembering, for the user's running notes on this document.";

pub fn ask(question_png: Vec<u8>, context: AskContext) -> Result<AskReply, String> {
    let client = Client::from_config()?;
    let mut parts = vec![Part::Image(question_png)];
    match context {
        AskContext::NotebookPage { png } => {
            parts.push(Part::Image(png));
            parts.push(Part::text("The second image is the notebook page the user is writing on."));
        }
        AskContext::Nothing => {}
    }
    parts.push(Part::text("Answer the handwritten question."));
    let schema = json!({
        "type": "object",
        "properties": {
            "question": { "type": "string" },
            "answer": { "type": "string" },
            "note": { "type": "string" }
        },
        "required": ["question", "answer", "note"],
        "additionalProperties": false
    });
    let value = client.structured(Prompt { system: ASK_SYSTEM, parts: &parts, schema, effort: Effort::Medium })?;
    serde_json::from_value(value).map_err(|e| format!("unexpected reply shape: {e}"))
}

/// One thing Claude wants drawn on an AI note, in canvas pixels.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct CanvasItem {
    pub kind: String,
    pub points: Vec<CanvasPoint>,
    pub text: String,
    pub size: f32,
    pub stroke_width: f32,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct CanvasPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CanvasReply {
    pub instruction: String,
    pub reply: String,
    pub items: Vec<CanvasItem>,
}

/// Spacing of the coordinate grid printed on the copy of the canvas sent to the model.
pub const GRID_SPACING_PX: u32 = 200;

/// The exact geometry of the page canvas and the image of it the model sees.
fn page_geometry(image_width: u32, image_height: u32) -> String {
    format!(
        "CANVAS GEOMETRY (exact):\n\
- Canvas: {cw} x {ch} pixels, portrait, origin (0,0) at the top-left, x to the right, y down.\n\
- Density: {dpi} DPI, so the page is {mmw:.1} mm x {mmh:.1} mm; 1 mm = {pxmm:.2} px.\n\
- The canvas image you receive is {iw} x {ih} pixels (scaled by {scale:.4}). A light grid with labels \
is printed on it every {grid} canvas pixels to help you measure; it is not on the real page.\n\
- ALWAYS answer in canvas pixels ({cw} x {ch}), never image pixels.",
        cw = SCREEN_WIDTH,
        ch = SCREEN_HEIGHT,
        dpi = SCREEN_DPI,
        mmw = screen_width_mm(),
        mmh = screen_height_mm(),
        pxmm = SCREEN_DPI as f32 / 25.4,
        iw = image_width,
        ih = image_height,
        scale = image_width as f32 / SCREEN_WIDTH as f32,
        grid = GRID_SPACING_PX,
    )
}

/// How drawing items work; shared by every request that draws.
const DRAWING_ITEMS: &str = "Drawing items:\n\
- text: points[0] is the top-left of the text box; size is the font size in px (28-48 reads well); \
text wraps at the right margin. Use \\n for line breaks.\n\
- polyline: a pen line through points (use many points for curves); stroke_width in px (3-6 typical).\n\
- rect: points[0] top-left, points[1] bottom-right.\n\
- ellipse: points[0] top-left, points[1] bottom-right of its bounding box.\n\
Unused fields: text \"\", size 0, stroke_width 0. The screen is grayscale.";

pub fn canvas_system_prompt(image_width: u32, image_height: u32) -> String {
    format!(
        "You collaborate on a handwritten page of an e-ink tablet (reMarkable 2). You can draw on it.\n\n{geometry}\n\n\
The first image is the user's handwritten instruction. The second image is the current canvas. \
Follow the instruction by returning drawing items.\n{DRAWING_ITEMS}\n\
Place things in empty space and never cover the user's ink unless asked. Keep `reply` to one short sentence for the panel.",
        geometry = page_geometry(image_width, image_height),
    )
}

fn items_schema() -> Value {
    json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "kind": { "type": "string", "enum": ["text", "polyline", "rect", "ellipse"] },
                        "points": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": { "x": { "type": "number" }, "y": { "type": "number" } },
                                "required": ["x", "y"],
                                "additionalProperties": false
                            }
                        },
                        "text": { "type": "string" },
                        "size": { "type": "number" },
                        "stroke_width": { "type": "number" }
                    },
                    "required": ["kind", "points", "text", "size", "stroke_width"],
                    "additionalProperties": false
                }
    })
}

fn canvas_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "instruction": { "type": "string", "description": "The handwritten instruction, transcribed." },
            "reply": { "type": "string" },
            "items": items_schema()
        },
        "required": ["instruction", "reply", "items"],
        "additionalProperties": false
    })
}

pub struct CanvasImage {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub fn draw_on_canvas(instruction_png: Vec<u8>, canvas: CanvasImage) -> Result<CanvasReply, String> {
    let client = Client::from_config()?;
    let parts = [Part::Image(instruction_png), Part::Image(canvas.png), Part::text("Follow the handwritten instruction on this canvas.")];
    let system = canvas_system_prompt(canvas.width, canvas.height);
    let value = client.structured(Prompt { system: &system, parts: &parts, schema: canvas_schema(), effort: Effort::High })?;
    serde_json::from_value(value).map_err(|e| format!("unexpected reply shape: {e}"))
}

/// What the AI helper is shown when the user asks for help with a book page.
pub struct HelpRequest {
    /// The handwritten instruction; `None` when the user only lassoed something.
    pub instruction_png: Option<Vec<u8>>,
    pub book_title: String,
    pub page_text: String,
    /// The page as shown, with the user's notes and a coordinate grid.
    pub page: CanvasImage,
    /// What the user circled with the lasso, possibly on several pages.
    pub selections: Vec<Selection>,
    /// The end of the sheet's earlier work, for follow-up questions.
    pub sheet_png: Option<Vec<u8>>,
    /// Width of the sheet's drawing area in pixels.
    pub sheet_width: u32,
}

/// A lassoed part of a page.
pub struct Selection {
    /// A sharp crop of the region, without the grid.
    pub png: Vec<u8>,
    /// The book's page number, when known.
    pub page: Option<usize>,
    /// Whether it is on the page shown in the page image.
    pub on_current_page: bool,
    /// The region in canvas pixels on its page: x, y, width, height.
    pub bounds: [f32; 4],
    /// The book text inside the loop.
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HelperReply {
    pub instruction: String,
    pub reply: String,
    /// Marks on the book page itself, in page canvas pixels.
    pub page_items: Vec<CanvasItem>,
    /// The worked answer on the helper sheet, in sheet pixels from its own top.
    pub sheet_items: Vec<CanvasItem>,
}

fn helper_system_prompt(request: &HelpRequest) -> String {
    format!(
        "You are a patient tutor built into an e-ink tablet (reMarkable 2). The user is reading a book \
and asks for help with what is on the page: math problems, exercises, diagrams, hard passages. \
You answer by drawing with a pen on two surfaces.\n\n\
1. THE BOOK PAGE (page_items): a few marks only. Circle or underline what you refer to, draw an arrow, \
or write a short note (a word or a number) in white space or the margins. Never cover the book's text. \
{geometry}\n\n\
2. THE HELPER SHEET (sheet_items): a scratch sheet under the page where your worked answer goes. \
It is {sheet_width} px wide and as tall as you need; y = 0 is the top of the space for this answer \
(earlier work sits above it). Lay the work out like a good tutor's handwritten solution: one step per line, \
about 60 px between lines of 36 px text, diagrams, axes and graphs drawn with polylines, and the final \
answer clearly marked (for example boxed with a rect). Write math in plain text with Unicode symbols \
(× ÷ − ± √ ² ³ ⁿ ½ π θ ≤ ≥ ≠ ≈ ∞ ∫ ∑ Δ →); write fractions as (a)/(b) or draw a fraction bar. \
No markdown, no LaTeX. Explain why each step follows, briefly.\n\n\
{DRAWING_ITEMS}\n\n\
`instruction` is the handwritten instruction transcribed (or what you took the request to be). \
`reply` is one short sentence for the panel's status line.",
        geometry = page_geometry(request.page.width, request.page.height),
        sheet_width = request.sheet_width,
    )
}

fn helper_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "instruction": { "type": "string" },
            "reply": { "type": "string" },
            "page_items": items_schema(),
            "sheet_items": items_schema()
        },
        "required": ["instruction", "reply", "page_items", "sheet_items"],
        "additionalProperties": false
    })
}

fn helper_parts(request: HelpRequest) -> Vec<Part> {
    let mut parts = Vec::new();
    match request.instruction_png {
        Some(png) => {
            parts.push(Part::Image(png));
            parts.push(Part::text("Above: the user's handwritten instruction."));
        }
        None => parts.push(Part::text("The user wrote no instruction: explain or solve the part of the page they selected.")),
    }
    parts.push(Part::Image(request.page.png));
    parts.push(Part::Text(format!("Above: the page of \"{}\" the user is reading, with the coordinate grid. Its text:\n\n{}", request.book_title, request.page_text)));
    let count = request.selections.len();
    for (index, selection) in request.selections.into_iter().enumerate() {
        let description = describe_selection(&selection, index, count);
        parts.push(Part::Image(selection.png));
        parts.push(Part::Text(description));
    }
    if let Some(sheet) = request.sheet_png {
        parts.push(Part::Image(sheet));
        parts.push(Part::text("Above: the end of your earlier work on the helper sheet, for context. Your new answer goes below it."));
    }
    parts.push(Part::text("Help the user, drawing on the page and the helper sheet."));
    parts
}

/// What the model is told about one lassoed part; the user wants these focused on.
fn describe_selection(selection: &Selection, index: usize, count: usize) -> String {
    let [x, y, w, h] = selection.bounds;
    let which = if count == 1 { "the part".to_owned() } else { format!("part {} of {count}", index + 1) };
    let page = selection.page.map(|page| format!(" from page {page}")).unwrap_or_default();
    let place = if selection.on_current_page {
        format!(" It is on the page shown above, at canvas x {x:.0}, y {y:.0}, {w:.0} x {h:.0} px.")
    } else {
        " It is on another page, so don't mark it on the page shown.".to_owned()
    };
    format!("Above: {which} the user circled with the lasso{page}.{place} Focus on it. Its text:\n\n{}", selection.text)
}

pub fn help_with_page(request: HelpRequest) -> Result<HelperReply, String> {
    let client = Client::from_config()?;
    let system = helper_system_prompt(&request);
    let parts = helper_parts(request);
    let value = client.structured(Prompt { system: &system, parts: &parts, schema: helper_schema(), effort: Effort::High })?;
    serde_json::from_value(value).map_err(|e| format!("unexpected reply shape: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_prompt_states_exact_canvas_geometry() {
        let prompt = canvas_system_prompt(1176, 1568);
        assert!(prompt.contains("1404 x 1872 pixels"));
        assert!(prompt.contains("226 DPI"));
        assert!(prompt.contains("1176 x 1568"));
    }

    #[test]
    fn helper_reply_parses_and_the_prompt_names_both_surfaces() {
        let value = json!({
            "instruction": "solve 3",
            "reply": "Solved below.",
            "page_items": [{"kind": "ellipse", "points": [{"x": 100, "y": 400}, {"x": 900, "y": 520}], "text": "", "size": 0, "stroke_width": 4}],
            "sheet_items": [{"kind": "text", "points": [{"x": 20, "y": 20}], "text": "x = 4", "size": 36, "stroke_width": 0}]
        });
        let reply: HelperReply = serde_json::from_value(value).unwrap();
        assert_eq!((reply.page_items.len(), reply.sheet_items[0].text.as_str()), (1, "x = 4"));
        let request = HelpRequest {
            instruction_png: None,
            book_title: "Algebra".into(),
            page_text: String::new(),
            page: CanvasImage { png: Vec::new(), width: 1176, height: 1568 },
            selections: Vec::new(),
            sheet_png: None,
            sheet_width: 1200,
        };
        let prompt = helper_system_prompt(&request);
        assert!(prompt.contains("1200 px wide") && prompt.contains("1404 x 1872 pixels"));
    }

    #[test]
    fn selections_say_where_they_are() {
        let selection = |page, on_current_page| Selection { png: Vec::new(), page, on_current_page, bounds: [10.0, 20.0, 300.0, 40.0], text: "x² = 4".into() };
        let here = describe_selection(&selection(Some(12), true), 0, 1);
        assert!(here.contains("the part") && here.contains("page 12") && here.contains("x 10, y 20"));
        let elsewhere = describe_selection(&selection(Some(3), false), 1, 2);
        assert!(elsewhere.contains("part 2 of 2") && elsewhere.contains("another page"));
    }

    #[test]
    fn canvas_reply_parses_from_schema_shaped_json() {
        let value = json!({
            "instruction": "draw a box",
            "reply": "Done.",
            "items": [{"kind": "rect", "points": [{"x": 10, "y": 20}, {"x": 110, "y": 220}], "text": "", "size": 0, "stroke_width": 4}]
        });
        let reply: CanvasReply = serde_json::from_value(value).unwrap();
        assert_eq!(reply.items[0].points[1], CanvasPoint { x: 110.0, y: 220.0 });
    }
}
