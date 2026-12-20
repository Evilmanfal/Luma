# Neo's patch to GPUI 0.2.2

This is `gpui` 0.2.2 from crates.io (Apache-2.0, Zed Industries), vendored
with one behavioral change. The examples and tests are left out.

**Problem:** on Windows, GPUI's `VSyncProvider` thread invalidates every
window on every display refresh, 60–144 times a second, even when nothing
changed. An idle window used about 1.4% of a CPU core just waking up to find
nothing to draw.

**Change:**
- `src/window.rs` adds `FRAME_WAKER` / `wake_frames()`. It is called when a
  view is invalidated, the window is marked dirty, a next-frame callback is
  queued, or input arrives (1.1 s, matching GPUI's "keep presenting for 1 s
  after input").
- `src/platform/windows/platform.rs`: the vsync thread only ticks while it
  has been woken recently, plus a 250 ms grace period. Otherwise it parks,
  waking once a second as a safety net.

Every change is marked `NEO PATCH`. To upgrade GPUI, re-apply those hunks or
drop the `[patch.crates-io]` entry in the workspace `Cargo.toml`.

## Poro patch

`src/elements/div.rs` (marked `POROPATCH`): moving the mouse off an element
whose tooltip is showing now requests a frame. Tooltips are hidden during
prepaint, and with the idle vsync change above an idle window doesn't
repaint on a plain mouse move, so tooltips stayed up until something else
redrew the window.

`src/elements/div.rs` (`POROPATCH`): `TOOLTIP_SHOW_DELAY` is 0 instead of
500 ms, so tooltips appear as soon as an element is hovered.

## Luma patch

`src/window.rs` adds `KEEP_RUNNING_WITHOUT_WINDOWS`, and
`src/platform/windows/platform.rs` (marked `LUMA PATCH`) checks it before
ending the message loop when the last window closes. Luma sets it so it can
close its window when it goes to the tray (freeing the window's swap chain,
sprite atlas and decoded pictures) and open a new one when it's shown again.

`src/app.rs` adds `App::take_asset` and `src/elements/img.rs` adds
`ImageSource::free` (both marked `LUMA PATCH`). Stock GPUI keeps every
picture drawn with `img(path)` decoded, and its texture in the window's
atlas, forever; `free` drops both, so Luma can cap how many thumbnails stay
in memory while the window is open.

`src/window.rs` adds `SMOOTH_SCROLL`, and `src/elements/div.rs` (marked
`LUMA PATCH`) uses it: while it's on, a mouse wheel notch (a line delta) is
queued per scrolled element instead of applied at once, and
`clamp_scroll_position` eases it in over the next frames (about 150 ms),
asking for a frame until it's done. Pixel deltas (touchpads) are unchanged.
Luma turns it off for Settings → App → Smooth scrolling / Performance mode.

`src/platform/windows/events.rs` and `window.rs` (marked `LUMA PATCH`):
`RevokeDragDrop` is called in `WM_DESTROY`, while the window still exists.
Stock GPUI called it after a window closed by the user was already destroyed;
it failed, and OLE kept the drop target, which holds the window and its
renderer: 25 to 40 MB for each time Luma's window went to the tray.
