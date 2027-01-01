# Marginalia

A pen-first launcher for the reMarkable 2, written in Rust: notebooks, books and PDFs you can
write on, and AI you ask by circling something on the page.

| Read | Ask | Keep |
|---|---|---|
| ![A book page](docs/images/reader.png) | ![Circling a problem to ask AI](docs/images/ask-ai.png) | ![The library](docs/images/library.png) |

## Quick start

**Try it in a window first** (needs [Rust](https://rustup.rs); nothing touches a tablet):

```sh
git clone https://github.com/kartar-sachmeet/marginalia && cd marginalia
cargo run --release
```

**Put it on your tablet.** You need a reMarkable 2 on firmware 3.29 (3.29.1 is the one it is used on),
its USB cable, and a Linux computer with Rust, CMake, a C compiler and a few GB free:

```sh
tools/setup            # checks each step, asks before it downloads or changes anything
tools/setup --check    # only says what is ready and what is missing
```

Setup connects to the tablet, gets reMarkable's SDK for its firmware, builds, installs and starts
Marginalia. The stock interface is stopped while it runs and comes back when you leave (swipe down
with three fingers, **Exit to reMarkable**). Your stock notebooks are only read, never changed.
A reboot also brings the stock interface back; start again with `tools/marginalia-device start`.

This is a personal project, not made or supported by reMarkable. Installing software over SSH is at
your own risk, so back up what matters first.

## Make it yours

Setup writes two files, and every tool reads them:

| To change | Edit |
|---|---|
| The tablet's address, Tailscale name, time zone | `~/.config/marginalia/computer.conf` ([all settings](tools/computer.conf.example)) |
| Lock screen pictures: a folder of your own | `LOCK_SCREEN_ART` in `computer.conf`, then deploy |
| How tablet mode maps to your screen | `RM_ORIENTATION`, `RM_MODE`, `RM_MONITOR` in `computer.conf` |
| Where new coding agents start | `AGENT_FOLDERS` in `computer.conf` |
| AI service and keys | `~/.config/marginalia/config.json`, then `tools/marginalia-device push-config` ([AI setup](#ai-setup)) |
| Reading themes | `THEMES` in `src/ui/reader_settings.rs` |
| The welcome tour's pages | `PAGES` in `src/ui/welcome_tour.rs` |

What works depends on what you set up; everything else stays out of the way:

| You have | You get |
|---|---|
| Just the tablet | Notebooks, books, PDFs, search, themes, files from a browser |
| \+ an AI key | Ask AI, AI notes |
| \+ a computer running `tools/agents/install-service` (needs [uv](https://docs.astral.sh/uv/)) | The shared board window, and AI on your own Claude, ChatGPT or Google plan |
| \+ `hc`, herdr's terminal tool, on that computer | Coding agents' replies on the tablet, and answering them by hand |
| \+ Tailscale (`tools/marginalia-tailscale install`) | All of that over any Wi-Fi, without the cable |

## What it does

It looks and behaves like the
stock launcher (firmware 3.x layout: a "Marginalia" title bar with the menu behind ☰, an
Ebooks chip beside the folder chips, and notebooks straight below as covers), and adds:

- **Instant ebook reflow.** After a font, size, spacing or margin change, the page you are on
  is laid out right away, starting at your exact reading position. A background worker lays
  out your chapter first, then the nearest chapters. If you turn to a page it hasn't reached,
  that page is laid out on the spot and its chapter moves to the front of the queue.
- **Books look like books.** Ebooks are set in their own styles: chapter titles, quotes and who
  said them, verse, lists, small capitals, real bold and italics, and raised footnote marks. Long words are
  hyphenated in English books. The chapter's name is at the top of each page and the page number at the
  bottom; the top bar adds how many pages are left in the chapter.
- **Themes & Settings.** The AA button opens a sheet with text size, six themes, and font, spacing,
  margins, justified and bold text, with the page still in view. "Book styles" switches a book between its
  own styles and the plain layout. Books you wrote in before styles existed stay plain, so notes stay in place.
- **Linked table of contents.** The contents button in the reader's top bar lists the book's
  chapters (from the EPUB, or from chapter headings) with their pages, and marks the one you're in;
  tap one to jump there.
- **Write on ebook pages.** Pen strokes on a page are kept as notes on that page and come back
  with its text; a pen tap still turns the page. The eraser end erases notes. Fingers never write.
- **Web articles.** `tools/marginalia-send <url>` cleans up a web page on the computer (Readability,
  as in Firefox's reader view), keeps its photos, charts (inline SVG charts too), diagrams and
  tables, and sends it to the tablet as an EPUB in the "Web articles" folder. See below.
- **PDFs.** PDFs open in the reader, like ebooks: notes written straight on the page, the
  page corners, the lasso and the AI helper (which sees the PDF page and your ink), and the
  magnifier. Pages render in the background, the next one ahead of time; the card shows the
  first page and how far you've read. Your notes are kept beside the PDF, which is never modified.
- **Pinch to zoom on PDFs.** Spread two fingers to zoom in (up to 400%), close them to zoom
  out; nearly the whole page snaps back to it. While the fingers move only a small zoom badge
  changes (redrawing the page each time would flash the e-ink); the page is drawn sharp from
  the PDF once they lift. Zoomed in, drag one finger to move around the page; page turns keep
  the zoom and column, starting at the top of the next page or the bottom of the previous one.
  Notes and the eraser work at any zoom. The lasso and the magnifier go back to the whole page.
  In the emulator, Ctrl + scroll wheel pinches at the pointer.
- **Magnifier.** The magnifying glass right of the AI button docks a pane at the bottom, the
  size of the AI panel, and draws the page smaller above it so nothing is covered. Hover the
  pen over the page and the pane shows that part at twice the page's full size; for PDFs it is
  drawn again from the file, so small print comes out sharp. You can keep writing on the
  smaller page; notes land where they would on the full-size one.
- **Pictures in books.** The reader shows images in EPUBs, scaled to the text column and never
  split across pages; tables read row by row and code keeps its line breaks.
- **Book covers** on library cards, decoded in the background and cached at card size, with
  the page you're on ("Page 7 of 56") and a progress bar. The sort button in the top bar
  cycles Recent (last read or edited) → Title → Added; the choice is remembered.
- **AI helper in books and PDFs.** Beside the page number: the lasso and the AI button. Tap the lasso,
  circle a problem or passage, write what you want right there on the page, and tap the small
  "To AI" flag by the loop (✕ cancels). Double-tap the lasso to collect several parts first,
  from any pages: turn pages as usual, or tap Page in the bar and type a page number; then
  Done, write, and send. The AI marks up the page (circles, arrows, short margin notes,
  erasable) and works the answer out on a scrollable sheet in the panel: steps, diagrams and
  graphs, one answer under the other, so follow-ups build on it. Drag the sheet with a finger,
  or use its floating buttons (up, down, taller/shorter, clear); write on it with the pen too.
- **Welcome tour.** The first start shows five short pages on writing, reading, asking AI, working with a
  computer and getting around, with a box to try the pen in. "Show the tour" in the quick menu
  (swipe down with three fingers) brings it back.
- **Recent.** The home screen's first row of cards is the four documents you last read or edited, from
  any folder, books included. Things that only arrived don't show there until you open them.
- **Search.** The magnifying glass in the library's top bar finds folders and documents by name,
  in every folder at once: type parts of words on the on-screen keyboard, in any order. Each
  result says which folder it is in. Handwriting and the text inside books aren't searched.
- **Clock and battery** at the top of every screen (top left on a shared board): the battery
  as five bars, rounded up, with a bolt while the cable is in. Only that small spot redraws
  when the minute changes. The tablet's own clock runs on UTC, so `tools/marginalia-device`
  saves this computer's time zone on the tablet when it deploys or starts (override with
  `RM_TZ=Asia/Kolkata`), and every launch uses it. A Wi-Fi mark shows while the tablet is on
  Wi-Fi, and a dot while an agent's reply is unread.
- **Settings**: tap the clock. Wi-Fi on/off, nearby networks (tap one to join; a new one asks
  for its password on an on-screen keyboard), how soon the tablet sleeps (5 min to never), and
  battery health, free storage, Tailscale and software versions. Wi-Fi goes through the
  tablet's own wpa_supplicant over D-Bus, as the stock app does; networks joined here are kept
  in `wifi-networks.json` (root-only) and given back to it on every start. The laptop window
  shows pretend networks and never touches the laptop's Wi-Fi.
- **Lock screen.** The power button saves what's open, shows a work of Shiva or Shakti art (21
  pieces, from the Pashupati seal and the Gudimallam linga through Chola bronzes, Kalighat
  paintings and Raja Ravi Varma to Adiyogi)
  with its title, artist and date, and puts the tablet to sleep three seconds later. Press it
  again to wake. The art is public domain or freely licensed, from Wikimedia Commons;
  for your own pictures, set `LOCK_SCREEN_ART` (see [Make it yours](#make-it-yours)).
  `tools/fetch-lockscreen-art` downloads anything added to `assets/lockscreen/art.json`, checks
  its licence, and makes the grayscale copy. Deploying copies the art only when it changed.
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
scroll wheel or arrow keys = turn page, Esc = back, M = quick menu, P = power button
(lock screen).

Data lives in `~/.local/share/marginalia` (override with `MARGINALIA_HOME`). Drop `.epub`
and `.pdf` files into its `books/` folder and they appear under **Ebooks**. EPUBs and PDFs
from the stock reMarkable library show up too, under a "reMarkable" folder.

Check the UI without a window:

```sh
cargo run --release -- --screenshot reader-settings /tmp/shot.png
# scenes: tour tour:<1-5> library library-recents search search-results notebook lasso ai-panel ai-note reader reader-settings contents reader-notes reader-magnifier
#         settings settings-password new-agent tablet tablet-connected pdf pdf-magnifier pdf-zoom pdf-pinching library-pdf, or pdf:<file.pdf>[:<page>] to open any PDF at a page
```

## AI setup

AI notes can use your own Claude, ChatGPT or Google plan, with no API key: choose **Claude**,
**Codex** or **Antigravity** under *AI notes use* in the settings (tap the clock). The tablet hands
the question to the agent hub, which asks `claude`, `codex` or `agy` on the computer, so the
computer has to be on, with that tool signed in. `"provider"` also takes `claude-plan`,
`codex-plan` and `antigravity-plan`, each with an optional `"model"`.

Or use an API key, which works without the computer. Put a key for any of the services in `~/.config/marginalia/config.json` (a template with empty keys
is there after `tools/setup`; empty keys count as "not set up"), then copy it to the tablet with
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
old-style top-level `"api_key"` counts as the Claude key. The settings and the quick menu's **AI**
row switch between the plans and the services that have a key, and the choice is remembered.

With a key, requests go straight from the tablet to the service, asking for JSON that matches a schema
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

## Files from a computer

Tap the clock, switch on **Files from a computer**, and open the address it shows in any computer's
browser (same Wi-Fi, USB, or `http://<tablet's Tailscale name>:8080`). Enter the code once per browser.

- Drop PDFs, EPUBs or whole folders on the page; dropped folders are recreated on the tablet.
- Make folders, rename, move (drag onto a folder), download and delete. Notebooks can't be downloaded.
- The stock app's books, agents' replies and their folders are shown but can't be changed.
- Switching it off and on makes a new code and shuts out browsers let in before. The page is plain
  HTTP, so on a network you don't trust use it over Tailscale or USB.

The server is `src/web/`; it hands every library change to the app's own loop (`Files::answer`).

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

`tools/setup` does all of this the first time. The tools find the tablet over USB or Tailscale by
themselves. The build expects the reMarkable SDK in `.toolchain/rm2-<version>` (3.29.1.0 unless
`RM_SDK_VERSION` says otherwise). Ink is drawn in the panel's Pen mode, dithered for speed, and
redrawn in true gray once the pen pauses. Every other update sends only the pixels that changed.

## Shared board (tablet ⇄ computer)

Make a Board on the tablet (+ → Board). With the agent hub running on the
computer, the board window opens by itself whenever a board is opened on the tablet, over USB
or Tailscale, and closes a few seconds after you leave it (unless it is recording). Without the
hub, `tools/marginalia-tablet watch` does the same over USB. To open it by hand, or again after
closing it:

    tools/marginalia-board

The window shows the same stretch of the board as the tablet, and both scroll together.
Everything either side writes appears on the other as it is drawn; the board is saved on
the tablet like any notebook.

On the tablet: the pen writes, the eraser end erases, a finger drag scrolls (on lift); the
toolbar has back, six pen colors (grays on e-ink, marked with their initials) and undo. The
pen is shared: a color picked on either side is picked on both.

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
| Old notes: `tools/marginalia-device import-notes` copies the stock app's notebooks, every page and stroke, into an "Old notes" folder with their folders kept, and handwriting on books onto their PDFs ("… (my notes)"). Long scrolling pages become several. Run it again for what is new; documents opened or edited in Marginalia since are never overwritten | done |
| PDFs in the reader: notes, lasso, AI, background rendering with prefetch, covers, progress | done; pages render in 0.15–0.7 s on the tablet |
| Magnifier pane (sharp PDF enlargements, pen hover) | works, but **too slow on the tablet**; must become instant, see `docs/known-issues.md` |
| AI panel, AI notes, AI drawing; Claude / Gemini / ChatGPT / OpenRouter | done; needs a key to exercise |
| On-device backend (Qt epaper plugin, evdev pen/touch, Pen-mode ink, quick menu) | running on 3.29.1; being tuned |
| Tablet mode + host script | working on the tablet |
| Web articles: clipper, send script, pictures in the reader | done; first on-device trial next |
| Pinch to zoom on PDFs | done; first on-device trial next |
| Lock screen with Shiva and Shakti art, sleep and wake on the power button, auto-lock (20 min, set in Settings) | sleep and wake work on the tablet |
| PDF margin cropping, PDF table of contents, sharp magnifier for ebooks | next |
| Agent inbox: replies as PDFs to annotate and send back, permission popups, both PCs (`docs/agent-inbox.md`) | working on the tablet; clean Antigravity and Grok replies next |
| New agent page (+ in Agents, or + → Agent): pick the computer, agent, space and folder (Documents/Misc or Documents/Projects), write the task, Start | works from the hub on; the page itself not yet tried on the tablet |
| End agent (hold its card in Agents): stops it and closes its tab; replies stay in Archive | works from the hub on; the menu not yet tried on the tablet |
| Agent hub as a laptop service (`tools/agents/install-service`), Tailscale on the tablet (`tools/marginalia-tailscale`) | working; notes reach agents over any Wi-Fi |
| Settings panel: Wi-Fi, sleep timer, battery, storage, Tailscale | done; joining a new network first tried on the tablet next |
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
tools/         setup, build-device, marginalia-device, marginalia-tablet (+ remouse-pen), marginalia-send
```

## License

Copyright (C) 2026-2027 Sachmeet Singh Bhatia

Marginalia is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE) as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. It comes with no warranty.
If you share a changed version, share its source under the same license.

Some files that come with it keep their own licenses:

- **Fonts** (`assets/fonts`, bundled in the binary): Noto Sans/Serif and Liberation Serif, under the
  SIL Open Font License ([Noto](assets/fonts/LICENSE-Noto.txt), [Liberation](assets/fonts/LICENSE-Liberation.txt)).
- **Lock screen art** (`assets/lockscreen`): each picture's source, photographer and license are in
  [`art.json`](assets/lockscreen/art.json). They were made grayscale and resized.
