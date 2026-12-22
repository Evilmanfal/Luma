//! Playing a clip: the thread that decodes its pictures, the sound (from
//! the whole clip in memory, or a feed read as it plays), and the speakers.

use super::*;

pub(super) fn decoder(path: PathBuf, rx: mpsc::Receiver<Cmd>, latest: Arc<Mutex<Option<Frame>>>, seq: Arc<AtomicU64>, stop: Arc<AtomicBool>, wake: async_channel::Sender<()>, fps: f64) {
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
        let _ = wake.try_send(());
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
    pub(super) client: windows::Win32::Media::Audio::IAudioClient,
    pub(super) render: windows::Win32::Media::Audio::IAudioRenderClient,
    pub(super) size: u32,
    /// Which device (the default one when it was opened).
    pub(super) device: String,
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
pub(super) unsafe fn take_output() -> anyhow::Result<Output> {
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
pub(super) unsafe fn give_back(out: Output) {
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
    pub(super) next: Instant,
}

impl DeviceWatch {
    pub(super) unsafe fn new() -> Self {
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
pub(super) fn play_audio(audio: Arc<Mutex<Option<Arc<Vec<Vec<[i16; 2]>>>>>>, vol: Arc<Mutex<Vec<f32>>>, from: f64, started: Instant, speed: f64, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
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
        if let Err(e) = out.client.Start() {
            give_back(out);
            return Err(e.into());
        }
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
            let free = out.size.saturating_sub(pad);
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
pub(super) fn audio_feed(path: PathBuf, rx: mpsc::Receiver<FeedCmd>, track: Arc<Mutex<Vec<usize>>>, stop: Arc<AtomicBool>) {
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

pub(super) fn play_audio_stream(feed: mpsc::Sender<FeedCmd>, track: Arc<Mutex<Vec<usize>>>, vol: Arc<Mutex<Vec<f32>>>, from: f64, started: Instant, speed: f64, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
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
        if let Err(e) = out.client.Start() {
            give_back(out);
            return Err(e.into());
        }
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
            let free = out.size.saturating_sub(pad);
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
pub(super) const STRETCH_HOP: usize = 960;

/// Plays sound faster or slower without changing its pitch (no chipmunk
/// voices at 2×): overlapping 40 ms slices are played 20 ms apart but taken
/// `speed` × 20 ms apart from the sound, and blended with a smooth window.
pub(super) struct Stretch {
    pub(super) speed: f64,
    /// Where the next slice starts in the sound (in samples).
    pub(super) pos: f64,
    /// Blended slices waiting to be played.
    acc: Vec<[f32; 2]>,
    pub(super) ready: std::collections::VecDeque<[f32; 2]>,
}

impl Stretch {
    pub(super) fn new(speed: f64, pos: f64) -> Self {
        Stretch { speed, pos, acc: vec![[0.0; 2]; STRETCH_GRAIN], ready: Default::default() }
    }

    /// Adds the next slice; `read(i)` gives the sound's sample `i`.
    pub(super) fn step(&mut self, read: &mut dyn FnMut(usize) -> [f32; 2]) {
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
    pub(super) fn next(&mut self, read: &mut dyn FnMut(usize) -> [f32; 2]) -> [f32; 2] {
        if self.ready.is_empty() {
            self.step(read);
        }
        self.ready.pop_front().unwrap_or([0.0; 2])
    }
}
