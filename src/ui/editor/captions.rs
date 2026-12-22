//! The editor's captions panel (in place of the audio and export one) and the
//! captions over the video. See crate::captions for how they're made.

use super::*;
use crate::captions::{draw, hear, lines_from, voice_tracks, Captions, Line, Style};
use crate::text_input::Changed;

/// The panel's state for one open clip.
#[derive(Default)]
pub(super) struct CapsUi {
    pub open: bool,
    /// Which audio tracks to listen to.
    tracks: Vec<bool>,
    /// The line being edited, and its text box.
    picked: Option<usize>,
    input: Option<gpui::Entity<TextInput>>,
    /// Choosing what to listen to again, with captions there already.
    again: bool,
    /// The captions before a line was deleted or they were made again.
    pub(super) before: Option<Captions>,
    have_model: bool,
    supported: bool,
    scroll: gpui::ScrollHandle,
    shown: Option<Shown>,
}

/// The caption over the video, as drawn for one text, look and size.
struct Shown {
    key: (String, Style, u32, u32),
    image: Arc<RenderImage>,
    /// Where it goes in the picture, and the size (window pixels).
    at: (f32, f32, f32, f32),
}

/// Captions being made.
pub struct CaptionsJob {
    path: PathBuf,
    downloading: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl CapsUi {
    /// A line is being typed in.
    pub(super) fn typing(&self) -> bool {
        self.input.is_some()
    }
}

impl CaptionsJob {
    /// Whether it's `clip` they're made for.
    pub fn is_for(&self, clip: &std::path::Path) -> bool {
        self.path == clip
    }
}

/// Readies the picture of the caption showing now.
pub(super) fn refresh(ed: &mut Editor, window: &mut Window) {
    let want = (|| {
        let caps = ed.clip.captions_on()?;
        let (frame, space) = (ed.image.as_ref()?.size(0), ed.video_box.get()?.size);
        let (w, h) = fit(frame, space);
        let scale = window.scale_factor();
        Some(((caps.at(ed.position)?, caps.style, (w * scale) as u32, (h * scale) as u32), (w, h), space, scale))
    })();
    let Some((key, (w, h), space, scale)) = want else {
        forget(ed, window);
        return;
    };
    if ed.caps.shown.as_ref().is_some_and(|s| s.key == key) {
        return;
    }
    forget(ed, window);
    let Some(p) = draw::draw(&key.0, key.1, key.2, key.3) else { return };
    let pixels: Vec<u8> = p.light.iter().zip(&p.solid).flat_map(|(l, s)| [*l, *l, *l, *s]).collect();
    let Some(buf) = image::RgbaImage::from_raw(p.w, p.h, pixels) else { return };
    let left = (f32::from(space.width) - w) / 2. + p.x as f32 / scale;
    let top = (f32::from(space.height) - h) / 2. + p.y as f32 / scale;
    ed.caps.shown = Some(Shown { key, image: Arc::new(RenderImage::new([image::Frame::new(buf)])), at: (left, top, p.w as f32 / scale, p.h as f32 / scale) });
}

/// Frees it.
pub fn forget(ed: &mut Editor, window: &mut Window) {
    if let Some(p) = take_shown(ed) {
        let _ = window.drop_image(p);
    }
}

/// Its picture, no longer shown.
pub(super) fn take_shown(ed: &mut Editor) -> Option<Arc<RenderImage>> {
    ed.caps.shown.take().map(|s| s.image)
}

/// The caption over the video.
pub(super) fn over_video(ed: &Editor) -> Option<AnyElement> {
    let s = ed.caps.shown.as_ref()?;
    let (x, y, w, h) = s.at;
    Some(img(s.image.clone()).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill).into_any_element())
}

/// Marks along the bottom of the timeline where there's a caption.
pub(super) fn marks(ed: &Editor, dur: f64) -> Vec<gpui::Div> {
    let Some(c) = ed.clip.captions_on() else { return Vec::new() };
    let pct = |t: f64| (t / dur).clamp(0.0, 1.0) as f32;
    c.lines
        .iter()
        .map(|l| div().absolute().bottom(px(3.)).h(px(4.)).rounded(px(2.)).left(gpui::relative(pct(l.start))).w(gpui::relative((pct(l.end) - pct(l.start)).max(0.002))).bg(rgb(SOFT)).opacity(0.7))
        .collect()
}

/// Opens the panel.
pub(super) fn open(this: &mut AppView) {
    if let Some(ed) = this.editor.as_mut() {
        open_in(ed);
    }
}

pub(super) fn open_in(ed: &mut Editor) {
    if ed.caps.tracks.len() != ed.volumes.len() {
        ed.caps.tracks = voice_tracks(&ed.track_names, ed.volumes.len());
    }
    ed.caps.open = true;
    ed.caps.have_model = hear::have_model();
    ed.caps.supported = hear::supported();
}

/// Captions were turned off in Settings: stops making any, and closes the
/// panel if the open clip has none.
pub fn turned_off(this: &mut AppView) {
    if let Some(j) = &this.captions_job {
        j.cancel.store(true, Ordering::Relaxed);
    }
    if let Some(ed) = this.editor.as_mut() {
        ed.caps.again = false;
        ed.caps.open &= ed.clip.captions.is_some();
    }
}

/// Deletes the speech model and turns captions off. Clips keep theirs.
pub fn uninstall(this: &mut AppView, cx: &mut Context<AppView>) {
    // (First: a clip's captions being made are using it.)
    turned_off(this);
    if let Err(e) = hear::remove_model() {
        this.notify(format!("Couldn't delete the speech model: {e}"), false, cx);
        return;
    }
    this.settings.clips.captions = false;
    this.save_settings(cx);
    this.notify(format!("Captions uninstalled ({} MB freed)", hear::MODEL_MB), true, cx);
}

/// Saves the open clip's captions with it.
fn save(this: &mut AppView) {
    let Some(ed) = this.editor.as_ref() else { return };
    let (path, caps) = (ed.clip.path.clone(), ed.clip.captions.clone());
    if let Some(c) = this.library.get_mut(&path) {
        if c.captions != caps {
            c.captions = caps;
            this.library.save();
        }
    }
}

fn change(this: &mut AppView, cx: &mut Context<AppView>, f: impl FnOnce(&mut Captions)) {
    if let Some(c) = this.editor.as_mut().and_then(|ed| ed.clip.captions.as_mut()) {
        f(c);
    }
    save(this);
    cx.notify();
}

/// Changes the look, and keeps it for the next clips.
fn restyle(this: &mut AppView, cx: &mut Context<AppView>, f: impl Fn(&mut Style)) {
    change(this, cx, |c| f(&mut c.style));
    if let Some(s) = this.editor.as_ref().and_then(|ed| ed.clip.captions.as_ref()).map(|c| c.style) {
        this.settings.clips.captions_style = s;
        crate::settings::save(&this.settings);
    }
}

/// Listens to the clip and writes its captions, downloading the speech model
/// first if this PC doesn't have it yet.
fn make(this: &mut AppView, cx: &mut Context<AppView>) {
    if this.captions_job.is_some() {
        return;
    }
    let Some(ed) = this.editor.as_mut() else { return };
    let tracks: Vec<usize> = ed.caps.tracks.iter().enumerate().filter(|(_, on)| **on).map(|(k, _)| k).collect();
    if tracks.is_empty() {
        return;
    }
    let (path, game) = (ed.clip.path.clone(), ed.clip.game.clone());
    let job = CaptionsJob { path: path.clone(), downloading: Arc::new(AtomicBool::new(!hear::have_model())), progress: Arc::default(), cancel: Arc::default() };
    let (downloading, progress, cancel) = (job.downloading.clone(), job.progress.clone(), job.cancel.clone());
    this.captions_job = Some(job);
    let (lang, gently) = (this.settings.clips.captions_language.clone(), this.game.is_some());
    // Redraw how far along it is.
    cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(Duration::from_millis(200)).await;
        let busy = this.update(cx, |this, cx| {
            cx.notify();
            this.captions_job.is_some()
        });
        if !matches!(busy, Ok(true)) {
            break;
        }
    })
    .detach();
    let clip = path.clone();
    crate::ui::spawn_job(
        cx,
        move || {
            hear::get_model(&progress, &cancel).map_err(|e| e.context("couldn't download the speech model"))?;
            progress.store(0, Ordering::Relaxed);
            downloading.store(false, Ordering::Relaxed);
            let at = Instant::now();
            let parts = hear::hear(&hear::Ask { clip: &clip, tracks: &tracks, lang: &lang, game: &game, gently }, &progress, &cancel)?;
            let lines = lines_from(&parts);
            // (How it went, not what was said.)
            crate::paths::log(format!("captions: {} lines from {} stretches of talking in {:.1} s", lines.len(), parts.len(), at.elapsed().as_secs_f64()));
            anyhow::Ok(lines)
        },
        move |this, r, cx| {
            let stopped = this.captions_job.take().is_some_and(|j| j.cancel.load(Ordering::Relaxed));
            match r {
                Ok(lines) if lines.is_empty() => this.notify("No talking found in this clip", false, cx),
                Ok(lines) => {
                    let n = lines.len();
                    let caps = Captions { lines, on: true, style: this.settings.clips.captions_style };
                    if let Some(c) = this.library.get_mut(&path) {
                        c.captions = Some(caps.clone());
                        this.library.save();
                    }
                    if let Some(ed) = this.editor.as_mut().filter(|e| e.clip.path == path) {
                        ed.caps.before = ed.clip.captions.replace(caps);
                        ed.caps.again = false;
                        ed.caps.picked = None;
                        ed.caps.input = None;
                        ed.caps.have_model = true;
                    }
                    this.notify(format!("Captions made ({n} {})", if n == 1 { "line" } else { "lines" }), true, cx);
                }
                Err(_) if stopped => {}
                Err(e) => {
                    crate::paths::log(format!("captions: {e:#}"));
                    this.notify(format!("No captions: {e:#}"), false, cx);
                }
            }
        },
    );
    cx.notify();
}

/// Goes to a line and opens its text to type in.
fn pick(this: &mut AppView, k: usize, window: &mut Window, cx: &mut Context<AppView>) {
    commit(this, window, cx);
    let Some(ed) = this.editor.as_mut() else { return };
    let Some(line) = ed.clip.captions.as_ref().and_then(|c| c.lines.get(k)).cloned() else { return };
    ed.pause();
    ed.seek((line.start + 0.05).min(line.end));
    let input = cx.new(|cx| TextInput::new(cx, "What's said", &line.text));
    input.read(cx).focus_handle(cx).focus(window);
    // What's typed shows on the video at once; Enter is done with the line.
    cx.subscribe(&input, |this, input, _: &Changed, cx| {
        let text = input.read(cx).text().to_string();
        if let Some(ed) = this.editor.as_mut().filter(|e| e.caps.input.as_ref() == Some(&input)) {
            if let Some(l) = ed.caps.picked.and_then(|k| ed.clip.captions.as_mut()?.lines.get_mut(k)) {
                l.retype(&text);
            }
        }
        cx.notify();
    })
    .detach();
    cx.subscribe_in(&input, window, |this, _, _: &Submitted, window, cx| {
        commit(this, window, cx);
    })
    .detach();
    ed.caps.picked = Some(k);
    ed.caps.input = Some(input);
    cx.notify();
}

/// Done with the line being edited: saves it, or removes it if it's empty.
/// False when none was.
pub fn commit(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> bool {
    let Some(ed) = this.editor.as_mut() else { return false };
    if ed.caps.input.take().is_none() {
        return false;
    }
    ed.caps.picked = None;
    change(this, cx, |c| {
        c.lines.retain(|l| !l.text.trim().is_empty());
        c.sort();
    });
    this.focus.focus(window);
    true
}

/// A new line at the playhead, ready to type in.
fn add_line(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    commit(this, window, cx);
    let style = this.settings.clips.captions_style;
    let Some(ed) = this.editor.as_mut() else { return };
    let (start, d) = (ed.position.min(ed.duration() - 0.2).max(0.0), ed.duration());
    let c = ed.clip.captions.get_or_insert_with(|| Captions { style, ..Default::default() });
    c.lines.push(Line { start, end: (start + 2.0).min(d), ..Default::default() });
    c.sort();
    let k = c.lines.iter().position(|l| l.start == start && l.text.is_empty()).unwrap_or(0);
    ed.caps.again = false;
    pick(this, k, window, cx);
}

/// Saves a `.srt` next to the clip. A trimmed clip's matches its export.
fn save_srt(this: &mut AppView, cx: &mut Context<AppView>) {
    let Some(ed) = this.editor.as_ref() else { return };
    let Some(c) = ed.clip.captions.as_ref() else { return };
    let trimmed = ed.kept_length() < ed.duration() - 0.05;
    let (text, name) = if trimmed { (c.trimmed(&ed.keep()).srt(), format!("{} (trimmed).srt", ed.clip.file_name())) } else { (c.srt(), format!("{}.srt", ed.clip.file_name())) };
    let path = ed.clip.path.with_file_name(&name);
    // (With a mark at the start, so every player reads the letters right.)
    match std::fs::write(&path, format!("\u{feff}{text}")) {
        Ok(()) => this.notify(format!("Saved {name} next to the clip"), true, cx),
        Err(e) => this.notify(format!("Couldn't save the .srt: {e}"), false, cx),
    }
}

fn small(b: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    b.h(px(30.)).px(px(11.)).text_size(px(13.))
}

fn tip(b: gpui::Stateful<gpui::Div>, text: &'static str) -> gpui::Stateful<gpui::Div> {
    b.tooltip(move |_, cx| cx.new(|_| Tip(text.into())).into())
}

/// The panel's content.
pub(super) fn panel(ed: &Editor, job: Option<&CaptionsJob>, view: &crate::settings::ClipsView, cx: &mut Context<AppView>) -> gpui::Div {
    let captions = ed.clip.captions.as_ref().filter(|_| !ed.caps.again);
    let mut head = div().flex_none().h(px(CAPS_H)).flex().items_center().gap(px(6.)).child(caps("CAPTIONS")).child(div().flex_1());
    if let Some(c) = captions.filter(|_| job.is_none()) {
        let on = c.on;
        head = head
            .when(ed.caps.before.is_some(), |d| {
                d.child(tip(small(button("cap-undo", "Undo")), "Put the captions back as they were").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(ed) = this.editor.as_mut() {
                        if let Some(b) = ed.caps.before.take() {
                            ed.clip.captions = Some(b);
                            ed.caps.picked = None;
                            ed.caps.input = None;
                        }
                    }
                    save(this);
                    cx.notify();
                })))
            })
            .when(view.captions, |d| {
                d.child(tip(icon_button("cap-again", "refresh", 30.), "Listen again").on_click(cx.listener(|this, _, window, cx| {
                    commit(this, window, cx);
                    if let Some(ed) = this.editor.as_mut() {
                        ed.caps.again = true;
                    }
                    cx.notify();
                })))
            })
            .child(tip(small(chip("cap-on", if on { "Shown" } else { "Hidden" }, on)), "Over the video and in exports").on_click(cx.listener(|this, _, _, cx| change(this, cx, |c| c.on = !c.on))));
    }
    let body = div().flex_1().min_h(px(0.)).flex().flex_col().gap(px(12.));
    // (Quiet while "Make captions" is the thing to press.)
    let done = if captions.is_some() && job.is_none() { primary("cap-done", "Done") } else { button("cap-done", "Back") };
    let done = done.flex_1().on_click(cx.listener(|this, _, window, cx| {
        commit(this, window, cx);
        if let Some(ed) = this.editor.as_mut() {
            ed.caps.open = false;
            ed.caps.again = false;
        }
        cx.notify();
    }));
    let panel = div().flex_1().min_h(px(0.)).flex().flex_col().gap(px(12.)).child(head);
    if let Some(j) = job {
        return panel.child(working(ed, j, body, cx)).child(div().flex_none().flex().child(done));
    }
    match captions {
        Some(c) => panel
            .child(looks(c, cx))
            .child(lines(ed, c, body, cx))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(8.))
                    .child(tip(button("cap-add", "Add line"), "A new line at the playhead").on_click(cx.listener(|this, _, window, cx| add_line(this, window, cx))))
                    .child(tip(button("cap-srt", ".srt"), "Save as a subtitle file, for other apps").on_click(cx.listener(|this, _, window, cx| {
                        commit(this, window, cx);
                        save_srt(this, cx);
                    })))
                    .child(done),
            ),
        None => panel.child(setup(ed, &view.captions_language, body, cx)).child(div().flex_none().flex().child(done)),
    }
}

/// How far along making them is.
fn working(ed: &Editor, j: &CaptionsJob, body: gpui::Div, cx: &mut Context<AppView>) -> gpui::Div {
    let p = (j.progress.load(Ordering::Relaxed) as f32 / 1000.).clamp(0., 1.);
    let what = if j.downloading.load(Ordering::Relaxed) {
        "Downloading the speech model"
    } else if j.path != ed.clip.path {
        "Listening to another clip"
    } else {
        "Listening"
    };
    body.child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{what}… {:.0}%", p * 100.)))
        .child(div().h(px(6.)).rounded(px(3.)).bg(rgb(BORDER_2)).child(div().h_full().rounded(px(3.)).w(gpui::relative(p)).bg(rgb(ACCENT))))
        .child(muted("You can keep using Luma meanwhile."))
        .child(div().flex().child(button("cap-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
            if let Some(j) = &this.captions_job {
                j.cancel.store(true, Ordering::Relaxed);
            }
            cx.notify();
        }))))
}

/// Before there are any: what to listen to.
fn setup(ed: &Editor, language: &str, body: gpui::Div, cx: &mut Context<AppView>) -> gpui::Div {
    let body = body.child(muted("Luma listens to the clip and writes down what's said. It all happens on this PC."));
    let mut tracks = div().flex().flex_wrap().gap(px(6.));
    let spare = media::spare_mix(&ed.track_names);
    for k in track_order(&ed.track_names, ed.volumes.len()).into_iter().filter(|k| Some(*k) != spare) {
        let on = ed.caps.tracks.get(k).copied().unwrap_or(false);
        // (Luma records friends together with the game.)
        let name = match track_name(&ed.track_names, k, ed.volumes.len()) {
            n if n == "Game" => "Game & friends".to_string(),
            n => n,
        };
        tracks = tracks.child(small(chip(SharedString::from(format!("cap-t{k}")), name, on)).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(t) = this.editor.as_mut().and_then(|ed| ed.caps.tracks.get_mut(k)) {
                *t = !*t;
            }
            cx.notify();
        })));
    }
    let mut languages = div().flex().gap(px(6.));
    for (id, label) in [("en", "English"), ("auto", "Detect")] {
        languages = languages.child(small(chip(SharedString::from(format!("cap-{id}")), label, language == id)).on_click(cx.listener(move |this, _, _, cx| {
            this.settings.clips.captions_language = id.into();
            crate::settings::save(&this.settings);
            cx.notify();
        })));
    }
    let any = ed.caps.tracks.iter().any(|t| *t);
    let body = body.child(caps("LISTEN TO")).child(tracks).child(caps("LANGUAGE")).child(languages);
    let body = if ed.caps.supported {
        body.child(
            div()
                .flex()
                .gap(px(8.))
                .child(primary("cap-make", "Make captions").flex_1().when(!any, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, _, cx| make(this, cx))))
                .child(tip(button("cap-own", "Type them"), "Write the captions yourself").on_click(cx.listener(|this, _, window, cx| add_line(this, window, cx)))),
        )
        .when(!ed.caps.have_model, |d| d.child(muted(format!("The first time downloads a speech model ({} MB).", hear::MODEL_MB))))
    } else {
        body.child(muted("This PC's processor is too old to listen to clips (it needs AVX2), but you can type captions yourself."))
            .child(button("cap-own", "Type them").on_click(cx.listener(|this, _, window, cx| add_line(this, window, cx))))
    };
    body.when(ed.caps.again, |d| {
        d.child(muted("The captions there now are replaced. Undo brings them back.")).child(div().flex().child(button("cap-keep", "Keep them").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.caps.again = false;
            }
            cx.notify();
        }))))
    })
}

/// Lines or words, the size, and top or bottom.
fn looks(c: &Captions, cx: &mut Context<AppView>) -> gpui::Div {
    let s = c.style;
    let one = |id: &'static str, label: &'static str, on: bool| small(chip(id, label, on)).px(px(9.));
    let words = |w: bool| cx.listener(move |this, _: &gpui::ClickEvent, _, cx| restyle(this, cx, |s| s.words = w));
    let (lines, single) = (words(false), words(true));
    let mut row = div().flex_none().flex().flex_wrap().gap(px(4.)).child(one("cap-l", "Lines", !s.words).on_click(lines)).child(one("cap-w", "Words", s.words).on_click(single)).child(div().w(px(2.)));
    for (k, (id, label)) in [("cap-s0", "S"), ("cap-s1", "M"), ("cap-s2", "L")].into_iter().enumerate() {
        row = row.child(one(id, label, s.size as usize == k).on_click(cx.listener(move |this, _, _, cx| restyle(this, cx, |s| s.size = k as u8))));
    }
    row.child(one("cap-top", if s.top { "Top" } else { "Bottom" }, false).on_click(cx.listener(|this, _, _, cx| restyle(this, cx, |s| s.top = !s.top))))
}

/// Every line: click to go to it and change it.
fn lines(ed: &Editor, c: &Captions, body: gpui::Div, cx: &mut Context<AppView>) -> gpui::Div {
    let unsure = c.lines.iter().filter(|l| l.unsure).count();
    let mut list = div().id("cap-lines").flex_1().min_h(px(0.)).overflow_y_scroll().track_scroll(&ed.caps.scroll).flex().flex_col().gap(px(2.));
    for (k, l) in c.lines.iter().enumerate() {
        let now = ed.position >= l.start && ed.position < l.end;
        let picked = ed.caps.picked == Some(k);
        let time = div().flex_none().w(px(40.)).text_size(px(12.)).text_color(rgb(if now { ACCENT } else { MUTED })).child(clock(l.start));
        let row = div().id(("cap-line", k)).flex_none().px(px(8.)).py(px(6.)).rounded(px(8.)).when(now || picked, |d| d.bg(rgb(PANEL_2)));
        list = list.child(match ed.caps.input.clone().filter(|_| picked) {
            Some(input) => row
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(field(input).border_color(rgb(ACCENT)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(muted(format!("{} – {}", clock(l.start), clock(l.end))).text_size(px(12.)).flex_1())
                        .child(tip(small(button("cap-from", "Start here")), "It appears at the playhead").px(px(8.)).on_click(cx.listener(move |this, _, _, cx| {
                            let t = this.editor.as_ref().map_or(0.0, |e| e.position);
                            change(this, cx, |c| {
                                if let Some(l) = c.lines.get_mut(k) {
                                    l.set_start(t);
                                }
                            });
                        })))
                        .child(tip(small(button("cap-to", "End here")), "It goes away at the playhead").px(px(8.)).on_click(cx.listener(move |this, _, _, cx| {
                            let t = this.editor.as_ref().map_or(0.0, |e| e.position);
                            change(this, cx, |c| {
                                if let Some(l) = c.lines.get_mut(k) {
                                    l.set_end(t);
                                }
                            });
                        })))
                        .child(tip(icon_button("cap-del", "trash", 30.), "Delete this line").on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(ed) = this.editor.as_mut() {
                                ed.caps.before = ed.clip.captions.clone();
                                ed.caps.picked = None;
                                ed.caps.input = None;
                            }
                            change(this, cx, |c| {
                                if k < c.lines.len() {
                                    c.lines.remove(k);
                                }
                            });
                            this.focus.focus(window);
                        }))),
                ),
            _ => row
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL_2)))
                .child(time)
                .child(div().flex_1().min_w(px(0.)).text_size(px(13.)).text_color(rgb(if l.unsure { SOFT } else { TEXT })).child(l.text.clone()))
                .when(l.unsure, |d| d.child(div().flex_none().size(px(7.)).rounded(px(99.)).bg(rgb(GOLD))))
                .on_click(cx.listener(move |this, _, window, cx| pick(this, k, window, cx))),
        });
    }
    body.child(list).when(unsure > 0, |d| {
        d.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(div().flex_none().size(px(7.)).rounded(px(99.)).bg(rgb(GOLD)))
                .child(muted(if unsure == 1 { "1 line Luma wasn't sure of".to_string() } else { format!("{unsure} lines Luma wasn't sure of") }).text_size(px(12.))),
        )
    })
}
