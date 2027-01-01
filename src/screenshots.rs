//! Headless scenes for checking the UI without a window. Each scene builds a
//! fresh library in a temporary directory, drives the real app with synthetic
//! pen input, and saves the final frame as a PNG.

use anyhow::Context;
use crate::device_status::{Battery, DeviceStatus};
use crate::geometry::Point;
use crate::ink::{Author, InkTool, Stroke};
use crate::input::{InputEvent, Key, PenEnd, Phase};
use crate::library::{DocumentKind, NotebookContent, Page, Template, TextItem};
use crate::ui::{App, UiContext};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn render(scene: &str, out: &Path) -> anyhow::Result<()> {
    // `lock` shows the lock screen's first artwork; `lock:<n>` the nth, `lock:all` every one.
    if let Some(which) = scene.strip_prefix("lock").map(|rest| rest.trim_start_matches(':')) {
        return render_lock_screen(which, out);
    }
    if let Some(spec) = scene.strip_prefix("document:") {
        return render_document(spec, out);
    }
    let home = std::env::temp_dir().join(format!("marginalia-scene-{scene}-{}-{}", std::process::id(), crate::library::model::now_seconds()));
    std::fs::create_dir_all(home.join("books"))?;
    write_sample_epub(&home.join("books/the-quiet-archive.epub"))?;
    std::env::set_var("MARGINALIA_HOME", &home);
    // `article:<file.epub>[:<page>]` opens a clipped article (or any EPUB) at a page.
    let article = scene.strip_prefix("article:").map(parse_article_scene).transpose()?;
    if let Some((epub, _)) = &article {
        let articles = home.join("books/articles");
        std::fs::create_dir_all(&articles)?;
        std::fs::copy(epub, articles.join(epub.file_name().unwrap_or_default()))?;
    }
    // `pdf` writes on a sample PDF, `pdf-magnifier` then hovers the magnifier
    // over it, `pdf-zoom` pinches it to 250% (`pdf-pinching` stops with the
    // fingers still down); `pdf:<file.pdf>[:<page>]` opens any PDF at a page.
    let pdf = match scene.strip_prefix("pdf:") {
        Some(spec) => Some(parse_article_scene(spec)?),
        None if matches!(scene, "pdf" | "pdf-magnifier" | "pdf-zoom" | "pdf-pinching" | "library-pdf") => Some((PathBuf::new(), SAMPLE_PDF_PAGE)),
        None => None,
    };
    if let Some((file, _)) = &pdf {
        add_pdf(&home.join("books"), file)?;
    }
    // `agents:<hub inbox>[:<folder name>]` shows the Agents folder (or the first
    // folder whose name starts with the given text, or home for an empty one)
    // filled from an agent hub inbox.
    let agents = scene.strip_prefix("agents:").map(|spec| match spec.split_once(':') {
        Some((inbox, folder)) => (PathBuf::from(inbox), folder.to_owned()),
        None => (PathBuf::from(spec), crate::library::agents::AGENTS_FOLDER_NAME.to_owned()),
    });
    if let Some((inbox, _)) = &agents {
        copy_dir(inbox, &home.join("agents")).with_context(|| format!("copying {}", inbox.display()))?;
    }
    // `new-agent` opens the New agent page with sample machines and a written task.
    if scene == "new-agent" {
        std::fs::create_dir_all(home.join("agents"))?;
        std::fs::write(home.join("agents/launch.json"), SAMPLE_LAUNCH)?;
    }
    // `permission` puts up a sample permission prompt over the library.
    if scene == "permission" {
        std::fs::create_dir_all(home.join("agents"))?;
        std::fs::write(home.join("agents/prompts.json"), SAMPLE_PROMPT)?;
    }
    // `tour[:<page>]` shows the welcome tour; every other scene is past it.
    let tour_page = scene.strip_prefix("tour").map(|page| page.trim_start_matches(':').parse::<usize>().unwrap_or(1));
    if tour_page.is_none() {
        crate::ui::mark_tour_seen();
    }
    let mut ctx = crate::build_context()?;
    seed_library(&mut ctx)?;
    if scene == "library-recents" {
        // As if every document had been opened, the last one most recently.
        for (order, document) in ctx.library.documents.iter_mut().enumerate() {
            document.modified = document.created + 1 + order as u64;
        }
    }
    let pdf_id = ctx.library.documents.iter().find(|d| matches!(d.kind, DocumentKind::Pdf { .. })).map(|d| d.id.clone());
    if scene == "reader-helper" {
        seed_helper_sheets(&ctx)?;
    }
    let article_id = article.as_ref().and_then(|_| {
        ctx.library.documents.iter().find(|d| matches!(&d.kind, DocumentKind::Ebook { file } if file.starts_with(home.join("books/articles")))).map(|d| d.id.clone())
    });
    let agents_folder = agents.as_ref().and_then(|(_, name)| ctx.library.folders.iter().find(|f| f.name.starts_with(name.as_str())).map(|f| f.id.clone()));
    let mut app = App::new(ctx);
    app.freeze_status(SCENE_STATUS);
    settle(&mut app);
    if let Some(page) = tour_page {
        for _ in 1..page {
            app.handle(InputEvent::Key(Key::Right));
            settle(&mut app);
        }
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {}", out.display());
        return Ok(());
    }
    // `settings` taps the clock to open the settings; `settings-password` goes
    // on to the password page for a network (with the emulator's pretend Wi-Fi).
    if let Some(page) = scene.strip_prefix("settings") {
        let clock = Point::new(crate::config::SCREEN_WIDTH as f32 / 2.0, 20.0);
        for phase in [Phase::Down, Phase::Up] {
            app.handle(InputEvent::Pen { phase, pos: clock, pressure: 1.0, end: PenEnd::Finger });
        }
        settle(&mut app);
        if page == "-password" {
            app.show_settings_password("Library");
        }
        app.frame();
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {}", out.display());
        return Ok(());
    }
    if scene == "new-agent" {
        app.start_new_agent();
        settle(&mut app);
        for line in 0..3 {
            stroke(&mut app, &scribble(120.0, 1200.0 + line as f32 * 80.0, 900.0 - line as f32 * 200.0), PenEnd::Tip);
        }
        app.frame();
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {}", out.display());
        return Ok(());
    }
    if scene == "permission" {
        app.show_waiting_prompt();
        app.frame();
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {}", out.display());
        return Ok(());
    }
    if let Some((_, name)) = &agents {
        // An empty name (`agents:<inbox>:`) shows the home screen with the Agents folder on it.
        if !name.is_empty() {
            app.open_folder(agents_folder.with_context(|| format!("no folder named {name}"))?);
            settle(&mut app);
        }
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {}", out.display());
        return Ok(());
    }
    if let (Some((_, page)), Some(id), false) = (&pdf, pdf_id, scene == "library-pdf") {
        app.open_document(id);
        settle_pdf(&mut app);
        for _ in 1..*page {
            app.handle(InputEvent::Key(Key::Right));
            settle_pdf(&mut app);
        }
        if matches!(scene, "pdf" | "pdf-magnifier" | "pdf-zoom" | "pdf-pinching") {
            // A margin note beside the text, and a circle around the heading.
            for (i, width) in [300.0, 220.0].iter().enumerate() {
                stroke(&mut app, &scribble(980.0, 820.0 + i as f32 * 70.0, *width), PenEnd::Tip);
            }
            let circle: Vec<Point> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0 * std::f32::consts::TAU;
                    Point::new(400.0 + 260.0 * t.cos(), 260.0 + 70.0 * t.sin())
                })
                .collect();
            stroke(&mut app, &circle, PenEnd::Tip);
        }
        if scene == "pdf-magnifier" {
            tap(&mut app, MAGNIFIER_BUTTON.0, MAGNIFIER_BUTTON.1);
            settle(&mut app);
            // Over the line of text under the circled heading, on the page drawn
            // smaller above the pane; the sharp view lands a moment later.
            app.handle(InputEvent::Hover { pos: Some(Point::new(477.0, 217.0)) });
            settle_pdf(&mut app);
        }
        if matches!(scene, "pdf-zoom" | "pdf-pinching") {
            // Two fingers spreading around the circled heading.
            let heading = Point::new(400.0, 260.0);
            app.handle(InputEvent::Pinch { phase: Phase::Down, center: heading, scale: 1.0 });
            app.handle(InputEvent::Pinch { phase: Phase::Move, center: heading, scale: 1.8 });
            if scene == "pdf-zoom" {
                app.handle(InputEvent::Pinch { phase: Phase::Up, center: heading, scale: 2.5 });
                settle_pdf(&mut app);
            }
        }
        settle(&mut app);
        app.canvas().save_png(out)?;
        println!("{scene}: wrote {} (data in {})", out.display(), home.display());
        return Ok(());
    }
    match (article, article_id) {
        (Some((_, page)), Some(id)) => {
            app.open_document(id);
            for _ in 1..page {
                app.handle(InputEvent::Key(Key::Right));
                settle(&mut app);
            }
        }
        (Some((epub, _)), None) => anyhow::bail!("{} did not import as a book", epub.display()),
        _ => play(scene, &mut app)?,
    }
    settle(&mut app);
    app.canvas().save_png(out)?;
    println!("{scene}: wrote {} (data in {})", out.display(), home.display());
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The page the `pdf` scene writes on.
const SAMPLE_PDF_PAGE: usize = 2;
const SAMPLE_PDF_PAGES: usize = 5;

/// Puts `file` (or, if empty, a sample paper) into the books folder.
/// Screenshots must not change with the time of day or the laptop's battery.
const SCENE_STATUS: DeviceStatus = DeviceStatus { hour: 10, minute: 34, battery: Some(Battery { percent: 82, charging: false }), wifi: true };

fn add_pdf(books: &Path, file: &Path) -> anyhow::Result<()> {
    if file.as_os_str().is_empty() {
        std::fs::write(books.join("sample-paper.pdf"), crate::pdf::sample::document("A Sample Paper", SAMPLE_PDF_PAGES))?;
    } else {
        std::fs::copy(file, books.join(file.file_name().unwrap_or_default()))?;
    }
    Ok(())
}

fn parse_article_scene(spec: &str) -> anyhow::Result<(PathBuf, usize)> {
    match spec.rsplit_once(':') {
        Some((file, page)) if page.parse::<usize>().is_ok() => Ok((PathBuf::from(file), page.parse()?)),
        _ => Ok((PathBuf::from(spec), 1)),
    }
}

/// `document:<id>[:<page>]`: a document of the library in `MARGINALIA_HOME`, e.g. to
/// check notes copied from the stock app. Opening it remembers the page, as usual.
fn render_document(spec: &str, out: &Path) -> anyhow::Result<()> {
    let (id, page) = parse_article_scene(spec)?;
    let id = id.to_string_lossy().into_owned();
    let mut ctx = crate::build_context()?;
    let document = ctx.library.document_mut(&id).with_context(|| format!("no document {id}"))?;
    document.last_page = page.saturating_sub(1);
    document.position = Some(crate::reader::Position::chapter_start(document.last_page));
    let mut app = App::new(ctx);
    app.open_document(id);
    settle_pdf(&mut app);
    app.canvas().save_png(out)
}

/// Grid slots on the seeded home screen: three folders come first, then documents.
/// Documents on the home grid, after the chips (Ebooks and the folders, one row).
const LECTURE_NOTES_CARD: usize = 1;
const GARDEN_PLAN_CARD: usize = 0;
/// The reader's footer: the lasso and the page number.
const LASSO_BUTTON: (f32, f32) = (440.0, 1832.0);
const PAGE_NUMBER: (f32, f32) = (702.0, 1832.0);
/// The larger A on the Themes & Settings sheet.
const LARGER_TEXT: (f32, f32) = (1200.0, 1100.0);
/// Right of the AI button.
const MAGNIFIER_BUTTON: (f32, f32) = (1048.0, 1832.0);
/// Renders lock screens; `which` is empty (the first), a number, or `all`
/// (written as `<out>-01.png`, `<out>-02.png`, …).
fn render_lock_screen(which: &str, out: &Path) -> anyhow::Result<()> {
    let screen = crate::ui::lock_screen::LockScreen::load(&crate::config::lock_screen_art_dir());
    let mut text = crate::gfx::TextRenderer::new(crate::gfx::Fonts::load());
    let mut canvas = crate::gfx::Canvas::new(crate::config::SCREEN_WIDTH, crate::config::SCREEN_HEIGHT);
    let mut draw = |index: usize, path: &Path| -> anyhow::Result<()> {
        screen.draw_artwork(&mut canvas, &mut text, Some(index));
        canvas.save_png(path)
    };
    match which {
        "all" => (0..screen.artwork_count()).try_for_each(|index| {
            let stem = out.with_extension("");
            draw(index, &PathBuf::from(format!("{}-{:02}.png", stem.display(), index + 1)))
        }),
        "" => draw(0, out),
        number => draw(number.parse::<usize>().context("lock:<n> wants a number")?.saturating_sub(1), out),
    }
}

/// Drawer rows: Ebooks, and Tablet mode below the divider.
const EBOOKS_ITEM: usize = 3;
const SEARCH_BUTTON: (f32, f32) = (954.0, 60.0);
const HIDE_KEYBOARD_BUTTON: (f32, f32) = (1239.0, 182.0);
/// The search keyboard's N and O.
const KEYS_N_O: [(f32, f32); 2] = [(969.0, 1716.0), (1169.0, 1528.0)];
/// Longer than the pause in typing that the search waits for.
const SEARCH_PAUSE: Duration = Duration::from_millis(500);
const TABLET_MODE_ITEM: usize = 7;
/// Top of the card grid: under one row of folder chips at home; right under the bar in collections.
const HOME_GRID_TOP: f32 = 120.0 + 84.0 + 20.0;
const COLLECTION_GRID_TOP: f32 = 120.0;

fn play(scene: &str, app: &mut App) -> anyhow::Result<()> {
    match scene {
        "library" | "library-recents" => {}
        "library-pdf" => open_drawer_item(app, EBOOKS_ITEM),
        "search" | "search-results" => {
            tap(app, SEARCH_BUTTON.0, SEARCH_BUTTON.1);
            for (x, y) in KEYS_N_O {
                tap(app, x, y);
            }
            std::thread::sleep(SEARCH_PAUSE);
            settle(app);
            if scene == "search-results" {
                tap(app, HIDE_KEYBOARD_BUTTON.0, HIDE_KEYBOARD_BUTTON.1);
            }
        }
        "library-drawer" => tap(app, 56.0, 60.0),
        "library-read" => {
            // Read a few pages, go home: the card shows the page and the sort button cycles.
            open_drawer_item(app, EBOOKS_ITEM);
            open_card(app, COLLECTION_GRID_TOP, 0);
            for _ in 0..6 {
                app.handle(InputEvent::Key(Key::Right));
                settle(app);
            }
            app.handle(InputEvent::Key(Key::Escape));
            settle(app);
            tap(app, 1404.0 - 16.0 - 2.0 * 96.0 - 16.0 - 85.0, 60.0); // sort: Recent → Title
        }
        "notebook" => open_card(app, HOME_GRID_TOP, LECTURE_NOTES_CARD),
        "lasso" => {
            open_card(app, HOME_GRID_TOP, LECTURE_NOTES_CARD);
            tap(app, 52.0, 52.0 + 4.0 * 94.0); // lasso tool
            let loop_points: Vec<Point> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0 * std::f32::consts::TAU;
                    Point::new(560.0 + 360.0 * t.cos(), 470.0 + 150.0 * t.sin())
                })
                .collect();
            stroke(app, &loop_points, PenEnd::Tip);
        }
        "ai-panel" => {
            open_card(app, HOME_GRID_TOP, LECTURE_NOTES_CARD);
            tap(app, 52.0, 52.0 + 8.0 * 94.0); // AI toggle
            for (i, word) in [180.0, 330.0, 520.0].iter().enumerate() {
                stroke(app, &scribble(*word, 1400.0, 120.0 + i as f32 * 25.0), PenEnd::Tip);
            }
        }
        "ai-note" => open_card(app, HOME_GRID_TOP, GARDEN_PLAN_CARD),
        "reader" | "reader-settings" | "contents" | "reader-notes" | "reader-magnifier" => {
            open_drawer_item(app, EBOOKS_ITEM);
            open_card(app, COLLECTION_GRID_TOP, 0);
            for _ in 0..3 {
                app.handle(InputEvent::Key(Key::Right));
                settle(app);
            }
            if scene == "reader-magnifier" {
                tap(app, MAGNIFIER_BUTTON.0, MAGNIFIER_BUTTON.1);
                app.handle(InputEvent::Hover { pos: Some(Point::new(500.0, 900.0)) });
                return Ok(());
            }
            if scene == "reader-notes" {
                // A margin note: three scribbled lines in the right margin area.
                for (i, width) in [520.0, 380.0, 450.0].iter().enumerate() {
                    stroke(app, &scribble(160.0, 640.0 + i as f32 * 70.0, *width), PenEnd::Tip);
                }
                return Ok(());
            }
            if scene != "reader" {
                tap(app, 702.0, 1872.0 - 40.0); // page number: show chrome
            }
            if scene == "reader-settings" {
                tap(app, 1404.0 - 16.0 - 2.0 * 96.0 + 40.0, 60.0); // Aa
                tap(app, LARGER_TEXT.0, LARGER_TEXT.1);
                tap(app, LARGER_TEXT.0, LARGER_TEXT.1);
            }
            if scene == "contents" {
                tap(app, 1404.0 - 16.0 - 96.0 + 40.0, 60.0); // contents
            }
        }
        "reader-helper" => {
            open_drawer_item(app, EBOOKS_ITEM);
            open_card(app, COLLECTION_GRID_TOP, 0);
            for _ in 0..3 {
                app.handle(InputEvent::Key(Key::Right));
                settle(app);
            }
            // The AI button right of the page number; a lasso loop would call the real AI.
            tap(app, 964.0, 1832.0);
        }
        "reader-footer" => {
            open_drawer_item(app, EBOOKS_ITEM);
            open_card(app, COLLECTION_GRID_TOP, 0);
            tap(app, LASSO_BUTTON.0, LASSO_BUTTON.1);
        }
        "reader-chrome" => {
            open_first_book(app);
            tap(app, PAGE_NUMBER.0, PAGE_NUMBER.1);
        }
        "reader-lasso" => {
            // One loop, then the request written beside it, waiting on the flag.
            open_first_book(app);
            tap(app, LASSO_BUTTON.0, LASSO_BUTTON.1);
            stroke(app, &ellipse(Point::new(702.0, 420.0), 600.0, 190.0), PenEnd::Tip);
            stroke(app, &zigzag(Point::new(160.0, 700.0), 420.0), PenEnd::Tip);
        }
        "reader-lasso-sent" => {
            open_first_book(app);
            tap(app, LASSO_BUTTON.0, LASSO_BUTTON.1);
            stroke(app, &ellipse(Point::new(702.0, 420.0), 600.0, 190.0), PenEnd::Tip);
            stroke(app, &zigzag(Point::new(160.0, 700.0), 420.0), PenEnd::Tip);
            tap(app, 1302.0 - 246.0 + 85.0, 610.0 + 12.0 + 32.0); // To AI, under the loop's right edge
        }
        "reader-collect" => {
            // Double-tap: collect a part, then the page pad.
            open_first_book(app);
            let lasso = Point::new(LASSO_BUTTON.0, LASSO_BUTTON.1);
            for _ in 0..2 {
                pen(app, Phase::Down, lasso, PenEnd::Tip);
                pen(app, Phase::Up, lasso, PenEnd::Tip);
            }
            settle(app);
            stroke(app, &ellipse(Point::new(702.0, 700.0), 600.0, 160.0), PenEnd::Tip);
            app.handle(InputEvent::Key(Key::Right));
            settle(app);
            tap(app, 1404.0 - 16.0 - 96.0 - 16.0 - 150.0 - 16.0 - 75.0, 60.0); // Page
            tap(app, 702.0 - 144.0, 120.0 + 24.0 + 90.0 + 48.0); // 1
            tap(app, 702.0, 120.0 + 24.0 + 90.0 + 48.0); // 2
        }
        #[cfg(feature = "emulator")]
        "board" => share_a_board(app)?,
        "tablet" => open_drawer_item(app, TABLET_MODE_ITEM),
        "tablet-connected" => {
            // What `marginalia-tablet watch` reports for a 16:10 laptop screen.
            std::fs::write(crate::ui::tablet_link_file(), "right fill 3072 1920\n")?;
            open_drawer_item(app, TABLET_MODE_ITEM);
        }
        other => anyhow::bail!("unknown scene {other}"),
    }
    Ok(())
}

/// A worked answer on every book's helper sheet, as the AI would leave it.
fn seed_helper_sheets(ctx: &UiContext) -> anyhow::Result<()> {
    use crate::ink::Author;
    use crate::library::HelperSheet;
    let line = |y: f32, size: f32, text: &str| TextItem { x: 20.0, y, width: 1100.0, size, text: text.into(), author: Author::Ai };
    let mut sheet = HelperSheet {
        texts: vec![
            line(0.0, 26.0, "• solve x² − 5x + 6 = 0"),
            line(60.0, 36.0, "x² − 5x + 6 = 0"),
            line(120.0, 36.0, "Find two numbers that multiply to 6 and add to −5: −2 and −3"),
            line(240.0, 36.0, "(x − 2)(x − 3) = 0"),
            line(300.0, 36.0, "x − 2 = 0  or  x − 3 = 0"),
            line(380.0, 40.0, "x = 2  or  x = 3"),
        ],
        ..HelperSheet::default()
    };
    let boxed = [Point::new(10.0, 370.0), Point::new(380.0, 370.0), Point::new(380.0, 440.0), Point::new(10.0, 440.0), Point::new(10.0, 370.0)];
    sheet.strokes.push(Stroke::from_points(InkTool::Fineliner, 4.0, &boxed, Author::Ai));
    // The parabola, crossing the axis at the two roots.
    let (origin, unit) = (Point::new(760.0, 560.0), 60.0);
    sheet.strokes.push(Stroke::from_points(InkTool::Fineliner, 3.0, &[Point::new(560.0, 560.0), Point::new(1160.0, 560.0)], Author::Ai));
    let curve: Vec<Point> = (0..=40)
        .map(|i| {
            let x = 0.5 + i as f32 * 0.1;
            Point::new(origin.x + x * unit, origin.y - (x * x - 5.0 * x + 6.0) * unit)
        })
        .collect();
    sheet.strokes.push(Stroke::from_points(InkTool::Fineliner, 4.0, &curve, Author::Ai));
    sheet.texts.push(line(600.0, 30.0, "The graph crosses the x-axis at 2 and 3."));
    sheet.height = 660.0;
    for document in ctx.library.documents.iter().filter(|d| matches!(d.kind, DocumentKind::Ebook { .. })) {
        ctx.store.save_helper_sheet(&document.id, &sheet)?;
    }
    Ok(())
}

#[cfg(feature = "emulator")]
/// Creates a board on the tablet, connects a pretend computer to it over the
/// network, and writes on both: each side's strokes must reach the other.
fn share_a_board(app: &mut App) -> anyhow::Result<()> {
    use crate::board::link::Connector;
    use crate::board::session::Session;
    use crate::board::{Board, PenColor, BOARD_PORT};
    const CREATE_BUTTON: (f32, f32) = (1332.0, 60.0);
    const BOARD_MENU_ROW: (f32, f32) = (1162.0, 396.0);
    tap(app, CREATE_BUTTON.0, CREATE_BUTTON.1);
    tap(app, BOARD_MENU_ROW.0, BOARD_MENU_ROW.1);
    let connector = Connector::start(std::net::SocketAddr::from(([127, 0, 0, 1], BOARD_PORT)));
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let link = loop {
        settle(app);
        if let Some(link) = connector.connected() {
            break link;
        }
        anyhow::ensure!(Instant::now() < deadline, "the computer could not connect to the board");
    };
    let mut computer = Session::new(Board::default(), 'd');
    computer.connect(link, false);
    // The computer draws a parabola in green; the tablet writes a line with the pen.
    let parabola = |x: f32| Point::new(x, 1100.0 - ((x - 700.0) / 20.0).powi(2));
    computer.pick_pen(PenColor::Green);
    computer.begin_stroke(parabola(300.0), 0.5);
    for step in 1..=40 {
        computer.extend_stroke(parabola(300.0 + step as f32 * 20.0), 0.5);
    }
    computer.end_stroke();
    stroke(app, &zigzag(Point::new(200.0, 1300.0), 900.0), PenEnd::Tip);
    for _ in 0..20 {
        settle(app);
        computer.receive();
    }
    let strokes = computer.board().strokes.len();
    eprintln!("board: the computer sees {strokes} strokes (its own and the tablet's)");
    anyhow::ensure!(strokes == 2, "the tablet's stroke did not reach the computer");
    Ok(())
}

fn open_first_book(app: &mut App) {
    open_drawer_item(app, EBOOKS_ITEM);
    open_card(app, COLLECTION_GRID_TOP, 0);
}

fn ellipse(center: Point, rx: f32, ry: f32) -> Vec<Point> {
    const STEPS: usize = 48;
    (0..=STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32 * std::f32::consts::TAU;
            Point::new(center.x + rx * t.cos(), center.y + ry * t.sin())
        })
        .collect()
}

/// A handwriting-like scribble `width` wide.
fn zigzag(start: Point, width: f32) -> Vec<Point> {
    const STEPS: usize = 24;
    (0..=STEPS).map(|i| Point::new(start.x + width * i as f32 / STEPS as f32, start.y + if i % 2 == 0 { 0.0 } else { 40.0 })).collect()
}

/// Opens the menu drawer and taps one of its rows.
fn open_drawer_item(app: &mut App, row: usize) {
    tap(app, 56.0, 60.0);
    tap(app, 170.0, 180.0 + row as f32 * 84.0 + 38.0);
    settle(app);
}

/// Opens the n-th card of the home grid (4 columns, 3 rows), mirroring its layout.
fn open_card(app: &mut App, grid_top: f32, index: usize) {
    const COLUMNS: usize = 4;
    const ROWS: f32 = 3.0;
    const GAP: f32 = 40.0;
    const PAGER: f32 = 100.0;
    let width = (1404.0 - (COLUMNS as f32 + 1.0) * GAP) / COLUMNS as f32;
    let height = (1872.0 - grid_top - PAGER - GAP) / ROWS - GAP;
    let (col, row) = ((index % COLUMNS) as f32, (index / COLUMNS) as f32);
    tap(app, GAP + col * (width + GAP) + width / 2.0, grid_top + GAP + row * (height + GAP) + height / 2.0);
    settle(app);
}

fn pen(app: &mut App, phase: Phase, pos: Point, end: PenEnd) {
    app.handle(InputEvent::Pen { phase, pos, pressure: 0.5, end });
}

fn tap(app: &mut App, x: f32, y: f32) {
    let pos = Point::new(x, y);
    pen(app, Phase::Down, pos, PenEnd::Tip);
    pen(app, Phase::Up, pos, PenEnd::Tip);
    settle(app);
}

fn stroke(app: &mut App, points: &[Point], end: PenEnd) {
    let Some((first, rest)) = points.split_first() else { return };
    pen(app, Phase::Down, *first, end);
    for p in rest {
        pen(app, Phase::Move, *p, end);
    }
    pen(app, Phase::Up, *points.last().unwrap_or(first), end);
    settle(app);
}

/// Lets background work (pagination, prefetch) catch up, then draws.
/// Real PDF pages can take a while to render; give them time to land.
fn settle_pdf(app: &mut App) {
    const PDF_SETTLE: Duration = Duration::from_millis(1500);
    let started = Instant::now();
    while started.elapsed() < PDF_SETTLE {
        settle(app);
    }
}

const SAMPLE_LAUNCH: &str = r#"{"machines":[{"name":"laptop","reachable":true,"agents":["claude-code","codex","antigravity","grok"],"spaces":[{"id":"sp0","name":"Coding"},{"id":"sp1","name":"Management"},{"id":"sp2","name":"Funding"},{"id":"sp3","name":"Opportunities"},{"id":"sp4","name":"Outside work"},{"id":"sp5","name":"Mathematics"},{"id":"sp6","name":"Learning"},{"id":"sp7","name":"Kept"}],"folders":[{"path":"/home/me/Documents/Misc","name":"Documents/Misc"},{"path":"/home/me/Documents/Projects","name":"Documents/Projects"}]},{"name":"desktop","reachable":false,"agents":[],"spaces":[],"folders":[]}]}"#;

const SAMPLE_PROMPT: &str = r#"{"prompts":[{"id":"sample","agent_key":"computer-t9-0","address":"t9","name":"Marginalia","agent":"claude-code","title":"Bash command","kind":"permission","context":["Bash command","cargo test --release --features emulator","Run the whole test suite with the emulator backend","Do you want to proceed?"],"options":["Yes","Yes, and don't ask again for cargo test commands in /home/me/Projects/marginalia","No, and tell Claude what to do differently (esc)"]}]}"#;

fn settle(app: &mut App) {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    for _ in 0..50 {
        app.tick();
        if Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    app.frame();
}

/// Handwriting-like loops: a run of connected arcs along a baseline.
fn scribble(x: f32, y: f32, width: f32) -> Vec<Point> {
    const LOOPS_PER_100PX: f32 = 4.0;
    let loops = (width / 100.0 * LOOPS_PER_100PX) as usize;
    let steps = loops * 12;
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let phase = t * loops as f32 * std::f32::consts::TAU;
            Point::new(x + t * width + 9.0 * phase.cos(), y - 18.0 * phase.sin().abs() - 6.0 * (phase * 0.37).sin())
        })
        .collect()
}

fn handwriting_page(template: Template, lines: &[(f32, &[f32])]) -> Page {
    let mut page = Page { template, ..Page::default() };
    for (y, words) in lines {
        let mut x = 180.0;
        for width in *words {
            let points = scribble(x, *y, *width);
            page.strokes.push(Stroke::from_points(InkTool::Ballpoint, 3.0, &points, Author::User));
            x += width + 40.0;
        }
    }
    page
}

fn seed_library(ctx: &mut UiContext) -> anyhow::Result<()> {
    let library = &mut ctx.library;
    let projects = library.create_folder("Projects", None);
    library.create_folder("Reading notes", None);
    let notebook = library.create_document("Lecture notes", DocumentKind::Notebook, None);
    let quick_folder = library.quick_notes_folder();
    let quick = library.create_document("Quick note 1", DocumentKind::QuickNote, Some(quick_folder));
    let ai_note = library.create_document("Garden plan", DocumentKind::AiNote, None);
    let _ = library.create_document("Sketches", DocumentKind::Notebook, Some(projects));

    let lines: [(f32, &[f32]); 5] = [
        (388.0, &[220.0, 140.0, 300.0]),
        (456.0, &[120.0, 260.0, 180.0, 90.0]),
        (524.0, &[300.0, 200.0]),
        (660.0, &[160.0, 120.0, 340.0]),
        (728.0, &[240.0, 180.0]),
    ];
    ctx.store.save_notebook(&notebook, &NotebookContent { pages: vec![handwriting_page(Template::Lined, &lines)] })?;
    ctx.store.save_notebook(&quick, &NotebookContent { pages: vec![handwriting_page(Template::Blank, &lines[..2])] })?;

    let mut garden = handwriting_page(Template::Dots, &[(300.0, &[260.0, 180.0])]);
    let bed = [Point::new(200.0, 600.0), Point::new(800.0, 600.0), Point::new(800.0, 1000.0), Point::new(200.0, 1000.0), Point::new(200.0, 600.0)];
    garden.strokes.push(Stroke::from_points(InkTool::Fineliner, 4.0, &bed, Author::Ai));
    garden.texts.push(TextItem {
        x: 220.0,
        y: 1030.0,
        width: 900.0,
        size: 34.0,
        text: "Raised bed: 600 × 400 px ≈ 6.7 × 4.5 cm on this page.\nTomatoes on the sunny (south) side.".into(),
        author: Author::Ai,
    });
    ctx.store.save_notebook(&ai_note, &NotebookContent { pages: vec![garden] })?;
    // Make the order on the home screen predictable: notebook, quick note's folder, AI note.
    for (id, age) in [(&notebook, 30), (&ai_note, 20)] {
        if let Some(doc) = ctx.library.document_mut(id) {
            doc.modified -= age;
        }
    }
    ctx.save_library();
    Ok(())
}

const SAMPLE_SENTENCES: [&str; 10] = [
    "The archive kept its quiet the way a lake keeps its cold, deep down and all year round.",
    "Nobody remembered who had first written in the margins, only that the notes had always been there.",
    "She turned the page and found her own handwriting, though she had never held this book before.",
    "Lamps were lit at four, whether or not anyone had come to read.",
    "Every shelf had a smell of its own: dust, cedar, rain, and something like oranges.",
    "The cataloguer worked slowly, because a misplaced book was a lost one.",
    "Outside, the tram rang its bell twice at the corner and moved on.",
    "Some readers came for answers; most came for the silence between them.",
    "In the last room the windows faced north, and the light there never changed.",
    "When the bell rang for closing, the pages seemed to settle like birds.",
];

fn sample_chapter(index: usize) -> String {
    const PARAGRAPHS_PER_CHAPTER: usize = 26;
    const SENTENCES_PER_PARAGRAPH: usize = 5;
    let mut body = format!("<h1>Chapter {}</h1>", index + 1);
    for p in 0..PARAGRAPHS_PER_CHAPTER {
        let sentences: Vec<&str> = (0..SENTENCES_PER_PARAGRAPH)
            .map(|s| SAMPLE_SENTENCES[(index * 7 + p * 3 + s * 5) % SAMPLE_SENTENCES.len()])
            .collect();
        let mut text = sentences.join(" ");
        if p == 2 {
            text = format!("<i>A note in the margin:</i> {text} <b>Remember this.</b>");
        }
        body.push_str(&format!("<p>{text}</p>"));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>Chapter {}</title></head><body>{body}</body></html>",
        index + 1
    )
}

/// Writes a small, valid EPUB with original sample text.
pub fn write_sample_epub(path: &PathBuf) -> anyhow::Result<()> {
    const CHAPTERS: usize = 8;
    let file = std::fs::File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default();
    zip.start_file("mimetype", stored)?;
    zip.write_all(b"application/epub+zip")?;
    zip.start_file("META-INF/container.xml", deflated)?;
    zip.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#)?;
    let manifest: String = (0..CHAPTERS).map(|i| format!(r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#)).collect();
    let spine: String = (0..CHAPTERS).map(|i| format!(r#"<itemref idref="c{i}"/>"#)).collect();
    zip.start_file("OEBPS/content.opf", deflated)?;
    write!(
        zip,
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">marginalia-sample</dc:identifier><dc:title>The Quiet Archive</dc:title><dc:language>en</dc:language></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    )?;
    for i in 0..CHAPTERS {
        zip.start_file(format!("OEBPS/c{i}.xhtml"), deflated)?;
        zip.write_all(sample_chapter(i).as_bytes())?;
    }
    zip.finish()?;
    Ok(())
}
