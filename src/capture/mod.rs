//! Recording: screen capture, encoders, replay buffer, clip saving and
//! full-length recordings.

pub mod audio;
pub mod d3d;
pub mod heap;
pub mod inputs;
pub mod kbm;
pub mod mf;
pub mod mux;
pub mod ring;
pub mod session;
pub mod video;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::settings::{Audio, Recording};
use audio::{AudioConfig, AudioShared, AudioSource};
use d3d::Source;
use ring::{Ring, SEC};
use video::VideoShared;

/// Something the recorder wants the app to know.
#[derive(Clone, Debug)]
pub enum RecorderEvent {
    Started { encoder: String, size: (u32, u32) },
    Stopped,
    ClipSaved { path: PathBuf, request: ClipRequest },
    ScreenshotSaved(PathBuf),
    SessionStarted,
    Error(String),
}

/// Why and how a clip is saved.
#[derive(Clone, Debug, Default)]
pub struct ClipRequest {
    pub game: String,
    /// Seconds of buffer before the moment of the request.
    pub before: u32,
    /// Seconds to keep recording after it.
    pub after: u32,
    /// "hotkey", "bookmark", "kill", "ace", "session"...
    pub trigger: String,
    /// Events inside the clip (seconds from the clip start, label).
    pub events: Vec<(f64, String)>,
    /// File name pattern (Storage settings).
    pub name_pattern: String,
    /// Used for {event} in the name and as the clip's title.
    pub title: String,
}

/// Everything a recording start needs.
#[derive(Clone)]
pub struct StartConfig {
    pub rec: Recording,
    pub audio: Audio,
    pub source: Source,
    pub game: String,
    /// The game's process (for "game audio only").
    pub game_pid: Option<u32>,
    /// Seconds the replay buffer holds.
    pub keep_secs: u32,
}

/// Set by the audio and video threads when their clock jumped far ahead:
/// the PC slept without Windows saying so first (Modern Standby can do
/// that), so recording ran through the sleep. The app then restarts
/// recording, as after a sleep it was told about: once, after a long jump
/// like that, the encoder's memory grew to gigabytes and stayed there until
/// recording restarted.
pub static WOKE_UP: AtomicBool = AtomicBool::new(false);

pub struct Recorder {
    pub ring: Arc<Mutex<Ring>>,
    pub video: Arc<VideoShared>,
    pub system: Arc<AudioShared>,
    pub mic: Arc<AudioShared>,
    running: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    clock: Mutex<Instant>,
    events: async_channel::Sender<RecorderEvent>,
    state: Mutex<State>,
    /// When recording last failed; automatic restarts wait a bit after that.
    failed_at: Mutex<Option<Instant>>,
    /// The settings the running recording was started with.
    started_with: Mutex<Option<(Recording, Audio, Option<u32>)>>,
    /// A full-length recording in progress: when it started and its request.
    /// A full-length recording: when its file really started (None while it
    /// waits for the first picture with sound), and what it's for.
    session: Mutex<Option<(Option<Instant>, ClipRequest)>>,
    /// When recording stopped because the PC is going to sleep or shutting
    /// down: it doesn't start again until the PC wakes up (see `start`).
    power_paused: Mutex<Option<Instant>>,
    /// The level meters' own audio readers while nothing records: their run
    /// flag and the settings they were opened with.
    monitor: Mutex<Option<(Arc<AtomicBool>, String)>>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub recording: bool,
    pub source: Option<Source>,
    pub game: String,
    pub encoder: String,
    pub started_at: Option<Instant>,
}

impl Recorder {
    pub fn new(audio: &Audio) -> (Arc<Recorder>, async_channel::Receiver<RecorderEvent>) {
        let (tx, rx) = async_channel::unbounded();
        let r = Arc::new(Recorder {
            ring: Arc::new(Mutex::new(Ring::new(30, 0))),
            video: Arc::new(VideoShared::default()),
            system: Arc::new(AudioShared::new(audio.system_volume, 0)),
            mic: Arc::new(AudioShared::new(audio.mic_volume, if audio.push_to_talk { audio.push_to_talk_vk } else { 0 })),
            running: Arc::new(AtomicBool::new(false)),
            threads: Mutex::new(Vec::new()),
            clock: Mutex::new(Instant::now()),
            events: tx,
            state: Mutex::new(State::default()),
            failed_at: Mutex::new(None),
            started_with: Mutex::new(None),
            session: Mutex::new(None),
            power_paused: Mutex::new(None),
            monitor: Mutex::new(None),
        });
        (r, rx)
    }

    pub fn state(&self) -> State {
        self.state.lock().clone()
    }

    /// Keeps the level meters moving while the menu or Audio settings show them:
    /// `want` true opens light readers for the mic and game sound (unless the
    /// recording already measures them); false, or a recording starting, closes them.
    pub fn monitor_levels(&self, want: bool, audio: &Audio) {
        let want = want && !self.is_recording();
        let key = format!("{}|{}|{}|{}", audio.system_audio, audio.output_device, audio.microphone, audio.mic_device);
        let mut m = self.monitor.lock();
        if let Some((stop, k)) = m.as_ref() {
            if want && *k == key {
                return;
            }
            stop.store(false, Ordering::Relaxed);
        }
        *m = None;
        if !want {
            return;
        }
        let running = Arc::new(AtomicBool::new(true));
        let base = audio::AudioConfig { source: audio::AudioSource::System, device: String::new(), only_process: None, mono: false, noise_gate_db: None, noise_suppression: false, mix: None, mic_into_mix: false };
        let sources = [
            (audio.system_audio, audio::AudioConfig { device: audio.output_device.clone(), ..base.clone() }, self.system.clone()),
            (audio.microphone, audio::AudioConfig { source: audio::AudioSource::Mic, device: audio.mic_device.clone(), ..base }, self.mic.clone()),
        ];
        for (on, cfg, shared) in sources {
            if !on {
                continue;
            }
            let running = running.clone();
            std::thread::Builder::new()
                .name("luma-level-meter".into())
                .spawn(move || {
                    if let Err(e) = audio::monitor(cfg, shared, running) {
                        crate::paths::log(format!("level meter: {e:#}"));
                    }
                })
                .ok();
        }
        *m = Some((running, key));
    }

    pub fn is_recording(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Seconds of video currently in the buffer.
    pub fn buffered_secs(&self) -> f64 {
        let r = self.ring.lock();
        match (r.video.packets.front(), r.video.packets.back()) {
            (Some(a), Some(b)) => (b.time - a.time) as f64 / SEC as f64,
            _ => 0.0,
        }
    }

    /// Live settings that don't need a restart.
    pub fn apply_live(&self, audio: &Audio) {
        self.system.volume.store((audio.system_volume * 100.0) as u32, Ordering::Relaxed);
        self.mic.volume.store((audio.mic_volume * 100.0) as u32, Ordering::Relaxed);
        self.mic.ptt_vk.store(if audio.push_to_talk { audio.push_to_talk_vk } else { 0 }, Ordering::Relaxed);
    }

    /// Starts (or keeps) recording. Restarts if the source or any setting
    /// that needs a restart changed.
    pub fn start(self: &Arc<Self>, cfg: &StartConfig) {
        // Volumes and push-to-talk apply live; everything else needs a restart.
        let mut audio_key = cfg.audio.clone();
        audio_key.system_volume = 0.0;
        audio_key.mic_volume = 0.0;
        audio_key.push_to_talk = false;
        audio_key.push_to_talk_vk = 0;
        let wanted = (cfg.rec.clone(), audio_key, if cfg.audio.game_audio_only { cfg.game_pid } else { None });
        if self.is_recording() {
            let same_source = self.state().source == Some(cfg.source);
            let same_settings = self.started_with.lock().as_ref() == Some(&wanted);
            if same_source && same_settings {
                self.state.lock().game = cfg.game.clone();
                return;
            }
            self.stop();
        }
        if self.failed_at.lock().map(|t| t.elapsed() < Duration::from_secs(20)).unwrap_or(false) {
            return;
        }
        // Paused for sleep: wait for the wake-up. If that message never comes,
        // 30 s on the clock also ends the pause. The clock counts the sleep, so
        // that's right after waking, and a cancelled sleep doesn't stop
        // recording for good.
        if self.power_paused.lock().map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(false) {
            return;
        }
        *self.started_with.lock() = Some(wanted);
        {
            let mut ring = self.ring.lock();
            *ring = Ring::new(cfg.keep_secs.max(5), cfg.rec.bitrate_mbps.clamp(2, 150) * 1_000_000);
        }
        let clock = Instant::now();
        *self.clock.lock() = clock;
        self.running.store(true, Ordering::Relaxed);
        *self.state.lock() = State { recording: true, source: Some(cfg.source), game: cfg.game.clone(), encoder: String::new(), started_at: Some(clock) };
        self.apply_live(&cfg.audio);

        let mut threads = self.threads.lock();
        {
            let r = &cfg.rec;
            let vcfg = video::VideoConfig {
                source: cfg.source,
                height: r.height,
                fps: r.fps.clamp(15, 240),
                bitrate: r.bitrate_mbps.clamp(2, 150) * 1_000_000,
                cursor: r.record_cursor,
                codec: r.codec,
                gpu: r.gpu.clone(),
                vfr: r.vfr,
                aspect: r.aspect.clone(),
            };
            let (ring, shared, running, me) = (self.ring.clone(), self.video.clone(), self.running.clone(), self.clone());
            threads.push(
                std::thread::Builder::new()
                    .name("luma-video".into())
                    .spawn(move || {
                        let watcher = {
                            let shared = shared.clone();
                            let me = me.clone();
                            std::thread::spawn(move || {
                                // Report "started" once the first frames are encoded.
                                for _ in 0..200 {
                                    std::thread::sleep(Duration::from_millis(50));
                                    if shared.frames.load(Ordering::Relaxed) > 0 {
                                        let encoder = shared.encoder_name.lock().clone();
                                        me.state.lock().encoder = encoder.clone();
                                        let _ = me.events.try_send(RecorderEvent::Started { encoder, size: *shared.size.lock() });
                                        return;
                                    }
                                    if !me.running.load(Ordering::Relaxed) {
                                        return;
                                    }
                                }
                            })
                        };
                        if let Err(e) = video::run(vcfg, ring, shared, running.clone(), clock) {
                            crate::paths::log(format!("video stopped: {e:#}"));
                            if running.load(Ordering::Relaxed) {
                                *me.failed_at.lock() = Some(Instant::now());
                                let _ = me.events.try_send(RecorderEvent::Error(format!("Recording stopped: {e:#}")));
                                running.store(false, Ordering::Relaxed);
                                me.state.lock().recording = false;
                                let _ = me.events.try_send(RecorderEvent::Stopped);
                            }
                        }
                        let _ = watcher.join();
                    })
                    .expect("spawn video thread"),
            );
        }
        let a = &cfg.audio;
        // Single-track mode: the mic is mixed into the system track.
        let single = !a.separate_tracks && a.system_audio && a.microphone;
        let mix = single.then(|| Arc::new(Mutex::new(std::collections::VecDeque::new())));
        let configs = [
            (
                a.system_audio,
                AudioConfig {
                    source: AudioSource::System,
                    device: a.output_device.clone(),
                    only_process: if a.game_audio_only { cfg.game_pid } else { None },
                    mono: false,
                    noise_gate_db: None,
                    noise_suppression: false,
                    mix: mix.clone(),
                    mic_into_mix: false,
                },
                self.system.clone(),
            ),
            (
                a.microphone,
                AudioConfig {
                    source: AudioSource::Mic,
                    device: a.mic_device.clone(),
                    only_process: None,
                    mono: a.mono_mic,
                    noise_gate_db: a.noise_gate.then_some(a.noise_gate_db),
                    noise_suppression: a.noise_suppression,
                    mix: mix.clone(),
                    mic_into_mix: single,
                },
                self.mic.clone(),
            ),
        ];
        for (on, acfg, shared) in configs {
            if !on {
                continue;
            }
            let src = acfg.source;
            if let Err(e) = audio::available(src) {
                crate::paths::log(format!("no {src:?} audio device: {e:#}"));
                continue;
            }
            {
                // (In single-track mode the mic has no track of its own.)
                let mut r = self.ring.lock();
                match src {
                    AudioSource::System => r.expect_system = true,
                    AudioSource::Mic => r.expect_mic = !acfg.mic_into_mix,
                }
            }
            let (ring, running) = (self.ring.clone(), self.running.clone());
            threads.push(
                std::thread::Builder::new()
                    .name(format!("luma-audio-{src:?}"))
                    .spawn(move || {
                        if let Err(e) = audio::run(acfg, ring, shared, running, clock) {
                            crate::paths::log(format!("{src:?} audio stopped: {e:#}"));
                        }
                    })
                    .expect("spawn audio thread"),
            );
        }
    }

    pub fn stop(&self) {
        if !self.running.swap(false, Ordering::Relaxed) {
            return;
        }
        let threads: Vec<_> = self.threads.lock().drain(..).collect();
        for t in threads {
            let _ = t.join();
        }
        self.state.lock().recording = false;
        {
            let mut r = self.ring.lock();
            r.clear();
            // Ends a full-length recording too (its writer finishes the file).
            r.tap = None;
        }
        *self.started_with.lock() = None;
        let _ = self.events.try_send(RecorderEvent::Stopped);
    }

    /// The PC is going to sleep or shutting down: stops recording until it's
    /// awake again. A full-length recording ends and is saved; the replay
    /// buffer is emptied (what's in it would be hours old after the sleep).
    pub fn pause_for_power(&self) {
        *self.power_paused.lock() = Some(Instant::now());
        if self.is_recording() {
            crate::paths::log("the PC is going to sleep or shutting down: recording paused");
        }
        self.stop();
    }

    /// The PC woke up: recording may start again.
    pub fn resume_after_power(&self) {
        *self.power_paused.lock() = None;
    }

    /// Waits, up to `max`, for a full-length recording's file to be finished.
    pub fn wait_for_session(&self, max: Duration) {
        let t = Instant::now();
        while self.session.lock().is_some() && t.elapsed() < max {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The recorder's clock right now (100 ns since start).
    pub fn now(&self) -> i64 {
        self.clock.lock().elapsed().as_nanos() as i64 / 100
    }

    /// Saves a clip: `before` seconds before now plus `after` seconds after.
    pub fn save_clip(self: &Arc<Self>, dir: PathBuf, req: ClipRequest) {
        if !self.is_recording() {
            let _ = self.events.try_send(RecorderEvent::Error("Not recording right now".into()));
            return;
        }
        let me = self.clone();
        let at = self.now();
        std::thread::spawn(move || {
            if req.after > 0 {
                std::thread::sleep(Duration::from_secs(req.after as u64));
            }
            // Let the encoder flush the last frames.
            std::thread::sleep(Duration::from_millis(300));
            let from = at - req.before as i64 * SEC;
            let to = at + req.after as i64 * SEC;
            let clip = me.ring.lock().snapshot(from, to);
            let Some(clip) = clip else {
                let _ = me.events.try_send(RecorderEvent::Error("Nothing recorded yet".into()));
                return;
            };
            let game = if req.game.is_empty() { "Desktop".to_string() } else { req.game.clone() };
            let name = session::file_name(&req.name_pattern, &game, &req.title);
            let path = session::unique_path(&dir, &game, &name, "mp4");
            mf::init_thread();
            match mux::write_mp4(&path, &clip) {
                Ok(()) => {
                    let mut req = req;
                    req.events.retain(|(t, _)| *t >= 0.0);
                    let _ = me.events.try_send(RecorderEvent::ClipSaved { path, request: req });
                }
                Err(e) => {
                    crate::paths::log(format!("saving clip failed: {e:#}"));
                    let _ = me.events.try_send(RecorderEvent::Error(format!("Couldn't save the clip: {e:#}")));
                }
            }
        });
    }

    /// How long the full-length recording has run (zero while it's starting).
    /// None once it's stopped, even while its file is still being finished:
    /// after a sleep, that must not count as recording (and start the replay
    /// buffer again with no game open).
    pub fn session_running(&self) -> Option<Duration> {
        let receiving = self.ring.lock().tap.is_some();
        if !receiving {
            return None;
        }
        self.session.lock().as_ref().map(|(t, _)| t.map(|t| t.elapsed()).unwrap_or(Duration::ZERO))
    }

    /// A full-length recording was asked for but hasn't written its first
    /// picture yet (it waits for the sound devices to be capturing).
    pub fn session_starting(&self) -> bool {
        matches!(self.session.lock().as_ref(), Some((None, _)))
    }

    /// Starts a full-length recording, or stops the one running. Returns true if one started.
    pub fn toggle_session(self: &Arc<Self>, dir: PathBuf, req: ClipRequest) -> bool {
        if self.session.lock().is_some() {
            self.ring.lock().tap = None; // the writer sees the channel close and finishes
            return false;
        }
        if !self.is_recording() {
            let _ = self.events.try_send(RecorderEvent::Error("Not recording right now".into()));
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.ring.lock().tap = Some(tx);
        *self.session.lock() = Some((None, req.clone()));
        let me = self.clone();
        let game = if req.game.is_empty() { "Desktop".to_string() } else { req.game.clone() };
        let name = session::file_name(&req.name_pattern, &game, "Recording");
        let path = session::unique_path(&dir, &game, &name, "mp4");
        let ring = self.ring.clone();
        std::thread::spawn(move || {
            // Announced (start sound, notice, timer) when the file really starts.
            let started = {
                let me = me.clone();
                move || {
                    if let Some(s) = me.session.lock().as_mut() {
                        s.0 = Some(Instant::now());
                    }
                    let _ = me.events.try_send(RecorderEvent::SessionStarted);
                }
            };
            let r = session::write(path, ring, rx, started);
            let req = me.session.lock().take().map(|(_, r)| r).unwrap_or_default();
            match r {
                Ok((path, _)) => {
                    let _ = me.events.try_send(RecorderEvent::ClipSaved { path, request: ClipRequest { trigger: "session".into(), ..req } });
                }
                // Stopped before it really started: nothing to save, nothing to say.
                Err(e) if e.to_string() == session::CANCELLED => {}
                Err(e) => {
                    crate::paths::log(format!("full recording failed: {e:#}"));
                    let _ = me.events.try_send(RecorderEvent::Error(format!("Full recording failed: {e:#}")));
                }
            }
        });
        true
    }

    /// Saves a PNG of the next frame.
    pub fn screenshot(self: &Arc<Self>, dir: PathBuf, game: String, pattern: String) {
        if !self.is_recording() {
            let _ = self.events.try_send(RecorderEvent::Error("Not recording right now".into()));
            return;
        }
        let me = self.clone();
        self.video.want_screenshot.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(20));
                if let Some((w, h, mut bgra)) = me.video.screenshot.lock().take() {
                    for px in bgra.chunks_exact_mut(4) {
                        px.swap(0, 2);
                        px[3] = 255;
                    }
                    let game = if game.is_empty() { "Desktop".to_string() } else { game };
                    let name = session::file_name(&pattern, &game, "Screenshot");
                    let path = session::unique_path(&dir, &game, &name, "png");
                    let _ = std::fs::create_dir_all(path.parent().unwrap());
                    match image::save_buffer(&path, &bgra, w, h, image::ColorType::Rgba8) {
                        Ok(()) => {
                            let _ = me.events.try_send(RecorderEvent::ScreenshotSaved(path));
                        }
                        Err(e) => {
                            let _ = me.events.try_send(RecorderEvent::Error(format!("Screenshot failed: {e}")));
                        }
                    }
                    return;
                }
            }
        });
    }
}

/// "2026-11-26 22-10-05" in local time.
pub fn timestamp() -> String {
    let t = local_time();
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.0, t.1, t.2, t.3, t.4, t.5)
}

pub fn local_time() -> (u16, u16, u16, u16, u16, u16) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond)
}
