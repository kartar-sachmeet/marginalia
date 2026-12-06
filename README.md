# Marginalia

A pen-first launcher for the reMarkable 2, written in Rust. It looks and behaves like the
stock launcher (firmware 3.x layout: a "Marginalia" title bar with the menu behind ☰, an
Ebooks chip beside the folder chips, and notebooks straight below as covers), and adds:

- **Instant ebook reflow.** After a font, size, spacing or margin change, the page you are on
  is laid out right away, starting at your exact reading position. A background worker lays
  out your chapter first, then the nearest chapters. If you turn to a page it hasn't reached,
  that page is laid out on the spot and its chapter moves to the front of the queue.
- **Linked table of contents.** The contents button in the reader's top bar lists the book's
  chapters (from the EPUB, or from chapter headings); tap one to jump there.
- **Write on ebook pages.** Pen strokes on a page are kept as notes on that page and come back
  with its text; a pen tap still turns the page. The eraser end erases notes. Fingers never write.
- **Web articles.** `tools/marginalia-send <url>` cleans up a web page on the computer (Readability,
  as in Firefox's reader view), keeps its photos, charts (inline SVG charts too), diagrams and
  tables, and sends it to the tablet as an EPUB in the "Web articles" folder. See below.
- **PDFs.** PDFs open as pages you write on, like a notebook's: every pen, both erasers,
  the lasso, undo and Ask AI (which sees the PDF page and your ink). Pages render in the
  background, the next one ahead of time; the card shows the first page and how far you've
  read. Your ink is kept beside the PDF, which is never modified.
- **Pictures in books.** The reader shows images in EPUBs, scaled to the text column and never
  split across pages; tables read row by row and code keeps its line breaks.
- **Book covers** on library cards, decoded in the background and cached at card size, with
  the page you're on ("Page 7 of 56") and a progress bar. The sort button in the top bar
  cycles Recent (last read or edited) → Title → Added; the choice is remembered.
- **AI helper in books.** Beside the page number: the lasso and the AI button. Tap the lasso,
  circle a problem or passage, write what you want right there on the page, and tap the small
  "To AI" flag by the loop (✕ cancels). Double-tap the lasso to collect several parts first,
  from any pages: turn pages as usual, or tap Page in the bar and type a page number; then
  Done, write, and send. The AI marks up the page (circles, arrows, short margin notes,
  erasable) and works the answer out on a scrollable sheet in the panel: steps, diagrams and
  graphs, one answer under the other, so follow-ups build on it. Drag the sheet with a finger,
  or use its floating buttons (up, down, taller/shorter, clear); write on it with the pen too.
- **Quick page turns.** Book pages are copied to the screen without resampling and shown
  with the e-ink plugin's document mode; the log records how long each turn took.
- **Pen next-page corner.** Tap the folded corner at the bottom right with the pen to turn the
  page in notebooks and books. It moves up when the AI panel is open.
- **Notebooks, quick notes, folders.** Quick notes have a one-tap button and land in a
  "Quick notes" folder; you can move them to any folder later.
- **Lasso select.** Draw a loop to select ink, then move, duplicate, delete or *ask the AI about it*.
- **Pen tools.** Ballpoint, fineliner, marker, pencil and highlighter, with pressure;
  a precise eraser and a whole-stroke eraser; undo and redo; templates (blank, lined, grid, dots).
- **AI panel.** A toggleable drawer at the bottom. *Ask AI* (notebooks): write a question by
  hand and the AI answers using the page you're on; in books the *AI helper* above takes its
  place. *AI notes*: it keeps running notes for each document.
  Claude, Gemini, ChatGPT or OpenRouter, switchable from the quick menu.
- **AI notes.** A document type where you write instructions by hand and Claude
  draws text, lines, boxes and ellipses on the canvas. It is told the exact canvas geometry:
  1404×1872 px, 226 DPI, the page size in mm, the scale of the image it sees, and a labelled
  coordinate grid. AI-drawn ink can be erased, lasso-selected and undone like your own.
- **Shared board.** A Board (from the + menu) is shared live with the computer: write on
  either and it shows on both, Khan Academy style on the computer (bright pens on black),
  ink on paper on the tablet. Paste pictures on the computer, and record the board with
  your voice. See below.
- **Tablet mode.** Turns the tablet into a pen tablet for the computer it's connected to
  (see below). The screen turns sideways to match, says whether the computer is connected,
  and outlines the part of the tablet that maps onto the computer screen. Hold the button
  at the top for one second to come back.
- **Quick menu.** Swipe down with three fingers anywhere: Home, Tablet mode, switch AI,
  Exit to reMarkable. (M in the emulator.)

## Run it (desktop emulator)

```sh
cargo run --release
cargo run --release -- --import ~/Books/some-book.epub
cargo run --release -- --import ~/Papers/some-paper.pdf
```

Mouse = pen tip, right mouse = eraser end, Shift/Ctrl = heavy/light pressure,
scroll wheel or arrow keys = turn page, Esc = back, M = quick menu.

Data lives in `~/.local/share/marginalia` (override with `MARGINALIA_HOME`). Drop `.epub`
and `.pdf` files into its `books/` folder and they appear under **Ebooks**. EPUBs and PDFs
from the stock reMarkable library show up too, under a "reMarkable" folder.

Check the UI without a window:

```sh
cargo run --release -- --screenshot reader-settings /tmp/shot.png
# scenes: library notebook lasso ai-panel ai-note reader reader-settings contents reader-notes tablet tablet-connected
#         pdf library-pdf, or pdf:<file.pdf>[:<page>] to open any PDF at a page
```

## AI setup

Put a key for any of the services in `~/.config/marginalia/config.json` (a template with empty keys
is there already; empty keys count as "not set up"), then copy it to the tablet with
`tools/marginalia-device push-config`. `"model"` is optional:

```json
{
  "provider": "anthropic",
  "anthropic":  { "api_key": "sk-ant-..." },
  "gemini":     { "api_key": "...", "model": "gemini-flash-latest" },
  "openai":     { "api_key": "sk-..." },
  "openrouter": { "api_key": "sk-or-...", "model": "openrouter/auto" }
}
```

Default models: `claude-opus-5-5`, `gemini-flash-latest`, `gpt-6.2-astra`, `openrouter/auto`.
`ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `OPENAI_API_KEY` and `OPENROUTER_API_KEY` also work, and an
old-style top-level `"api_key"` counts as the Claude key. The quick menu's **AI** row switches
between the services that have a key, and the choice is remembered.

Requests go straight from the tablet to the service, asking for JSON that matches a schema
(structured outputs on every service). Handwriting is sent as an image; the model transcribes
and answers it.

In the AI panel, **Auto send** (next to the send button) sends your handwriting by itself 3 seconds
after you stop writing; the setting is remembered. Handwriting in the panel is drawn like notebook
ink, without full-screen refreshes.

## Web articles

```sh
tools/marginalia-send https://example.com/some-article [more urls…]
tools/marginalia-send --sync      # send articles saved while the tablet was unplugged
```

Each page is fetched and cleaned on the computer (`marginalia --clip <url> [<dir>]`): Readability
finds the article, and share bars, edit links, newsletter boxes and citation markers are dropped.
Pictures are converted for e-ink: grayscale, transparency on white, at most the panel's width;
photos stay JPEG and charts/diagrams become PNG. Inline SVG charts are rendered with their
labels. The EPUB lands in the local library and on the tablet under "Web articles"; a running
Marginalia picks it up within a few seconds. Charts drawn by JavaScript into a `<canvas>` or
embedded through an iframe can't be captured, since nothing runs the page's scripts.

## On the tablet (firmware 3.29)

Marginalia draws through reMarkable's own Qt e-ink plugin, so it needs firmware with the
`epaper` scenegraph plugin (3.29.1 works; 3.14 does not). The stock interface is stopped while
Marginalia runs and always restarted when it exits.

```sh
tools/marginalia-device deploy        # cross-build with the official SDK and copy over
tools/marginalia-device start [secs]  # run (optionally with a time limit)
tools/marginalia-device stop          # back to the stock interface
tools/marginalia-device log
```

The build expects the reMarkable SDK for 3.29.1.0 in `.toolchain/rm2-3.29.1.0`
(`RM_SDK_VERSION` picks another). Ink is drawn in the panel's Pen mode, dithered for speed, and
redrawn in true gray once the pen pauses. Every other update sends only the pixels that changed.

## Shared board (tablet ⇄ computer)

Make a Board on the tablet (+ → Board). With `tools/marginalia-tablet watch` running on
the computer (the same watcher tablet mode uses), the board window opens by itself whenever
a board is open on the tablet, and closes a few seconds after you leave it (unless it is
recording). Without the watcher, open it by hand:

    tools/marginalia-board

The window shows the same stretch of the board as the tablet, and both scroll together.
Everything either side writes appears on the other as it is drawn; the board is saved on
the tablet like any notebook.

On the tablet: the pen writes, the eraser end erases, a finger drag scrolls (on lift); the
toolbar has back, six pen colors (grays on e-ink) and undo.

On the computer:

| Input | Does |
| --- | --- |
| Left mouse | write |
| Right mouse | erase |
| Wheel, PgUp/PgDn | scroll (the tablet follows) |
| 1–6, or click a swatch | pen color: white, yellow, green, blue, pink, orange |
| Ctrl+V | paste the clipboard's picture where the mouse is |
| Shift + drag | move a picture |
| Delete | remove the picture under the mouse |
| Ctrl+Z | undo your last stroke |
| R | start / stop recording |

Recordings are the board alone (no palette, no desktop) plus the default microphone, as
MP4 in `~/Videos/Marginalia`. They need `ffmpeg`; pasting needs `wl-paste` (wl-clipboard).

The tablet only listens on the USB network (10.11.99.1, port 7484), so only the computer
it is plugged into can join; nothing is reachable over Wi-Fi.

## Tablet mode (pen → computer)

This uses [remarkable-mouse](https://github.com/Evidlo/remarkable_mouse), which reads the
pen over SSH, so nothing extra is installed on the tablet. On the computer:

```sh
uv tool install remarkable-mouse     # or: pipx install remarkable-mouse
ssh-copy-id root@10.11.99.1          # once; the tablet's root password is shown in its settings
tools/marginalia-tablet setup        # checks everything
tools/marginalia-tablet watch        # leave running
```

`watch` runs remouse through `tools/remouse-pen`, which gives the computer a pen-only virtual
device: remouse's own device also declares unused multitouch axes, and with those the desktop
ignores hovering, so the cursor would only move while the pen touched the screen.

`watch` checks once a second (over a single reused SSH connection) whether Marginalia is in
tablet mode. It starts forwarding the moment you enter it and stops when you hold
"return to Marginalia". While it forwards it writes a one-line `tablet-link` file on the
tablet (orientation, scaling, screen size), which is how the tablet knows it's connected and
where to draw the screen outline. remouse gets the same SSH key `ssh` logs in with (paramiko
would otherwise ask for the root password).

On Linux it forwards pressure through `/dev/uinput` (`--evdev`), which also works on Wayland.
Settings: `RM_ORIENTATION` (where the tablet's bottom edge points; default `right`, so you
hold it sideways), `RM_MODE` (`fill` keeps the whole screen reachable, `fit` uses the whole
tablet), `RM_MONITOR`. Other remouse flags go in `REMOUSE_ARGS`, e.g. `REMOUSE_ARGS="--threshold 400"`.

## Status

| Area | State |
|---|---|
| Library, folders, favorites, move/delete, quick notes, book covers | done |
| Notebooks: pens, pressure, erasers, lasso, undo, templates, page corner | done |
| EPUB reader: phased reflow, linked contents, pen notes on pages, settings | done |
| Stock library: EPUBs and PDFs from the reMarkable app appear under a "reMarkable" folder | done |
| PDFs: pages to write on, background rendering with prefetch, covers, progress | done; first on-device trial next |
| AI panel, AI notes, AI drawing; Claude / Gemini / ChatGPT / OpenRouter | done; needs a key to exercise |
| On-device backend (Qt epaper plugin, evdev pen/touch, Pen-mode ink, quick menu) | running on 3.29.1; being tuned |
| Tablet mode + host script | remouse verified against the tablet; first on-device trial next |
| Web articles: clipper, send script, pictures in the reader | done; first on-device trial next |
| PDF zoom and margin cropping, PDF table of contents | next |
| Handwriting-to-text, renaming via handwriting | later |

Timings on a laptop (release build, 1,240-page book, after a font size change):
visible page ready in ~6 ms, next page on demand ~0.1 ms, reading chapter ~8 ms,
whole book in the background ~80 ms. The rM2's CPU is much slower; expect these to be
10–30× longer there. That needs measuring on the device.

PDF pages take about 55–110 ms each on a laptop (a 25-page LaTeX paper, at panel size),
so expect roughly 0.5–3 s on the tablet; the page after the one you're reading is
rendered ahead, so reading in order rarely waits.

```sh
cargo test                                                  # unit + integration tests
cargo test --release reflow_timing -- --ignored --nocapture # timings above
MARGINALIA_PDF=paper.pdf cargo test --release pdf_timing -- --ignored --nocapture
```

## Layout

```
src/gfx        canvas, text (with glyph fallback), icons, grayscale images
src/ink        strokes, pressure, erasers, lasso, undo
src/library    folders/documents model, JSON store with atomic writes
src/reader     EPUB parsing (text + images), page layout, phased paginator, page cache
src/pdf        PDF title and page rendering (hayro, pure Rust), background page renderer
src/clipper    web article → EPUB (desktop build only)
src/ai         provider choice, HTTP client + per-service wire formats, ask + canvas-drawing requests
src/ui         library, notebook (also PDFs), reader, AI panel, tablet mode, app shell
src/platform   emulator (desktop) and device (evdev input, touch gestures, display link)
device/        marginalia-display (Qt e-ink front end) and the on-tablet run script
tools/         build-device, marginalia-device, marginalia-tablet (+ remouse-pen), marginalia-send
```

Fonts: Noto Sans/Serif and Liberation Serif (SIL Open Font License), bundled in the binary.
