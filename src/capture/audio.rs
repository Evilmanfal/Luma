//! Audio threads: system sound (WASAPI loopback of the default output) and
//! the microphone, each resampled to 48 kHz stereo, encoded to AAC and put
//! in the replay buffer as its own track (Medal-style separate tracks), after
//! one with both mixed: most players only play a file's first track.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

use super::mf;
use super::ring::{Packet, Ring, StreamFormat, SEC};

pub const RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
/// The longest gap filled with silence (48 kHz frames): 10 s. Loopback sends
/// nothing while nothing plays, so short gaps are normal. A longer one means
/// the PC slept or the thread stalled, and the track skips ahead instead.
const MAX_SILENCE_FILL: i64 = 10 * RATE as i64;
const AAC_BYTES_PER_SEC: u32 = 24_000; // 192 kbit/s

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSource {
    System,
    Mic,
}

/// Live levels and volume for the UI / settings.
pub struct AudioShared {
    /// Peak level 0..=1000 of the last ~100 ms.
    pub level: AtomicU32,
    /// Volume × 100.
    pub volume: AtomicU32,
    /// Push-to-talk key (0 = always on).
    pub ptt_vk: AtomicU32,
    /// The device is open and being recorded.
    pub here: AtomicBool,
    /// The loudest it was (millionths) since someone looked, as it came from
    /// the device: before the volume, push-to-talk and noise settings.
    pub raw_peak: AtomicU32,
    pub device_name: Mutex<String>,
}

impl AudioShared {
    pub fn new(volume: f32, ptt_vk: u32) -> Self {
        AudioShared {
            level: AtomicU32::new(0),
            volume: AtomicU32::new((volume * 100.0) as u32),
            ptt_vk: AtomicU32::new(ptt_vk),
            here: AtomicBool::new(false),
            raw_peak: AtomicU32::new(0),
            device_name: Mutex::new(String::new()),
        }
    }
}

/// The device's sample format, reduced to what we convert from.
struct Format {
    rate: u32,
    channels: u16,
    float: bool,
    bits: u16,
}

unsafe fn read_format(p: *const WAVEFORMATEX) -> Format {
    let f = &*p;
    let tag = f.wFormatTag as u32;
    let mut float = tag == WAVE_FORMAT_IEEE_FLOAT;
    if tag == WAVE_FORMAT_EXTENSIBLE {
        let ext = &*(p as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        float = sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    }
    Format { rate: f.nSamplesPerSec, channels: f.nChannels, float, bits: f.wBitsPerSample }
}

impl Format {
    /// Sample `idx` of a buffer in this format, as -1..1. Unknown formats read as silence.
    #[inline]
    unsafe fn sample(&self, data: *const u8, idx: usize) -> f32 {
        match (self.float, self.bits) {
            (true, 32) => *(data as *const f32).add(idx),
            (_, 16) => *(data as *const i16).add(idx) as f32 / 32768.0,
            (false, 32) => *(data as *const i32).add(idx) as f32 / 2147483648.0,
            (_, 24) => {
                let p = data.add(idx * 3);
                let v = ((*p as i32) << 8 | (*p.add(1) as i32) << 16 | (*p.add(2) as i32) << 24) >> 8;
                v as f32 / 8388608.0
            }
            _ => 0.0,
        }
    }
}

/// Linear resampler to 48 kHz stereo f32.
struct Resampler {
    ratio: f64,
    pos: f64,
    last: [f32; 2],
    started: bool,
}

impl Resampler {
    fn new(from: u32) -> Self {
        Resampler { ratio: from as f64 / RATE as f64, pos: 0.0, last: [0.0; 2], started: false }
    }

    fn process(&mut self, input: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        if (self.ratio - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        if input.is_empty() {
            return;
        }
        if !self.started {
            // Nothing came before the first block: start from its first sample.
            self.started = true;
            self.last = input[0];
        }
        // Sequence C: C[0] = last sample of the previous block, C[k + 1] = input[k].
        let n = input.len() as f64;
        let at = |j: usize| if j == 0 { self.last } else { input[j - 1] };
        while self.pos < n {
            let j = self.pos.floor() as usize;
            let f = (self.pos - j as f64) as f32;
            let (a, b) = (at(j), at(j + 1));
            out.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
            self.pos += self.ratio;
        }
        self.pos -= n;
        if let Some(l) = input.last() {
            self.last = *l;
        }
    }
}

struct Aac {
    mft: IMFTransform,
    out_size: u32,
    user_data: Vec<u8>,
}

impl Aac {
    fn new() -> Result<Aac> {
        let (mft, _) = mf::find_mft(MFT_CATEGORY_AUDIO_ENCODER, (MFMediaType_Audio, MFAudioFormat_PCM), (MFMediaType_Audio, MFAudioFormat_AAC), false, "")?;
        unsafe {
            let inp = mf::media_type()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            inp.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            inp.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            inp.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            inp.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CHANNELS * 2)?;
            inp.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * CHANNELS * 2)?;
            let out = mf::media_type()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SEC)?;
            out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            // The encoder wants the output type first; some versions the other way round.
            if mft.SetOutputType(0, &out, 0).is_ok() {
                mft.SetInputType(0, &inp, 0)?;
            } else {
                mft.SetInputType(0, &inp, 0)?;
                mft.SetOutputType(0, &out, 0)?;
            }
            let cur = mft.GetOutputCurrentType(0)?;
            let user_data = mf::blob(&cur.cast()?, &MF_MT_USER_DATA).unwrap_or_default();
            let info = mft.GetOutputStreamInfo(0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Aac { mft, out_size: info.cbSize.max(8192), user_data })
        }
    }

    fn format(&self) -> StreamFormat {
        StreamFormat::Aac { rate: RATE, channels: CHANNELS, bitrate: AAC_BYTES_PER_SEC * 8, user_data: self.user_data.clone() }
    }

    fn encode(&mut self, pcm: &[i16], time: i64, out: &mut Vec<Packet>) -> Result<()> {
        let bytes = unsafe { std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 2) };
        let dur = (pcm.len() as i64 / CHANNELS as i64) * SEC / RATE as i64;
        let sample = mf::sample_from_bytes(bytes, time, dur)?;
        unsafe { self.mft.ProcessInput(0, &sample, 0)? };
        loop {
            let s = mf::empty_sample(self.out_size)?;
            let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(s)),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0;
            let r = unsafe { self.mft.ProcessOutput(0, &mut buf, &mut status) };
            let [mut b] = buf;
            let s = unsafe { std::mem::ManuallyDrop::take(&mut b.pSample) };
            unsafe { std::mem::ManuallyDrop::drop(&mut b.pEvents) };
            match r {
                Ok(()) => {
                    let s = s.unwrap();
                    let data = mf::sample_data(&s)?;
                    if data.is_empty() {
                        continue;
                    }
                    let (t, d) = unsafe { (s.GetSampleTime().unwrap_or(time), s.GetSampleDuration().unwrap_or(1024 * SEC / RATE as i64)) };
                    out.push(Packet { data, time: t, dur: d, key: true });
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
    }
}

fn device_name(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = dev.OpenPropertyStore(windows::Win32::System::Com::STGM_READ) else { return String::new() };
        let key = windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
        match store.GetValue(&key) {
            Ok(v) => v.to_string(),
            Err(_) => String::new(),
        }
    }
}

/// Active devices for a source: (id, name). The first entry is Windows' default.
pub fn devices(source: AudioSource) -> Vec<(String, String)> {
    mf::init_thread();
    let mut out = Vec::new();
    unsafe {
        let Ok(enumr) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
        let flow = if source == AudioSource::System { eRender } else { eCapture };
        let Ok(list) = enumr.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return out };
        let n = list.GetCount().unwrap_or(0);
        for i in 0..n {
            if let Ok(d) = list.Item(i) {
                let id = d.GetId().ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                });
                if let Some(id) = id {
                    out.push((id, device_name(&d)));
                }
            }
        }
    }
    out
}

/// How one audio thread runs.
#[derive(Clone)]
pub struct AudioConfig {
    pub source: AudioSource,
    /// Device id ("" = Windows default).
    pub device: String,
    /// System sound only: record just this process (and its children).
    pub only_process: Option<u32>,
    pub mono: bool,
    pub noise_gate_db: Option<f32>,
    pub noise_suppression: bool,
    /// The mic hands its sound to the system thread through this, which
    /// encodes the two mixed.
    pub mix: Option<Arc<Mutex<MicSound>>>,
    /// The mix is the only track: game and mic don't get their own.
    pub single: bool,
    /// System sound: a voice chat playing on another output, to add in.
    pub chat: Option<Arc<Chat>>,
}

/// The mic's sound waiting to be mixed in, placed on the recording's clock
/// (48 kHz frames), so it lands where it was said however late either
/// device started.
#[derive(Default)]
pub struct MicSound {
    start: i64,
    sound: std::collections::VecDeque<[f32; 2]>,
}

impl MicSound {
    /// The most kept waiting: 2 s.
    const MOST: usize = 2 * RATE as usize;

    /// Adds sound that begins at frame `at`.
    fn add(&mut self, at: i64, sound: &[[f32; 2]]) {
        let gap = at - (self.start + self.sound.len() as i64);
        if self.sound.is_empty() || gap < 0 || gap > Self::MOST as i64 {
            self.sound.clear();
            self.start = at;
        } else {
            self.sound.extend(std::iter::repeat_n([0.0; 2], gap as usize));
        }
        self.sound.extend(sound);
        let over = self.sound.len().saturating_sub(Self::MOST);
        self.sound.drain(..over);
        self.start += over as i64;
    }

    /// Mixes it into `out`, which begins at frame `at`, and drops what's older.
    fn mix_into(&mut self, at: i64, out: &mut [[f32; 2]]) {
        let old = (at - self.start).clamp(0, self.sound.len() as i64);
        self.sound.drain(..old as usize);
        self.start += old;
        let from = (self.start - at).clamp(0, out.len() as i64) as usize;
        for (s, v) in out[from..].iter_mut().zip(self.sound.iter()) {
            s[0] += v[0];
            s[1] += v[1];
        }
    }
}

/// How far the mixed track runs behind (48 kHz frames), so the mic's sound is
/// there by then: its thread is never more than 50 ms or so behind.
const MIX_BEHIND: usize = RATE as usize / 10;
/// A device whose clock runs fast gets this far ahead (300 ms) at most.
const MOST_AHEAD: i64 = RATE as i64 * 3 / 10;

/// One track being encoded: its sound on the way to whole 10 ms pieces.
struct Output {
    aac: Aac,
    /// Where it goes in the replay buffer (see `Ring::add`).
    kind: u8,
    pending: Vec<i16>,
    packets: Vec<Packet>,
    /// The time of `pending`'s first frame (48 kHz frames on the clock).
    at: i64,
    failed: bool,
}

impl Output {
    fn new(kind: u8, at: i64, ring: &Mutex<Ring>) -> Result<Output> {
        let aac = Aac::new()?;
        ring.lock().set_audio_format(kind, aac.format());
        Ok(Output { aac, kind, pending: Vec::new(), packets: Vec::new(), at, failed: false })
    }

    fn push(&mut self, sound: &[[f32; 2]]) {
        for s in sound {
            self.pending.push((s[0].clamp(-1.0, 1.0) * 32767.0) as i16);
            self.pending.push((s[1].clamp(-1.0, 1.0) * 32767.0) as i16);
        }
    }

    fn encode(&mut self, ring: &Mutex<Ring>) {
        const CHUNK: usize = (RATE / 100 * CHANNELS) as usize; // 10 ms
        self.packets.clear();
        let mut used = 0;
        while self.pending.len() - used >= CHUNK {
            let time = self.at * SEC / RATE as i64;
            if let Err(e) = self.aac.encode(&self.pending[used..used + CHUNK], time, &mut self.packets) {
                // That bit is lost; a new encoder carries on with the rest.
                if !std::mem::replace(&mut self.failed, true) {
                    crate::paths::log(format!("the sound encoder failed ({e:#}): starting another"));
                }
                if let Ok(aac) = Aac::new() {
                    self.aac = aac;
                }
            }
            used += CHUNK;
            self.at += (CHUNK / CHANNELS as usize) as i64;
        }
        self.pending.drain(..used);
        if !self.packets.is_empty() {
            let mut r = ring.lock();
            for p in self.packets.drain(..) {
                r.add(self.kind, p);
            }
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Ok(s) = self.aac.mft.cast::<IMFShutdown>() {
            let _ = unsafe { s.Shutdown() };
        }
    }
}

/// Voice chats recorded from another output too, by their exe.
const CHAT_APPS: &[&str] = &[
    "discord.exe", "discordptb.exe", "discordcanary.exe", "discorddevelopment.exe", "vesktop.exe", "equibop.exe", "legcord.exe", "armcord.exe",
    "ts3client_win64.exe", "ts3client_win32.exe", "teamspeak.exe", "mumble.exe",
];

/// A voice chat's sound on its way into the system track.
#[derive(Default)]
pub struct Chat {
    sound: Mutex<std::collections::VecDeque<[f32; 2]>>,
    /// The recorded output turned out to have it already (a mixer app plays
    /// every output on it): adding it would double the voices.
    doubled: AtomicBool,
}

/// Notices when the sound being added is already in what's recorded: the same
/// wave, always as long before or after, in several loud moments in a row.
#[derive(Default)]
struct DoubleCheck {
    main: Vec<f32>,
    chat: Vec<f32>,
    /// Samples so far of the next kept one (48 kHz down to 4).
    sum: ([f32; 2], u32),
    lag: usize,
    hits: u32,
    misses: u32,
}

impl DoubleCheck {
    const EVERY: u32 = 12;
    /// How far apart the two can be: 250 ms either way.
    const REACH: usize = 1000;
    const WINDOW: usize = 2400;

    fn add(&mut self, main: [f32; 2], chat: [f32; 2]) -> bool {
        // Often enough not: that's settled.
        if self.misses >= 20 {
            return false;
        }
        self.sum.0[0] += main[0] + main[1];
        self.sum.0[1] += chat[0] + chat[1];
        self.sum.1 += 1;
        if self.sum.1 < Self::EVERY {
            return false;
        }
        self.main.push(self.sum.0[0]);
        self.chat.push(self.sum.0[1]);
        self.sum = Default::default();
        if self.main.len() < Self::WINDOW + 2 * Self::REACH {
            return false;
        }
        let chat = &self.chat[Self::REACH..Self::REACH + Self::WINDOW];
        let power = |s: &[f32]| s.iter().map(|v| (v * v) as f64).sum::<f64>();
        let loud = power(chat);
        // (Quiet: says nothing either way.)
        if loud / Self::WINDOW as f64 > 0.01 * 0.01 {
            // Two-stage coarse-to-fine lag search (~4x fewer MACs than scanning all 2001 lags at full rate).
            let main2: Vec<f32> = self.main.chunks_exact(2).map(|p| 0.5 * (p[0] + p[1])).collect();
            let chat2: Vec<f32> = chat.chunks_exact(2).map(|p| 0.5 * (p[0] + p[1])).collect();
            let win2 = chat2.len();
            let loud2 = power(&chat2);
            let mut around2 = power(&main2[..win2]);
            let (mut coarse_best, mut coarse_at) = (0f64, 0usize);
            for lag2 in 0..=Self::REACH {
                let m = &main2[lag2..lag2 + win2];
                let both = m.iter().zip(&chat2).map(|(a, b)| a * b).sum::<f32>() as f64;
                let alike = both / (around2 * loud2).sqrt().max(1e-9);
                if alike > coarse_best {
                    (coarse_best, coarse_at) = (alike, lag2);
                }
                if lag2 < Self::REACH {
                    let (out, into) = (main2[lag2] as f64, main2[lag2 + win2] as f64);
                    around2 = (around2 + into * into - out * out).max(0.0);
                }
            }
            let lo = (coarse_at * 2).saturating_sub(4);
            let hi = (coarse_at * 2 + 4).min(2 * Self::REACH);
            let (mut best, mut at) = (0f64, 0usize);
            for lag in lo..=hi {
                let main = &self.main[lag..lag + Self::WINDOW];
                let around = power(main);
                let both = main.iter().zip(chat).map(|(a, b)| a * b).sum::<f32>() as f64;
                let alike = both / (around * loud).sqrt().max(1e-9);
                if alike > best {
                    (best, at) = (alike, lag);
                }
            }
            if best > 0.35 && (self.hits == 0 || at.abs_diff(self.lag) <= 2) {
                self.hits += 1;
            } else {
                self.hits = (best > 0.35) as u32;
                self.misses += 1;
            }
            self.lag = at;
        }
        self.main.clear();
        self.chat.clear();
        self.hits >= 3
    }
}

fn id_of(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let p = dev.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The device to record: the chosen one while it's there, else Windows' default.
unsafe fn wanted_device(cfg: &AudioConfig) -> Result<IMMDevice> {
    let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let there = |id: &str| enumr.GetDevice(&windows::core::HSTRING::from(id)).ok().filter(|d| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE));
    // Testing: the default output, as if changed in Windows (its id, in a file).
    if cfg.source == AudioSource::System {
        if let Some(d) = std::env::var("LUMA_TEST_OUTPUT").ok().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|id| there(id.trim())) {
            return Ok(d);
        }
    }
    if let Some(d) = Some(&cfg.device).filter(|d| !d.is_empty()).and_then(|d| there(d)) {
        return Ok(d);
    }
    Ok(match cfg.source {
        AudioSource::System => enumr.GetDefaultAudioEndpoint(eRender, eConsole)?,
        AudioSource::Mic => enumr.GetDefaultAudioEndpoint(eCapture, eCommunications).or_else(|_| enumr.GetDefaultAudioEndpoint(eCapture, eConsole))?,
    })
}

/// A voice chat playing on another output than `main`: its process, and that
/// output's name. None if it plays on `main` (it's recorded there already).
unsafe fn chat_elsewhere(main: &str) -> Result<Option<(u32, String)>> {
    let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let list = enumr.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    // (Playing, process, device) of each chat on another output.
    let mut found: Vec<(bool, u32, IMMDevice)> = Vec::new();
    let (mut on_main, mut playing_on_main) = (false, false);
    for i in 0..list.GetCount()? {
        let dev = list.Item(i)?;
        let here = id_of(&dev).as_deref() == Some(main);
        let Ok(m) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
        let Ok(sessions) = m.GetSessionEnumerator() else { continue };
        for k in 0..sessions.GetCount().unwrap_or(0) {
            let Ok(s) = sessions.GetSession(k) else { continue };
            let state = s.GetState().unwrap_or(AudioSessionStateExpired);
            let Some(pid) = s.cast::<IAudioSessionControl2>().ok().and_then(|s| s.GetProcessId().ok()) else { continue };
            if pid == 0 || state == AudioSessionStateExpired {
                continue;
            }
            let exe = crate::launchers::process_path(pid).and_then(|p| p.rsplit('\\').next().map(|n| n.to_ascii_lowercase())).unwrap_or_default();
            if !CHAT_APPS.contains(&exe.as_str()) {
                continue;
            }
            let playing = state == AudioSessionStateActive;
            if here {
                on_main = true;
                playing_on_main |= playing;
            } else {
                found.push((playing, pid, dev.clone()));
            }
        }
    }
    found.sort_by_key(|f| !f.0);
    Ok(found.into_iter().next().filter(|f| !playing_on_main && (f.0 || !on_main)).map(|(_, pid, dev)| (pid, device_name(&dev))))
}

/// Records a voice chat that plays on another output than the one recorded
/// (`system`), for as long as it does, into `chat`.
pub fn run_chat(system: AudioConfig, chat: Arc<Chat>, running: Arc<AtomicBool>, video: Arc<super::video::VideoShared>) {
    mf::init_thread();
    let mut open: Option<(u32, IAudioClient, IAudioCaptureClient)> = None;
    let mut main = String::new();
    let mut looked: Option<Instant> = None;
    while running.load(Ordering::Relaxed) {
        if video.held.load(Ordering::Relaxed) {
            if let Some((_, client, _)) = open.take() {
                let _ = unsafe { client.Stop() };
            }
            chat.sound.lock().clear();
            looked = None;
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        if looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            looked = Some(Instant::now());
            let now = unsafe { wanted_device(&system) }.ok().and_then(|d| id_of(&d)).unwrap_or_default();
            if now != main {
                main = now;
                chat.doubled.store(false, Ordering::Relaxed);
            }
            let found = if chat.doubled.load(Ordering::Relaxed) { None } else { unsafe { chat_elsewhere(&main) }.ok().flatten() };
            if found.as_ref().map(|f| f.0) != open.as_ref().map(|o| o.0) {
                if let Some((_, client, _)) = open.take() {
                    let _ = unsafe { client.Stop() };
                }
                if let Some((pid, on)) = found {
                    match unsafe { process_client(pid) } {
                        Ok((client, cap)) => {
                            crate::paths::log(format!("voice chat plays on {on}: recording it from there too"));
                            open = Some((pid, client, cap));
                        }
                        Err(e) => crate::paths::log(format!("voice chat plays on {on}, but it can't be recorded: {e:#}")),
                    }
                }
            }
        }
        let Some((_, _, cap)) = &open else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        std::thread::sleep(Duration::from_millis(10));
        let mut block: Vec<[f32; 2]> = Vec::new();
        let ok = (|| -> Result<()> {
            unsafe {
                while cap.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                    cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        block.resize(block.len() + frames as usize, [0.0; 2]);
                    } else if frames > 0 && !data.is_null() {
                        block.extend_from_slice(std::slice::from_raw_parts(data as *const [f32; 2], frames as usize));
                    }
                    cap.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        })();
        if ok.is_err() {
            open = None;
        }
        let mut q = chat.sound.lock();
        q.extend(block);
        // The two clocks drift apart over hours: never let it run late.
        if q.len() > RATE as usize / 5 {
            let late = q.len() - RATE as usize * 2 / 25;
            q.drain(..late);
        }
    }
    if let Some((_, client, _)) = open {
        let _ = unsafe { client.Stop() };
    }
}

/// Just one process' sound: 48 kHz stereo, started.
unsafe fn process_client(pid: u32) -> Result<(IAudioClient, IAudioCaptureClient)> {
    let client = process_loopback_client(pid)?;
    let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 2_000_000, 0, &fmt, None)?;
    let cap = client.GetService()?;
    client.Start()?;
    Ok((client, cap))
}

#[windows::core::implement(IActivateAudioInterfaceCompletionHandler, windows::Win32::System::Com::IAgileObject)]
struct ActivateDone(std::sync::mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivateDone_Impl {
    fn ActivateCompleted(&self, _op: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

impl windows::Win32::System::Com::IAgileObject_Impl for ActivateDone_Impl {}

/// PROPVARIANT holding a BLOB (same memory layout as the Windows struct).
#[repr(C)]
struct BlobVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    size: u32,
    _pad: u32,
    data: *const u8,
}

/// An IAudioClient that hears only `pid` (and its child processes). Windows 10 2004+.
unsafe fn process_loopback_client(pid: u32) -> Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE },
        },
    };
    let blob = BlobVariant {
        vt: 65, // VT_BLOB
        r1: 0,
        r2: 0,
        r3: 0,
        size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        _pad: 0,
        data: &params as *const _ as *const u8,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = ActivateDone(tx).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&blob as *const BlobVariant as *const _),
        &handler,
    )?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow!("Windows didn't answer the game-audio request"))?;
    let mut hr = windows::core::HRESULT(0);
    let mut iface = None;
    op.GetActivateResult(&mut hr, &mut iface)?;
    hr.ok()?;
    Ok(iface.ok_or_else(|| anyhow!("no audio client"))?.cast()?)
}

/// Opens the right capture client for a config. Returns the client, its
/// format and its device's id (None for one process' sound).
unsafe fn open_client(cfg: &AudioConfig, shared: &AudioShared) -> Result<(IAudioClient, Format, Option<String>)> {
    // Game audio only: process loopback in a fixed format.
    if let (AudioSource::System, Some(pid)) = (cfg.source, cfg.only_process) {
        match process_loopback_client(pid) {
            Ok(client) => {
                let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 2_000_000, 0, &fmt, None)?;
                *shared.device_name.lock() = "Game audio only".into();
                return Ok((client, Format { rate: RATE, channels: 2, float: true, bits: 32 }, None));
            }
            Err(e) => crate::paths::log(format!("game-only audio unavailable, recording all system sound: {e:#}")),
        }
    }
    let dev = wanted_device(cfg)?;
    *shared.device_name.lock() = device_name(&dev);
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let mix = client.GetMixFormat()?;
    let fmt = read_format(mix);
    let flags = if cfg.source == AudioSource::System { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, mix, None)?;
    CoTaskMemFree(Some(mix as *const _));
    Ok((client, fmt, id_of(&dev)))
}

/// Opens/closes the mic with a short hold so words aren't clipped.
struct Gate {
    threshold: f32,
    gain: f32,
    hold: u32,
}

impl Gate {
    fn process(&mut self, block: &mut [[f32; 2]]) {
        if block.is_empty() {
            return;
        }
        let rms = (block.iter().map(|s| (s[0] * s[0] + s[1] * s[1]) / 2.0).sum::<f32>() / block.len() as f32).sqrt();
        let db = 20.0 * rms.max(1e-9).log10();
        if db >= self.threshold {
            self.hold = 25; // ~250 ms of 10 ms blocks
        } else if self.hold > 0 {
            self.hold -= 1;
        }
        let target = if self.hold > 0 { 1.0 } else { 0.0 };
        let step = 1.0 / block.len() as f32 * 0.5;
        for s in block.iter_mut() {
            self.gain += (target - self.gain).clamp(-step, step);
            s[0] *= self.gain;
            s[1] *= self.gain;
        }
    }
}

/// RNNoise (nnnoiseless) on 480-sample mono frames at 48 kHz.
struct Denoise {
    state: Box<nnnoiseless::DenoiseState<'static>>,
    input: Vec<f32>,
    output: std::collections::VecDeque<f32>,
}

impl Denoise {
    fn new() -> Self {
        Denoise { state: nnnoiseless::DenoiseState::new(), input: Vec::new(), output: std::collections::VecDeque::new() }
    }

    /// Same number of samples out as in (with a 10 ms delay).
    fn process(&mut self, block: &mut [[f32; 2]]) {
        const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
        for s in block.iter() {
            self.input.push((s[0] + s[1]) * 0.5 * 32768.0);
        }
        let mut out = [0f32; N];
        let mut used = 0;
        while self.input.len() - used >= N {
            self.state.process_frame(&mut out, &self.input[used..used + N]);
            self.output.extend(out.iter().map(|v| v / 32768.0));
            used += N;
        }
        self.input.drain(..used);
        for s in block.iter_mut() {
            let v = self.output.pop_front().unwrap_or(0.0);
            *s = [v, v];
        }
    }
}

/// Captures one source until `running` is cleared.
pub fn run(cfg: AudioConfig, ring: Arc<Mutex<Ring>>, shared: Arc<AudioShared>, running: Arc<AtomicBool>, video: Arc<super::video::VideoShared>, clock: Instant) -> Result<()> {
    mf::init_thread();
    let source = cfg.source;
    // Testing: act like a sound device that's slow to wake up (Bluetooth headsets).
    if let Some(ms) = std::env::var("LUMA_TEST_AUDIO_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    unsafe {
        // Testing: the device can't be opened for the first so many ms.
        let shut = std::env::var("LUMA_TEST_AUDIO_SHUT_MS").ok().and_then(|v| v.parse::<u128>().ok()).unwrap_or(0);
        let open = || -> Result<_> {
            if clock.elapsed().as_millis() < shut {
                return Err(anyhow!("kept shut for a test"));
            }
            let (client, fmt, id) = open_client(&cfg, &shared)?;
            let cap: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok((client, fmt, id, cap))
        };
        // Can't be opened right now (in use, or just waking up): silence until
        // it can. Giving up here left the whole recording without it.
        let mut device = match open() {
            Ok(d) => Some(d),
            Err(e) => {
                crate::paths::log(format!("{source:?} audio can't be opened yet, trying on: {e:#}"));
                None
            }
        };
        let mut resampler = Resampler::new(device.as_ref().map_or(RATE, |d| d.1.rate));
        let mut gate = cfg.noise_gate_db.map(|t| Gate { threshold: t, gain: 0.0, hold: 0 });
        let mut denoise = cfg.noise_suppression.then(Denoise::new);
        let mut stereo: Vec<[f32; 2]> = Vec::new();
        let mut at48: Vec<[f32; 2]> = Vec::new();
        // Audio time is counted in 48 kHz frames from the shared clock's start.
        let mut written = (clock.elapsed().as_secs_f64() * RATE as f64) as i64;
        // The source's own track, unless the mix is the only one.
        let mut own = match source {
            _ if cfg.single => None,
            AudioSource::System => Some(Output::new(1, written, &ring)?),
            AudioSource::Mic => Some(Output::new(2, written, &ring)?),
        };
        // Game and mic mixed, from the system thread. `late`: its sound still
        // waiting for the mic's.
        let mut both = match cfg.mix.as_ref().filter(|_| source == AudioSource::System) {
            Some(_) => Some(Output::new(if cfg.single { 1 } else { 3 }, written, &ring)?),
            None => None,
        };
        let mut late: Vec<[f32; 2]> = Vec::new();
        // Testing: a tone (its Hz) in the mic's place.
        let tone = std::env::var("LUMA_TEST_MIC").ok().and_then(|v| v.parse::<f64>().ok()).filter(|_| source == AudioSource::Mic);
        let mut peak = 0f32;
        let mut peak_at = Instant::now();
        // Unplugged, or another one is the default now: go on with that.
        let mut lost = device.is_none();
        let mut checked = Instant::now();
        let mut double = DoubleCheck::default();
        let mut chat_buf: Vec<[f32; 2]> = Vec::new();
        let mut was_held = false;

        while running.load(Ordering::Relaxed) {
            if video.held.load(Ordering::Relaxed) {
                if !was_held {
                    was_held = true;
                    if let Some((client, ..)) = &device {
                        let _ = client.Stop();
                    }
                    shared.level.store(0, Ordering::Relaxed);
                    peak = 0.0;
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            } else if was_held {
                was_held = false;
                if let Some((client, ..)) = &device {
                    if client.Reset().is_err() || client.Start().is_err() {
                        lost = true;
                    }
                }
                let expected = (clock.elapsed().as_secs_f64() * RATE as f64) as i64;
                written = written.max(expected);
                // The sound still waiting is dropped, so each track goes on
                // from now, not from where that sound began (the mix runs a
                // tenth of a second behind: it'd be early by that much, each time).
                for o in own.iter_mut().chain(both.iter_mut()) {
                    o.pending.clear();
                    o.at = written;
                }
                late.clear();
            }
            std::thread::sleep(Duration::from_millis(10));
            stereo.clear();
            if checked.elapsed() > Duration::from_millis(1000) {
                checked = Instant::now();
                let id = device.as_ref().and_then(|d| d.2.as_ref());
                let moved = id.is_some() && wanted_device(&cfg).ok().and_then(|d| id_of(&d)).is_some_and(|now| Some(&now) != id);
                if lost || moved {
                    // (If it can't be opened yet: again in a second.)
                    if let Ok(next) = open() {
                        if let Some((client, ..)) = &device {
                            let _ = client.Stop();
                        }
                        resampler = Resampler::new(next.1.rate);
                        device = Some(next);
                        double = DoubleCheck::default();
                        lost = false;
                        crate::paths::log(format!("{source:?} audio: going on with {}", shared.device_name.lock()));
                    }
                }
            }
            let mut read = |fmt: &Format, cap: &IAudioCaptureClient| -> Result<()> { loop {
                let n = cap.GetNextPacketSize()?;
                if n == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let ch = fmt.channels.max(1) as usize;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                if silent {
                    stereo.resize(stereo.len() + frames as usize, [0.0; 2]);
                } else {
                    let right = 1.min(ch - 1);
                    stereo.reserve(frames as usize);
                    for i in 0..frames as usize {
                        let (l, r) = (fmt.sample(data, i * ch), fmt.sample(data, i * ch + right));
                        // Mono mic: both channels get the average (a one-sided mic is heard on both sides).
                        stereo.push(if cfg.mono { [(l + r) * 0.5; 2] } else { [l, r] });
                    }
                }
                cap.ReleaseBuffer(frames)?;
            } Ok(()) };
            if let Some((_, fmt, _, cap)) = device.as_ref().filter(|_| !lost) {
                if let Err(e) = read(fmt, cap) {
                    crate::paths::log(format!("{source:?} audio: lost {} ({e:#})", shared.device_name.lock()));
                    lost = true;
                }
            }
            shared.here.store(!lost, Ordering::Relaxed);
            if source == AudioSource::Mic {
                let peak = stereo.iter().fold(0f32, |m, s| m.max(s[0].abs()).max(s[1].abs()));
                shared.raw_peak.fetch_max((peak.min(1.0) * 1e6) as u32, Ordering::Relaxed);
            }
            at48.clear();
            if !stereo.is_empty() {
                resampler.process(&stereo, &mut at48);
            }
            // Loopback sends nothing while nothing plays: fill the gap with silence
            // so the track keeps time with the video.
            let expected = (clock.elapsed().as_secs_f64() * RATE as f64) as i64;
            let behind = expected - written - at48.len() as i64;
            if behind > MAX_SILENCE_FILL {
                // The PC slept (the clock keeps counting) or the thread stalled:
                // skip ahead, like the video thread does. Filling hours of sleep
                // with silence used gigabytes and a whole CPU core.
                crate::paths::log(format!("{source:?} audio: {:.0} s behind (the PC slept?), skipping ahead", behind as f64 / RATE as f64));
                written += behind;
                if let Some(o) = own.as_mut() {
                    o.at += behind;
                }
                if let Some(o) = both.as_mut() {
                    o.at += behind;
                }
                // A minute or more: a sleep, not a stall (see `WOKE_UP`).
                if behind > 60 * RATE as i64 {
                    super::WOKE_UP.store(true, Ordering::Relaxed);
                }
            } else if behind > (RATE / 20) as i64 {
                at48.extend(std::iter::repeat([0.0, 0.0]).take(behind as usize));
            } else if behind < -MOST_AHEAD {
                // Over hours, a device's clock that runs fast would put its
                // sound ever further behind the picture: leave out the few
                // frames too many.
                at48.truncate(at48.len().saturating_sub((-behind - MOST_AHEAD) as usize));
            }
            if let Some(hz) = tone {
                for (i, s) in at48.iter_mut().enumerate() {
                    *s = [((written + i as i64) as f64 / RATE as f64 * hz * std::f64::consts::TAU).sin() as f32 * 0.1; 2];
                }
            }
            if let Some(chat) = cfg.chat.as_ref().filter(|c| !c.doubled.load(Ordering::Relaxed)) {
                chat_buf.clear();
                {
                    let mut q = chat.sound.lock();
                    let n = at48.len().min(q.len());
                    chat_buf.extend(q.drain(..n));
                }
                let mut doubled = false;
                for (s, v) in at48.iter_mut().zip(chat_buf.iter().copied()) {
                    if double.add(*s, v) {
                        doubled = true;
                        break;
                    }
                    s[0] += v[0];
                    s[1] += v[1];
                }
                if doubled {
                    crate::paths::log("the recorded output has the voice chat too: not adding it twice");
                    chat.doubled.store(true, Ordering::Relaxed);
                    chat.sound.lock().clear();
                }
            }
            if let Some(d) = denoise.as_mut() {
                d.process(&mut at48);
            }
            if let Some(g) = gate.as_mut() {
                g.process(&mut at48);
            }
            let vol = shared.volume.load(Ordering::Relaxed) as f32 / 100.0;
            let ptt = shared.ptt_vk.load(Ordering::Relaxed);
            let muted = ptt != 0 && !crate::win::key_down(ptt as i32);
            for s in at48.iter_mut() {
                if muted {
                    *s = [0.0, 0.0];
                } else {
                    s[0] *= vol;
                    s[1] *= vol;
                }
                peak = peak.max(s[0].abs()).max(s[1].abs());
            }
            if peak_at.elapsed() > Duration::from_millis(100) {
                shared.level.store((peak.min(1.0) * 1000.0) as u32, Ordering::Relaxed);
                peak = 0.0;
                peak_at = Instant::now();
            }
            if let Some(o) = own.as_mut() {
                o.push(&at48);
                o.encode(&ring);
            }
            match (&cfg.mix, both.as_mut()) {
                // The mic's side: hand its sound over.
                (Some(m), None) => m.lock().add(written, &at48),
                (Some(m), Some(o)) => {
                    late.extend_from_slice(&at48);
                    let ready = late.len().saturating_sub(MIX_BEHIND);
                    if ready > 0 {
                        let at = o.at + (o.pending.len() / CHANNELS as usize) as i64;
                        m.lock().mix_into(at, &mut late[..ready]);
                        o.push(&late[..ready]);
                        late.drain(..ready);
                        o.encode(&ring);
                    }
                }
                _ => {}
            }
            written += at48.len() as i64;
        }
        if let Some((client, ..)) = &device {
            let _ = client.Stop();
        }
    }
    Ok(())
}

/// Reads a source only to measure how loud it is, for the level meters while
/// nothing is recording: no encoding, no buffer, a few wake-ups a second.
/// Stops (and sets the level back to 0) when `running` is cleared.
pub fn monitor(cfg: AudioConfig, shared: Arc<AudioShared>, running: Arc<AtomicBool>) -> Result<()> {
    mf::init_thread();
    let mut result = unsafe { monitor_loop(&cfg, &shared, &running) };
    // Its device changed or went away: on with the new one.
    while running.load(Ordering::Relaxed) {
        if result.is_err() {
            std::thread::sleep(Duration::from_secs(1));
        }
        result = unsafe { monitor_loop(&cfg, &shared, &running) };
    }
    shared.level.store(0, Ordering::Relaxed);
    result
}

unsafe fn monitor_loop(cfg: &AudioConfig, shared: &AudioShared, running: &AtomicBool) -> Result<()> {
    let (client, fmt, id) = open_client(cfg, shared)?;
    let cap: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let mut checked = Instant::now();
    let ch = fmt.channels.max(1) as usize;
    while running.load(Ordering::Relaxed) {
        // About 20 updates a second: enough for a meter, little CPU.
        std::thread::sleep(Duration::from_millis(50));
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if id.is_some() && wanted_device(cfg).ok().and_then(|d| id_of(&d)).is_some_and(|now| Some(now) != id) {
                break;
            }
        }
        let mut peak = 0f32;
        loop {
            let n = cap.GetNextPacketSize()?;
            if n == 0 {
                break;
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                for idx in 0..frames as usize * ch {
                    peak = peak.max(fmt.sample(data, idx).abs());
                }
            }
            cap.ReleaseBuffer(frames)?;
        }
        // As it would be recorded: at its volume, and silent while push-to-talk is up.
        let vol = shared.volume.load(Ordering::Relaxed) as f32 / 100.0;
        let ptt = shared.ptt_vk.load(Ordering::Relaxed);
        let level = if ptt != 0 && !crate::win::key_down(ptt as i32) { 0.0 } else { (peak * vol).min(1.0) };
        shared.level.store((level * 1000.0) as u32, Ordering::Relaxed);
    }
    let _ = client.Stop();
    Ok(())
}

/// Whether the system has a default device for this source.
pub fn available(source: AudioSource) -> Result<()> {
    mf::init_thread();
    unsafe {
        let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let flow = if source == AudioSource::System { eRender } else { eCapture };
        enumr.GetDefaultAudioEndpoint(flow, eConsole).map(|_| ()).map_err(|e| anyhow!("{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_lands_where_it_was_said() {
        let mut m = MicSound::default();
        // The mic from frame 100 on; mixed into sound that began at 90.
        m.add(100, &[[1.0; 2]; 20]);
        let mut out = [[0.5; 2]; 20];
        m.mix_into(90, &mut out);
        assert!(out[..10].iter().all(|s| s[0] == 0.5) && out[10..].iter().all(|s| s[0] == 1.5));
        // What comes next carries on, over a gap too.
        m.add(130, &[[1.0; 2]; 10]);
        let mut out = [[0.0; 2]; 30];
        m.mix_into(110, &mut out);
        let got: Vec<f32> = out.iter().map(|s| s[0]).collect();
        assert_eq!(got, [[1.0f32; 10], [0.0; 10], [1.0; 10]].concat());
        // The output opened long after the mic: nothing old is played.
        m.add(140, &vec![[1.0; 2]; 10 * RATE as usize]);
        assert_eq!(m.sound.len(), MicSound::MOST);
        let mut out = [[0.0; 2]; 10];
        m.mix_into(10 * RATE as i64 + 135, &mut out);
        assert!(out[..5].iter().all(|s| s[0] == 1.0) && out[5..].iter().all(|s| s[0] == 0.0));
    }

    /// Voices (noise in bursts) over a game (other noise), with and without
    /// the recorded output having them already, a little later.
    #[test]
    fn voices_already_there() {
        let noise = |seed: u64| {
            let (mut x, mut low) = (seed, 0f32);
            move || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                low += ((x >> 40) as f32 / (1u64 << 23) as f32 - 1.0 - low) * 0.1;
                low
            }
        };
        let run = |there: bool| {
            let (mut voice, mut game) = (noise(1), noise(2));
            let mut late = std::collections::VecDeque::from(vec![0f32; 3000]);
            let mut d = DoubleCheck::default();
            (0..20 * RATE as usize).position(|i| {
                let v = if i / 24_000 % 3 < 2 { voice() } else { 0.0 };
                late.push_back(v);
                let before = late.pop_front().unwrap();
                let main = game() + if there { before } else { 0.0 };
                d.add([main; 2], [v; 2])
            })
        };
        assert!(run(true).is_some_and(|at| at < 10 * RATE as usize), "noticed within 10 s");
        assert_eq!(run(false), None);
    }

    #[test]
    fn resampler_keeps_length() {
        let mut r = Resampler::new(44_100);
        let input = vec![[0.5f32, -0.5]; 4410];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        assert!((out.len() as i64 - 4800).abs() <= 1, "{}", out.len());
        assert!(out.iter().all(|s| (s[0] - 0.5).abs() < 1e-3));
    }
}
