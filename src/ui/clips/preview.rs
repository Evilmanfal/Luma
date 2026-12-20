//! Clips playing by themselves: the big one, and a tile under the mouse.

use super::*;

/// A muted preview of a clip, playing in its tile while the mouse is on it.
pub struct HoverPreview {
    pub path: PathBuf,
    /// The newest decoded frame, and a count that goes up with each one.
    latest: std::sync::Arc<parking_lot::Mutex<Option<crate::media::Frame>>>,
    seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    shown_seq: u64,
    /// The frame on screen.
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// LUMA_PERF: frames shown since `perf_t`.
    perf_n: u32,
    perf_t: std::time::Instant,
}

impl Drop for HoverPreview {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How long the mouse rests on a tile before its preview starts (so moving
/// across the grid doesn't start a preview on every tile it passes).
const HOVER_DELAY: std::time::Duration = std::time::Duration::from_millis(350);

/// The mouse came onto a tile: after a short pause, play its preview.
pub(super) fn hover_start(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    if this.hover_preview.as_ref().map(|h| h.path == path).unwrap_or(false) {
        return;
    }
    // Replaces any other preview (stopping its decoder and dropping its texture).
    hover_stop(this, window);
    this.hover_preview = Some(start_preview(path, 480, HOVER_DELAY, cx));
}

/// A muted, looping preview of a clip, decoded at most `max_w` wide, that
/// starts after `delay` (unless it's dropped first).
fn start_preview(path: PathBuf, max_w: u32, delay: std::time::Duration, cx: &mut Context<AppView>) -> HoverPreview {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let latest = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let seq = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    if perf_log() {
        crate::paths::log(format!("perf preview: start {}", path.display()));
    }
    let preview = HoverPreview { path: path.clone(), latest: latest.clone(), seq: seq.clone(), shown_seq: 0, image: None, stop: stop.clone(), perf_n: 0, perf_t: std::time::Instant::now() };
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // The decoder nudges this loop once per new picture, and the page
        // redraws then (not with every refresh of the monitor). It ends when
        // the decoder stops (the preview was dropped, or the clip can't be read).
        let (wake, woken) = async_channel::bounded::<()>(1);
        {
            let (path, latest, seq, stop) = (path.clone(), latest.clone(), seq.clone(), stop.clone());
            std::thread::spawn(move || preview_decoder(path, max_w, latest, seq, stop, wake));
        }
        while woken.recv().await.is_ok() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
    preview
}

/// LUMA_PERF is set (read once).
fn perf_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUMA_PERF").is_some())
}

/// The big clip plays by itself, muted and looping, while Luma's window is
/// the focused one, nothing is open over the page and it isn't scrolled out
/// of view; it stops otherwise (and starts over when it's back).
pub(super) fn hero_autoplay(this: &mut AppView, hero: Option<&Clip>, window: &mut Window, cx: &mut Context<AppView>) {
    // The big clip sits 24 px below the top of the page; it's out of view
    // once the page has scrolled past its bottom edge.
    let in_view = -f32::from(this.scroll.handle.offset().y) < 24. + this.hero_h;
    let want = hero
        .filter(|c| this.settings.clips.autoplay_big && !crate::ui::perf_mode() && !c.screenshot && in_view && window.is_window_active() && this.popout.is_none() && (this.rename.is_none() || this.clips_ui.rename_spot != RenameSpot::Big))
        .map(|c| c.path.clone());
    if this.hero_preview.as_ref().map(|h| &h.path) == want.as_ref() {
        return;
    }
    hero_stop(this, window);
    if let Some(path) = want {
        this.hero_preview = Some(start_preview(path, 1280, std::time::Duration::from_millis(250), cx));
    }
}

/// Stops the big clip's preview and frees its picture.
pub fn hero_stop(this: &mut AppView, window: &mut Window) {
    if let Some(mut h) = this.hero_preview.take() {
        if let Some(img) = h.image.take() {
            let _ = window.drop_image(img);
        }
    }
}

/// The mouse left the tile: stop its preview and free its picture.
pub fn hover_stop(this: &mut AppView, window: &mut Window) {
    if let Some(mut h) = this.hover_preview.take() {
        if perf_log() {
            crate::paths::log("perf preview: stop");
        }
        if let Some(img) = h.image.take() {
            let _ = window.drop_image(img);
        }
    }
}

/// Turns the preview's newest decoded frame into the picture on screen, and
/// keeps the page redrawing with the monitor while the preview plays.
pub(super) fn show_preview_frame(this: &mut AppView, window: &mut Window) {
    if !window.is_window_active() {
        hover_stop(this, window);
        hero_stop(this, window);
        return;
    }
    if let Some(h) = this.hover_preview.as_mut() {
        advance_preview(h, window);
    }
    if let Some(h) = this.hero_preview.as_mut() {
        advance_preview(h, window);
    }
}

fn advance_preview(h: &mut HoverPreview, window: &mut Window) {
    if h.stop.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let seq = h.seq.load(std::sync::atomic::Ordering::Relaxed);
    if seq == h.shown_seq {
        return;
    }
    h.shown_seq = seq;
    let Some(f) = h.latest.lock().take() else { return };
    // The frame's pixels go straight into the picture (no extra copy).
    let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) else { return };
    let img = std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(buf)]));
    if let Some(old) = h.image.replace(img) {
        let _ = window.drop_image(old);
    }
    if perf_log() {
        h.perf_n += 1;
        if h.perf_t.elapsed() >= std::time::Duration::from_secs(2) {
            crate::paths::log(format!("perf preview: {:.0} frames/s shown", h.perf_n as f64 / h.perf_t.elapsed().as_secs_f64()));
            (h.perf_n, h.perf_t) = (0, std::time::Instant::now());
        }
    }
}

/// Decodes a clip small (fine for a tile) and hands out frames in real time,
/// from the start, looping, until stopped. No sound.
fn preview_decoder(
    path: PathBuf,
    max_w: u32,
    latest: std::sync::Arc<parking_lot::Mutex<Option<crate::media::Frame>>>,
    seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    wake: async_channel::Sender<()>,
) {
    use std::sync::atomic::Ordering;
    let Ok(reader) = crate::media::FrameReader::open_scaled(&path, max_w) else { return };
    // Up to 60 pictures a second, like normal playback.
    let gap = 1.0 / 60.0;
    'replay: while !stop.load(Ordering::Relaxed) {
        if reader.seek(0.0).is_err() {
            return;
        }
        let started = std::time::Instant::now();
        let mut next_show = f64::MIN;
        let mut first: Option<f64> = None;
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            match reader.next_from(next_show) {
                Ok(Some(f)) if f.bgra.is_empty() => {}
                Ok(Some(f)) => {
                    let t0 = *first.get_or_insert(f.time);
                    let due = f.time - t0;
                    let now = started.elapsed().as_secs_f64();
                    if due > now {
                        std::thread::sleep(std::time::Duration::from_secs_f64((due - now).min(0.5)));
                    }
                    // Skip copying frames closer together than `gap` (next_from keeps 0.02 s early).
                    next_show = f.time + gap + 0.02 - 0.005;
                    *latest.lock() = Some(f);
                    seq.fetch_add(1, Ordering::Relaxed);
                    // (Full: a redraw is already on its way, and it takes the newest picture.)
                    let _ = wake.try_send(());
                }
                // The end: start over (unless nothing could be read at all).
                _ if first.is_none() => return,
                _ => continue 'replay,
            }
        }
    }
}
