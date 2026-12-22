//! The copy button (paste into Discord) opens a small menu of three ways to
//! copy a clip: under 20 MB (Discord without Nitro), under 1 GB (Nitro,
//! full resolution), or the original file. A clip over the size is first
//! re-encoded at a lower bitrate.

use super::icons::icon;
use super::theme::*;
use super::{AppView, Tip};
use gpui::{anchored, deferred, div, prelude::*, px, Animation, AnimationExt, AnyElement, Context, Div, SharedString, Stateful};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// The audio the export writes (AAC).
const AUDIO_KBPS: f64 = 192.0;
/// Below this the picture falls apart.
const MIN_VIDEO_KBPS: u32 = 150;
/// Graphics-card encoders won't go much below this at 1080p and up (a
/// 763 kbps 1080p60 clip came out at 1.1 Mbps): asking for less wastes a
/// pass, so such clips go straight to 720p.
const FLOOR_KBPS_1080: u32 = 1200;
/// Nitro copies are good enough at this; more only makes the file bigger.
const NITRO_MAX_KBPS: u32 = 80_000;
/// Copies kept in the data folder (older ones are deleted).
const KEEP_COPIES: usize = 8;

/// How to copy a clip.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum CopyKind {
    /// Under 20 MB, for Discord without Nitro: the clip's own size if it
    /// fits, else 720p (for 1080p and up), else "trim it".
    Free,
    /// Under 1 GB, for Nitro: always the clip's own size, at up to 80 Mbps.
    Nitro,
    /// The clip's file as it is.
    Original,
}

impl CopyKind {
    /// Files are always strictly smaller than this (bytes).
    pub fn limit(self) -> u64 {
        match self {
            CopyKind::Free => 20_000_000,
            CopyKind::Nitro => 1_000_000_000,
            CopyKind::Original => u64::MAX,
        }
    }

    /// What the bitrate aims for, leaving room for the encoder going over.
    fn aim(self) -> u64 {
        self.limit() / 100 * 92
    }

    fn label(self) -> &'static str {
        match self {
            CopyKind::Free => "20 MB",
            CopyKind::Nitro => "1 GB",
            CopyKind::Original => "",
        }
    }
}

/// The video bitrate (kbps) that fits `seconds` of clip into `bytes`, or
/// `None` when it would be too low to watch.
pub fn video_kbps(seconds: f64, bytes: u64) -> Option<u32> {
    // 3% for the MP4 container.
    let total = bytes as f64 * 8.0 / 1000.0 / seconds.max(0.5) * 0.97;
    let video = (total - AUDIO_KBPS).min(100_000.0);
    (video >= MIN_VIDEO_KBPS as f64).then_some(video as u32)
}

/// The sizes to try, in order: the clip's own (0), then 720p for a
/// 1080p-or-bigger clip that has to fit 20 MB. Skips its own size when the
/// bitrate it would need is below what the encoder can do there.
fn heights(kind: CopyKind, seconds: f64, src_h: u32) -> Vec<u32> {
    if kind != CopyKind::Free || src_h < 1080 {
        return vec![0];
    }
    match video_kbps(seconds, kind.aim()) {
        Some(k) if k >= FLOOR_KBPS_1080 => vec![0, 720],
        _ => vec![720],
    }
}

/// Re-encodes `keep` of `input` into `out` until it's under the kind's
/// limit. Returns its size and height.
/// The clip's own video bitrate (kbps), from its file size and length.
fn source_kbps(bytes: u64, seconds: f64) -> u32 {
    ((bytes as f64 * 8.0 / 1000.0 / seconds.max(0.5)) - AUDIO_KBPS).max(MIN_VIDEO_KBPS as f64) as u32
}

fn make(input: &Path, out: &Path, keep: Vec<(f64, f64)>, seconds: f64, src_h: u32, kind: CopyKind, captions: Option<crate::captions::Captions>, progress: &AtomicU32, cancel: &AtomicBool) -> anyhow::Result<(u64, u32)> {
    // Above the clip's own bitrate a copy only gets bigger and slower: the
    // detail isn't there to keep (a 23 Mbps clip came out 75% bigger at 80).
    let src_bytes = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let src_seconds = crate::media::info(input).map(|i| i.duration).unwrap_or(seconds);
    let ceiling = (source_kbps(src_bytes, src_seconds) as f64 * 1.25) as u32;
    for height in heights(kind, seconds, src_h) {
        let Some(mut kbps) = video_kbps(seconds, kind.aim()) else { break };
        if kind == CopyKind::Nitro {
            kbps = kbps.min(NITRO_MAX_KBPS);
        }
        kbps = kbps.min(ceiling.max(MIN_VIDEO_KBPS));
        for _ in 0..2 {
            progress.store(0, Ordering::Relaxed);
            let job = crate::media::ExportJob { input: input.to_path_buf(), output: out.to_path_buf(), keep: keep.clone(), volumes: Vec::new(), height, bitrate_kbps: kbps, captions: captions.clone() };
            crate::media::export(&job, progress, cancel)?;
            let size = std::fs::metadata(out)?.len();
            if size < kind.limit() {
                let made = crate::media::info(out).map(|i| i.height).unwrap_or(0);
                return Ok((size, made));
            }
            // Went over: lower the bitrate by as much, and a bit more.
            crate::paths::log(format!("discord copy: {size} bytes at {kbps} kbps, height {height}, trying lower"));
            kbps = (kbps as f64 * kind.aim() as f64 / size as f64 * 0.9) as u32;
            if kbps < MIN_VIDEO_KBPS {
                break;
            }
        }
    }
    let _ = std::fs::remove_file(out);
    anyhow::bail!("too long to get under {} without ruining the picture. Trim it shorter, then copy it again", kind.label())
}

/// Where the small copy of a clip (this kind, this trim) goes. A folder per
/// version, so the file keeps the clip's own name for Discord.
fn copy_path(clip: &crate::library::Clip, keep: &[(f64, f64)], kind: CopyKind) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    clip.path.hash(&mut h);
    clip.size_bytes.hash(&mut h);
    kind.hash(&mut h);
    // Raised when copies come out differently, so older ones aren't reused
    // (2: only "All Audio" of Medal's tracks; 1 had every sound twice).
    2u32.hash(&mut h);
    std::fs::metadata(&clip.path).and_then(|m| m.modified()).ok().hash(&mut h);
    for (a, b) in keep {
        a.to_bits().hash(&mut h);
        b.to_bits().hash(&mut h);
    }
    if let Some(c) = clip.captions_on() {
        serde_json::to_string(c).unwrap_or_default().hash(&mut h);
    }
    let name = clip.path.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "clip.mp4".into());
    crate::paths::data_dir().join("discord").join(format!("{:016x}", h.finish())).join(name)
}

/// Deletes all but the newest few copies.
fn tidy() {
    let Ok(dir) = std::fs::read_dir(crate::paths::data_dir().join("discord")) else { return };
    let mut all: Vec<_> = dir.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    all.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in all.into_iter().skip(KEEP_COPIES) {
        let _ = std::fs::remove_dir_all(p);
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

fn put_on_clipboard(this: &mut AppView, path: &Path, msg: String, cx: &mut Context<AppView>) {
    let ok = crate::win::copy_file_to_clipboard(&path.to_string_lossy());
    this.notify(if ok { msg } else { "Couldn't copy the file".to_string() }, ok, cx);
}

/// A copy being made.
pub struct CopyJob {
    pub path: PathBuf,
    /// 0..=1000.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    name: String,
    kind: CopyKind,
}

impl CopyJob {
    fn done(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.
    }
}

impl AppView {
    /// How far along the clip at `path`'s copy is (0..=1), while it's being made.
    pub fn discord_copy_progress(&self, path: &Path) -> Option<f32> {
        self.discord_copy.as_ref().filter(|j| j.path == path).map(CopyJob::done)
    }

    /// Stops the copy being made (it ends with "Copy cancelled").
    fn cancel_copy(&mut self) {
        if let Some(j) = &self.discord_copy {
            j.cancel.store(true, Ordering::Relaxed);
        }
        self.copy_ask = None;
    }

    /// Puts the clip on the clipboard as a file, first made under the
    /// kind's size when it's bigger or trimmed.
    pub fn copy_clip(&mut self, path: PathBuf, kind: CopyKind, cx: &mut Context<AppView>) {
        self.copy_menu = None;
        if self.discord_copy.is_some() {
            self.copy_ask = Some(path);
            cx.notify();
            return;
        }
        let Some(clip) = self.library.clips.iter().find(|c| c.path == path).cloned() else { return };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(clip.size_bytes);
        let trimmed = if kind == CopyKind::Original { None } else { clip.trimmed_parts() };
        // Captions are drawn into the copy (the original stays as it is).
        let captions = clip.captions_on().cloned();
        // Clips from before 1.0.1 can have the mic only in a second track,
        // which Discord doesn't play: those are always mixed into a copy.
        let mic_unheard = || {
            let names = crate::media::audio_track_names(&path);
            names.len() > 1 && !names.iter().any(|n| n.eq_ignore_ascii_case("all audio"))
        };
        if clip.screenshot || kind == CopyKind::Original || (trimmed.is_none() && size < kind.limit() && captions.is_none() && !mic_unheard()) {
            let msg = match kind {
                CopyKind::Original => format!("Copied the original ({}). Paste it anywhere", mb(size)),
                _ => format!("Copied ({}, already under {}). Paste it into Discord", mb(size), kind.label()),
            };
            put_on_clipboard(self, &path, msg, cx);
            return;
        }
        let keep = trimmed.unwrap_or_else(|| vec![(0.0, clip.duration)]);
        let out = copy_path(&clip, &keep, kind);
        let done_msg = move |size: u64, height: u32| {
            let at = if height > 0 { format!(", {height}p") } else { String::new() };
            format!("Copied ({}{at}, under {}). Paste it into Discord", mb(size), kind.label())
        };
        // Made before (same clip, kind and trim): copy it straight away.
        if let Some(made) = std::fs::metadata(&out).ok().map(|m| m.len()).filter(|&s| s > 0 && s < kind.limit()) {
            let height = crate::media::info(&out).map(|i| i.height).unwrap_or(0);
            put_on_clipboard(self, &out, done_msg(made, height), cx);
            return;
        }
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        self.discord_copy = Some(CopyJob { path: path.clone(), progress: progress.clone(), cancel: cancel.clone(), name: clip.display_title(), kind });
        self.notify(format!("Making it under {} for Discord…", kind.label()), true, cx);
        // Redraw the button's progress while it works.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let busy = this.update(cx, |this, cx| {
                cx.notify();
                this.discord_copy.is_some()
            });
            if !matches!(busy, Ok(true)) {
                break;
            }
        })
        .detach();
        let seconds = clip.play_length().max(0.5);
        let src_h = clip.height;
        super::spawn_job(
            cx,
            move || {
                // (In this order: it takes old folders away, this one's too.)
                tidy();
                if let Some(dir) = out.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let made = make(&path, &out, keep, seconds, src_h, kind, captions, &progress, &cancel);
                if cancel.load(Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&out);
                    anyhow::bail!("cancelled");
                }
                let (size, height) = made?;
                anyhow::Ok((out, size, height))
            },
            move |this, r, cx| {
                this.discord_copy = None;
                // "One is in progress, cancel it?" has nothing left to ask.
                this.copy_ask = None;
                match r {
                    Ok((out, size, height)) => put_on_clipboard(this, &out, done_msg(size, height), cx),
                    Err(e) if e.to_string() == "cancelled" => this.notify("Copy cancelled", true, cx),
                    Err(e) => {
                        crate::paths::log(format!("discord copy: {e:#}"));
                        this.notify(format!("This clip is {e:#}"), false, cx);
                    }
                }
            },
        );
    }
}

thread_local! {
    /// The popout over which clip's copy button a mouse-down outside it just
    /// closed, and when: that mouse-down may be on the button itself, whose
    /// click would open it again straight away.
    static JUST_CLOSED: std::cell::RefCell<Option<(PathBuf, std::time::Instant)>> = const { std::cell::RefCell::new(None) };
}

/// Closes the popouts over the copy buttons (a mouse-down outside them).
fn close_popouts(this: &mut AppView, path: &Path) {
    this.copy_menu = None;
    this.copy_ask = None;
    JUST_CLOSED.with(|c| *c.borrow_mut() = Some((path.to_path_buf(), std::time::Instant::now())));
}

/// Whether the popout over `path`'s copy button was closed by the
/// mouse-down of the click being handled.
fn just_closed(path: &Path) -> bool {
    JUST_CLOSED.with(|c| c.borrow_mut().take()).is_some_and(|(p, at)| p == path && at.elapsed() < std::time::Duration::from_millis(500))
}

/// The copy button: shows how far along a copy is while it's being made;
/// otherwise opens the menu of ways to copy (a screenshot just copies).
pub fn copy_button(this: &mut AppView, path: &Path, screenshot: bool, in_popout: bool, cx: &mut Context<AppView>) -> AnyElement {
    // The big clip behind the popout may be the same clip: menus open on the popout's button.
    let here = in_popout || this.popout.is_none();
    let making = this.discord_copy_progress(path);
    let open = here && this.copy_menu.as_deref() == Some(path);
    let btn: Stateful<Div> = match making {
        // How far along; hovered, an X and "Cancel?" instead.
        Some(p) => div()
            .id("f-copy")
            .group("f-copy-making")
            .relative()
            .flex_none()
            .size(px(38.))
            .rounded(px(10.))
            .bg(rgba(0xf4f1ec24))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xf4f1ec3a)))
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .group_hover("f-copy-making", |s| s.opacity(0.))
                    .child(format!("{:.0}%", p * 100.)),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(1.))
                    .opacity(0.)
                    .group_hover("f-copy-making", |s| s.opacity(1.))
                    .child(icon("x", 14., rgb(TEXT)))
                    .child(div().text_size(px(9.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Cancel?")),
            ),
        None => labelled("f-copy", "copy", "Copy").when(open, |d| d.bg(rgba(0xf4f1ec3a))),
    };
    let tip = if screenshot { "Copy to clipboard (paste into Discord)" } else { "Copy for Discord" };
    // No tooltip while it shows "Cancel?" (or a popout is open over it).
    let btn = if making.is_none() && !open { btn.tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into()) } else { btn };
    let btn = btn.on_click(cx.listener({
        let path = path.to_path_buf();
        move |this, _, _, cx| {
            if just_closed(&path) {
                // This click's mouse-down closed the popout over this button.
                cx.notify();
            } else if this.discord_copy.is_some() {
                // One is being made: ask whether to cancel it.
                this.copy_menu = None;
                this.copy_ask = if this.copy_ask.as_ref() == Some(&path) { None } else { Some(path.clone()) };
                cx.notify();
            } else if screenshot {
                this.copy_clip(path.clone(), CopyKind::Original, cx);
            } else {
                this.copy_menu = if this.copy_menu.as_ref() == Some(&path) { None } else { Some(path.clone()) };
                this.more_open = false;
                cx.notify();
            }
        }
    }));
    let menu = if here && this.copy_ask.as_deref() == Some(path) && this.discord_copy.is_some() {
        Some(cancel_ask(this, path, cx))
    } else {
        (open && making.is_none()).then(|| copy_menu(this, path, cx))
    };
    div().relative().flex_none().child(btn).children(menu).into_any_element()
}

/// Over a copy button clicked while a copy is being made: says which, and
/// asks whether to cancel it. Closes by itself when the copy ends.
fn cancel_ask(this: &AppView, path: &Path, cx: &mut Context<AppView>) -> AnyElement {
    let Some(job) = this.discord_copy.as_ref() else { return div().into_any_element() };
    let button = |id: &'static str, label: &'static str, primary: bool| {
        div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h(px(36.))
            .rounded(px(8.))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(primary, |d| d.bg(rgb(RED)).text_color(rgb(TEXT)).hover(|s| s.opacity(0.9)))
            .when(!primary, |d| d.bg(rgba(0xf4f1ec24)).hover(|s| s.bg(rgba(0xf4f1ec3a))))
            .child(label)
    };
    let panel = div()
        .id("copy-ask")
        .w(px(290.))
        .p(px(14.))
        .rounded(px(12.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child("A copy is in progress"))
        .child(div().text_size(px(13.)).text_color(rgb(SOFT)).child(format!("\u{201c}{}\u{201d}, under {}: {:.0}% done. Cancel it?", job.name, job.kind.label(), job.done() * 100.)))
        .child(
            div()
                .mt(px(6.))
                .flex()
                .gap(px(8.))
                .child(button("copy-ask-no", "No", false).on_click(cx.listener(|this, _, _, cx| {
                    this.copy_ask = None;
                    cx.notify();
                })))
                .child(button("copy-ask-yes", "Yes, cancel", true).on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_copy();
                    cx.notify();
                }))),
        )
        .occlude()
        .on_mouse_down_out(cx.listener({
            let path = path.to_path_buf();
            move |this, _, _, cx| {
                close_popouts(this, &path);
                cx.notify();
            }
        }));
    float_over_button(this, panel, &format!("copy-ask-{}", path.display()))
}

/// `panel` by the copy button, drawn over everything, sliding in as it opens:
/// under it on the page, over it in the popout (whose buttons are at the
/// bottom of the window).
fn float_over_button(this: &AppView, panel: Stateful<Div>, key: &str) -> AnyElement {
    let under = this.popout.is_none();
    let gap = move |d: Stateful<Div>, by: f32| if under { d.mt(px(by)) } else { d.mb(px(by)) };
    let panel: AnyElement = if this.settings.app.animate() {
        panel
            .with_animation(SharedString::from(key.to_string()), Animation::new(std::time::Duration::from_millis(160)), move |d, t| {
                let e = 1. - (1. - t).powi(3);
                gap(d.opacity(e), 8. + 6. * (1. - e))
            })
            .into_any_element()
    } else {
        gap(panel, 8.).into_any_element()
    };
    let (place, corner) = if under { (div().absolute().bottom_0().left_0(), gpui::Corner::TopLeft) } else { (div().absolute().top_0().right_0(), gpui::Corner::BottomRight) };
    place.child(deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(1)).into_any_element()
}

/// The copy button's menu.
fn copy_menu(this: &AppView, path: &Path, cx: &mut Context<AppView>) -> AnyElement {
    let size = this.library.clips.iter().find(|c| c.path == path).map(|c| std::fs::metadata(&c.path).map(|m| m.len()).unwrap_or(c.size_bytes)).unwrap_or(0);
    let item = |id: &'static str, ic: &'static str, title: &'static str, detail: String, kind: CopyKind| {
        let path = path.to_path_buf();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon(ic, 18., rgb(TEXT)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                    .child(div().text_size(px(12.)).text_color(rgb(SOFT)).child(detail)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.copy_clip(path.clone(), kind, cx)))
    };
    let panel = div()
        .id("copy-menu")
        .w(px(290.))
        .p(px(6.))
        .rounded(px(12.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .flex()
        .flex_col()
        .child(div().px(px(10.)).pt(px(6.)).pb(px(4.)).text_size(px(12.)).text_color(rgb(SOFT)).child("Copy for Discord"))
        .child(item("copy-free", "copy", "Without Nitro", "Under 20 MB, smaller if it has to be".into(), CopyKind::Free))
        .child(item("copy-nitro", "sparkle", "With Nitro", "Under 1 GB, full resolution".into(), CopyKind::Nitro))
        .child(item("copy-original", "film", "Original", format!("The file as it is, {}", mb(size)), CopyKind::Original))
        .occlude()
        .on_mouse_down_out(cx.listener({
            let path = path.to_path_buf();
            move |this, _, _, cx| {
                close_popouts(this, &path);
                cx.notify();
            }
        }));
    float_over_button(this, panel, &format!("copy-menu-{}", path.display()))
}

/// `luma.exe --discord-copy-test <clip> [nitro]`: makes the copy of a clip
/// into the temp folder and prints how it came out.
pub fn self_test(input: &Path, nitro: bool) {
    let src = match crate::media::info(input) {
        Ok(i) => i,
        Err(e) => return println!("can't read the clip: {e:#}"),
    };
    let kind = if nitro { CopyKind::Nitro } else { CopyKind::Free };
    let out = std::env::temp_dir().join("luma-discord-test.mp4");
    let progress = AtomicU32::new(0);
    let t = std::time::Instant::now();
    println!("source {}x{} {:.1} fps {:.1}s {} bytes ({kind:?})", src.width, src.height, src.fps, src.duration, std::fs::metadata(input).map(|m| m.len()).unwrap_or(0));
    match make(input, &out, vec![(0.0, src.duration)], src.duration, src.height, kind, None, &progress, &AtomicBool::new(false)).and_then(|(size, _)| Ok((size, crate::media::info(&out)?))) {
        Ok((size, made)) => println!("copy   {}x{} {:.1} fps {:.1}s {} bytes in {:.1}s", made.width, made.height, made.fps, made.duration, size, t.elapsed().as_secs_f64()),
        Err(e) => println!("failed after {:.1}s: {e:#}", t.elapsed().as_secs_f64()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_fits() {
        // 30 s into 18.4 MB: about 4.6 Mbps of video.
        let k = video_kbps(30.0, CopyKind::Free.aim()).unwrap();
        assert!((4300..4700).contains(&k), "{k}");
        let bytes = (k as f64 + AUDIO_KBPS) * 1000.0 / 8.0 * 30.0;
        assert!(bytes < CopyKind::Free.limit() as f64);
        // Too long to watch at that size.
        assert!(video_kbps(3600.0, CopyKind::Free.aim()).is_none());
    }

    #[test]
    fn sizes_tried() {
        // Short 1080p clip: its own size first, 720p if that runs over.
        assert_eq!(heights(CopyKind::Free, 30.0, 1080), vec![0, 720]);
        // 2.5 minutes of 1080p needs less than the encoder can do: 720p straight away.
        assert_eq!(heights(CopyKind::Free, 150.0, 1080), vec![720]);
        // 720p clips and Nitro copies keep their size.
        assert_eq!(heights(CopyKind::Free, 150.0, 720), vec![0]);
        assert_eq!(heights(CopyKind::Nitro, 150.0, 2160), vec![0]);
    }
}
