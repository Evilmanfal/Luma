//! The clip editor: play the clip (picture and sound), trim the start and
//! end, cut sections out, set each audio track's volume, save a frame as a
//! screenshot and export the result as a new clip.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{canvas, div, img, prelude::*, px, AnyElement, Bounds, Context, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, RenderImage, SharedString, Window};
use parking_lot::Mutex;

use super::theme::*;
use super::icons::icon;
use super::{AppView, Page};
use crate::library::Clip;
use crate::media::{self, ExportJob, ExportTask, Frame, FrameReader, Info};
use crate::text_input::{Submitted, TextInput};

enum Cmd {
    Seek(f64),
    /// Play from a time at a speed (1.0 = normal).
    Play(f64, f64),
    Pause,
    /// Decode at most this many pixels wide (more when maximized).
    Width(u32),
}

/// Frame width for the normal player; maximized gets the clip's own size.
const PLAYER_WIDTH: u32 = 1280;
const FULLSCREEN_WIDTH: u32 = 3840;

/// Who posted a Medal clip being watched, and where it lives on medal.tv.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    pub author: String,
    pub author_id: String,
    pub views: i64,
    pub url: String,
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
    /// Playback speed (1.0 = normal); the picture and the sound both follow it.
    pub speed: f64,
    /// The speed menu is open.
    speed_open: bool,
    /// This player's id (its redraw loop runs while it's the one open).
    uid: u64,
    /// When Play was pressed on a stream (LUMA_PERF: time to the first picture).
    play_pressed_at: Option<Instant>,
    /// A stream that was told to play but has no picture yet: the frame
    /// count when Play was pressed. The clock and the sound start with the
    /// first picture, so the play bar doesn't run ahead while it loads.
    waiting_for_picture: Option<u64>,
    pub start: f64,
    pub end: f64,
    /// Sections removed from the middle.
    pub cuts: Vec<(f64, f64)>,
    /// Start of a cut being marked.
    pub cut_mark: Option<f64>,
    pub volumes: Vec<f32>,
    /// Track names from the file ("All Audio", "Game", "Mic"…), "" if unnamed.
    track_names: Vec<String>,
    /// Where each volume slider is on screen (for clicks and drags).
    vol_bounds: Vec<Rc<Cell<Option<Bounds<Pixels>>>>>,
    /// The slider being dragged.
    vol_drag: Option<usize>,
    /// Volume before muting, to go back to on unmute.
    vol_before_mute: Vec<f32>,
    /// The clip's sound, shared with the playback thread (not copied per play).
    audio: Arc<Mutex<Option<Arc<Vec<Vec<[i16; 2]>>>>>>,
    audio_stop: Arc<AtomicBool>,
    audio_vol: Arc<Mutex<Vec<f32>>>,
    /// The listening volume (0–200 %): the full-screen slider. It scales
    /// what you hear, not the track volumes that get exported.
    master: f32,
    /// The listening volume before muting, to go back to on unmute.
    master_before_mute: f32,
    /// Where the full-screen volume slider is on screen.
    master_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the video box is on screen, to fit the picture inside it.
    video_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The full-screen volume slider is being dragged.
    master_drag: bool,
    timeline: Rc<Cell<Option<Bounds<Pixels>>>>,
    scrubbing: bool,
    /// A trim edge is being dragged on the timeline: true for the start, false for the end.
    trim_drag: Option<bool>,
    /// Earlier trims and cuts, newest last, for Ctrl+Z.
    undo: Vec<(f64, f64, Vec<(f64, f64)>)>,
    /// It was playing when the drag started.
    resume_after_scrub: bool,
    pub export: Option<(ExportTask, PathBuf)>,
    pub export_height: u32,
    /// The video fills the whole screen.
    pub fullscreen: bool,
    /// The title is being renamed in place.
    pub title_input: Option<gpui::Entity<TextInput>>,
    /// Watching someone's clip from Medal (downloaded to the cache): just the
    /// player, no editing tools.
    pub watch: Option<Watch>,
    /// The clip is HEVC and Windows can't decode HEVC (the add-on isn't installed).
    hevc_missing: bool,
    /// Playing from this web address instead of a file (Medal clips in the Medal tab).
    stream: Option<String>,
    /// The clip's sound, opened and partly decoded ahead (see `audio_feed`),
    /// and which of its tracks it plays.
    feed: mpsc::Sender<FeedCmd>,
    /// Which of the clip's tracks the feed plays, side by side (see AudioReader).
    feed_tracks: Arc<Mutex<Vec<usize>>>,
    stop: Arc<AtomicBool>,
}

/// Ids for players, so each redraw loop knows its own.
static NEXT_EDITOR_UID: AtomicU64 = AtomicU64::new(1);

impl Editor {
    pub fn open(clip: Clip, cx: &mut Context<AppView>) -> Editor {
        Self::open_with(clip, true, cx)
    }

    /// For the Clips page's popout: just watching, so the sound is read as it
    /// plays (see `audio_feed`) instead of the whole clip decoded into memory
    /// (tens to hundreds of MB for long clips with several tracks).
    pub fn open_for_popout(clip: Clip, cx: &mut Context<AppView>) -> Editor {
        Self::open_with(clip, false, cx)
    }

    /// Decodes the whole clip's sound in the background (for the editor), if it isn't yet.
    pub fn load_full_audio(&self) {
        if self.audio.lock().is_some() || self.stream.is_some() {
            return;
        }
        let (path, audio) = (self.clip.path.clone(), self.audio.clone());
        std::thread::spawn(move || {
            if let Ok(t) = media::read_audio(&path) {
                *audio.lock() = Some(Arc::new(t));
            }
        });
    }

    fn open_with(clip: Clip, full_audio: bool, cx: &mut Context<AppView>) -> Editor {
        let info = media::info(&clip.path).unwrap_or_default();
        let audio = Arc::new(Mutex::new(None));
        if full_audio {
            let (path, audio) = (clip.path.clone(), audio.clone());
            std::thread::spawn(move || {
                if let Ok(t) = media::read_audio(&path) {
                    *audio.lock() = Some(Arc::new(t));
                }
            });
        }
        // Medal names its tracks ("All Audio", "Game", "Mic"…). "All Audio" is
        // already the mix of the others: play just that by default, like Medal.
        let track_names = media::audio_track_names(&clip.path);
        let mut ed = Self::build(clip, info, track_names, audio, None, cx);
        ed.restore_trim();
        ed
    }

    /// Puts back the trim and cuts saved with the clip, and goes to the start.
    fn restore_trim(&mut self) {
        let d = self.duration();
        if let Some((a, b)) = self.clip.trim {
            let a = a.clamp(0.0, d);
            let b = b.clamp(0.0, d);
            if b - a >= 0.2 {
                self.start = a;
                self.end = b;
            }
        }
        self.cuts = self.clip.cuts.iter().copied().filter(|(a, b)| b > a && *a < d).collect();
        if self.start > 0.0 {
            let s = self.start;
            self.seek(s);
        }
    }

    /// The trim and cuts as saved with the clip: none when the whole clip plays.
    fn trim_to_save(&self) -> (Option<(f64, f64)>, Vec<(f64, f64)>) {
        let whole = self.start <= 0.001 && self.end >= self.duration() - 0.001;
        (if whole { None } else { Some((self.start, self.end)) }, self.cuts.clone())
    }

    /// Plays a clip straight from a web address (a Medal clip in the Medal
    /// tab): nothing is downloaded first. The picture and the sound are both
    /// read as they play; `duration` comes from Medal, since asking the
    /// stream would make the window wait on the network.
    pub fn open_stream(clip: Clip, url: String, duration: f64, cx: &mut Context<AppView>) -> Editor {
        let info = Info { duration, audio_tracks: 1, ..Default::default() };
        Self::build(clip, info, Vec::new(), Arc::new(Mutex::new(None)), Some(url), cx)
    }

    /// Redraws while this player (`uid`) is the one open: advances the clock,
    /// skips cut parts, and repaints (playback, export progress). Stops by
    /// itself when another player takes its place or it closes.
    pub fn start_ticker(uid: u64, cx: &mut Context<AppView>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let alive = this
                .update(cx, |this, cx| {
                    // (Not the Medal feed's posts: they have no loop button.)
                    let again = this.settings.clips.loop_play && (this.page == Page::Editor || (this.page == Page::Clips && this.popout.is_some()));
                    let Some(ed) = this.editor.as_mut().filter(|e| e.uid == uid) else { return false };
                    let mut redraw = ed.seq.load(Ordering::Relaxed) != ed.shown_seq || ed.export.is_some();
                    if ed.playing {
                        ed.picture_arrived();
                        if let Some((at, from)) = ed.play_from {
                            ed.position = from + at.elapsed().as_secs_f64() * ed.speed;
                            let cut = ed.cuts.iter().find(|(a, b)| ed.position >= *a && ed.position < *b).map(|c| c.1);
                            // The end, or a cut that runs up to it.
                            if ed.position >= ed.end || cut.is_some_and(|b| b >= ed.end) {
                                match loop_start(&ed.keep()).filter(|_| again) {
                                    Some(t) => ed.seek_play(t),
                                    None => {
                                        ed.pause();
                                        ed.position = ed.end;
                                    }
                                }
                            } else if let Some(b) = cut {
                                ed.seek_play(b);
                            }
                        }
                        redraw = true;
                    }
                    let in_popout = this.page == Page::Clips && this.popout.as_ref() == Some(&ed.clip.path);
                    if redraw && (this.page == Page::Editor || in_popout) {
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
    }

    /// Whether the player has a picture to show yet (a stream takes a moment).
    pub fn has_picture(&self) -> bool {
        self.image.is_some()
    }

    /// This player's id (see `start_ticker`).
    pub fn uid(&self) -> u64 {
        self.uid
    }

    fn build(clip: Clip, info: Info, track_names: Vec<String>, audio: Arc<Mutex<Option<Arc<Vec<Vec<[i16; 2]>>>>>>, stream: Option<String>, cx: &mut Context<AppView>) -> Editor {
        let info_codec_hevc = info.codec == "HEVC";
        let (tx, rx) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let seq = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        {
            // A stream's picture comes from the same address (the decoder opens it on its own thread).
            let path = stream.as_ref().map(PathBuf::from).unwrap_or_else(|| clip.path.clone());
            let (latest, seq, stop) = (latest.clone(), seq.clone(), stop.clone());
            // (60 when unknown, e.g. a stream: only used to space frames when sped up.)
            let fps = if info.fps > 1.0 { info.fps } else { 60.0 };
            std::thread::spawn(move || decoder(path, rx, latest, seq, stop, fps));
        }
        let _ = tx.send(Cmd::Seek(0.0));
        // The sound, opened now (not when Play is pressed) so it starts with the picture.
        let (feed, feed_rx) = mpsc::channel();
        let feed_tracks: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        {
            let path = stream.as_ref().map(PathBuf::from).unwrap_or_else(|| clip.path.clone());
            let (track, stop) = (feed_tracks.clone(), stop.clone());
            std::thread::spawn(move || audio_feed(path, feed_rx, track, stop));
        }
        let tracks = info.audio_tracks.max(1) as usize;
        let volumes = media::default_volumes(&track_names, tracks);
        let uid = NEXT_EDITOR_UID.fetch_add(1, Ordering::Relaxed);
        Editor::start_ticker(uid, cx);
        let end = info.duration.max(0.1);
        Editor {
            volumes: volumes.clone(),
            track_names,
            vol_bounds: (0..tracks).map(|_| Rc::new(Cell::new(None))).collect(),
            vol_drag: None,
            vol_before_mute: vec![1.0; tracks],
            audio_vol: Arc::new(Mutex::new(volumes)),
            master: f32::from_bits(LISTEN_VOLUME.load(Ordering::Relaxed)),
            master_before_mute: 1.0,
            master_bounds: Rc::new(Cell::new(None)),
            video_box: Rc::new(Cell::new(None)),
            master_drag: false,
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
            speed: last_speed(),
            speed_open: false,
            uid,
            play_pressed_at: None,
            waiting_for_picture: None,
            start: 0.0,
            end,
            cuts: Vec::new(),
            cut_mark: None,
            audio,
            audio_stop: Arc::new(AtomicBool::new(true)),
            timeline: Rc::new(Cell::new(None)),
            scrubbing: false,
            trim_drag: None,
            undo: Vec::new(),
            resume_after_scrub: false,
            export: None,
            export_height: 0,
            fullscreen: false,
            title_input: None,
            watch: None,
            hevc_missing: info_codec_hevc && !media::hevc_supported(),
            stream,
            feed,
            feed_tracks,
            stop,
        }
    }

    fn duration(&self) -> f64 {
        self.info.duration.max(0.1)
    }

    /// Remembers the trim and cuts before a change, for Ctrl+Z.
    fn remember_trim(&mut self) {
        let now = (self.start, self.end, self.cuts.clone());
        if self.undo.last() != Some(&now) {
            self.undo.push(now);
            if self.undo.len() > 50 {
                self.undo.remove(0);
            }
        }
    }

    /// Goes back to the trim and cuts before the last change. False when there's nothing to undo.
    fn undo_trim(&mut self) -> bool {
        let Some((a, b, cuts)) = self.undo.pop() else { return false };
        // An edge still being dragged would move the trim again on the next mouse move.
        self.trim_drag = None;
        self.start = a;
        self.end = b;
        self.cuts = cuts;
        self.cut_mark = None;
        true
    }

    fn start_here(&mut self) {
        self.remember_trim();
        self.start = self.position.min(self.end - 0.2).max(0.0);
    }

    fn end_here(&mut self) {
        self.remember_trim();
        self.end = self.position.max(self.start + 0.2).min(self.duration());
    }

    pub fn seek(&mut self, t: f64) {
        let t = t.clamp(0.0, self.duration());
        self.position = t;
        if self.playing {
            self.seek_play(t);
        } else {
            let _ = self.cmd.send(Cmd::Seek(t));
            // Get the sound there ready too, so Play has it at once.
            let _ = self.feed.send(FeedCmd::Prepare(t));
        }
    }

    /// Dragging the timeline: playback pauses while the picture follows the
    /// mouse, then carries on from where it's let go.
    pub fn begin_scrub(&mut self, t: f64) {
        self.scrubbing = true;
        self.resume_after_scrub = self.playing;
        if self.playing {
            self.pause();
        }
        self.scrub_to(t);
    }

    pub fn scrub_to(&mut self, t: f64) {
        let t = t.clamp(0.0, self.duration());
        self.position = t;
        let _ = self.cmd.send(Cmd::Seek(t));
    }

    pub fn end_scrub(&mut self) {
        self.scrubbing = false;
        if std::mem::take(&mut self.resume_after_scrub) {
            self.playing = true;
            let p = self.position;
            self.seek_play(p);
        } else {
            let _ = self.cmd.send(Cmd::Seek(self.position));
            let _ = self.feed.send(FeedCmd::Prepare(self.position));
        }
    }

    fn seek_play(&mut self, t: f64) {
        self.position = t;
        let _ = self.cmd.send(Cmd::Play(t, self.speed));
        if self.stream.is_some() {
            // Loads over the network: start the clock when the picture comes.
            self.play_from = None;
            self.audio_stop.store(true, Ordering::Relaxed);
            self.waiting_for_picture = Some(self.seq.load(Ordering::Relaxed));
            self.play_pressed_at = Some(Instant::now());
            return;
        }
        self.play_from = Some((Instant::now(), t));
        self.start_audio(t);
    }

    /// A stream's first picture after Play arrived: start the clock and the sound.
    fn picture_arrived(&mut self) {
        if let Some(at_play) = self.waiting_for_picture {
            if self.seq.load(Ordering::Relaxed) != at_play {
                self.waiting_for_picture = None;
                if let Some(at) = self.play_pressed_at.take() {
                    if std::env::var_os("LUMA_PERF").is_some() {
                        crate::paths::log(format!("perf stream: picture {:.0} ms after Play", at.elapsed().as_secs_f64() * 1000.0));
                    }
                }
                let t = self.position;
                self.play_from = Some((Instant::now(), t));
                self.start_audio(t);
            }
        }
    }

    /// Hands over the picture being shown (to free it when the clip closes).
    pub fn take_image(&mut self) -> Option<Arc<RenderImage>> {
        self.image.take()
    }

    /// Changes the playback speed; playing carries on from where it is.
    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(0.25, 2.0);
        LAST_SPEED.store(self.speed.to_bits(), Ordering::Relaxed);
        if self.playing {
            let p = self.position;
            self.seek_play(p);
        }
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
        self.waiting_for_picture = None;
        let _ = self.cmd.send(Cmd::Pause);
        self.audio_stop.store(true, Ordering::Relaxed);
    }

    /// Sound back on (the popout taking over a muted feed clip).
    pub fn unmute(&mut self) {
        for k in 0..self.volumes.len() {
            if self.volumes[k] <= 0.001 {
                self.volumes[k] = if self.vol_before_mute[k] > 0.001 { self.vol_before_mute[k] } else { 1.0 };
            }
        }
        self.sync_volume();
    }

    /// Silences every track (the Medal feed's clips start muted, like Medal's);
    /// the speaker button or the volume slider brings the sound back.
    pub fn mute(&mut self) {
        for k in 0..self.volumes.len() {
            self.vol_before_mute[k] = 1.0;
            self.volumes[k] = 0.0;
        }
        self.sync_volume();
    }

    /// Hands the playback thread each track's volume, times the listening volume.
    fn sync_volume(&self) {
        *self.audio_vol.lock() = self.volumes.iter().map(|v| v * self.master).collect();
    }

    /// Sets the listening volume, and remembers it for the next clip opened
    /// (until Luma quits).
    fn set_master(&mut self, v: f32) {
        self.master = v;
        LISTEN_VOLUME.store(v.to_bits(), Ordering::Relaxed);
        self.sync_volume();
    }

    fn start_audio(&mut self, from: f64) {
        self.audio_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.audio_stop = stop.clone();
        self.sync_volume();
        let (audio, vol) = (self.audio.clone(), self.audio_vol.clone());
        let started = Instant::now();
        let speed = self.speed;
        // Sound straight away from the feed: always for a Medal stream, and for a
        // file until its full audio (every track, for the volume sliders) is loaded.
        if self.stream.is_some() || self.audio.lock().is_none() {
            let (feed, track) = (self.feed.clone(), self.feed_tracks.clone());
            std::thread::spawn(move || {
                if let Err(e) = play_audio_stream(feed, track, vol, from, started, speed, stop) {
                    crate::paths::log(format!("sound (feed) stopped: {e:#}"));
                }
            });
            return;
        }
        std::thread::spawn(move || {
            if let Err(e) = play_audio(audio, vol, from, started, speed, stop) {
                crate::paths::log(format!("sound (full mix) stopped: {e:#}"));
            }
        });
    }

    /// The parts that will be exported.
    pub fn keep(&self) -> Vec<(f64, f64)> {
        crate::library::keep_parts(self.start, self.end, &self.cuts)
    }

    pub fn kept_length(&self) -> f64 {
        self.keep().iter().map(|(a, b)| b - a).sum()
    }

    /// Puts back edits from before the editor was closed (Luma went to the tray).
    pub fn restore(&mut self, start: f64, end: f64, cuts: Vec<(f64, f64)>, volumes: Vec<f32>, position: f64) {
        self.start = start;
        self.end = end;
        self.cuts = cuts;
        if volumes.len() == self.volumes.len() {
            self.volumes = volumes;
            self.sync_volume();
        }
        self.seek(position);
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.audio_stop.store(true, Ordering::Relaxed);
    }
}

/// Where a looping clip starts again: its first part that isn't cut. None
/// when there's next to nothing left to play (it would restart non-stop).
fn loop_start(keep: &[(f64, f64)]) -> Option<f64> {
    let length: f64 = keep.iter().map(|(a, b)| b - a).sum();
    keep.first().filter(|_| length >= 0.2).map(|p| p.0)
}

/// The button that makes clips play over and over, lit while it's on. One
/// setting for the popout and the editor, kept for next time.
pub fn loop_button(id: &'static str, size: f32, on: bool, cx: &mut Context<AppView>) -> gpui::Stateful<gpui::Div> {
    let tip = if on { "Loop is on: the clip starts again at its end" } else { "Loop: play the clip over and over" };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(10.))
        .bg(if on { rgba(ACCENT << 8 | 0x38) } else { rgba(0xf4f1ec24) })
        .cursor_pointer()
        .hover(move |s| s.bg(if on { rgba(ACCENT << 8 | 0x55) } else { rgba(0xf4f1ec3a) }))
        .child(icon("repeat", (size * 0.41).round(), rgb(if on { ACCENT_HOVER } else { TEXT })))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
        .on_click(cx.listener(|this, _, _, cx| {
            this.settings.clips.loop_play = !this.settings.clips.loop_play;
            crate::settings::save(&this.settings);
            cx.notify();
        }))
}

fn decoder(path: PathBuf, rx: mpsc::Receiver<Cmd>, latest: Arc<Mutex<Option<Frame>>>, seq: Arc<AtomicU64>, stop: Arc<AtomicBool>, fps: f64) {
    let Ok(mut reader) = FrameReader::open_scaled(&path, PLAYER_WIDTH) else { return };
    // When playback (re)started, from where, and at what speed.
    let mut playing: Option<(Instant, f64, f64)> = None;
    let mut last_shown = Instant::now();
    // Sped up, frames come faster than the screen can show them: only the ones
    // from this clip time on get copied off the graphics card (the ones in
    // between are decoded and skipped). At 2x that's every other frame, so the
    // picture updates as often as at normal speed instead of falling behind.
    let mut next_show = f64::MIN;
    // The first frame after Play hasn't come yet.
    let mut first = false;
    // LUMA_PERF: frames shown per second while playing, and how far behind the clock.
    let perf = std::env::var_os("LUMA_PERF").is_some();
    let (mut perf_n, mut perf_t, mut perf_behind) = (0u32, Instant::now(), 0f64);
    // Where the picture is, to carry on from there after reopening at another size.
    let mut shown_at = 0.0f64;
    let publish = |f: Frame, shown_at: &mut f64| {
        *shown_at = f.time;
        *latest.lock() = Some(f);
        seq.fetch_add(1, Ordering::Relaxed);
    };
    while !stop.load(Ordering::Relaxed) {
        let cmd = if playing.is_some() { rx.try_recv().ok() } else { rx.recv_timeout(Duration::from_millis(100)).ok() };
        match cmd {
            Some(Cmd::Seek(t)) => {
                playing = None;
                // Seeks pile up while the timeline is dragged: only the newest matters.
                let mut t = t;
                let mut next = None;
                while let Ok(c) = rx.try_recv() {
                    match c {
                        Cmd::Seek(n) => t = n,
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                if let Ok(Some(f)) = reader.frame_at(t) {
                    publish(f, &mut shown_at);
                }
                match next {
                    Some(Cmd::Play(t, sp)) => {
                        let _ = reader.seek(t);
                        playing = Some((Instant::now(), t, sp));
                        next_show = f64::MIN;
                        first = true;
                    }
                    Some(Cmd::Width(w)) => {
                        if let Ok(r) = FrameReader::open_scaled(&path, w) {
                            reader = r;
                            if let Ok(Some(f)) = reader.frame_at(shown_at) {
                                publish(f, &mut shown_at);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some(Cmd::Play(t, sp)) => {
                let _ = reader.seek(t);
                playing = Some((Instant::now(), t, sp));
                next_show = f64::MIN;
                first = true;
            }
            Some(Cmd::Pause) => playing = None,
            None => {}
            Some(Cmd::Width(w)) => {
                if let Ok(r) = FrameReader::open_scaled(&path, w) {
                    reader = r;
                    match playing {
                        Some((at, from, sp)) => {
                            let t = from + at.elapsed().as_secs_f64() * sp;
                            let _ = reader.seek(t);
                            playing = Some((Instant::now(), t, sp));
                            next_show = f64::MIN;
                        }
                        None => {
                            if let Ok(Some(f)) = reader.frame_at(shown_at) {
                                publish(f, &mut shown_at);
                            }
                        }
                    }
                }
            }
        }
        if let Some((mut at, mut from, sp)) = playing {
            match reader.next_from(if sp > 1.0 { next_show.max(from) } else { from }) {
                Ok(Some(f)) if f.bgra.is_empty() => {}
                Ok(Some(f)) => {
                    if f.time + 0.02 < from {
                        continue; // frames before the seek point (decoded from the keyframe)
                    }
                    if std::mem::take(&mut first) {
                        // Playback is timed from here.
                        (at, from) = (Instant::now(), f.time);
                        playing = Some((at, from, sp));
                    }
                    // When this frame is due, in real time (sooner when sped up).
                    let due = (f.time - from) / sp;
                    let now = at.elapsed().as_secs_f64();
                    if due > now {
                        std::thread::sleep(Duration::from_secs_f64((due - now).min(0.5)));
                    } else if now - due > 0.1 && last_shown.elapsed() < Duration::from_millis(120) {
                        continue; // running late: drop this frame (but never freeze the picture)
                    }
                    last_shown = Instant::now();
                    // The next frame worth copying (next_from keeps frames up to 0.02 s early).
                    next_show = f.time + (sp - 0.5) / fps + 0.02;
                    if perf {
                        perf_n += 1;
                        perf_behind = perf_behind.max(at.elapsed().as_secs_f64() * sp - (f.time - from));
                        if perf_t.elapsed() >= Duration::from_secs(2) {
                            crate::paths::log(format!("perf video: {:.0} frames/s shown at {sp}x, up to {:.0} ms behind", perf_n as f64 / perf_t.elapsed().as_secs_f64(), perf_behind * 1000.0));
                            (perf_n, perf_t, perf_behind) = (0, Instant::now(), 0.0);
                        }
                    }
                    publish(f, &mut shown_at);
                }
                _ => playing = None,
            }
        }
    }
}

/// The speakers, opened and ready to play 48 kHz stereo float.
pub struct Output {
    client: windows::Win32::Media::Audio::IAudioClient,
    render: windows::Win32::Media::Audio::IAudioRenderClient,
    size: u32,
    /// Which device (the default one when it was opened).
    device: String,
}
// The audio client is free-threaded (opened in the multithreaded apartment).
unsafe impl Send for Output {}

/// Speakers opened earlier and not in use. Some PCs take many seconds to open
/// the sound device (headsets, audio "enhancement" drivers); opening it on
/// every Play made the sound start that long after the picture. It's opened
/// once (when Luma starts) and handed from one play to the next.
static SPARE_OUTPUT: Mutex<Option<Output>> = Mutex::new(None);
/// How many plays have the speakers now.
static OUTPUTS_IN_USE: AtomicU64 = AtomicU64::new(0);

/// The default sound device's id.
unsafe fn default_output_id() -> anyhow::Result<(windows::Win32::Media::Audio::IMMDevice, String)> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let dev = enumr.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let id = dev.GetId()?;
    let s = id.to_string().unwrap_or_default();
    CoTaskMemFree(Some(id.0 as *const _));
    Ok((dev, s))
}

unsafe fn open_output(dev: &windows::Win32::Media::Audio::IMMDevice, device: String) -> anyhow::Result<Output> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::CLSCTX_ALL;
    let t = Instant::now();
    // Testing: act like a PC whose sound device is slow to open.
    if let Some(ms) = std::env::var("LUMA_TEST_OUTPUT_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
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
    if t.elapsed().as_millis() > 300 {
        crate::paths::log(format!("player: the sound device took {} ms to open", t.elapsed().as_millis()));
    }
    Ok(Output { client, render, size, device })
}

/// The speakers for a play: the ones opened earlier if the default device is
/// still the same, else freshly opened (slow on some PCs).
unsafe fn take_output() -> anyhow::Result<Output> {
    let (dev, id) = default_output_id()?;
    // A clip that jumps or starts again: the play before was told to stop only
    // just now, and hands its speakers over within a few milliseconds.
    let until = Instant::now() + Duration::from_millis(80);
    let spare = loop {
        let spare = SPARE_OUTPUT.lock().take();
        if spare.is_some() || OUTPUTS_IN_USE.load(Ordering::Relaxed) == 0 || Instant::now() >= until {
            break spare;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let out = match spare {
        Some(o) if o.device == id => o,
        _ => open_output(&dev, id)?,
    };
    OUTPUTS_IN_USE.fetch_add(1, Ordering::Relaxed);
    Ok(out)
}

/// A play is done with the speakers: keep them open for the next one.
unsafe fn give_back(out: Output) {
    let _ = out.client.Stop();
    if out.client.Reset().is_ok() {
        let mut spare = SPARE_OUTPUT.lock();
        if spare.is_none() {
            *spare = Some(out);
        }
    }
    // (After it's back, so a play waiting for it doesn't give up early.)
    OUTPUTS_IN_USE.fetch_sub(1, Ordering::Relaxed);
}

/// How often a play checks whether Windows' sound output was switched.
const WATCH_EVERY: Duration = Duration::from_millis(300);

/// Notices, during a play, when Windows' default output is switched (or the
/// device in use goes away), so the sound moves over right away instead of
/// staying on the old device until the next Play.
struct DeviceWatch {
    enumr: Option<windows::Win32::Media::Audio::IMMDeviceEnumerator>,
    next: Instant,
}

impl DeviceWatch {
    unsafe fn new() -> Self {
        use windows::Win32::Media::Audio::*;
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
        DeviceWatch { enumr: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok(), next: Instant::now() + WATCH_EVERY }
    }

    /// The device to play on now, if it isn't `out`'s any more. `lost`: `out`
    /// stopped working, so reopen even the same device (and check right away).
    unsafe fn moved(&mut self, out: &Output, lost: bool) -> Option<(windows::Win32::Media::Audio::IMMDevice, String)> {
        use windows::Win32::Media::Audio::*;
        use windows::Win32::System::Com::CoTaskMemFree;
        if !lost && Instant::now() < self.next {
            return None;
        }
        self.next = Instant::now() + WATCH_EVERY;
        let dev = self.enumr.as_ref()?.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id = dev.GetId().ok()?;
        let s = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        (lost || s != out.device).then_some((dev, s))
    }
}

/// Moves a play to another device: the old one stops, the new one starts.
unsafe fn switch_output(out: &mut Output, dev: &windows::Win32::Media::Audio::IMMDevice, id: String) -> bool {
    match open_output(dev, id) {
        Ok(o) => {
            let _ = out.client.Stop();
            *out = o;
            out.client.Start().is_ok()
        }
        Err(e) => {
            crate::paths::log(format!("player: couldn't open the new sound output: {e:#}"));
            false
        }
    }
}

/// Opens the speakers in the background (when Luma starts, and again when the
/// default device changes), so the first Play has sound at once.
pub fn warm_output() {
    std::thread::spawn(|| unsafe {
        crate::capture::mf::init_thread();
        let mut last = String::new();
        loop {
            if let Ok((dev, id)) = default_output_id() {
                // A new default device (or the first look): have it open and waiting.
                if id != last {
                    let ready = SPARE_OUTPUT.lock().as_ref().map(|o| o.device == id).unwrap_or(false);
                    if !ready {
                        if let Ok(o) = open_output(&dev, id.clone()) {
                            *SPARE_OUTPUT.lock() = Some(o);
                        }
                    }
                    last = id;
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// Plays the clip's audio (all tracks mixed with their volumes) from `from` seconds.
/// `started`: when playback began, so audio that finishes loading late joins in sync.
fn play_audio(audio: Arc<Mutex<Option<Arc<Vec<Vec<[i16; 2]>>>>>>, vol: Arc<Mutex<Vec<f32>>>, from: f64, started: Instant, speed: f64, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    crate::capture::mf::init_thread();
    // Wait for the audio to be read (long clips with several tracks take a few seconds).
    while audio.lock().is_none() {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(tracks) = audio.lock().clone() else { return Ok(()) };
    if tracks.is_empty() {
        return Ok(());
    }
    unsafe {
        let mut out = take_output()?;
        let mut watch = DeviceWatch::new();
        // Start where the picture is now, not where it was when Play was pressed.
        let mut pos = ((from + started.elapsed().as_secs_f64() * speed) * 48_000.0) as usize;
        let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0);
        let mut first_sound = false;
        // Faster or slower than normal: stretched, keeping its pitch.
        let mut stretch = (speed != 1.0).then(|| Stretch::new(speed, pos as f64));
        out.client.Start()?;
        while !stop.load(Ordering::Relaxed) && stretch.as_ref().map(|st| (st.pos as usize) < len).unwrap_or(pos < len) {
            let pad = out.client.GetCurrentPadding();
            // Windows' output was switched (or this one went away): carry on
            // there, from where the picture is.
            if let Some((dev, id)) = watch.moved(&out, pad.is_err()) {
                if switch_output(&mut out, &dev, id) {
                    pos = ((from + started.elapsed().as_secs_f64() * speed) * 48_000.0) as usize;
                    if speed != 1.0 {
                        stretch = Some(Stretch::new(speed, pos as f64));
                    }
                    continue;
                }
            }
            let Ok(pad) = pad else {
                // No device to play on yet.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let free = out.size - pad;
            if free < 480 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let Ok(data) = out.render.GetBuffer(free) else { continue };
            let data = data as *mut f32;
            let v = vol.lock().clone();
            // Every track mixed with its volume, at one sample.
            let mix = |p: usize| {
                let (mut l, mut r) = (0f32, 0f32);
                for (k, t) in tracks.iter().enumerate() {
                    if let Some(s) = t.get(p) {
                        let g = v.get(k).copied().unwrap_or(1.0);
                        l += s[0] as f32 / 32768.0 * g;
                        r += s[1] as f32 / 32768.0 * g;
                    }
                }
                [l, r]
            };
            for i in 0..free as usize {
                let [l, r] = match stretch.as_mut() {
                    Some(st) => st.next(&mut |p| mix(p)),
                    None => mix(pos + i),
                };
                *data.add(i * 2) = soft_limit(l);
                *data.add(i * 2 + 1) = soft_limit(r);
                if !first_sound && (l != 0.0 || r != 0.0) {
                    first_sound = true;
                    if std::env::var_os("LUMA_PERF").is_some() {
                        crate::paths::log(format!("perf audio: first sound {:.0} ms after Play (full mix)", started.elapsed().as_secs_f64() * 1000.0));
                    }
                }
            }
            let _ = out.render.ReleaseBuffer(free, 0);
            pos += free as usize;
        }
        give_back(out);
    }
    Ok(())
}

/// Plays a stream's sound (a Medal clip watched in the Medal tab) as it
/// arrives. A second thread fetches it; here it goes to the speakers. Sound
/// that arrives late is skipped so it stays in step with the picture, and a
/// stall plays silence rather than falling behind.
/// Asks a clip's audio feed for sound from a time on.
pub enum FeedCmd {
    Play(f64, mpsc::SyncSender<(f64, Vec<f32>)>),
    /// The picture moved here while paused: decode a little from here, so Play has sound at once.
    Prepare(f64),
}

/// How much sound the feed decodes ahead, before Play is pressed.
const FEED_HEAD_SECS: f64 = 3.0;

/// A clip's sound, ready before Play: opened as soon as the clip opens (a
/// file, or a Medal clip's web address), with the first seconds already
/// decoded. Play from the start gets sound at once; anywhere else, a jump
/// in an already-open reader is quick. Runs until the clip closes.
fn audio_feed(path: PathBuf, rx: mpsc::Receiver<FeedCmd>, track: Arc<Mutex<Vec<usize>>>, stop: Arc<AtomicBool>) {
    let mut r = match media::AudioReader::open(&path) {
        Ok(r) => r,
        Err(e) => {
            crate::paths::log(format!("audio feed couldn't open the sound: {e:#}"));
            return;
        }
    };
    *track.lock() = r.tracks.clone();
    // Numbers per frame: left and right of each track played.
    let w = r.width();
    let end_of = move |t: f64, s: &Vec<f32>| t + s.len() as f64 / w as f64 / 48_000.0;
    // A few seconds decoded ahead: the start at first, later wherever the
    // picture was moved to while paused.
    let fill = |r: &mut media::AudioReader, from: f64, stop: &AtomicBool| {
        let mut head: Vec<(f64, Vec<f32>)> = Vec::new();
        let (mut start, mut end) = (from, from);
        while end - start < FEED_HEAD_SECS && !stop.load(Ordering::Relaxed) {
            match r.next() {
                Ok(Some((t, s))) => {
                    if head.is_empty() {
                        start = t.min(from);
                    }
                    end = end_of(t, &s);
                    head.push((t, s));
                }
                _ => break,
            }
        }
        (head, start, end)
    };
    let (mut head, mut head_start, mut head_end) = fill(&mut r, 0.0, &stop);
    head_start = head_start.min(0.0);
    // Where the reader is (it continues right after the head at first).
    let mut reader_at = head_end;
    let mut out: Option<mpsc::SyncSender<(f64, Vec<f32>)>> = None;
    // What's been sent in the current play (so pieces never overlap after a jump).
    let mut sent_to = 0.0f64;
    while !stop.load(Ordering::Relaxed) {
        let cmd = if out.is_some() { rx.try_recv().ok() } else { rx.recv_timeout(Duration::from_millis(100)).ok() };
        if let Some(FeedCmd::Prepare(at)) = cmd {
            if out.is_none() && !(at >= head_start - 0.05 && at < head_end - 0.5) && r.seek(at).is_ok() {
                (head, head_start, head_end) = fill(&mut r, at, &stop);
                reader_at = head_end;
            }
            continue;
        }
        if let Some(FeedCmd::Play(from, tx)) = cmd {
            sent_to = from - 0.05;
            if from >= head_start - 0.05 && from < head_end - 0.05 && !head.is_empty() {
                // From the decoded head: no waiting.
                for (t, s) in &head {
                    if end_of(*t, s) > from - 0.05 && tx.send((*t, s.clone())).is_ok() {
                        sent_to = end_of(*t, s);
                    }
                }
                if (reader_at - head_end).abs() > 0.01 && r.seek(head_end).is_ok() {
                    reader_at = head_end;
                }
            } else if r.seek(from).is_ok() {
                reader_at = from;
            }
            out = Some(tx);
        }
        let Some(tx) = out.as_ref() else { continue };
        match r.next() {
            Ok(Some((t, mut s))) => {
                let end = end_of(t, &s);
                reader_at = end;
                if end <= sent_to + 0.001 {
                    continue; // already sent
                }
                // Trim the part that overlaps what was already sent.
                let t = if t < sent_to {
                    let cut = (((sent_to - t) * 48_000.0) as usize * w).min(s.len()) / w * w;
                    s.drain(..cut);
                    sent_to
                } else {
                    t
                };
                sent_to = end;
                if tx.send((t, s)).is_err() {
                    out = None; // that play stopped
                }
            }
            _ => out = None, // the end
        }
    }
}

fn play_audio_stream(feed: mpsc::Sender<FeedCmd>, track: Arc<Mutex<Vec<usize>>>, vol: Arc<Mutex<Vec<f32>>>, from: f64, started: Instant, speed: f64, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    use std::collections::VecDeque;
    const RATE: f64 = 48_000.0;
    // The clip's feed (already open, the first seconds already decoded) sends the sound from `from`.
    let (tx, rx) = mpsc::sync_channel::<(f64, Vec<f32>)>(64);
    if feed.send(FeedCmd::Play(from, tx)).is_err() {
        return Ok(());
    }
    crate::capture::mf::init_thread();
    // Where the picture is now.
    let now = || from + started.elapsed().as_secs_f64() * speed;
    // Faster or slower than normal: stretched, keeping its pitch (positions are
    // counted from the front of the queue).
    let mut stretch = (speed != 1.0).then(|| Stretch::new(speed, 0.0));
    unsafe {
        let mut out = take_output()?;
        let mut watch = DeviceWatch::new();
        // Frames waiting to be played (each track's left and right side by
        // side, `w` numbers a frame), and the time of the first one.
        let mut queue: VecDeque<f32> = VecDeque::new();
        let mut w;
        let mut head = 0.0f64;
        let mut ended = false;
        let mut first_sound = false;
        out.client.Start()?;
        while !stop.load(Ordering::Relaxed) {
            // Windows' output was switched (or this one went away): carry on
            // there (sound behind the picture is dropped below).
            let pad = out.client.GetCurrentPadding();
            if let Some((dev, id)) = watch.moved(&out, pad.is_err()) {
                if switch_output(&mut out, &dev, id) {
                    continue;
                }
            }
            if pad.is_err() {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            // Take whatever has arrived.
            loop {
                match rx.try_recv() {
                    Ok((ts, s)) => {
                        if queue.is_empty() {
                            head = ts;
                        }
                        queue.extend(s);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        ended = true;
                        break;
                    }
                }
            }
            // Each track's volume (the feed says which tracks it sends; a
            // stream has a single volume, used whatever index its track has).
            let gains: Vec<f32> = {
                let v = vol.lock();
                let t = track.lock();
                if t.is_empty() { vec![v.first().copied().unwrap_or(1.0)] } else { t.iter().map(|&k| v.get(k).or(v.first()).copied().unwrap_or(1.0)).collect() }
            };
            w = 2 * gains.len();
            // Drop sound that's already behind the picture.
            let behind = now() - head;
            if behind > 0.06 && !queue.is_empty() {
                let frames = ((behind * RATE) as usize).min(queue.len() / w);
                queue.drain(..frames * w);
                head += frames as f64 / RATE;
                if let Some(st) = stretch.as_mut() {
                    st.pos = (st.pos - frames as f64).max(0.0);
                }
            }
            if ended && queue.is_empty() {
                break;
            }
            let Ok(pad) = out.client.GetCurrentPadding() else { continue };
            let free = out.size - pad;
            if free < 480 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let Ok(data) = out.render.GetBuffer(free) else { continue };
            let data = data as *mut f32;
            // Frame `i` of the queue, every track mixed at its volume.
            let mix = |q: &VecDeque<f32>, i: usize| -> [f32; 2] {
                let (mut l, mut r) = (0.0f32, 0.0f32);
                for (k, g) in gains.iter().enumerate() {
                    l += q[i * w + 2 * k] * g;
                    r += q[i * w + 2 * k + 1] * g;
                }
                [l, r]
            };
            // Sound that starts a little in the future: wait for it with silence.
            let wait = if head > now() + 0.01 { (((head - now()) * RATE) as usize).min(free as usize) } else { 0 };
            for i in 0..free as usize {
                let (l, r) = if let Some(st) = stretch.as_mut() {
                    // Another slice once there's enough sound queued for it.
                    if st.ready.is_empty() && i >= wait && queue.len() / w >= st.pos as usize + STRETCH_GRAIN {
                        st.step(&mut |k| mix(&queue, k));
                        let used = st.pos as usize;
                        queue.drain(..w * used);
                        head += used as f64 / RATE;
                        st.pos -= used as f64;
                    }
                    st.ready.pop_front().map(|[l, r]| (l, r)).unwrap_or((0.0, 0.0))
                } else if i >= wait && queue.len() >= w {
                    let [l, r] = mix(&queue, 0);
                    queue.drain(..w);
                    head += 1.0 / RATE;
                    (l, r)
                } else {
                    (0.0, 0.0)
                };
                *data.add(i * 2) = soft_limit(l);
                *data.add(i * 2 + 1) = soft_limit(r);
                if !first_sound && (l != 0.0 || r != 0.0) {
                    first_sound = true;
                    if std::env::var_os("LUMA_PERF").is_some() {
                        crate::paths::log(format!("perf audio: first sound {:.0} ms after Play (feed)", started.elapsed().as_secs_f64() * 1000.0));
                    }
                }
            }
            let _ = out.render.ReleaseBuffer(free, 0);
        }
        give_back(out);
    }
    Ok(())
}

/// Length of one slice of sound in the stretcher (40 ms), and how far apart
/// slices are played (half that: each overlaps the next by half).
const STRETCH_GRAIN: usize = 1920;
const STRETCH_HOP: usize = 960;

/// Plays sound faster or slower without changing its pitch (no chipmunk
/// voices at 2×): overlapping 40 ms slices are played 20 ms apart but taken
/// `speed` × 20 ms apart from the sound, and blended with a smooth window.
struct Stretch {
    speed: f64,
    /// Where the next slice starts in the sound (in samples).
    pos: f64,
    /// Blended slices waiting to be played.
    acc: Vec<[f32; 2]>,
    ready: std::collections::VecDeque<[f32; 2]>,
}

impl Stretch {
    fn new(speed: f64, pos: f64) -> Self {
        Stretch { speed, pos, acc: vec![[0.0; 2]; STRETCH_GRAIN], ready: Default::default() }
    }

    /// Adds the next slice; `read(i)` gives the sound's sample `i`.
    fn step(&mut self, read: &mut dyn FnMut(usize) -> [f32; 2]) {
        let start = self.pos as usize;
        for n in 0..STRETCH_GRAIN {
            // Periodic Hann window: two of them half-overlapped add up to exactly 1.
            let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / STRETCH_GRAIN as f32).cos();
            let [l, r] = read(start + n);
            self.acc[n][0] += l * w;
            self.acc[n][1] += r * w;
        }
        self.ready.extend(self.acc.drain(..STRETCH_HOP));
        self.acc.extend(std::iter::repeat([0.0; 2]).take(STRETCH_HOP));
        self.pos += STRETCH_HOP as f64 * self.speed;
    }

    /// The next sample to play.
    fn next(&mut self, read: &mut dyn FnMut(usize) -> [f32; 2]) -> [f32; 2] {
        if self.ready.is_empty() {
            self.step(read);
        }
        self.ready.pop_front().unwrap_or([0.0; 2])
    }
}

/// The listening volume last set, so the next clip opens at it too (1.0).
static LISTEN_VOLUME: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The speed last picked, so the next clip opens at it too.
static LAST_SPEED: AtomicU64 = AtomicU64::new(0x3ff0_0000_0000_0000); // 1.0

fn last_speed() -> f64 {
    f64::from_bits(LAST_SPEED.load(Ordering::Relaxed))
}

const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

fn speed_label(s: f64) -> String {
    let t = format!("{s:.2}");
    format!("{}×", t.trim_end_matches('0').trim_end_matches('.'))
}

/// The playback speed button ("1×") and its menu; `up`: the menu opens above
/// the button (in the full-screen bar at the bottom of the screen).
fn speed_control(ed: &Editor, id: &'static str, up: bool, cx: &mut Context<AppView>) -> AnyElement {
    let current = ed.speed;
    let btn = button(id, speed_label(current))
        .min_w(px(52.))
        .when(current != 1.0, |d| d.border_color(rgb(ACCENT)).text_color(rgb(ACCENT)))
        .tooltip(|_, cx| cx.new(|_| Tip("Playback speed".into())).into())
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            if let Some(ed) = this.editor.as_mut() {
                ed.speed_open = !ed.speed_open;
            }
            cx.notify();
        }));
    let mut holder = div().relative().child(btn);
    if ed.speed_open {
        let mut menu = div()
            .id(SharedString::from(format!("{id}-menu")))
            .w(px(124.))
            .p(px(4.))
            .rounded(px(10.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .flex()
            .flex_col();
        for s in SPEEDS {
            let on = (s - current).abs() < 1e-6;
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("{id}-{s}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgba(0xff5a3c26)).text_color(rgb(ACCENT)).font_weight(gpui::FontWeight::BOLD))
                    .when(!on, |d| d.hover(|h| h.bg(rgb(PANEL_2))))
                    .child(if s == 1.0 { "1× (normal)".to_string() } else { speed_label(s) })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(ed) = this.editor.as_mut() {
                            ed.set_speed(s);
                            ed.speed_open = false;
                        }
                        cx.notify();
                    })),
            );
        }
        let menu = menu.occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.speed_open = false;
            }
            cx.notify();
        }));
        let place = div().absolute().left_0();
        let place = if up { place.bottom(px(44.)) } else { place.top(px(40.)) };
        holder = holder.child(place.child(gpui::deferred(menu).with_priority(2)));
    }
    holder.into_any_element()
}

pub(crate) fn to_image(f: &Frame) -> Option<Arc<RenderImage>> {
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

/// Moves the trim edge being dragged to `t` (kept at least 0.2 s from the
/// other edge); the picture shows the frame at the edge.
fn drag_trim_to(ed: &mut Editor, t: f64) {
    let d = ed.duration();
    let t = match ed.trim_drag {
        Some(true) => {
            ed.start = t.min(ed.end - 0.2).max(0.0);
            ed.start
        }
        Some(false) => {
            ed.end = t.max(ed.start + 0.2).min(d);
            ed.end
        }
        None => return,
    };
    ed.scrub_to(t);
}

/// The mouse let go of the timeline: stop scrubbing, and save a dragged trim.
fn end_timeline_drag(this: &mut AppView) {
    let Some(ed) = this.editor.as_mut() else { return };
    let trimmed = ed.trim_drag.take().is_some();
    ed.end_scrub();
    if trimmed {
        // A press on the edge that didn't move it leaves nothing to undo.
        if ed.undo.last() == Some(&(ed.start, ed.end, ed.cuts.clone())) {
            ed.undo.pop();
        }
        save_trim(this);
    }
}

/// The editor's keys (not while typing): Left/Right step a second (a frame
/// with Shift), I/O trim the start/end to the playhead, Ctrl+Z undoes the
/// last trim or cut. Returns true when the key was used.
pub fn handle_key(this: &mut AppView, key: &str, ctrl: bool, shift: bool, cx: &mut Context<AppView>) -> bool {
    let Some(ed) = this.editor.as_mut() else { return false };
    let own = ed.watch.is_none();
    match key {
        "left" | "right" => {
            let step = if shift { 1.0 / if ed.info.fps > 1.0 { ed.info.fps } else { 60.0 } } else { 1.0 };
            let p = ed.position + if key == "left" { -step } else { step };
            ed.seek(p);
        }
        "i" if own && !ctrl => ed.start_here(),
        "o" if own && !ctrl => ed.end_here(),
        "z" if own && ctrl => {
            if !ed.undo_trim() {
                return true;
            }
            this.notify("Undone", true, cx);
        }
        _ => return false,
    }
    save_trim(this);
    cx.notify();
    true
}

/// Saves the editor's trim and cuts with the clip, so it plays trimmed the
/// next time it's opened. The file isn't changed.
fn save_trim(this: &mut AppView) {
    let Some(ed) = this.editor.as_mut().filter(|e| e.watch.is_none() && e.stream.is_none()) else { return };
    let (trim, cuts) = ed.trim_to_save();
    if ed.clip.trim == trim && ed.clip.cuts == cuts {
        return;
    }
    ed.clip.trim = trim;
    ed.clip.cuts = cuts.clone();
    let path = ed.clip.path.clone();
    if let Some(c) = this.library.get_mut(&path) {
        c.trim = trim;
        c.cuts = cuts;
        this.library.save();
    }
}

/// Gives an exported file the source clip's date (created and modified), so
/// it keeps it even if the library is rebuilt from the folder.
pub(crate) fn keep_file_date(path: &std::path::Path, unix: i64) {
    if unix <= 0 {
        return;
    }
    let t = std::time::UNIX_EPOCH + Duration::from_secs(unix as u64);
    let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) else { return };
    let times = std::fs::FileTimes::new().set_modified(t);
    #[cfg(windows)]
    let times = std::os::windows::fs::FileTimesExt::set_created(times, t);
    let _ = f.set_times(times);
}

/// New frame from the decoder → new image (and free the old one).
fn take_new_frame(ed: &mut Editor, window: &mut Window) {
    let seq = ed.seq.load(Ordering::Relaxed);
    if seq != ed.shown_seq {
        ed.shown_seq = seq;
        if let Some(f) = ed.latest.lock().take() {
            if let Some(img) = to_image(&f) {
                if let Some(old) = ed.image.replace(img) {
                    let _ = window.drop_image(old);
                }
            }
            // (Not while dragging: the frame lags the mouse a little, and the
            // playhead would jump back and forth.)
            if !ed.playing && !ed.scrubbing {
                ed.position = f.time.max(0.0).min(ed.duration());
            }
            ed.last_frame = Some(f);
        }
    }
    // Playing: draw in step with the monitor's refresh, so frames come out evenly.
    if ed.playing {
        window.request_animation_frame();
    }
}

pub fn render(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    // The clips before and after this one, for the arrows on the video.
    let nav = match this.editor.as_ref() {
        Some(ed) if ed.watch.is_none() => super::clips::neighbours(this, &ed.clip.path, cx),
        _ => (None, None),
    };
    // The quick clip picker beside Close (not while watching Medal clips).
    let quick = match this.editor.as_ref().filter(|e| e.watch.is_none()).map(|e| e.clip.path.clone()) {
        Some(p) => super::clips::quick_picker(this, &p, cx),
        None => div().into_any_element(),
    };
    let Some(ed) = this.editor.as_mut() else {
        return div().px(px(28.)).py(px(24.)).child(muted("Open a clip from the Clips page to edit it.")).into_any_element();
    };

    take_new_frame(ed, window);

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
                keep_file_date(&path, source.created);
                let info = media::info(&path).ok();
                this.library.add(Clip {
                    size_bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    path: path.clone(),
                    // The cut copy keeps the clip's title and the date it was clipped.
                    title: source.display_title(),
                    game: source.game.clone(),
                    created: source.created,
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

    // The video takes whatever height the window has left after the controls,
    // so it grows and shrinks with the window.
    let player = video_surface(ed, &nav, false, false, [10.; 4], cx).flex_1().min_w(px(0.));

    // Timeline: kept range, cut sections, events, playhead.
    let tl_bounds = ed.timeline.clone();
    let mut timeline = div()
        .id("timeline")
        .relative()
        .w_full()
        .h(px(46.))
        .rounded(px(6.))
        .bg(rgb(PANEL_2))
        // Outlined, so the whole clip's length still shows where the trim dims it.
        .border_1()
        .border_color(rgb(BORDER_2))
        .cursor_pointer()
        .child(canvas(move |b, _, _| tl_bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        // Outside the trim: dimmed.
        .child(div().absolute().top_0().bottom_0().left_0().w(gpui::relative(pct(ed.start))).bg(rgba(0x00000099)).rounded_l(px(6.)))
        .child(div().absolute().top_0().bottom_0().right_0().w(gpui::relative(1.0 - pct(ed.end))).bg(rgba(0x00000099)).rounded_r(px(6.)))
        // Trim edges.
        .child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(ed.start))).w(px(3.)).bg(rgb(ACCENT)))
        .child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(ed.end))).ml(px(-3.)).w(px(3.)).bg(rgb(ACCENT)));
    // A grip on each trim edge (your own clips only): drag it to trim.
    if ed.watch.is_none() {
        let grip = |id: &'static str, at: f32, ml: f32| {
            div()
                .id(id)
                .absolute()
                .top(px(11.))
                .h(px(24.))
                .w(px(10.))
                .ml(px(ml))
                .left(gpui::relative(at))
                .rounded(px(3.))
                .bg(rgb(ACCENT))
                .flex()
                .items_center()
                .justify_center()
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .child(div().w(px(2.)).h(px(10.)).rounded(px(1.)).bg(rgba(0x0a0a0b99)))
        };
        timeline = timeline.child(grip("trim-start", pct(ed.start), -4.)).child(grip("trim-end", pct(ed.end), -6.));
    }
    for (a, b) in &ed.cuts {
        timeline = timeline.child(
            div().absolute().top_0().bottom_0().left(gpui::relative(pct(*a))).w(gpui::relative(pct(*b) - pct(*a))).bg(rgba(0xe8605e55)).border_1().border_color(rgb(RED)),
        );
    }
    if let Some(m) = ed.cut_mark {
        timeline = timeline.child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(m))).w(px(2.)).bg(rgb(RED)));
    }
    // A thin coloured tick on the track for every highlight.
    for (t, label) in &ed.clip.events {
        let (_, _, color) = event_look(label);
        timeline = timeline.child(div().absolute().top_0().bottom_0().left(gpui::relative(pct(*t))).ml(px(-1.)).w(px(2.)).bg(rgb(color)).opacity(0.8));
    }
    let lane = events_lane(ed, dur, cx);
    timeline = timeline
        .child(div().absolute().top(px(-4.)).bottom(px(-4.)).left(gpui::relative(pct(ed.position))).ml(px(-1.)).w(px(2.)).bg(rgb(TEXT)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    if let Some(b) = ed.timeline.get() {
                        let w = f32::from(b.size.width).max(1.0);
                        let x = f32::from(e.position.x - b.origin.x);
                        let f = (x / w).clamp(0.0, 1.0) as f64;
                        let d = ed.duration();
                        // A drag whose release was missed (let go outside the window) ends here.
                        ed.trim_drag = None;
                        // Pressed on (or within a few pixels of) a trim edge: drag that edge.
                        if ed.watch.is_none() {
                            let to_start = (x - (ed.start / d) as f32 * w).abs();
                            let to_end = (x - (ed.end / d) as f32 * w).abs();
                            if to_start.min(to_end) <= 8.0 {
                                ed.remember_trim();
                                ed.trim_drag = Some(to_start <= to_end);
                            }
                        }
                        ed.begin_scrub(f * d);
                        if ed.trim_drag.is_some() {
                            drag_trim_to(ed, f * d);
                        }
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
                        if ed.trim_drag.is_some() {
                            drag_trim_to(ed, f * d);
                        } else {
                            ed.scrub_to(f * d);
                        }
                        cx.notify();
                    }
                } else if ed.scrubbing {
                    end_timeline_drag(this);
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.editor.as_ref().is_some_and(|ed| ed.scrubbing) {
                end_timeline_drag(this);
                cx.notify();
            }
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.editor.as_ref().is_some_and(|ed| ed.scrubbing) {
                end_timeline_drag(this);
                cx.notify();
            }
        }));

    let pos = ed.position;
    let looping = this.settings.clips.loop_play;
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
        .child(speed_control(ed, "speed", true, cx))
        .child(div().text_size(px(13.)).child(format!("{} / {}", clock(pos), clock(dur))))
        .child(div().flex_1())
        .child(loop_button("loop", 36., looping, cx));
    // Trimming and cutting: only for your own clips, not ones you're watching.
    let controls = if ed.watch.is_some() {
        controls
    } else {
        controls
        .child(button("set-start", "Start here").tooltip(|_, cx| cx.new(|_| Tip("Trim the start to the playhead · I (or drag the left edge)".into())).into()).on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.start_here();
            }
            save_trim(this);
            cx.notify();
        })))
        .child(button("set-end", "End here").tooltip(|_, cx| cx.new(|_| Tip("Trim the end to the playhead · O (or drag the right edge)".into())).into()).on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.end_here();
            }
            save_trim(this);
            cx.notify();
        })))
        .child(button("cut", if ed.cut_mark.is_some() { "End cut here" } else { "Cut from here" }).on_click(cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                match ed.cut_mark.take() {
                    None => ed.cut_mark = Some(ed.position),
                    Some(a) => {
                        let (a, b) = if a < ed.position { (a, ed.position) } else { (ed.position, a) };
                        if b - a > 0.05 {
                            ed.remember_trim();
                            ed.cuts.push((a, b));
                        }
                    }
                }
            }
            save_trim(this);
            cx.notify();
        })))
        .child(button("reset", "Reset").tooltip(|_, cx| cx.new(|_| Tip("Play the whole clip again · Ctrl+Z undoes".into())).into()).on_click(cx.listener(|this, _, _, cx| {
            let mut changed = false;
            if let Some(ed) = this.editor.as_mut() {
                changed = ed.start > 0.0 || ed.end < ed.duration() || !ed.cuts.is_empty();
                if changed {
                    ed.remember_trim();
                }
                ed.start = 0.0;
                ed.end = ed.duration();
                ed.cuts.clear();
                ed.cut_mark = None;
            }
            save_trim(this);
            if changed {
                this.notify("Trim and cuts reset · Ctrl+Z to undo", true, cx);
            }
            cx.notify();
        })))
    };

    let layout = choose_layout(ed, window);

    // Audio tracks: the name and value, then a mute button and a volume
    // slider (0–200 %). Beside the video they're a list (one line each when
    // space is short); under the controls they sit in columns.
    let compact = matches!(layout, Layout::Side { compact: true });
    let tracks = div().id("tracks").flex().gap(px(if compact { TRACK_GAP_COMPACT } else { TRACK_GAP }));
    let mut tracks = match layout {
        Layout::Below { .. } => tracks.flex_row().flex_wrap(),
        // Only when nothing fits does the list scroll (a lot of tracks in a tiny window).
        _ => tracks.flex_1().min_h(px(0.)).overflow_y_scroll().flex_col(),
    }
        // Dragging keeps working when the mouse slides off the slider.
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let Some(ed) = this.editor.as_mut() else { return };
            let Some(k) = ed.vol_drag else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                ed.vol_drag = None;
                return;
            }
            set_volume_at(ed, k, e.position.x);
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
            if let Some(ed) = this.editor.as_mut() {
                ed.vol_drag = None;
            }
        }));
    let spare = media::spare_mix(&ed.track_names);
    for k in track_order(&ed.track_names, ed.volumes.len()).into_iter().filter(|k| Some(*k) != spare) {
        let named = ed.track_names.get(k).filter(|n| !n.is_empty()).map(|n| friendly_track_name(n));
        let name = match (k, ed.volumes.len()) {
            _ if named.is_some() => named.unwrap(),
            (0, 1) => "Audio".to_string(),
            (0, _) => "Game & system sound".to_string(),
            (1, _) => "Microphone".to_string(),
            (n, _) => format!("Track {}", n + 1),
        };
        let v = ed.volumes[k];
        let frac = (v / MAX_VOLUME).clamp(0.0, 1.0);
        let bounds = ed.vol_bounds[k].clone();
        let muted = v <= 0.001;
        let slider = div()
            .id(SharedString::from(format!("vol-{k}")))
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h(px(24.))
            .cursor_pointer()
            .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
            // Track, filled part, a mark at 100 %, and the knob.
            .child(div().absolute().left_0().right_0().top(px(9.)).h(px(6.)).rounded(px(3.)).bg(rgb(BORDER_2)))
            .child(div().absolute().left_0().top(px(9.)).h(px(6.)).rounded(px(3.)).w(gpui::relative(frac)).bg(rgb(if muted { MUTED } else { ACCENT })))
            .child(div().absolute().left(gpui::relative(1.0 / MAX_VOLUME)).top(px(5.)).h(px(14.)).w(px(2.)).ml(px(-1.)).bg(rgba(0xf4f1ec55)))
            .child(div().absolute().left(gpui::relative(frac)).top(px(4.)).ml(px(-8.)).size(px(16.)).rounded(px(99.)).bg(rgb(TEXT)).border_2().border_color(rgb(BG)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    ed.vol_drag = Some(k);
                    set_volume_at(ed, k, e.position.x);
                }
                cx.notify();
            }));
        let mute_btn = div()
            .id(SharedString::from(format!("mute-{k}")))
            .size(px(32.))
            .flex_none()
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon(if muted { "mute" } else { "volume" }, 18., rgb(if muted { MUTED } else { TEXT })))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    if ed.volumes[k] > 0.001 {
                        ed.vol_before_mute[k] = ed.volumes[k];
                        ed.volumes[k] = 0.0;
                    } else {
                        ed.volumes[k] = if ed.vol_before_mute[k] > 0.001 { ed.vol_before_mute[k] } else { 1.0 };
                    }
                    ed.sync_volume();
                }
                cx.notify();
            }));
        let name_el = div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(name);
        let value_el = div().flex_none().text_size(px(12.)).text_color(rgb(if muted { MUTED } else { SOFT })).child(if muted { "Muted".to_string() } else { format!("{:.0}%", v * 100.0) });
        let row = if compact {
            // One line: mute, name, slider, value.
            div()
                .flex_none()
                .h(px(TRACK_H_COMPACT))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(mute_btn)
                .child(name_el.w(px(96.)).flex_none())
                .child(slider)
                .child(value_el.w(px(44.)).flex().justify_end())
        } else {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().flex().items_center().gap(px(8.)).child(name_el.flex_1().min_w(px(0.))).child(value_el))
                .child(div().flex().items_center().gap(px(8.)).child(mute_btn).child(slider))
        };
        tracks = tracks.child(match layout {
            Layout::Below { track_w } => row.w(px(track_w)),
            _ => row,
        });
    }

    // Export.
    let kept = ed.kept_length();
    // A local clip with a trim or cuts (not a Medal stream or someone's clip).
    let trimmed = ed.watch.is_none() && ed.stream.is_none() && kept < ed.duration() - 0.05;
    let exporting = ed.export.as_ref().map(|(t, _)| t.progress.load(Ordering::Relaxed));
    let mut sizes = div().flex().gap(px(6.));
    for (label, h) in [("Original", 0u32), ("1080p", 1080), ("720p", 720)] {
        sizes = sizes.child(chip(SharedString::from(format!("exh-{h}")), label, ed.export_height == h).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut() {
                ed.export_height = h;
            }
            cx.notify();
        })));
    }
    let actions = div().flex().items_center().gap(px(8.));
    let actions = match exporting {
        Some(p) => actions.child(div().flex_1().child(muted(format!("Exporting… {}%", p / 10)))).child(button("cancel-export", "Cancel").on_click(cx.listener(|this, _, _, cx| {
            if let Some((t, _)) = this.editor.as_ref().and_then(|e| e.export.as_ref()) {
                t.cancel.store(true, Ordering::Relaxed);
            }
            cx.notify();
        }))),
        None => actions
            .child(button("save-frame", "Save frame").flex_1().on_click(cx.listener(|this, _, _, cx| {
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
            // The trim becomes the clip (the full one goes to the Recycle Bin).
            .when(trimmed, |d| {
                d.child(button("save-trim", "Save trim").flex_1().on_click(cx.listener(|this, _, _, cx| {
                    save_trim(this);
                    let Some(path) = this.editor.as_ref().map(|e| e.clip.path.clone()) else { return };
                    this.apply_trim(path.clone(), false, cx);
                    // Watch it trim in the popout, over the Clips page.
                    if this.uploads.iter().any(|u| u.path == path && u.trimming) {
                        super::clips::show_trimming_in_popout(this, path, cx);
                    }
                })))
            })
            .child(primary("export", "Export clip").flex_1().on_click(cx.listener(|this, _, _, cx| {
                let Some(ed) = this.editor.as_mut() else { return };
                ed.pause();
                let out = unique_output(&ed.clip.path);
                let job = ExportJob {
                    input: ed.clip.path.clone(),
                    output: out.clone(),
                    keep: ed.keep(),
                    volumes: ed.volumes.clone(),
                    height: ed.export_height,
                    bitrate_kbps: this.settings.recording.bitrate_mbps * 1000,
                };
                ed.export = Some((media::spawn_export(job), out));
                cx.notify();
            }))),
    };
    let export_box = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(div().flex().items_center().justify_between().gap(px(8.)).child(caps("EXPORT")).child(muted(format!("New length {}", duration(kept)))))
        .child(sizes)
        .child(actions);
    let panel = div().min_h(px(0.)).flex().p(px(PANEL_PAD)).rounded(px(12.)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER));
    let side_panel = match layout {
        // Under the controls, across the page: audio tracks on the left, export on the right.
        Layout::Below { .. } => panel
            .flex_none()
            .w_full()
            .gap(px(PANEL_GAP))
            .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(14.)).child(caps("AUDIO TRACKS")).child(tracks))
            .child(export_box.w(px(EXPORT_W)).pl(px(PANEL_GAP)).border_l_1().border_color(rgb(BORDER))),
        // Beside the video: audio tracks on top, export at the bottom.
        _ => panel
            .w(px(SIDE_PANEL_W))
            .flex_none()
            .flex_col()
            .gap(px(14.))
            .child(caps("AUDIO TRACKS"))
            .child(tracks)
            .child(export_box.pt(px(14.)).border_t_1().border_color(rgb(BORDER))),
    };

    let header = if let Some(w) = ed.watch.clone() {
        let author_id = w.author_id.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(button("back", "← Medal").on_click(cx.listener(|this, _, _, cx| {
                this.page = Page::Medal;
                cx.notify();
            })))
            .child(title(ed.clip.display_title()).max_w(px(520.)).truncate())
            .when(!w.author.is_empty(), |d| {
                d.child(
                    div()
                        .id("w-author")
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(SOFT))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .tooltip(|_, cx| cx.new(|_| super::Tip("Open their profile".into())).into())
                        .child(format!("by {}", w.author))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !author_id.is_empty() {
                                this.page = Page::Medal;
                                super::medal_page::open_profile(this, author_id.clone(), cx);
                            }
                        })),
                )
            })
            .child(muted(format!("{}{} views", if ed.clip.game.is_empty() { String::new() } else { format!("{} · ", ed.clip.game) }, w.views)))
            .child(div().flex_1())
            .child(button("w-web", "Open on medal.tv").on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&w.url))))
            .child(button("close-editor", "Close").on_click(cx.listener(|this, _, window, cx| {
                if let Some(mut ed) = this.editor.take() {
                    ed.pause();
                    if let Some(img) = ed.image.take() {
                        let _ = window.drop_image(img);
                    }
                }
                this.page = Page::Medal;
                cx.notify();
            })))
    } else {
        div()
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
        .child(title_editor(ed, cx))
        .child(muted(format!("{} · {}×{} · {:.0} fps", ed.clip.game, ed.info.width, ed.info.height, ed.info.fps)))
        .child(div().flex_1())
        .child(quick)
        .child(button("close-editor", "Close").on_click(cx.listener(|this, _, window, cx| {
            if let Some(mut ed) = this.editor.take() {
                ed.pause();
                if let Some(img) = ed.image.take() {
                    let _ = window.drop_image(img);
                }
            }
            this.page = Page::Clips;
            cx.notify();
        })))
    };

    // Maximized: just the video and a slim control bar, over the whole screen.
    if ed.fullscreen {
        let viewport = window.viewport_size();
        let playing = ed.playing;
        // The bar sits under the video, so it never covers the picture.
        let bar = div()
            .flex_none()
            .px(px(24.))
            .pt(px(12.))
            .pb(px(18.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .bg(rgb(0x000000))
            .id("fs-bar");
        // Dragging the volume keeps working when the mouse slides off it.
        let bar = master_drag_handlers(bar, cx)
            .children(lane)
            .child(timeline.h(px(34.)).bg(rgba(0xf4f1ec26)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .id("fs-play")
                            .size(px(40.))
                            .rounded(px(99.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(TEXT))
                            .cursor_pointer()
                            .child(icon(if playing { "pause" } else { "play" }, 18., rgb(BG)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                toggle_play(this);
                                cx.notify();
                            })),
                    )
                    .child(master_slider(ed, cx))
                    .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} / {}", clock(pos), clock(dur))))
                    .child(div().flex_1().text_size(px(14.)).text_color(rgb(SOFT)).truncate().child(ed.clip.display_title()))
                    .child(speed_control(ed, "fs-speed", true, cx))
                    .child(muted("Esc to exit"))
                    .child(
                        icon_button("fs-exit", "minimize", 40.).on_click(cx.listener(|this, _, window, cx| {
                            set_fullscreen(this, false, window);
                            cx.notify();
                        })),
                    ),
            );
        return div()
            .id("fs")
            .flex()
            .flex_col()
            .w(viewport.width)
            .h(viewport.height)
            .bg(rgb(0x000000))
            .child(video_surface(ed, &nav, false, false, [0.; 4], cx).w_full().flex_1().min_h(px(0.)))
            .child(bar)
            .into_any_element();
    }

    // Exactly the window's height under the app header, so the page never
    // scrolls: the video takes whatever room the rest leaves.
    let page_h = (f32::from(window.viewport_size().height) - super::HEADER_H).max(0.);
    let (beside, below) = match layout {
        Layout::Side { .. } => (Some(side_panel), None),
        Layout::Below { .. } => (None, Some(side_panel)),
        Layout::Watching => (None, None),
    };
    master_drag_handlers(
        div()
            .id("editor-page")
            .h(px(page_h))
            .px(px(PAGE_PAD_X))
            .py(px(PAGE_PAD_Y))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .child(header.flex_none().h(px(HEADER_ROW_H)))
            // The video and, when there's room beside it, the audio and
            // export panel; the timeline and controls run under them.
            .child(
                div()
                    .flex()
                    .gap(px(PANEL_GAP))
                    .flex_1()
                    .min_h(px(0.))
                    .child(player)
                    .children(beside),
            )
            .children(lane.map(|l| l.flex_none()))
            .child(timeline.flex_none())
            .child(controls.flex_none().h(px(CONTROLS_H)))
            // Short of room beside the video: the panel moves under the controls.
            .children(below),
        cx,
    )
    .into_any_element()
}

/// Where the audio and export panel goes.
#[derive(Clone, Copy)]
enum Layout {
    /// Beside the video. `compact`: one line per audio track, so it fits.
    Side { compact: bool },
    /// Under the controls, across the page, the tracks in columns `track_w` wide.
    Below { track_w: f32 },
    /// Watching someone else's clip: no panel.
    Watching,
}

// The editor page's sizes, which `choose_layout` adds up. Text lines are
// about 1.6 times their font size tall.
const PAGE_PAD_X: f32 = 28.;
const PAGE_PAD_Y: f32 = 24.;
const ROW_GAP: f32 = 14.;
const HEADER_ROW_H: f32 = 46.;
const LANE_H: f32 = 26.;
const TIMELINE_H: f32 = 46.;
const CONTROLS_H: f32 = 36.;
/// The audio and export panel: its width beside the video, its padding,
/// and the space between it and the video (or between its two halves).
const SIDE_PANEL_W: f32 = 340.;
const PANEL_PAD: f32 = 18.;
const PANEL_GAP: f32 = 16.;
const CAPS_H: f32 = 18.;
/// One audio track: name over a slider, or (compact) all on one line.
const TRACK_H: f32 = 59.;
const TRACK_GAP: f32 = 14.;
const TRACK_H_COMPACT: f32 = 32.;
const TRACK_GAP_COMPACT: f32 = 8.;
/// The narrowest audio track column under the controls.
const TRACK_MIN_W: f32 = 220.;
/// The export part: heading and new length, sizes, and buttons.
const EXPORT_H: f32 = 21. + 12. + 32. + 12. + 36.;
const EXPORT_W: f32 = 320.;
/// The shortest the video may get with the panel under it.
const MIN_VIDEO_H: f32 = 140.;

/// Picks where the audio and export panel goes so nothing on the page
/// scrolls and the video is as big as it can be. Beside the video wins
/// while it fits there (a short window uses one-line tracks); a narrow,
/// tall window puts it under the controls, where the video gets the full
/// width.
fn choose_layout(ed: &Editor, window: &Window) -> Layout {
    if ed.watch.is_some() {
        return Layout::Watching;
    }
    let vp = window.viewport_size();
    let page_w = f32::from(vp.width) - 2. * PAGE_PAD_X;
    let page_h = f32::from(vp.height) - super::HEADER_H - 2. * PAGE_PAD_Y;
    let lane = if ed.clip.events.is_empty() { 0. } else { LANE_H + ROW_GAP };
    // The room the video (and the panel beside it) shares.
    let area_h = page_h - HEADER_ROW_H - TIMELINE_H - CONTROLS_H - 3. * ROW_GAP - lane;

    // (As many as are listed.)
    let n = (ed.volumes.len() - media::spare_mix(&ed.track_names).is_some() as usize).max(1) as f32;
    let list_h = |h: f32, gap: f32| n * h + (n - 1.) * gap;
    let side_h = |h: f32, gap: f32| 2. * PANEL_PAD + 2. + CAPS_H + 14. + list_h(h, gap) + 14. + 14. + 1. + EXPORT_H;
    let side_full = side_h(TRACK_H, TRACK_GAP);
    let side_compact = side_h(TRACK_H_COMPACT, TRACK_GAP_COMPACT);

    // Under the controls: as many track columns as fit, in as few rows.
    let tracks_w = page_w - 2. * PANEL_PAD - 2. - PANEL_GAP - EXPORT_W;
    let cols = (((tracks_w + TRACK_GAP) / (TRACK_MIN_W + TRACK_GAP)).floor() as usize).clamp(1, n as usize);
    let rows = (n as usize).div_ceil(cols) as f32;
    let track_w = ((tracks_w - (cols - 1) as f32 * TRACK_GAP) / cols as f32).max(0.);
    let below_h = 2. * PANEL_PAD + 2. + (CAPS_H + 14. + rows * TRACK_H + (rows - 1.) * TRACK_GAP).max(EXPORT_H);
    let below_video_h = area_h - ROW_GAP - below_h;

    // How much picture each layout shows, at the clip's shape.
    let aspect = if ed.info.width > 0 && ed.info.height > 0 { ed.info.width as f32 / ed.info.height as f32 } else { 16. / 9. };
    let shown = |w: f32, h: f32| {
        let w = w.min(h * aspect).max(0.);
        w * w / aspect
    };
    let side_fits = area_h >= side_compact;
    let below_fits = below_video_h >= MIN_VIDEO_H;
    let side_area = shown(page_w - PANEL_GAP - SIDE_PANEL_W, area_h);
    let below_area = shown(page_w, below_video_h);
    if below_fits && (!side_fits || below_area > side_area) {
        Layout::Below { track_w }
    } else {
        Layout::Side { compact: area_h < side_full }
    }
}

/// Keeps a volume drag going while the mouse moves anywhere over `el`.
fn master_drag_handlers(el: gpui::Stateful<gpui::Div>, cx: &mut Context<AppView>) -> gpui::Stateful<gpui::Div> {
    el.on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
        let Some(ed) = this.editor.as_mut() else { return };
        if !ed.master_drag {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            ed.master_drag = false;
            return;
        }
        set_master_at(ed, e.position.x);
        cx.notify();
    }))
    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
        if let Some(ed) = this.editor.as_mut() {
            ed.master_drag = false;
        }
    }))
}

struct Tip(String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(4.)).rounded(px(6.)).bg(rgb(PANEL_2)).border_1().border_color(rgb(BORDER)).text_size(px(12.)).text_color(rgb(TEXT)).child(self.0.clone())
    }
}

/// Volume sliders go up to 200 %.
const MAX_VOLUME: f32 = 2.0;

/// Sets track `k`'s volume from where the mouse is on its slider.
fn set_volume_at(ed: &mut Editor, k: usize, x: Pixels) {
    let Some(b) = ed.vol_bounds[k].get() else { return };
    ed.volumes[k] = volume_at(b, x);
    ed.sync_volume();
}

/// The volume (0–200 %) at `x` on a slider at `b`, pulled a little towards 100 %.
fn volume_at(b: Bounds<Pixels>, x: Pixels) -> f32 {
    let f = ((x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
    let v = (f * MAX_VOLUME * 100.0).round() / 100.0;
    if (v - 1.0).abs() < 0.04 { 1.0 } else { v }
}

/// Sets the full-screen volume from where the mouse is on its slider.
fn set_master_at(ed: &mut Editor, x: Pixels) {
    let Some(b) = ed.master_bounds.get() else { return };
    ed.set_master(volume_at(b, x));
}

/// The full-screen bar's volume control: a speaker (mute) and a slider for
/// the listening volume (0–200 %). The track sliders and the export stay as
/// they are.
fn master_slider(ed: &Editor, cx: &mut Context<AppView>) -> gpui::Div {
    let v = ed.master;
    let frac = (v / MAX_VOLUME).clamp(0.0, 1.0);
    let muted = v <= 0.001;
    let bounds = ed.master_bounds.clone();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .id("fs-mute")
                .size(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(rgba(0xf4f1ec1f)))
                .child(icon(if muted { "mute" } else { "volume" }, 18., rgb(if muted { MUTED } else { TEXT })))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let Some(ed) = this.editor.as_mut() else { return };
                    if ed.master > 0.001 {
                        ed.master_before_mute = ed.master;
                        ed.set_master(0.0);
                    } else {
                        ed.set_master(if ed.master_before_mute > 0.001 { ed.master_before_mute } else { 1.0 });
                    }
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("fs-volume")
                .relative()
                .w(px(140.))
                .h(px(24.))
                .flex_none()
                .cursor_pointer()
                .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                .child(div().absolute().left_0().right_0().top(px(10.)).h(px(4.)).rounded(px(2.)).bg(rgba(0xf4f1ec40)))
                .child(div().absolute().left_0().top(px(10.)).h(px(4.)).rounded(px(2.)).w(gpui::relative(frac)).bg(rgb(if muted { MUTED } else { TEXT })))
                // A mark at 100 %, like the track sliders.
                .child(div().absolute().left(gpui::relative(1.0 / MAX_VOLUME)).top(px(7.)).h(px(10.)).w(px(2.)).ml(px(-1.)).bg(rgba(0xf4f1ec55)))
                .child(div().absolute().left(gpui::relative(frac)).top(px(5.)).ml(px(-7.)).size(px(14.)).rounded(px(99.)).bg(rgb(TEXT)))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if let Some(ed) = this.editor.as_mut() {
                        ed.master_drag = true;
                        set_master_at(ed, e.position.x);
                    }
                    cx.stop_propagation();
                    cx.notify();
                })),
        )
        .child(div().w(px(38.)).text_size(px(12.)).text_color(rgb(SOFT)).child(format!("{:.0}%", v * 100.0)))
}

/// Keeps loud mixes from clipping harshly: unchanged below 0.8, then eased towards 1.0.
fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 {
        x
    } else {
        x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh())
    }
}

/// The order the track sliders are listed in: All Audio, then the mic, the
/// game, Discord, and anything else (each slider still drives its own track).
fn track_order(names: &[String], n: usize) -> Vec<usize> {
    let rank = |k: usize| {
        let name = names.get(k).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        match name.as_str() {
            "all audio" | "all" => 0,
            "mic" | "microphone" => 1,
            "discord" => 3,
            "" => 2,
            _ if crate::games::GAMES.iter().any(|g| g.exes.contains(&format!("{name}.exe").as_str())) || name == "game" => 2,
            _ => 4,
        }
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&k| rank(k));
    order
}

/// Medal names per-app tracks after the process ("VALORANT-Win64-Shipping"):
/// show the game's name instead, and tidy the rest.
fn friendly_track_name(n: &str) -> String {
    let exe = format!("{}.exe", n.to_ascii_lowercase());
    if let Some(g) = crate::games::GAMES.iter().find(|g| g.exes.contains(&exe.as_str())) {
        return g.name.to_string();
    }
    let t = n.trim_end_matches(".exe").replace("-Win64-Shipping", "").replace("_", " ");
    match t.to_ascii_lowercase().as_str() {
        "mic" | "microphone" => "Microphone".into(),
        "game" => "Game".into(),
        "all audio" => "All Audio (mix)".into(),
        _ => t,
    }
}

/// Shown in place of the picture when the clip is HEVC and Windows can't
/// decode HEVC: why, and a button to Microsoft's free add-on.
fn hevc_missing_notice(ed: &Editor, cx: &mut Context<AppView>) -> AnyElement {
    let path = ed.clip.path.clone();
    div()
        .max_w(px(460.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .p(px(20.))
        .child(div().text_size(px(17.)).font_weight(gpui::FontWeight::BOLD).child("This clip is HEVC"))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(SOFT))
                .text_center()
                .child("Windows needs Microsoft's HEVC add-on to play it. There's a free version: install it from the Microsoft Store, then try again."),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .pt(px(4.))
                .child(primary("hevc-get", "Get free HEVC support").on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                    crate::win::shell_open(media::HEVC_STORE_LINK);
                })))
                .child(button("hevc-retry", "I've installed it, try again").on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if media::hevc_supported() {
                        // Open it again from scratch, now that it can be decoded.
                        this.editor = None;
                        this.open_editor(path.clone(), cx);
                    } else {
                        this.notify("HEVC support isn't installed yet", false, cx);
                    }
                }))),
        )
        .into_any_element()
}

/// A round arrow at the left or right edge of the video (over the black bars
/// beside a 16:9 picture) that opens the previous or next clip.
fn nav_arrow(id: &'static str, glyph: &'static str, to: PathBuf, left: bool, cx: &mut Context<AppView>) -> AnyElement {
    let arrow = div()
        .id(id)
        .size(px(44.))
        .rounded(px(99.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x0a0a0bb0))
        .border_1()
        .border_color(rgba(0xf4f1ec26))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0x26262ae0)))
        .child(icon(glyph, 22., rgb(TEXT)))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            switch_clip(this, to.clone(), window, cx);
        }));
    let side = div().absolute().top_0().bottom_0().flex().items_center().px(px(14.));
    (if left { side.left_0() } else { side.right_0() }).child(arrow).into_any_element()
}

/// Opens another clip in the editor, staying full screen if it was.
pub fn switch_clip(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    let fullscreen = this.editor.as_ref().map(|e| e.fullscreen).unwrap_or(false);
    if let Some(mut old) = this.editor.take() {
        old.pause();
        if let Some(img) = old.image.take() {
            let _ = window.drop_image(img);
        }
    }
    this.open_editor(path, cx);
    if let Some(ed) = this.editor.as_mut() {
        ed.fullscreen = fullscreen;
    }
    cx.notify();
}

/// The video picture: click it to play or pause; the corner has the volume
/// and the full-screen button. `in_popout`: it's the Clips page's popout.
/// `in_feed`: the Medal feed's player: no full-screen button, and clicks are left
/// to the feed (it opens the popout) instead of playing and pausing.
/// `radius`: the corners of the card it sits in (top-left, top-right,
/// bottom-right, bottom-left). GPUI doesn't clip children to a rounded
/// parent, so the black box and the picture are rounded themselves.
fn video_surface(ed: &Editor, nav: &(Option<PathBuf>, Option<PathBuf>), in_popout: bool, in_feed: bool, radius: [f32; 4], cx: &mut Context<AppView>) -> gpui::Stateful<gpui::Div> {
    let fullscreen = ed.fullscreen;
    let (prev, next) = nav.clone();
    let video_box = ed.video_box.clone();
    // The whole picture, as big as fits and centred: black bars fill the rest.
    let picture = match (&ed.image, ed.video_box.get()) {
        (Some(i), Some(b)) => {
            let (fw, fh) = fit(i.size(0), b.size);
            let (x, y) = ((f32::from(b.size.width) - fw) / 2., (f32::from(b.size.height) - fh) / 2.);
            // The picture's corners are rounded only where it reaches the box's
            // corners (no black bars there).
            let r = |v: f32| px(if x < 1. && y < 1. { v } else { 0. });
            Some(
                img(i.clone())
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(fw))
                    .h(px(fh))
                    .rounded_tl(r(radius[0]))
                    .rounded_tr(r(radius[1]))
                    .rounded_br(r(radius[2]))
                    .rounded_bl(r(radius[3]))
                    .object_fit(ObjectFit::Fill)
                    .into_any_element(),
            )
        }
        // The box isn't measured yet: draw it next frame.
        (Some(_), None) => None,
        (None, _) if ed.hevc_missing => Some(hevc_missing_notice(ed, cx)),
        (None, _) => Some(muted("Loading…").into_any_element()),
    };
    div()
        .id("video")
        .relative()
        .rounded_tl(px(radius[0]))
        .rounded_tr(px(radius[1]))
        .rounded_br(px(radius[2]))
        .rounded_bl(px(radius[3]))
        .bg(rgb(0x000000))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .cursor_pointer()
        // Measure the box; when it changes size, draw again with the new size.
        .child(
            canvas(
                move |b, window, _| {
                    if video_box.get() != Some(b) {
                        video_box.set(Some(b));
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .children(picture)
        // A play sign while paused, so it's clear a click will start it.
        .when(!ed.playing && ed.image.is_some(), |d| {
            d.child(
                div().absolute().top_0().left_0().right_0().bottom_0().flex().items_center().justify_center().child(
                    div().size(px(64.)).rounded(px(99.)).bg(rgba(0xf4f1ecdd)).flex().items_center().justify_center().child(icon("play", 26., rgb(BG))),
                ),
            )
        })
        .when_some(prev, |d, p| d.child(nav_arrow("prev-clip", "chevron-left", p, true, cx)))
        .when_some(next, |d, p| d.child(nav_arrow("next-clip", "chevron-right", p, false, cx)))
        .when(!fullscreen, |d| {
            // Volume, then full screen, in the bottom-right corner.
            d.child(
                master_drag_handlers(
                    div()
                        .id("corner-controls")
                        .absolute()
                        .right(px(12.))
                        .bottom(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(6.))
                        .rounded(px(10.))
                        .bg(rgba(0x0a0a0bb0))
                        .occlude(),
                    cx,
                )
                .child(master_slider(ed, cx))
                .when(!in_feed, |d| d.child(
                    icon_button("maximize", "maximize", 36.).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        // From the popout, full screen happens on the Editor page.
                        if in_popout {
                            this.popout = None;
                            this.page = Page::Editor;
                        }
                        set_fullscreen(this, true, window);
                        cx.notify();
                    })),
                )),
            )
        })
        .when(!in_feed, |d| {
            d.on_click(cx.listener(|this, _, window, cx| {
                // Clicking the video also lets Space control playback.
                this.focus.focus(window);
                toggle_play(this);
                cx.notify();
            }))
        })
}

pub fn toggle_play(this: &mut AppView) {
    if let Some(ed) = this.editor.as_mut() {
        if ed.playing {
            ed.pause()
        } else {
            ed.play()
        }
    }
}

/// Fills the screen with the video (the window goes full screen too), or goes back.
pub fn set_fullscreen(this: &mut AppView, on: bool, window: &mut Window) {
    let Some(ed) = this.editor.as_mut() else { return };
    if ed.fullscreen != on {
        let _ = ed.cmd.send(Cmd::Width(if on { FULLSCREEN_WIDTH } else { PLAYER_WIDTH }));
    }
    ed.fullscreen = on;
    if window.is_fullscreen() != on {
        window.toggle_fullscreen();
    }
    // So Esc and Space reach the app.
    this.focus.focus(window);
}

/// The clip's name beside "← Clips": click it to rename the clip right there.
fn title_editor(ed: &Editor, cx: &mut Context<AppView>) -> AnyElement {
    if let Some(input) = ed.title_input.clone() {
        return div()
            .id("ed-title-edit")
            .w(px(420.))
            .child(field(input).border_color(rgb(ACCENT)))
            // Clicking anywhere else keeps the new name.
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                commit_title(this, window, cx);
            }))
            .into_any_element();
    }
    div()
        .id("ed-title")
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .py(px(2.))
        .ml(px(-4.))
        .rounded(px(8.))
        .cursor_text()
        .hover(|s| s.bg(rgb(PANEL_2)))
        .child(title(ed.clip.display_title()).max_w(px(560.)).truncate())
        .child(icon("pencil", 15., rgb(MUTED)))
        .on_click(cx.listener(|this, _, window, cx| begin_rename(this, window, cx)))
        .into_any_element()
}

fn begin_rename(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(ed) = this.editor.as_mut() else { return };
    let name = ed.clip.display_title().to_string();
    let input = cx.new(|cx| {
        let mut t = TextInput::new(cx, "Clip title", &name);
        t.select_everything(cx);
        t
    });
    input.read(cx).focus_handle(cx).focus(window);
    // Enter keeps it.
    cx.subscribe_in(&input, window, |this, _, _: &Submitted, window, cx| commit_title(this, window, cx)).detach();
    ed.title_input = Some(input);
    cx.notify();
}

/// Saves the typed name (empty = back to the automatic one) and leaves the box.
pub fn commit_title(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(ed) = this.editor.as_mut() else { return };
    let Some(input) = ed.title_input.take() else { return };
    let text = input.read(cx).text().trim().to_string();
    if text != ed.clip.display_title().to_string() {
        ed.clip.title = text.clone();
        ed.clip.title_from_medal = false;
        let path = ed.clip.path.clone();
        this.rename_clip(path, text, cx);
    }
    this.focus.focus(window);
    cx.notify();
}

/// Leaves the box without renaming.
pub fn cancel_rename(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    if let Some(ed) = this.editor.as_mut() {
        if ed.title_input.take().is_some() {
            this.focus.focus(window);
            cx.notify();
        }
    }
}

/// How a highlight looks: icon, short text on the marker, colour.
fn event_look(label: &str) -> (&'static str, Option<String>, u32) {
    let l = label.to_ascii_lowercase();
    let multi = |n: &str| ("crosshair", Some(n.to_string()), ACCENT);
    match l.as_str() {
        "ace" | "penta kill" | "5k" => multi("ACE"),
        "2k" | "double kill" => multi("2K"),
        "3k" | "triple kill" => multi("3K"),
        "4k" | "quadra kill" => multi("4K"),
        "death" | "eliminated" | "died" => ("skull", None, MUTED),
        "assist" => ("handshake", None, BLUE),
        "round win" | "victory" | "win" => ("trophy", None, GOLD),
        _ if l.contains("headshot") => ("crosshair", Some("HS".into()), GOLD),
        _ if l.contains("kill") || l.contains("elimination") || l.contains("knock") => ("crosshair", None, GOLD),
        _ => ("flag", None, BLUE),
    }
}

/// Which of several close highlights to show on a shared marker.
fn event_rank(label: &str) -> u32 {
    match label.to_ascii_lowercase().as_str() {
        "ace" | "penta kill" | "5k" => 9,
        "4k" | "quadra kill" => 8,
        "3k" | "triple kill" => 7,
        "2k" | "double kill" => 6,
        "death" | "eliminated" | "died" => 2,
        "assist" => 3,
        _ => 5,
    }
}

/// Markers above the timeline, like Medal's: one per highlight (close ones
/// share a marker showing the biggest). Click one to jump just before it.
fn events_lane(ed: &Editor, dur: f64, cx: &mut Context<AppView>) -> Option<gpui::Div> {
    if ed.clip.events.is_empty() {
        return None;
    }
    let mut events = ed.clip.events.clone();
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Group highlights closer than ~2% of the clip.
    let mut groups: Vec<Vec<(f64, String)>> = Vec::new();
    for e in events {
        match groups.last_mut() {
            Some(g) if e.0 - g[0].0 < dur * 0.02 => g.push(e),
            _ => groups.push(vec![e]),
        }
    }
    let mut lane = div().relative().w_full().h(px(26.));
    for (n, g) in groups.into_iter().enumerate() {
        let best = g.iter().max_by_key(|(_, l)| event_rank(l)).cloned().unwrap();
        let (icon_name, text, color) = event_look(&best.1);
        let at = g[0].0;
        let tip = g.iter().map(|(t, l)| format!("{l} at {}", duration(*t))).collect::<Vec<_>>().join(",  ");
        let pill = div()
            .id(SharedString::from(format!("ev-{n}")))
            .flex()
            .items_center()
            .gap(px(3.))
            .h(px(22.))
            .px(px(6.))
            .rounded(px(11.))
            .bg(rgb(color))
            .text_color(rgb(BG))
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::EXTRA_BOLD)
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .child(icon(icon_name, 13., rgb(BG)))
            .children(text)
            .when(g.len() > 1, |d| d.child(div().text_size(px(10.)).opacity(0.7).child(format!("+{}", g.len() - 1))))
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(ed) = this.editor.as_mut() {
                    // A moment before, to see it happen.
                    ed.seek((at - 1.5).max(0.0));
                }
                cx.notify();
            }));
        // Starts at the highlight's time (the marker's left edge sits just before it).
        lane = lane.child(div().absolute().top_0().left(gpui::relative((at / dur).clamp(0.0, 1.0) as f32)).ml(px(-11.)).child(pill));
    }
    Some(lane)
}

/// The size of a `frame`-sized picture shrunk or grown to fit `space`, keeping its shape.
fn fit(frame: gpui::Size<gpui::DevicePixels>, space: gpui::Size<Pixels>) -> (f32, f32) {
    let (iw, ih) = (i32::from(frame.width).max(1) as f32, i32::from(frame.height).max(1) as f32);
    let (sw, sh) = (f32::from(space.width), f32::from(space.height));
    let scale = (sw / iw).min(sh / ih);
    (iw * scale, ih * scale)
}

/// The clip playing in the Clips page's popout, if it's `path`.
fn popout_editor<'a>(this: &'a mut AppView, path: &std::path::Path) -> Option<&'a mut Editor> {
    this.editor.as_mut().filter(|e| e.clip.path == path)
}

/// Starts playing `path` in the popout. A clip already open in the editor
/// is kept as it is; another one is closed.
pub fn play_in_popout(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    if popout_editor(this, &path).is_none() {
        let Some(clip) = this.library.clips.iter().find(|c| c.path == path).cloned() else { return };
        if clip.screenshot {
            return;
        }
        if let Some(mut old) = this.editor.take() {
            old.pause();
            if let Some(img) = old.image.take() {
                let _ = window.drop_image(img);
            }
        }
        this.editor = Some(Editor::open_for_popout(clip, cx));
        // Opened just for the popout: closed again when the popout closes.
        this.popout_player = Some(path.clone());
    }
    if let Some(ed) = this.editor.as_mut() {
        ed.play();
    }
    cx.notify();
}

/// Pauses the clip in the popout (when it closes).
pub fn pause_popout(this: &mut AppView, path: &std::path::Path) {
    if let Some(ed) = popout_editor(this, path) {
        ed.pause();
    }
}

/// The popout's video, when `path` is the clip loaded in the player, with
/// the popout card's corners (`radius`, as for `video_surface`).
pub fn popout_video(this: &mut AppView, path: &std::path::Path, radius: [f32; 4], window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    take_new_frame(ed, window);
    let ed = this.editor.as_ref()?;
    Some(master_drag_handlers(video_surface(ed, &(None, None), true, false, radius, cx).size_full(), cx).into_any_element())
}

/// The Medal feed's player for `path` (a post playing by itself): the video
/// and its volume, no full-screen button. A click on it goes to `on_click`
/// (the feed opens the post's popout), not play/pause.
pub fn feed_video(
    this: &mut AppView,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<AppView>,
    on_click: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    take_new_frame(ed, window);
    let ed = this.editor.as_ref()?;
    Some(
        master_drag_handlers(video_surface(ed, &(None, None), true, true, [12.; 4], cx).size_full(), cx)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .into_any_element(),
    )
}

/// The popout's play button, time and seek bar, when `path` is loaded.
pub fn popout_controls(this: &mut AppView, path: &std::path::Path, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    let dur = ed.duration();
    let f = (ed.position / dur).clamp(0.0, 1.0) as f32;
    let playing = ed.playing;
    let tl_bounds = ed.timeline.clone();
    let seek_x = |this: &mut AppView, x: Pixels| -> Option<f64> {
        let ed = this.editor.as_mut()?;
        let b = ed.timeline.get()?;
        Some(((x - b.origin.x) / b.size.width).clamp(0.0, 1.0) as f64 * ed.duration())
    };
    let bar = div()
        .id("popout-seek")
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h(px(24.))
        .cursor_pointer()
        .child(canvas(move |b, _, _| tl_bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        .child(div().absolute().left_0().right_0().top(px(10.)).h(px(4.)).rounded(px(2.)).bg(rgb(BORDER_2)))
        .child(div().absolute().left_0().top(px(10.)).h(px(4.)).rounded(px(2.)).w(gpui::relative(f)).bg(rgb(ACCENT)))
        .child(div().absolute().left(gpui::relative(f)).top(px(5.)).ml(px(-7.)).size(px(14.)).rounded(px(99.)).bg(rgb(TEXT)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            if let Some(t) = seek_x(this, e.position.x) {
                if let Some(ed) = this.editor.as_mut() {
                    ed.begin_scrub(t);
                }
            }
            cx.notify();
        }))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            let scrubbing = this.editor.as_ref().map(|ed| ed.scrubbing).unwrap_or(false);
            if !scrubbing {
                return;
            }
            if e.pressed_button == Some(MouseButton::Left) {
                if let Some(t) = seek_x(this, e.position.x) {
                    if let Some(ed) = this.editor.as_mut() {
                        ed.scrub_to(t);
                    }
                }
            } else if let Some(ed) = this.editor.as_mut() {
                ed.end_scrub();
            }
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut().filter(|ed| ed.scrubbing) {
                ed.end_scrub();
                cx.notify();
            }
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut().filter(|ed| ed.scrubbing) {
                ed.end_scrub();
                cx.notify();
            }
        }));
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("popout-play")
                    .size(px(40.))
                    .flex_none()
                    .rounded(px(99.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(TEXT))
                    .cursor_pointer()
                    .child(icon(if playing { "pause" } else { "play" }, 18., rgb(BG)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        toggle_play(this);
                        cx.notify();
                    })),
            )
            .child(div().flex_none().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} / {}", clock(ed.position), clock(dur))))
            .child(bar)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_from_the_first_part_kept() {
        assert_eq!(loop_start(&[(0.0, 10.0)]), Some(0.0));
        assert_eq!(loop_start(&[(3.0, 5.0), (7.0, 9.0)]), Some(3.0));
        assert_eq!(loop_start(&[]), None, "everything is cut");
        assert_eq!(loop_start(&[(3.0, 3.05)]), None);
    }

    #[test]
    fn stretch_keeps_normal_speed_intact_and_moves_faster_at_2x() {
        let sound: Vec<[f32; 2]> = (0..48_000).map(|i| [(i as f32 * 0.01).sin(), (i as f32 * 0.02).cos()]).collect();
        let mut read = |i: usize| sound.get(i).copied().unwrap_or([0.0; 2]);
        // 1×: once the first slice has faded in, the output is the sound itself.
        let mut st = Stretch::new(1.0, 0.0);
        let out: Vec<[f32; 2]> = (0..10_000).map(|_| st.next(&mut read)).collect();
        for i in STRETCH_HOP..10_000 {
            assert!((out[i][0] - sound[i][0]).abs() < 1e-4 && (out[i][1] - sound[i][1]).abs() < 1e-4, "sample {i}");
        }
        // 2×: playing 9600 samples (0.2 s) uses 0.4 s of the sound.
        let mut st = Stretch::new(2.0, 0.0);
        for _ in 0..9_600 {
            st.next(&mut read);
        }
        assert!((st.pos - 19_200.0).abs() <= (2 * STRETCH_HOP) as f64, "pos {}", st.pos);
    }

    #[test]
    fn speed_labels() {
        assert_eq!(speed_label(1.0), "1×");
        assert_eq!(speed_label(0.25), "0.25×");
        assert_eq!(speed_label(1.5), "1.5×");
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;

    /// With a sound device that takes 3 s to open, a Play after Luma has
    /// started gets the speakers at once, and keeps them for the next Play.
    #[test]
    fn slow_device_opened_ahead() {
        std::env::set_var("LUMA_TEST_OUTPUT_DELAY_MS", "3000");
        warm_output();
        std::thread::sleep(Duration::from_millis(3800));
        unsafe {
            crate::capture::mf::init_thread();
            for _ in 0..3 {
                let t = Instant::now();
                let out = take_output().expect("speakers");
                let ms = t.elapsed().as_millis();
                assert!(ms < 500, "took {ms} ms");
                out.client.Start().unwrap();
                std::thread::sleep(Duration::from_millis(50));
                give_back(out);
            }
        }
    }
}
