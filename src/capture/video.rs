//! The video thread: grabs the newest captured frame at a fixed frame rate,
//! converts it to NV12 on the GPU and encodes it to H.264 with the GPU's
//! encoder (NVENC / AMF / QuickSync through Media Foundation), falling back
//! to Windows' software encoder. Encoded frames go into the replay buffer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};

use super::d3d::{output_size, texture_size, Capture, Converter, Gpu, Source};
use super::mf::{self, pack};
use super::ring::{Packet, Ring, StreamFormat, SEC};
use crate::settings::Codec;

pub struct VideoConfig {
    pub source: Source,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub cursor: bool,
    pub codec: Codec,
    /// Graphics card to use ("" = automatic).
    pub gpu: String,
    /// Variable frame rate: only encode frames when the screen changed.
    pub vfr: bool,
    /// "original", "16:9", "4:3", "21:9".
    pub aspect: String,
}

/// Media Foundation's subtype for a codec.
pub fn subtype(c: Codec) -> windows::core::GUID {
    match c {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
    }
}

/// Shared with the rest of the app: the latest frame for screen-based
/// event detection, and some live numbers for the UI.
#[derive(Default)]
pub struct VideoShared {
    /// Something else to capture from now on, without starting over: the
    /// game's new window (see `Recorder::start`).
    pub switch_to: Mutex<Option<Source>>,
    /// The buffer is on hold: nothing is captured or encoded meanwhile.
    pub held: AtomicBool,
    /// The game is back but its window gives no new picture: the app then
    /// records its screen instead (see `back_from_hold`).
    pub window_stuck: AtomicBool,
    pub frames: AtomicU64,
    pub encoder_name: Mutex<String>,
    pub size: Mutex<(u32, u32)>,
    /// When set, the next captured frame is copied here as BGRA (for screenshots).
    pub want_screenshot: AtomicBool,
    pub screenshot: Mutex<Option<(u32, u32, Vec<u8>)>>,
    /// Screen regions (x, y, w, h as fractions of the frame) the event detector wants, read 5 times a second.
    pub probe_regions: Mutex<Vec<(f32, f32, f32, f32)>>,
    pub probes: Mutex<Option<ProbeFrame>>,
    /// Keyboard & mouse overlay in the video: 0 = off, else 1 + corner
    /// (0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right). Changes apply live.
    pub input_overlay: std::sync::atomic::AtomicU8,
}

pub struct ProbeFrame {
    pub time: i64,
    pub size: (u32, u32),
    /// One BGRA image per requested region.
    pub regions: Vec<((u32, u32, u32, u32), Vec<u8>)>,
}

enum Mode {
    /// Hardware, asynchronous MFT working on GPU textures.
    Async(IMFMediaEventGenerator),
    /// Software, synchronous MFT working on system memory.
    Sync,
}

struct Encoder {
    codec: Codec,
    mft: IMFTransform,
    mode: Mode,
    provides_samples: bool,
    out_size: u32,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    seq_header: Vec<u8>,
}

fn variant_u32(v: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: v },
            }),
        },
    }
}

impl Encoder {
    fn new(gpu: &Gpu, manager: &IMFDXGIDeviceManager, codec: Codec, width: u32, height: u32, fps: u32, bitrate: u32) -> Result<(Encoder, String)> {
        let video_nv12 = (MFMediaType_Video, MFVideoFormat_NV12);
        // The chosen codec on the GPU first; then H.264 on the GPU; then the software H.264 encoder.
        let mut tries = vec![(codec, true)];
        if codec != Codec::H264 {
            tries.push((Codec::H264, true));
        }
        tries.push((Codec::H264, false));
        // Testing: as on a PC whose graphics card can't encode.
        if std::env::var_os("LUMA_TEST_SOFTWARE").is_some() {
            tries.retain(|(_, hw)| !hw);
        }
        for (c, hw) in tries {
            let out = (MFMediaType_Video, subtype(c));
            let Ok((mft, name)) = mf::find_mft(MFT_CATEGORY_VIDEO_ENCODER, video_nv12, out, hw, &gpu.vendor) else { continue };
            match Self::setup(mft, if hw { Some(manager) } else { None }, c, width, height, fps, bitrate) {
                Ok(e) => {
                    if c != codec {
                        crate::paths::log(format!("{} isn't available here; using {}", codec.label(), c.label()));
                    }
                    return Ok((e, if hw { name } else { format!("{name} (software)") }));
                }
                Err(err) => crate::paths::log(format!("encoder '{name}' failed: {err:#}")),
            }
        }
        Err(anyhow!("no video encoder could be started"))
    }

    fn setup(mft: IMFTransform, manager: Option<&IMFDXGIDeviceManager>, codec: Codec, width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Encoder> {
        unsafe {
            let mut is_async = false;
            if let Ok(attrs) = mft.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 1 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    is_async = true;
                }
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            if let Some(m) = manager {
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize).context("set D3D manager")?;
            }
            let out = mf::media_type()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &subtype(codec))?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if codec == Codec::H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            mft.SetOutputType(0, &out, 0).context("set the encoder's output type")?;

            let inp = mf::media_type()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &inp, 0).context("set NV12 input type")?;

            // Rate control: peak-constrained VBR, a keyframe every second so
            // clips can start close to where they were asked to.
            if let Ok(codec) = mft.cast::<ICodecAPI>() {
                let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &variant_u32(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32));
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variant_u32(bitrate));
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &variant_u32(bitrate.saturating_mul(3) / 2));
                let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &variant_u32(fps));
                let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &variant_u32(0));
                let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &variant_u32(0));
            }

            let info = mft.GetOutputStreamInfo(0)?;
            let provides_samples = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
            let out_size = info.cbSize.max(width * height * 2);

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let mode = if is_async { Mode::Async(mft.cast()?) } else { Mode::Sync };
            Ok(Encoder { codec, mft, mode, provides_samples, out_size, width, height, fps, bitrate, seq_header: Vec::new() })
        }
    }

    fn shut_down(&self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }

    fn format(&self) -> StreamFormat {
        StreamFormat::Video { codec: self.codec, width: self.width, height: self.height, fps: self.fps, bitrate: self.bitrate, seq_header: self.seq_header.clone() }
    }

    /// Pulls every encoded frame that's ready. Returns false when the MFT wants more input.
    fn drain(&mut self, ring: &Mutex<Ring>) -> Result<()> {
        loop {
            let sample = if self.provides_samples { None } else { Some(mf::empty_sample(self.out_size)?) };
            let mut buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(sample),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let r = unsafe { self.mft.ProcessOutput(0, &mut buf, &mut status) };
            let [mut out] = buf;
            let sample = unsafe { std::mem::ManuallyDrop::take(&mut out.pSample) };
            unsafe { std::mem::ManuallyDrop::drop(&mut out.pEvents) };
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    unsafe {
                        let t = self.mft.GetOutputAvailableType(0, 0)?;
                        self.mft.SetOutputType(0, &t, 0)?;
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            let Some(sample) = sample else { continue };
            self.store(&sample, ring)?;
            if matches!(self.mode, Mode::Async(_)) {
                return Ok(());
            }
        }
    }

    fn store(&mut self, sample: &IMFSample, ring: &Mutex<Ring>) -> Result<()> {
        let data = mf::sample_data(sample)?;
        let (time, dur, key) = unsafe {
            (
                sample.GetSampleTime().unwrap_or(0),
                sample.GetSampleDuration().unwrap_or(SEC / self.fps as i64),
                sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1,
            )
        };
        if self.seq_header.is_empty() {
            if let Ok(t) = unsafe { self.mft.GetOutputCurrentType(0) } {
                if let Some(b) = mf::blob(&t.cast().unwrap(), &MF_MT_MPEG_SEQUENCE_HEADER) {
                    self.seq_header = b;
                }
            }
            if self.seq_header.is_empty() && key && self.codec != Codec::Av1 {
                self.seq_header = mf::parameter_sets(&data, self.codec == Codec::Hevc);
            }
        }
        let mut ring = ring.lock();
        if ring.video.format.is_none() && (!self.seq_header.is_empty() || self.codec == Codec::Av1) {
            ring.video.format = Some(self.format());
        }
        // Don't start the buffer on a non-keyframe.
        if ring.video.packets.is_empty() && !key {
            return Ok(());
        }
        ring.add(0, Packet { data, time, dur, key });
        Ok(())
    }
}

/// System-memory copy of an NV12 texture, for the software encoder.
fn nv12_to_sample(gpu: &Gpu, staging: &ID3D11Texture2D, src: &ID3D11Texture2D, w: u32, h: u32) -> Result<IMFSample> {
    unsafe {
        gpu.context.CopyResource(staging, src);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let size = (w * h * 3 / 2) as usize;
        let buf = MFCreateMemoryBuffer(size as u32)?;
        let mut dst = std::ptr::null_mut();
        buf.Lock(&mut dst, None, None)?;
        let pitch = map.RowPitch as usize;
        let base = map.pData as *const u8;
        if pitch == w as usize {
            std::ptr::copy_nonoverlapping(base, dst, size);
        } else {
            for row in 0..h as usize {
                std::ptr::copy_nonoverlapping(base.add(row * pitch), dst.add(row * w as usize), w as usize);
            }
            // The UV plane follows the Y plane at `pitch * height` in the mapped texture.
            let uv_src = base.add(pitch * h as usize);
            let uv_dst = dst.add((w * h) as usize);
            for row in 0..(h / 2) as usize {
                std::ptr::copy_nonoverlapping(uv_src.add(row * pitch), uv_dst.add(row * w as usize), w as usize);
            }
        }
        buf.Unlock()?;
        buf.SetCurrentLength(size as u32)?;
        gpu.context.Unmap(staging, 0);
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        Ok(s)
    }
}

/// Whether a game's window needs a bigger recording than the one running: a
/// quarter more picture. (Up to that it's fitted in, like a smaller one; a
/// window losing its title bar isn't worth converting half a clip for.)
fn outgrows(now: (u32, u32), new: (u32, u32)) -> bool {
    let area = |s: (u32, u32)| s.0 as u64 * s.1 as u64;
    area(new) * 4 > area(now) * 5
}

/// How long the window has to be bigger first: it may be on its way there
/// (dragged by its corner, or going full screen in steps).
const GROW_AFTER: Duration = Duration::from_millis(1000);

/// An encoder's events, waited for. One whose graphics driver has crashed or
/// been restarted may never send another, and nothing would get out of waiting
/// for it (recording couldn't even be stopped): it's shut down then, which ends
/// the wait with an error.
struct Events {
    gen: IMFMediaEventGenerator,
    /// Odd while it's being waited for; goes up each time it starts or ends.
    turn: Arc<AtomicU64>,
}

impl Events {
    /// An encoder always answers within moments. (Counted in seconds the PC
    /// was awake: asleep, this thread doesn't count either.)
    const STUCK: u32 = 10;

    fn new(gen: IMFMediaEventGenerator, mft: &IMFTransform) -> Events {
        struct Encoder(IMFShutdown);
        // Media Foundation's encoders can be used from any thread.
        unsafe impl Send for Encoder {}
        impl Encoder {
            fn shut_down(&self) {
                let _ = unsafe { self.0.Shutdown() };
            }
        }
        let turn = Arc::new(AtomicU64::new(0));
        if let Ok(s) = mft.cast::<IMFShutdown>() {
            let (enc, turn) = (Encoder(s), Arc::downgrade(&turn));
            std::thread::spawn(move || {
                let (mut last, mut same) = (0, 0);
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let Some(now) = turn.upgrade().map(|t| t.load(Ordering::Relaxed)) else { return };
                    same = if now % 2 == 1 && now == last { same + 1 } else { 0 };
                    last = now;
                    if same >= Events::STUCK {
                        crate::paths::log(format!("the video encoder hasn't answered for {same} s: shutting it down"));
                        return enc.shut_down();
                    }
                }
            });
        }
        Events { gen, turn }
    }

    /// The next one's kind.
    fn next(&self) -> Result<u32> {
        self.turn.fetch_add(1, Ordering::Relaxed);
        let ev = unsafe { self.gen.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) };
        self.turn.fetch_add(1, Ordering::Relaxed);
        let ev = ev.context("the video encoder stopped")?;
        unsafe {
            ev.GetStatus()?.ok().context("the video encoder failed")?;
            let kind = ev.GetType()?;
            if kind == MEError.0 as u32 {
                return Err(anyhow!("the video encoder failed"));
            }
            Ok(kind)
        }
    }
}

/// Encodes every picture `next` gives (NV12, with its time and length) the way
/// `target` says, as fast as it goes.
pub fn encode_all(gpu: &Gpu, manager: &IMFDXGIDeviceManager, target: &StreamFormat, next: &mut dyn FnMut() -> Result<Option<(ID3D11Texture2D, i64, i64)>>) -> Result<(StreamFormat, Vec<Packet>)> {
    let StreamFormat::Video { codec, width: w, height: h, fps, bitrate, .. } = *target else { return Err(anyhow!("not a video")) };
    let (mut enc, _) = Encoder::new(gpu, manager, codec, w, h, fps, bitrate)?;
    // Long enough to keep all of it.
    let out = Mutex::new(Ring::new(1_000_000, bitrate));
    // One surface per picture the encoder can have in hand.
    const IN_HAND: u64 = 20;
    let surfaces = (0..IN_HAND + 4).map(|_| gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, false)).collect::<Result<Vec<_>>>()?;
    let staging = if matches!(enc.mode, Mode::Sync) { Some(gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_FLAG(0), true)?) } else { None };
    let mut conv: Option<Converter> = None;
    let mut sent = 0u64;
    let mut send = |enc: &mut Encoder| -> Result<bool> {
        let Some((picture, time, dur)) = next()? else { return Ok(false) };
        let size = texture_size(&picture);
        if conv.as_ref().map(|c| c.in_size() != size).unwrap_or(true) {
            conv = Some(Converter::new(gpu, size, (w, h), fps)?.from_video());
        }
        let surf = &surfaces[(sent % surfaces.len() as u64) as usize];
        conv.as_ref().unwrap().convert(&picture, surf)?;
        let sample = surface_sample(gpu, staging.as_ref(), surf, w, h)?;
        unsafe {
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(if dur > 0 { dur } else { SEC / fps as i64 })?;
            enc.mft.ProcessInput(0, &sample, 0)?;
        }
        sent += 1;
        Ok(true)
    };
    let r = (|| -> Result<()> {
        match enc.mode {
            Mode::Async(ref gen) => {
                let events = Events::new(gen.clone(), &enc.mft);
                let (mut wanted, mut in_hand, mut done) = (0u32, 0u64, false);
                loop {
                    while wanted > 0 && in_hand < IN_HAND && !done {
                        wanted -= 1;
                        if send(&mut enc)? {
                            in_hand += 1;
                        } else {
                            done = true;
                            unsafe {
                                enc.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
                                enc.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
                            }
                        }
                    }
                    let kind = events.next()?;
                    if kind == METransformNeedInput.0 as u32 {
                        wanted += 1;
                    } else if kind == METransformHaveOutput.0 as u32 {
                        enc.drain(&out)?;
                        in_hand = in_hand.saturating_sub(1);
                    } else if kind == METransformDrainComplete.0 as u32 {
                        return Ok(());
                    }
                }
            }
            Mode::Sync => {
                while send(&mut enc)? {
                    enc.drain(&out)?;
                }
                unsafe { enc.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
                enc.drain(&out)
            }
        }
    })();
    enc.shut_down();
    r?;
    let mut ring = out.into_inner();
    let format = ring.video.format.take().ok_or_else(|| anyhow!("the encoder gave nothing"))?;
    Ok((format, ring.video.packets.drain(..).collect()))
}

/// A converted picture as the encoder takes it.
fn surface_sample(gpu: &Gpu, staging: Option<&ID3D11Texture2D>, surf: &ID3D11Texture2D, w: u32, h: u32) -> Result<IMFSample> {
    if let Some(st) = staging {
        return nv12_to_sample(gpu, st, surf, w, h);
    }
    unsafe {
        let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, surf, 0, false)?;
        if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            let len = b2.GetContiguousLength()?;
            buf.SetCurrentLength(len)?;
        }
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        Ok(s)
    }
}

/// The game is back after a hold: waits for a picture that's really new
/// before going on. A capture that went through a full-screen game being
/// minimized can stay stuck on its last picture, so a new one is made (it
/// starts with what's on screen now), again if that gives nothing.
fn back_from_hold(gpu: &Gpu, capture: &mut Capture, source: &mut Source, frame: &mut Option<ID3D11Texture2D>, cfg: &VideoConfig, shared: &VideoShared, running: &AtomicBool) -> Result<()> {
    let going = || running.load(Ordering::Relaxed) && !shared.held.load(Ordering::Relaxed);
    for attempt in 1..=10 {
        if let Some(to) = shared.switch_to.lock().take() {
            *source = to;
        }
        match Capture::new(gpu, *source, cfg.cursor) {
            Ok(c) => *capture = c,
            Err(e) => crate::paths::log(format!("back from hold, attempt {attempt}: {e:#}")),
        }
        let since = Instant::now();
        while going() && since.elapsed() < Duration::from_millis(1500) {
            if capture.latest(gpu, frame)? {
                if attempt > 1 {
                    crate::paths::log(format!("back from hold: a new picture on attempt {attempt} ({source:?})"));
                }
                return Ok(());
            }
            if shared.switch_to.lock().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if !going() {
            return Ok(());
        }
        if attempt >= 2 && matches!(source, Source::Window(_)) {
            shared.window_stuck.store(true, Ordering::Relaxed);
        }
    }
    Err(anyhow!("no frames from the screen capture"))
}

/// Runs until `running` is cleared. Errors end the thread (the recorder restarts it).
pub fn run(cfg: VideoConfig, ring: Arc<Mutex<Ring>>, shared: Arc<VideoShared>, running: Arc<AtomicBool>, clock: Instant) -> Result<()> {
    mf::init_thread();
    let gpu = Gpu::new(&cfg.gpu)?;
    let mut capture = Capture::new(&gpu, cfg.source, cfg.cursor)?;

    // Wait for the first frame to learn the source size.
    let mut frame_tex: Option<ID3D11Texture2D> = None;
    let start_wait = Instant::now();
    while !capture.latest(&gpu, &mut frame_tex)? {
        if !running.load(Ordering::Relaxed) {
            return Ok(());
        }
        if start_wait.elapsed() > Duration::from_secs(10) {
            return Err(anyhow!("no frames from the screen capture"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let src_size = texture_size(frame_tex.as_ref().unwrap());
    let (mut w, mut h) = output_size(src_size, cfg.height, &cfg.aspect);

    let mut reset_token = 0u32;
    let mut manager = None;
    unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)? };
    let manager = manager.ok_or_else(|| anyhow!("no DXGI device manager"))?;
    unsafe { manager.ResetDevice(&gpu.device, reset_token)? };

    let frame_dur = SEC / cfg.fps as i64;
    // Frame times follow the shared clock so audio and video line up.
    let first_index = (clock.elapsed().as_nanos() as i64 / 100) / frame_dur;
    let mut index = first_index;
    let mut probes = ProbeReader::default();
    // Keyboard & mouse overlay: drawn on a copy of the frame, so frames that
    // repeat (nothing new on screen) don't get it drawn twice.
    let mut kbm: Option<super::kbm::KbmOverlay> = None;
    let mut kbm_failed = false;
    let mut composite: Option<ID3D11Texture2D> = None;
    let mut last_kbm_held: [bool; 256] = [false; 256];
    let mut last_kbm_overlay: u8 = 0;
    let mut last_kbm_size: (u32, u32) = (0, 0);

    // What to capture next, when to (re)try, and how often that failed.
    let mut switching: Option<(Source, Instant, u32)> = None;
    let mut source = cfg.source;

    // The size to go on at, with a new encoder; and a bigger one the window
    // has had since.
    let grow: std::cell::Cell<Option<(u32, u32)>> = Default::default();
    let mut bigger: Option<((u32, u32), Instant)> = None;

    // Once per size: see `grow`.
    loop {
        *shared.size.lock() = (w, h);
        let (mut enc, name) = Encoder::new(&gpu, &manager, cfg.codec, w, h, cfg.fps, cfg.bitrate)?;
        crate::paths::log(format!("recording {w}x{h}@{} with {name}", cfg.fps));
        *shared.encoder_name.lock() = name;

        let mut conv = Converter::new(&gpu, texture_size(frame_tex.as_ref().unwrap()), (w, h), cfg.fps)?;
        // A few NV12 surfaces in rotation so the encoder can still read one while we fill the next:
        // more once it has that many in hand (`in_hand`).
        const MOST_SURFACES: usize = 24;
        let in_hand = std::cell::Cell::new(0usize);
        let mut surface_i = 0usize;
        let mut surfaces = Vec::new();
        for _ in 0..6 {
            surfaces.push(gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, false)?);
        }
        let staging = if matches!(enc.mode, Mode::Sync) { Some(gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_FLAG(0), true)?) } else { None };

        let mut submit = |enc: &mut Encoder, conv: &mut Converter, frame_tex: &mut Option<ID3D11Texture2D>, index: &mut i64| -> Result<()> {
            if shared.held.load(Ordering::Relaxed) {
                while shared.held.load(Ordering::Relaxed) {
                    if !running.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if let Some(to) = shared.switch_to.lock().take() {
                    source = to;
                }
                switching = None;
                back_from_hold(&gpu, &mut capture, &mut source, frame_tex, &cfg, &shared, &running)?;
                *index = (clock.elapsed().as_nanos() as i64 / 100) / frame_dur;
            }
            // Wait for this frame's moment, then take whatever the screen shows now.
            let due = Duration::from_nanos((*index * frame_dur * 100) as u64);
            let now = clock.elapsed();
            if due > now {
                std::thread::sleep(due - now);
            } else if now - due > Duration::from_millis(250) {
                // Fell far behind (system stall): skip ahead instead of rushing frames.
                // A minute or more behind: the PC slept (see `WOKE_UP`).
                if now - due > Duration::from_secs(60) {
                    super::WOKE_UP.store(true, Ordering::Relaxed);
                }
                *index = (clock.elapsed().as_nanos() as i64 / 100) / frame_dur;
            }
            if let Some(to) = shared.switch_to.lock().take() {
                switching = Some((to, Instant::now(), 0u32));
            }
            // The old picture stays until the new window's first frame.
            if let Some((to, at, tries)) = switching.filter(|(_, at, _)| *at <= Instant::now()) {
                match Capture::new(&gpu, to, cfg.cursor) {
                    Ok(c) => {
                        capture = c;
                        source = to;
                        switching = None;
                    }
                    Err(e) if tries < 10 => {
                        if tries == 0 {
                            crate::paths::log(format!("couldn't follow the game to {to:?} yet: {e:#}"));
                        }
                        switching = Some((to, at + Duration::from_secs(1), tries + 1));
                    }
                    Err(e) => return Err(e.context("capture the game's new window")),
                }
            }
            let mut fresh = capture.latest(&gpu, frame_tex)?;
            if cfg.vfr {
                // Variable frame rate: sleep on WGC's FrameArrived condvar (up to a second).
                let waited = Instant::now();
                while !fresh && running.load(Ordering::Relaxed) {
                    let Some(rem) = Duration::from_secs(1).checked_sub(waited.elapsed()) else { break };
                    if rem.is_zero() {
                        break;
                    }
                    capture.wait_frame(rem.min(Duration::from_millis(250)));
                    fresh = capture.latest(&gpu, frame_tex)?;
                }
                *index = (*index).max((clock.elapsed().as_nanos() as i64 / 100) / frame_dur);
            }
            let src = frame_tex.as_ref().unwrap();
            let size = texture_size(src);
            // The window outgrew the recording: go on at its size, once it has
            // settled there (see `outgrows`).
            let full = output_size(size, cfg.height, &cfg.aspect);
            if outgrows((w, h), full) {
                let (to, since) = *bigger.get_or_insert((full, Instant::now()));
                if to != full {
                    bigger = Some((full, Instant::now()));
                } else if since.elapsed() >= GROW_AFTER && ring.lock().retire_video() {
                    grow.set(Some(full));
                }
            } else {
                bigger = None;
            }
            if size != conv.in_size() {
                *conv = Converter::new(&gpu, size, conv.out_size(), cfg.fps)?;
            }
            surface_i = (surface_i + 1) % surfaces.len();
            if in_hand.get() + 1 >= surfaces.len() && surfaces.len() < MOST_SURFACES {
                // (The one here is the oldest, and so the next one after it.)
                surfaces.insert(surface_i, gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, false)?);
            }
            let surf = &surfaces[surface_i];
            // Screenshots and the kill detector see the game without the overlay.
            side_jobs(&gpu, src, &shared, &mut probes, clock)?;
            let overlay = shared.input_overlay.load(Ordering::Relaxed);
            let mut drawn = false;
            if overlay == 0 {
                if kbm.is_some() || composite.is_some() {
                    kbm = None;
                    composite = None;
                    last_kbm_overlay = 0;
                    last_kbm_size = (0, 0);
                }
            } else if !kbm_failed {
                let held = super::inputs::snapshot();
                let need_composite = composite.as_ref().map(|c| texture_size(c) != size).unwrap_or(true);
                let dirty = fresh || need_composite || last_kbm_overlay != overlay || last_kbm_size != size || last_kbm_held != held;
                if !dirty {
                    drawn = true;
                } else {
                    let r = (|| -> Result<()> {
                        if kbm.is_none() {
                            kbm = Some(super::kbm::KbmOverlay::new(&gpu)?);
                        }
                        if need_composite {
                            composite = Some(gpu.texture(size.0, size.1, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET, false)?);
                        }
                        let c = composite.as_ref().unwrap();
                        unsafe { gpu.context.CopyResource(c, src) };
                        kbm.as_mut().unwrap().draw(c, overlay - 1, &held)?;
                        last_kbm_held = held;
                        last_kbm_overlay = overlay;
                        last_kbm_size = size;
                        Ok(())
                    })();
                    match r {
                        Ok(()) => drawn = true,
                        Err(e) => {
                            // Never let the overlay stop a recording.
                            crate::paths::log(format!("keyboard & mouse overlay off: {e:#}"));
                            kbm_failed = true;
                        }
                    }
                }
            }
            conv.convert(if drawn { composite.as_ref().unwrap() } else { src }, surf)?;

            let sample = surface_sample(&gpu, staging.as_ref(), surf, w, h)?;
            unsafe {
                sample.SetSampleTime(*index * frame_dur)?;
                sample.SetSampleDuration(frame_dur)?;
                enc.mft.ProcessInput(0, &sample, 0)?;
            }
            in_hand.set(in_hand.get() + 1);
            *index += 1;
            shared.frames.fetch_add(1, Ordering::Relaxed);
            Ok(())
        };

        let result = (|| -> Result<()> {
            match enc.mode {
                Mode::Async(ref gen) => {
                    let events = Events::new(gen.clone(), &enc.mft);
                    while running.load(Ordering::Relaxed) && grow.get().is_none() {
                        let kind = events.next()?;
                        if kind == METransformNeedInput.0 as u32 {
                            submit(&mut enc, &mut conv, &mut frame_tex, &mut index)?;
                        } else if kind == METransformHaveOutput.0 as u32 {
                            enc.drain(&ring)?;
                            in_hand.set(in_hand.get().saturating_sub(1));
                        }
                    }
                }
                Mode::Sync => {
                    while running.load(Ordering::Relaxed) && grow.get().is_none() {
                        submit(&mut enc, &mut conv, &mut frame_tex, &mut index)?;
                        // (Growing: the buffer is waiting for the new encoder's.)
                        if grow.get().is_none() {
                            enc.drain(&ring)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        enc.shut_down();
        result?;
        match grow.take() {
            Some(size) => {
                (w, h) = size;
                if ring.lock().start_converting() {
                    super::join::catch_up(ring.clone());
                }
            }
            None => return Ok(()),
        }
    }
}

/// The event detector's screen probes, read back from the GPU without
/// waiting for it. The regions are copied into staging textures on one frame
/// and read on a later one, once the GPU has finished the copy: reading right
/// after copying made the video thread wait for the GPU (busy with the game)
/// five times a second. The staging textures are kept and reused.
#[derive(Default)]
struct ProbeReader {
    last: Option<Instant>,
    /// Copied and not read yet: when, the frame's size, and each region with its texture.
    pending: Option<(i64, (u32, u32), Vec<((u32, u32, u32, u32), ID3D11Texture2D)>)>,
    /// Staging textures not in use, by size.
    spare: Vec<((u32, u32), ID3D11Texture2D)>,
}

impl ProbeReader {
    /// Reads the pending copies if the GPU is done with them. Returns false
    /// (and keeps them pending) if it isn't yet.
    fn collect(&mut self, gpu: &Gpu, shared: &VideoShared) -> Result<bool> {
        let Some((time, size, copies)) = self.pending.take() else { return Ok(true) };
        let mut out = Vec::with_capacity(copies.len());
        for (i, (r, tex)) in copies.iter().enumerate() {
            match map_rows(gpu, tex, r.2, r.3, true) {
                Ok(Some(pixels)) => out.push((*r, pixels)),
                Ok(None) if i == 0 => {
                    // Still drawing (the first copy, so none are done): next frame.
                    self.pending = Some((time, size, copies));
                    return Ok(false);
                }
                // A later one still drawing: this time, wait for it.
                Ok(None) => out.push((*r, map_rows(gpu, tex, r.2, r.3, false)?.unwrap_or_default())),
                Err(e) => return Err(e),
            }
        }
        self.spare.extend(copies.into_iter().map(|(r, t)| ((r.2, r.3), t)));
        *shared.probes.lock() = Some(ProbeFrame { time, size, regions: out });
        Ok(true)
    }

    fn staging(&mut self, gpu: &Gpu, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        if let Some(i) = self.spare.iter().position(|(s, _)| *s == (w, h)) {
            return Ok(self.spare.swap_remove(i).1);
        }
        // Regions of other sizes (the game changed resolution): let them go.
        if self.spare.len() >= 16 {
            self.spare.clear();
        }
        gpu.texture(w, h, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0), true)
    }
}

/// Screenshots and the event detector's screen probes, read from the BGRA frame.
fn side_jobs(gpu: &Gpu, src: &ID3D11Texture2D, shared: &VideoShared, probes: &mut ProbeReader, clock: Instant) -> Result<()> {
    let (sw, sh) = texture_size(src);
    if shared.want_screenshot.swap(false, Ordering::Relaxed) {
        let pixels = read_region(gpu, src, (0, 0, sw, sh))?;
        *shared.screenshot.lock() = Some((sw, sh, pixels));
    }
    if !probes.collect(gpu, shared)? {
        return Ok(());
    }
    if probes.last.is_some_and(|t| t.elapsed() < Duration::from_millis(200)) {
        return Ok(());
    }
    let regions = shared.probe_regions.lock().clone();
    if regions.is_empty() {
        // Nothing wants them: let go of the textures too.
        probes.spare.clear();
        return Ok(());
    }
    probes.last = Some(Instant::now());
    let mut copies = Vec::with_capacity(regions.len());
    for f in regions {
        let x = ((f.0.clamp(0.0, 1.0) * sw as f32) as u32).min(sw - 1);
        let y = ((f.1.clamp(0.0, 1.0) * sh as f32) as u32).min(sh - 1);
        let w = ((f.2.clamp(0.0, 1.0) * sw as f32) as u32).min(sw - x);
        let h = ((f.3.clamp(0.0, 1.0) * sh as f32) as u32).min(sh - y);
        if w == 0 || h == 0 {
            continue;
        }
        let tex = probes.staging(gpu, w, h)?;
        let bx = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        unsafe { gpu.context.CopySubresourceRegion(&tex, 0, 0, 0, 0, src, 0, Some(&bx)) };
        copies.push(((x, y, w, h), tex));
    }
    probes.pending = Some((clock.elapsed().as_nanos() as i64 / 100, (sw, sh), copies));
    Ok(())
}

/// A staging texture's pixels, tightly packed. With `try_only`, None if the
/// GPU hasn't finished writing it yet (instead of waiting).
fn map_rows(gpu: &Gpu, staging: &ID3D11Texture2D, w: u32, h: u32, try_only: bool) -> Result<Option<Vec<u8>>> {
    unsafe {
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if try_only { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 } else { 0 };
        if let Err(e) = gpu.context.Map(staging, 0, D3D11_MAP_READ, flags, Some(&mut map)) {
            if e.code() == windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING {
                return Ok(None);
            }
            return Err(e.into());
        }
        let mut out = vec![0u8; (w * h * 4) as usize];
        for row in 0..h as usize {
            std::ptr::copy_nonoverlapping((map.pData as *const u8).add(row * map.RowPitch as usize), out.as_mut_ptr().add(row * w as usize * 4), w as usize * 4);
        }
        gpu.context.Unmap(staging, 0);
        Ok(Some(out))
    }
}

/// Copies a region of a BGRA texture to the CPU (tightly packed rows),
/// waiting for the GPU. Used for screenshots, which are rare.
pub fn read_region(gpu: &Gpu, src: &ID3D11Texture2D, (x, y, w, h): (u32, u32, u32, u32)) -> Result<Vec<u8>> {
    let staging = gpu.texture(w, h, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0), true)?;
    let bx = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
    unsafe { gpu.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, src, 0, Some(&bx)) };
    Ok(map_rows(gpu, &staging, w, h, false)?.unwrap_or_default())
}

#[cfg(test)]
mod grow_tests {
    use super::outgrows;

    #[test]
    fn sizes() {
        let hd = (1920, 1080);
        assert!(outgrows((640, 360), hd) && outgrows((1280, 720), hd) && outgrows(hd, (2560, 1440)));
        // Smaller, the same, or only a title bar more: fitted in.
        assert!(!outgrows(hd, (1280, 960)) && !outgrows(hd, hd) && !outgrows((1920, 1032), hd));
    }
}
