//! Audio threads: system sound (WASAPI loopback of the default output) and
//! the microphone, each resampled to 48 kHz stereo, encoded to AAC and put
//! in the replay buffer as its own track (Medal-style separate tracks).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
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
    pub device_name: Mutex<String>,
}

impl AudioShared {
    pub fn new(volume: f32, ptt_vk: u32) -> Self {
        AudioShared {
            level: AtomicU32::new(0),
            volume: AtomicU32::new((volume * 100.0) as u32),
            ptt_vk: AtomicU32::new(ptt_vk),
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
        let _ = sub == KSDATAFORMAT_SUBTYPE_PCM;
    }
    Format { rate: f.nSamplesPerSec, channels: f.nChannels, float, bits: f.wBitsPerSample }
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
                    let data = mf::sample_bytes(&s)?;
                    if data.is_empty() {
                        continue;
                    }
                    let (t, d) = unsafe { (s.GetSampleTime().unwrap_or(time), s.GetSampleDuration().unwrap_or(1024 * SEC / RATE as i64)) };
                    out.push(Packet { data: data.into(), time: t, dur: d, key: true });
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
    /// Single-track mode: the mic hands its sound to the system track through this.
    pub mix: Option<Arc<Mutex<std::collections::VecDeque<[f32; 2]>>>>,
    /// The mic is mixed into the system track instead of getting its own.
    pub mic_into_mix: bool,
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

/// Opens the right capture client for a config. Returns the client, its format and whether it's loopback.
unsafe fn open_client(cfg: &AudioConfig, shared: &AudioShared) -> Result<(IAudioClient, Format)> {
    // Game audio only: process loopback in a fixed format.
    if let (AudioSource::System, Some(pid)) = (cfg.source, cfg.only_process) {
        match process_loopback_client(pid) {
            Ok(client) => {
                let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 2_000_000, 0, &fmt, None)?;
                *shared.device_name.lock() = "Game audio only".into();
                return Ok((client, Format { rate: RATE, channels: 2, float: true, bits: 32 }));
            }
            Err(e) => crate::paths::log(format!("game-only audio unavailable, recording all system sound: {e:#}")),
        }
    }
    let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let default = || -> windows::core::Result<IMMDevice> {
        match cfg.source {
            AudioSource::System => enumr.GetDefaultAudioEndpoint(eRender, eConsole),
            AudioSource::Mic => enumr.GetDefaultAudioEndpoint(eCapture, eCommunications).or_else(|_| enumr.GetDefaultAudioEndpoint(eCapture, eConsole)),
        }
    };
    let dev = if cfg.device.is_empty() {
        default()?
    } else {
        enumr.GetDevice(&windows::core::HSTRING::from(cfg.device.as_str())).or_else(|_| default())?
    };
    *shared.device_name.lock() = device_name(&dev);
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let mix = client.GetMixFormat()?;
    let fmt = read_format(mix);
    let flags = if cfg.source == AudioSource::System { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, mix, None)?;
    CoTaskMemFree(Some(mix as *const _));
    Ok((client, fmt))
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
        while self.input.len() >= N {
            let frame: Vec<f32> = self.input.drain(..N).collect();
            self.state.process_frame(&mut out, &frame);
            self.output.extend(out.iter().map(|v| v / 32768.0));
        }
        for s in block.iter_mut() {
            let v = self.output.pop_front().unwrap_or(0.0);
            *s = [v, v];
        }
    }
}

/// Captures one source until `running` is cleared.
pub fn run(cfg: AudioConfig, ring: Arc<Mutex<Ring>>, shared: Arc<AudioShared>, running: Arc<AtomicBool>, clock: Instant) -> Result<()> {
    mf::init_thread();
    let source = cfg.source;
    // Testing: act like a sound device that's slow to wake up (Bluetooth headsets).
    if let Some(ms) = std::env::var("LUMA_TEST_AUDIO_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    unsafe {
        let (client, fmt) = open_client(&cfg, &shared)?;
        let cap: IAudioCaptureClient = client.GetService()?;
        // In single-track mode the mic doesn't encode a track of its own.
        let mut aac = if cfg.mic_into_mix { None } else { Some(Aac::new()?) };
        if let Some(aac) = &aac {
            let mut r = ring.lock();
            let t = match source {
                AudioSource::System => &mut r.system,
                AudioSource::Mic => &mut r.mic,
            };
            t.format = Some(aac.format());
        }
        client.Start()?;

        let mut resampler = Resampler::new(fmt.rate);
        let mut gate = cfg.noise_gate_db.map(|t| Gate { threshold: t, gain: 0.0, hold: 0 });
        let mut denoise = cfg.noise_suppression.then(Denoise::new);
        let mut stereo: Vec<[f32; 2]> = Vec::new();
        let mut at48: Vec<[f32; 2]> = Vec::new();
        let mut pending: Vec<i16> = Vec::new();
        let mut packets = Vec::new();
        // Audio time is counted in 48 kHz frames from the shared clock's start.
        let start_frames = (clock.elapsed().as_secs_f64() * RATE as f64) as i64;
        let mut written: i64 = start_frames;
        let mut peak = 0f32;
        let mut peak_at = Instant::now();
        let chunk = (RATE / 100) as usize * CHANNELS as usize; // 10 ms
        let kind = if source == AudioSource::System { 1u8 } else { 2u8 };

        while running.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            stereo.clear();
            loop {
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
                for i in 0..frames as usize {
                    let get = |c: usize| -> f32 {
                        if silent {
                            return 0.0;
                        }
                        let idx = i * ch + c.min(ch - 1);
                        if fmt.float && fmt.bits == 32 {
                            *(data as *const f32).add(idx)
                        } else if fmt.bits == 16 {
                            *(data as *const i16).add(idx) as f32 / 32768.0
                        } else if fmt.bits == 32 {
                            *(data as *const i32).add(idx) as f32 / 2147483648.0
                        } else if fmt.bits == 24 {
                            let p = (data as *const u8).add(idx * 3);
                            let v = ((*p as i32) << 8 | (*p.add(1) as i32) << 16 | (*p.add(2) as i32) << 24) >> 8;
                            v as f32 / 8388608.0
                        } else {
                            0.0
                        }
                    };
                    let (l, r) = if ch == 1 { (get(0), get(0)) } else { (get(0), get(1)) };
                    // Mono mic: both channels get the average (a one-sided mic is heard on both sides).
                    stereo.push(if cfg.mono { [(l + r) * 0.5; 2] } else { [l, r] });
                }
                cap.ReleaseBuffer(frames)?;
            }
            at48.clear();
            if !stereo.is_empty() {
                resampler.process(&stereo, &mut at48);
            }
            // Loopback sends nothing while nothing plays: fill the gap with silence
            // so the track keeps time with the video.
            let expected = (clock.elapsed().as_secs_f64() * RATE as f64) as i64;
            let have = written + (pending.len() / CHANNELS as usize) as i64 + at48.len() as i64;
            let behind = expected - have;
            if behind > MAX_SILENCE_FILL {
                // The PC slept (the clock keeps counting) or the thread stalled:
                // skip ahead, like the video thread does. Filling hours of sleep
                // with silence used gigabytes and a whole CPU core.
                crate::paths::log(format!("{source:?} audio: {:.0} s behind (the PC slept?), skipping ahead", behind as f64 / RATE as f64));
                written += behind;
            } else if behind > (RATE / 20) as i64 {
                at48.extend(std::iter::repeat([0.0, 0.0]).take(behind as usize));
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
            if cfg.mic_into_mix {
                // Hand the mic's sound to the system track (keep at most 1 s waiting).
                if let Some(m) = &cfg.mix {
                    let mut q = m.lock();
                    q.extend(at48.iter().copied());
                    while q.len() > RATE as usize {
                        q.pop_front();
                    }
                }
                written += at48.len() as i64;
                continue;
            }
            if let Some(m) = &cfg.mix {
                // Single-track mode, system side: add the mic in.
                let mut q = m.lock();
                for s in at48.iter_mut() {
                    if let Some(v) = q.pop_front() {
                        s[0] += v[0];
                        s[1] += v[1];
                    }
                }
            }
            for s in &at48 {
                pending.push((s[0].clamp(-1.0, 1.0) * 32767.0) as i16);
                pending.push((s[1].clamp(-1.0, 1.0) * 32767.0) as i16);
            }
            let Some(enc) = aac.as_mut() else { continue };
            while pending.len() >= chunk {
                let block: Vec<i16> = pending.drain(..chunk).collect();
                let time = written * SEC / RATE as i64;
                enc.encode(&block, time, &mut packets)?;
                written += (chunk / CHANNELS as usize) as i64;
            }
            if !packets.is_empty() {
                let mut r = ring.lock();
                let keep = r.keep;
                for p in packets.drain(..) {
                    r.send_tap(kind, &p);
                    let t = match source {
                        AudioSource::System => &mut r.system,
                        AudioSource::Mic => &mut r.mic,
                    };
                    t.push(p, keep);
                }
            }
        }
        let _ = client.Stop();
        if let Some(a) = aac.take() {
            if let Ok(s) = a.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
    Ok(())
}

/// Reads a source only to measure how loud it is, for the level meters while
/// nothing is recording: no encoding, no buffer, a few wake-ups a second.
/// Stops (and sets the level back to 0) when `running` is cleared.
pub fn monitor(cfg: AudioConfig, shared: Arc<AudioShared>, running: Arc<AtomicBool>) -> Result<()> {
    mf::init_thread();
    let result = unsafe { monitor_loop(&cfg, &shared, &running) };
    shared.level.store(0, Ordering::Relaxed);
    result
}

unsafe fn monitor_loop(cfg: &AudioConfig, shared: &AudioShared, running: &AtomicBool) -> Result<()> {
    let (client, fmt) = open_client(cfg, shared)?;
    let cap: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    let ch = fmt.channels.max(1) as usize;
    while running.load(Ordering::Relaxed) {
        // About 20 updates a second: enough for a meter, little CPU.
        std::thread::sleep(Duration::from_millis(50));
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
                let samples = frames as usize * ch;
                for idx in 0..samples {
                    let v = if fmt.float && fmt.bits == 32 {
                        *(data as *const f32).add(idx)
                    } else if fmt.bits == 16 {
                        *(data as *const i16).add(idx) as f32 / 32768.0
                    } else if fmt.bits == 32 {
                        *(data as *const i32).add(idx) as f32 / 2147483648.0
                    } else {
                        0.0
                    };
                    peak = peak.max(v.abs());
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
    fn resampler_keeps_length() {
        let mut r = Resampler::new(44_100);
        let input = vec![[0.5f32, -0.5]; 4410];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        assert!((out.len() as i64 - 4800).abs() <= 1, "{}", out.len());
        assert!(out.iter().all(|s| (s[0] - 0.5).abs() < 1e-3));
    }
}
