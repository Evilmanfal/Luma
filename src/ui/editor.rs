//! The clip editor: play the clip (picture and sound), trim the start and
//! end, cut sections out, set each audio track's volume, save a frame as a
//! screenshot and export the result as a new clip.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{canvas, div, img, prelude::*, px, AnyElement, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, RenderImage, SharedString, Window};
use parking_lot::Mutex;

use super::theme::*;
use super::{AppView, Page};
use crate::library::Clip;
use crate::media::{self, ExportJob, ExportTask, Frame, FrameReader, Info};

enum Cmd {
    Seek(f64),
    Play(f64),
    Pause,
}

pub struct Editor {
    pub clip: Clip,
    pub info: Info,
    cmd: mpsc::Sender<Cmd>,
    latest: Arc<Mutex<Option<Frame>>>,
    seq: Arc<AtomicU64>,
    shown_seq: u64,
    image: Option<Arc<RenderImage>>,
    last_frame: Option<Frame>,
    pub position: f64,
    pub playing: bool,
    play_from: Option<(Instant, f64)>,
    pub start: f64,
    pub end: f64,
    /// Sections removed from the middle.
    pub cuts: Vec<(f64, f64)>,
    /// Start of a cut being marked.
    pub cut_mark: Option<f64>,
    pub volumes: Vec<f32>,
    audio: Arc<Mutex<Option<Vec<Vec<[f32; 2]>>>>>,
    audio_stop: Arc<AtomicBool>,
    audio_vol: Arc<Mutex<Vec<f32>>>,
    timeline: Rc<Cell<Option<Bounds<Pixels>>>>,
    scrubbing: bool,
    pub export: Option<(ExportTask, PathBuf)>,
    pub export_height: u32,
    stop: Arc<AtomicBool>,
}

impl Editor {
    pub fn open(clip: Clip, cx: &mut Context<AppView>) -> Editor {
        let info = media::info(&clip.path).unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let seq = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (path, latest, seq, stop) = (clip.path.clone(), latest.clone(), seq.clone(), stop.clone());
            std::thread::spawn(move || decoder(path, rx, latest, seq, stop));
        }
        let _ = tx.send(Cmd::Seek(0.0));
        let audio = Arc::new(Mutex::new(None));
        {
            let (path, audio) = (clip.path.clone(), audio.clone());
            std::thread::spawn(move || {
                if let Ok(t) = media::read_audio(&path) {
                    *audio.lock() = Some(t);
                }
            });
        }
        let tracks = info.audio_tracks.max(1) as usize;
        // Redraw while the editor is open (playback, export progress).
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let alive = this
                .update(cx, |this, cx| {
                    let Some(ed) = this.editor.as_mut() else { return false };
                    let mut redraw = ed.seq.load(Ordering::Relaxed) != ed.shown_seq || ed.export.is_some();
                    if ed.playing {
                        if let Some((at, from)) = ed.play_from {
                            ed.position = from + at.elapsed().as_secs_f64();
                            if ed.position >= ed.end {
                                ed.pause();
                                ed.position = ed.end;
                            } else if let Some(&(_, b)) = ed.cuts.iter().find(|(a, b)| ed.position >= *a && ed.position < *b) {
                                ed.seek_play(b);
                            }
                        }
                        redraw = true;
                    }
                    if redraw && this.page == Page::Editor {
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
        let end = info.duration.max(0.1);
        Editor {
            volumes: vec![1.0; tracks],
            audio_vol: Arc::new(Mutex::new(vec![1.0; tracks])),
            clip,
            info,
            cmd: tx,
            latest,
            seq,
            shown_seq: 0,
            image: None,
            last_frame: None,
            position: 0.0,
            playing: false,
            play_from: None,
            start: 0.0,
            end,
            cuts: Vec::new(),
            cut_mark: None,
            audio,
            audio_stop: Arc::new(AtomicBool::new(true)),
            timeline: Rc::new(Cell::new(None)),
            scrubbing: false,
            export: None,
            export_height: 0,
            stop,
        }
    }

    fn duration(&self) -> f64 {
        self.info.duration.max(0.1)
    }

    pub fn seek(&mut self, t: f64) {
        let t = t.clamp(0.0, self.duration());
        self.position = t;
        if self.playing {
            self.seek_play(t);
        } else {
            let _ = self.cmd.send(Cmd::Seek(t));
        }
    }

    fn seek_play(&mut self, t: f64) {
        self.position = t;
        self.play_from = Some((Instant::now(), t));
        let _ = self.cmd.send(Cmd::Play(t));
        self.start_audio(t);
    }

    pub fn play(&mut self) {
        if self.position >= self.end - 0.05 || self.position < self.start {
            self.position = self.start;
        }
        self.playing = true;
        let p = self.position;
        self.seek_play(p);
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.play_from = None;
        let _ = self.cmd.send(Cmd::Pause);
        self.audio_stop.store(true, Ordering::Relaxed);
    }

    fn start_audio(&mut self, from: f64) {
        self.audio_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.audio_stop = stop.clone();
        *self.audio_vol.lock() = self.volumes.clone();
        let (audio, vol) = (self.audio.clone(), self.audio_vol.clone());
        std::thread::spawn(move || {
            let _ = play_audio(audio, vol, from, stop);
        });
    }

    /// The parts that will be exported.
    pub fn keep(&self) -> Vec<(f64, f64)> {
        let mut cuts = self.cuts.clone();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out = Vec::new();
        let mut at = self.start;
        for (a, b) in cuts {
            if b <= at || a >= self.end {
                continue;
            }
            if a > at {
                out.push((at, a.min(self.end)));
            }
            at = at.max(b);
        }
        if at < self.end {
            out.push((at, self.end));
        }
        out
    }

    pub fn kept_length(&self) -> f64 {
        self.keep().iter().map(|(a, b)| b - a).sum()
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.audio_stop.store(true, Ordering::Relaxed);
    }
}

fn decoder(path: PathBuf, rx: mpsc::Receiver<Cmd>, latest: Arc<Mutex<Option<Frame>>>, seq: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
    let Ok(reader) = FrameReader::open(&path) else { return };
    let mut playing: Option<(Instant, f64)> = None;
    let publish = |f: Frame| {
        *latest.lock() = Some(f);
        seq.fetch_add(1, Ordering::Relaxed);
    };
    while !stop.load(Ordering::Relaxed) {
        let cmd = if playing.is_some() { rx.try_recv().ok() } else { rx.recv_timeout(Duration::from_millis(100)).ok() };
        match cmd {
            Some(Cmd::Seek(t)) => {
                playing = None;
                // Only the newest seek matters while scrubbing.
                let mut t = t;
                while let Ok(Cmd::Seek(n)) = rx.try_recv() {
                    t = n;
                }
                if let Ok(Some(f)) = reader.frame_at(t) {
                    publish(f);
                }
            }
            Some(Cmd::Play(t)) => {
                let _ = reader.seek(t);
                playing = Some((Instant::now(), t));
            }
            Some(Cmd::Pause) => playing = None,
            None => {}
        }
        if let Some((at, from)) = playing {
            match reader.next() {
                Ok(Some(f)) if f.bgra.is_empty() => {}
                Ok(Some(f)) => {
                    if f.time + 0.02 < from {
                        continue; // frames before the seek point (decoded from the keyframe)
                    }
                    let due = f.time - from;
                    let now = at.elapsed().as_secs_f64();
                    if due > now {
                        std::thread::sleep(Duration::from_secs_f64((due - now).min(0.5)));
                    } else if now - due > 0.1 {
                        continue; // running late: drop the frame
                    }
                    publish(f);
                }
                _ => playing = None,
            }
        }
    }
}

/// Plays the clip's audio (all tracks mixed with their volumes) from `from` seconds.
fn play_audio(audio: Arc<Mutex<Option<Vec<Vec<[f32; 2]>>>>>, vol: Arc<Mutex<Vec<f32>>>, from: f64, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    crate::capture::mf::init_thread();
    // Wait for the audio to be read (first play right after opening).
    for _ in 0..100 {
        if audio.lock().is_some() || stop.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let tracks = audio.lock().clone().unwrap_or_default();
    if tracks.is_empty() {
        return Ok(());
    }
    unsafe {
        let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = enumr.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // IEEE float
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &fmt, None)?;
        let render: IAudioRenderClient = client.GetService()?;
        let size = client.GetBufferSize()?;
        let mut pos = (from * 48_000.0) as usize;
        let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0);
        client.Start()?;
        while !stop.load(Ordering::Relaxed) && pos < len {
            let pad = client.GetCurrentPadding()?;
            let free = size - pad;
            if free < 480 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let data = render.GetBuffer(free)? as *mut f32;
            let v = vol.lock().clone();
            for i in 0..free as usize {
                let (mut l, mut r) = (0f32, 0f32);
                for (k, t) in tracks.iter().enumerate() {
                    if let Some(s) = t.get(pos + i) {
                        let g = v.get(k).copied().unwrap_or(1.0);
                        l += s[0] * g;
                        r += s[1] * g;
                    }
                }
                *data.add(i * 2) = l.clamp(-1.0, 1.0);
                *data.add(i * 2 + 1) = r.clamp(-1.0, 1.0);
            }
            render.ReleaseBuffer(free, 0)?;
            pos += free as usize;
        }
        let _ = client.Stop();
    }
    Ok(())
}

fn to_image(f: &Frame) -> Option<Arc<RenderImage>> {
    // GPUI's RenderImage wants BGRA, which is what the decoder gives.
    let buf = image::RgbaImage::from_raw(f.width, f.height, f.bgra.clone())?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buf)])))
}

fn unique_output(src: &std::path::Path) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Clip".into());
    let dir = src.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem} (edit).mp4") } else { format!("{stem} (edit {n}).mp4") };
        let p = dir.join(name);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem} (edit {}).mp4", crate::paths::unix_now()))
}

pub fn render(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let Some(ed) = this.editor.as_mut() else {
        return div().p(px(20.)).child(muted("Open a clip from the Clips page to edit it.")).into_any_element();
    };

    // New frame from the decoder → new image (and free the old one).
    let seq = ed.seq.load(Ordering::Relaxed);
    if seq != ed.shown_seq {
        ed.shown_seq = seq;
        if let Some(f) = ed.latest.lock().take() {
            if let Some(img) = to_image(&f) {
                if let Some(old) = ed.image.replace(img) {
                    let _ = window.drop_image(old);
                }
            }
            if !ed.playing {
                ed.position = f.time.max(0.0).min(ed.duration());
            }
            ed.last_frame = Some(f);
        }
    }

    // Export finished?
    let mut finished: Option<Result<PathBuf, String>> = None;
    if let Some((task, _)) = &ed.export {
        finished = task.result.lock().take();
    }
    if let Some(res) = finished {
        let (_, out) = ed.export.take().unwrap();
        let source = ed.clip.clone();
        match res {
            Ok(path) => {
                let info = media::info(&path).ok();
                this.library.add(Clip {
                    size_bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    path: path.clone(),
                    title: if source.title.is_empty() { String::new() } else { format!("{} (edit)", source.title) },
                    game: source.game.clone(),
                    created: crate::paths::unix_now(),
                    duration: info.as_ref().map(|i| i.duration).unwrap_or(0.0),
                    width: info.as_ref().map(|i| i.width).unwrap_or(0),
                    height: info.as_ref().map(|i| i.height).unwrap_or(0),
                    trigger: "edit".into(),
                    edited_from: Some(source.path.clone()),
                    ..Default::default()
                });
                this.notify(format!("Exported {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), true, cx);
            }
            Err(e) => {
                let _ = std::fs::remove_file(out.with_extension("part.mp4"));
                this.notify(format!("Export failed: {e}"), false, cx);
            }
        }
    }
    let Some(ed) = this.editor.as_mut() else { return div().into_any_element() };

    let dur = ed.duration();
    let pct = |t: f64| (t / dur).clamp(0.0, 1.0) as f32;

    let player = div()
        .w_full()
        .h(px(440.))
        .rounded(px(10.))
        .bg(rgb(0x000000))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(match &ed.image {
            Some(i) => img(i.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            None => muted("Loading…").into_any_element(),
        });

    // Timeline: kept range, cut sections, events, playhead.
    let tl_bounds = ed.timeline.clone();
    let mut timeline = div()
        .id("timeline")
        .relative()
        .w_full()
        .h(px(46.))
        .rounded(px(6.))
        .bg(rgb(PANEL_2))
        .cursor_pointer()
        .child(canvas(move |b, _, _| tl_bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        // Outside the trim: dimmed.
        .child(div().absolute().top_0().bottom_0().left_0().w(gpui::relative(pct(ed.start))).bg(rgba(0x00000099)).rounded_l(px(6.)))
        .child(div().absolute().top_0().bottom_0().right_0().w(gpui::relative(1.0 - pct(ed.end))).bg(rgba(0x00000099)).rounded_r(px(6.)))
        // Trim edges.
        .child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(ed.start))).w(px(3.)).bg(rgb(ACCENT)))
        .child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(ed.end))).ml(px(-3.)).w(px(3.)).bg(rgb(ACCENT)));
    for (a, b) in &ed.cuts {
        timeline = timeline.child(
            div().absolute().top_0().bottom_0().left(gpui::relative(pct(*a))).w(gpui::relative(pct(*b) - pct(*a))).bg(rgba(0xe8605e55)).border_1().border_color(rgb(RED)),
        );
    }
    if let Some(m) = ed.cut_mark {
        timeline = timeline.child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(m))).w(px(2.)).bg(rgb(RED)));
    }
    for (t, label) in &ed.clip.events {
        timeline = timeline.child(
            div()
                .absolute()
                .top(px(2.))
                .left(gpui::relative(pct(*t)))
                .ml(px(-4.))
                .size(px(8.))
                .rounded(px(8.))
                .bg(rgb(GOLD))
                .id(SharedString::from(format!("ev-{t}")))
                .tooltip({
                    let l = label.clone();
                    move |_, cx| cx.new(|_| Tip(l.clone())).into()
                }),
        );
    }
    timeline = timeline
        .child(div().absolute().top(px(-4.)).bottom(px(-4.)).left(gpui::relative(pct(ed.position))).ml(px(-1.)).w(px(2.)).bg(rgb(TEXT)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    if let Some(b) = ed.timeline.get() {
                        let f = ((e.position.x - b.origin.x) / b.size.width).clamp(0.0, 1.0) as f64;
                        ed.scrubbing = true;
                        let d = ed.duration();
                        ed.seek(f * d);
                        cx.notify();
                    }
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                if ed.scrubbing && e.pressed_button == Some(MouseButton::Left) {
                    if let Some(b) = ed.timeline.get() {
                        let f = ((e.position.x - b.origin.x) / b.size.width).clamp(0.0, 1.0) as f64;
                        let d = ed.duration();
                        ed.seek(f * d);
                        cx.notify();
                    }
                } else if ed.scrubbing {
                    ed.scrubbing = false;
                }
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
            if let Some(ed) = this.editor.as_mut() {
                ed.scrubbing = false;
            }
        }));

    let pos = ed.position;
    let controls = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(primary("play", if ed.playing { "Pause" } else { "Play" }).w(px(80.)).on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                if ed.playing { ed.pause() } else { ed.play() }
            }
            cx.notify();
        })))
        .child(button("back1", "−1s").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                let p = ed.position;
                ed.seek(p - 1.0);
            }
            cx.notify();
        })))
        .child(button("fwd1", "+1s").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                let p = ed.position;
                ed.seek(p + 1.0);
            }
            cx.notify();
        })))
        .child(div().text_size(px(13.)).child(format!("{} / {}", duration_precise(pos), duration_precise(dur))))
        .child(div().flex_1())
        .child(button("set-start", "Start here").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.start = ed.position.min(ed.end - 0.2).max(0.0);
            }
            cx.notify();
        })))
        .child(button("set-end", "End here").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.end = ed.position.max(ed.start + 0.2).min(ed.duration());
            }
            cx.notify();
        })))
        .child(button("cut", if ed.cut_mark.is_some() { "End cut here" } else { "Cut from here" }).on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                match ed.cut_mark.take() {
                    None => ed.cut_mark = Some(ed.position),
                    Some(a) => {
                        let (a, b) = if a < ed.position { (a, ed.position) } else { (ed.position, a) };
                        if b - a > 0.05 {
                            ed.cuts.push((a, b));
                        }
                    }
                }
            }
            cx.notify();
        })))
        .child(button("reset", "Reset").on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.start = 0.0;
                ed.end = ed.duration();
                ed.cuts.clear();
                ed.cut_mark = None;
            }
            cx.notify();
        })));

    // Audio tracks.
    let mut tracks = div().flex().flex_col().gap(px(6.)).child(section("AUDIO TRACKS"));
    for k in 0..ed.volumes.len() {
        let name = match (k, ed.volumes.len()) {
            (0, 1) => "Audio".to_string(),
            (0, _) => "Game & system sound".to_string(),
            (1, _) => "Microphone".to_string(),
            (n, _) => format!("Track {}", n + 1),
        };
        let v = ed.volumes[k];
        let mut row = div().flex().items_center().gap(px(6.)).child(div().w(px(170.)).text_size(px(13.)).child(name));
        for (label, value) in [("Mute", 0.0f32), ("50%", 0.5), ("100%", 1.0), ("150%", 1.5)] {
            row = row.child(chip(SharedString::from(format!("vol-{k}-{label}")), label, (v - value).abs() < 0.01).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    ed.volumes[k] = value;
                    *ed.audio_vol.lock() = ed.volumes.clone();
                }
                cx.notify();
            })));
        }
        tracks = tracks.child(row);
    }

    // Export.
    let kept = ed.kept_length();
    let exporting = ed.export.as_ref().map(|(t, _)| t.progress.load(Ordering::Relaxed));
    let mut export_row = div().flex().items_center().gap(px(8.)).child(section("EXPORT"));
    for (label, h) in [("Original", 0u32), ("1080p", 1080), ("720p", 720)] {
        export_row = export_row.child(chip(SharedString::from(format!("exh-{h}")), label, ed.export_height == h).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.export_height = h;
            }
            cx.notify();
        })));
    }
    export_row = export_row.child(div().flex_1()).child(muted(format!("New length {}", duration_precise(kept))));
    export_row = match exporting {
        Some(p) => export_row.child(muted(format!("Exporting… {}%", p / 10))).child(button("cancel-export", "Cancel").on_click(cx.listener(|this, _, _, cx| {
            if let Some((t, _)) = this.editor.as_ref().and_then(|e| e.export.as_ref()) {
                t.cancel.store(true, Ordering::Relaxed);
            }
            cx.notify();
        }))),
        None => export_row
            .child(button("save-frame", "Save frame").on_click(cx.listener(|this, _, _, cx| {
                let Some(ed) = this.editor.as_ref() else { return };
                let Some(f) = &ed.last_frame else { return };
                let out = ed.clip.path.with_file_name(format!("{} frame {:.1}s.png", ed.clip.file_name(), f.time));
                match media::save_frame(f, &out) {
                    Ok(()) => {
                        let game = ed.clip.game.clone();
                        this.library.add(Clip { path: out.clone(), game, created: crate::paths::unix_now(), screenshot: true, trigger: "screenshot".into(), size_bytes: std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0), ..Default::default() });
                        this.notify("Frame saved as a screenshot", true, cx);
                    }
                    Err(e) => this.notify(format!("Couldn't save the frame: {e}"), false, cx),
                }
            })))
            .child(primary("export", "Export clip").on_click(cx.listener(|this, _, _, cx| {
                let Some(ed) = this.editor.as_mut() else { return };
                ed.pause();
                let out = unique_output(&ed.clip.path);
                let job = ExportJob {
                    input: ed.clip.path.clone(),
                    output: out.clone(),
                    keep: ed.keep(),
                    volumes: ed.volumes.clone(),
                    height: ed.export_height,
                    bitrate_mbps: this.settings.recording.bitrate_mbps,
                };
                ed.export = Some((media::spawn_export(job), out));
                cx.notify();
            }))),
    };

    let header = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(button("back", "← Clips").on_click(cx.listener(|this, _, _, cx| {
            this.page = Page::Clips;
            if let Some(ed) = this.editor.as_mut() {
                ed.pause();
            }
            cx.notify();
        })))
        .child(title(ed.clip.display_title()))
        .child(muted(format!("{} · {}×{} · {:.0} fps", ed.clip.game, ed.info.width, ed.info.height, ed.info.fps)))
        .child(div().flex_1())
        .child(button("close-editor", "Close").on_click(cx.listener(|this, _, window, cx| {
            if let Some(mut ed) = this.editor.take() {
                ed.pause();
                if let Some(img) = ed.image.take() {
                    let _ = window.drop_image(img);
                }
            }
            this.page = Page::Clips;
            cx.notify();
        })));

    div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(header)
        .child(player)
        .child(timeline)
        .child(controls)
        .child(card().flex().flex_col().gap(px(12.)).child(tracks).child(export_row))
        .child(muted("Tip: click or drag on the timeline to move; \"Cut from here\" then \"End cut here\" removes a section."))
        .into_any_element()
}

struct Tip(String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(4.)).rounded(px(6.)).bg(rgb(PANEL_2)).border_1().border_color(rgb(BORDER)).text_size(px(12.)).text_color(rgb(TEXT)).child(self.0.clone())
    }
}
