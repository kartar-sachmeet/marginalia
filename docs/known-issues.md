# Known issues

## Magnifier is far too slow on the tablet (must be instant)

Reported by the owner on 2026-12-15. Every hover that moves the view waits for a
fresh enlargement before the pane changes, so it lags well behind the pen. The
owner wants it instant and is fine with changing the architecture to get there.

**Why it's slow today**

- PDFs: each move sends a new request to the PDF worker (`src/pdf/pages.rs`),
  which renders just that crop with hayro at 2× and only then shows it
  (`ReaderView::refresh_magnifier` in `src/ui/reader_view.rs`). Full pages
  already take 150–700 ms on the tablet, and a 2× crop is in the same range,
  so every move costs a render plus a gray e-ink refresh of the whole pane.
- Ebooks: the pane enlarges the screen image on each move, which is cheaper but
  still repaints the whole pane with a gray waveform.

**Direction for the fix**

1. When the magnifier opens, render the whole page once at 2× in the
   background and keep it (notes drawn on a separate layer at the same scale).
   A hover then only copies a rectangle out of that bitmap: no rendering on the
   pen path. Prefetch the 2× bitmaps for the next and previous pages too.
2. Ebooks: lay the page out again at 2× font size into the same kind of
   cached bitmap, so the pane is sharp as well as fast.
3. While the pen is moving, refresh the pane with the fast black-and-white
   waveform (as ink does), then settle it to gray once the pen stops, like
   `display.settle` does for strokes.
4. Measure on the tablet: target under ~50 ms from hover to pane update.
