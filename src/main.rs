//! Marginalia: a pen-first launcher for the reMarkable 2.

mod ai;
mod board;
/// The computer's window onto a shared board.
#[cfg(all(feature = "emulator", feature = "clipper"))]
mod board_window;
#[cfg(feature = "clipper")]
mod clipper;
mod config;
mod device_settings;
mod device_status;
mod feedback;
mod geometry;
mod gfx;
mod ink;
mod input;
mod library;
mod pdf;
mod platform;
mod reader;
mod screenshots;
mod system_info;
mod ui;
mod web;
mod wifi;

use anyhow::Context;
use platform::Platform;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage:
  marginalia                          run in the desktop emulator
  marginalia --device                 run on the reMarkable (stock UI must be stopped;
                                      use tools/marginalia-device)
  marginalia --import <book>          copy an .epub or .pdf into the library
  marginalia --import-notes [<dir>]   copy the stock app's notebooks, and handwriting on
                                      its books, into the library (Marginalia stopped)
  marginalia --clip <url> [<dir>]     save a web article (text, photos, charts) as an
                                      epub in the Web articles folder, or in <dir>
  marginalia --board [<ip>[:<port>]]   share the board open on the tablet: write on both,
                                      paste pictures, record videos (default 10.11.99.1)
  marginalia --lock-screen-art <from> <to>
                                      make a folder of pictures ready for the lock screen
                                      (tools/marginalia-device does this for LOCK_SCREEN_ART)
  marginalia --screenshot <scene> <out.png>
                                      render a scene headlessly (library, notebook,
                                      lasso, reader, reader-settings, contents, reader-notes,
                                      reader-magnifier, ai-panel, ai-note, tablet,
                                      tablet-connected, pdf, pdf-magnifier, pdf-zoom, pdf-pinching, library-pdf, lock[:<n>|:all],
                                      pdf:<file.pdf>[:<page>], agents:<hub inbox>[:<folder>],
                                      document:<id>[:<page>])
  marginalia --feedback-pages <reply.pdf> <notes.json> <out-dir>
                                      draw the pages of an agent's reply written on, as
                                      PNGs for the agent hub; prints their paths";

/// Upper bound on how long the loop sleeps when idle; keeps ticks responsive.
const IDLE_SLEEP: Duration = Duration::from_millis(4);

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => run_emulator(),
        ["--device"] => run_device(),
        ["--import", path] => import(PathBuf::from(path)),
        ["--import-notes"] => import_notes(&config::stock_library_dir()),
        ["--import-notes", dir] => import_notes(&PathBuf::from(dir)),
        ["--screenshot", scene, out] => screenshots::render(scene, &PathBuf::from(out)),
        ["--feedback-pages", pdf, notes, out_dir] => feedback::run(&PathBuf::from(pdf), &PathBuf::from(notes), &PathBuf::from(out_dir)),
        ["--lock-screen-art", from, to] => {
            let count = ui::lock_screen::prepare_art(&PathBuf::from(from), &PathBuf::from(to))?;
            println!("prepared {count} pictures");
            Ok(())
        }
        ["--board"] => run_board(None),
        ["--board", host] => run_board(Some(host)),
        ["--board-screenshot", out] => board_screenshot(&PathBuf::from(out)),
        ["--clip", url] => clip(url, None),
        ["--clip", url, out_dir] => clip(url, Some(PathBuf::from(out_dir))),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

pub fn build_context() -> anyhow::Result<ui::UiContext> {
    let store = library::Store::open(config::data_dir()).context("opening the data directory")?;
    let mut library = store.load_library();
    let added = store.import_new_books(&mut library)
        + library::stock::sync(&mut library, &config::stock_library_dir())
        + library::agents::sync(&mut library, &config::agents_dir());
    if added > 0 {
        store.save_library(&library)?;
    }
    Ok(ui::UiContext { text: gfx::TextRenderer::new(gfx::Fonts::load()), store, library })
}

fn import(path: PathBuf) -> anyhow::Result<()> {
    let store = library::Store::open(config::data_dir())?;
    let copied = store.copy_into_books(&path)?;
    let mut library = store.load_library();
    let added = store.import_new_books(&mut library);
    store.save_library(&library)?;
    println!("imported {} ({added} new) into {}", copied.display(), store.root().display());
    Ok(())
}

/// Prints what was copied; problems with single pages don't stop the rest.
fn import_notes(stock_dir: &std::path::Path) -> anyhow::Result<()> {
    let store = library::Store::open(config::data_dir())?;
    let mut library = store.load_library();
    let report = library::import_notes::run(&store, &mut library, stock_dir);
    store.save_library(&library)?;
    println!("copied {} notebooks ({} pages) and handwriting on {} books ({} pages): {} strokes", report.notebooks, report.notebook_pages, report.books, report.book_pages, report.strokes);
    println!("{} already up to date", report.unchanged);
    for name in &report.kept {
        println!("kept as edited in Marginalia, though it also changed in the stock app: {name}");
    }
    for problem in &report.problems {
        println!("problem: {problem}");
    }
    Ok(())
}

/// Clips into the local library's articles (so the emulator shows it) unless
/// a folder is given; prints the EPUB's path last, for `marginalia-send`.
#[cfg(feature = "clipper")]
fn clip(url: &str, out_dir: Option<PathBuf>) -> anyhow::Result<()> {
    let store = library::Store::open(config::data_dir())?;
    let path = clipper::clip(url, &out_dir.clone().unwrap_or_else(|| store.articles_dir()))?;
    if out_dir.is_none() {
        let mut library = store.load_library();
        store.import_new_books(&mut library);
        store.save_library(&library)?;
    }
    println!("{}", path.display());
    Ok(())
}

#[cfg(not(feature = "clipper"))]
fn clip(_url: &str, _out_dir: Option<PathBuf>) -> anyhow::Result<()> {
    anyhow::bail!("this build can't clip articles; run --clip on the computer")
}

#[cfg(all(feature = "emulator", feature = "clipper"))]
fn run_board(host: Option<&str>) -> anyhow::Result<()> {
    board_window::run(host.unwrap_or(board_window::TABLET_ADDRESS))
}

#[cfg(all(feature = "emulator", feature = "clipper"))]
fn board_screenshot(out: &std::path::Path) -> anyhow::Result<()> {
    board_window::screenshot(out)
}

#[cfg(not(all(feature = "emulator", feature = "clipper")))]
fn run_board(_host: Option<&str>) -> anyhow::Result<()> {
    anyhow::bail!("the board window runs on the computer: marginalia --board")
}

#[cfg(not(all(feature = "emulator", feature = "clipper")))]
fn board_screenshot(_out: &std::path::Path) -> anyhow::Result<()> {
    anyhow::bail!("the board window runs on the computer")
}

#[cfg(feature = "emulator")]
fn run_emulator() -> anyhow::Result<()> {
    let mut platform = platform::emulator::Emulator::new(config::SCREEN_WIDTH, config::SCREEN_HEIGHT)?;
    run_app(&mut platform)
}

#[cfg(not(feature = "emulator"))]
fn run_emulator() -> anyhow::Result<()> {
    anyhow::bail!("this build has no emulator; run with --device on the tablet")
}

fn run_device() -> anyhow::Result<()> {
    let executable = std::env::current_exe().context("locating the marginalia binary")?;
    let install_dir = executable.parent().context("binary has no parent directory")?;
    let mut platform = platform::device::Device::start(install_dir)?;
    run_app(&mut platform)
}

fn run_app(platform: &mut impl Platform) -> anyhow::Result<()> {
    ui::clear_computer_flags();
    let mut app = ui::App::new(build_context()?);
    run(&mut app, platform);
    app.shutdown();
    ui::clear_computer_flags();
    Ok(())
}

fn run(app: &mut ui::App, platform: &mut impl Platform) {
    while platform.is_running() && !app.wants_exit() {
        let started = Instant::now();
        for event in platform.poll() {
            app.handle(event);
        }
        app.tick();
        let drawing = Instant::now();
        if let Some((region, refresh)) = app.frame() {
            let drawn = drawing.elapsed();
            platform.present(app.canvas(), region, refresh);
            if refresh == ui::Refresh::Page {
                // For tuning page turns on the tablet: input to frame, then frame to panel.
                eprintln!("marginalia: page turn drawn in {} ms, sent in {} ms", drawn.as_millis(), drawing.elapsed().saturating_sub(drawn).as_millis());
            }
        }
        platform.settle(app.canvas());
        if app.take_sleep_request() {
            platform.sleep();
        }
        // Read the clock once: a second reading can land past IDLE_SLEEP, and
        // subtracting durations below zero panics (it ended a run on the tablet).
        if let Some(remaining) = IDLE_SLEEP.checked_sub(started.elapsed()) {
            std::thread::sleep(remaining);
        }
    }
}
