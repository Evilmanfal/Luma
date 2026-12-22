//! Reading clips back: length/size, thumbnails, frames for the editor's
//! player, audio for playback, and exporting an edited clip (trim, cuts,
//! track volumes, resolution) with Media Foundation.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use windows::core::{Interface, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::capture::mf::{self, pack, unpack};
use crate::capture::ring::SEC;

const FIRST_VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ANY_STREAM: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Number of audio tracks (system, mic...).
    pub audio_tracks: u32,
    /// The video's codec: "H.264", "HEVC", "AV1", or "" if unknown.
    pub codec: String,
}

/// Whether Windows can decode HEVC (H.265). It can't out of the box: that
/// needs Microsoft's "HEVC Video Extensions" add-on (there's a free one, see
/// `HEVC_STORE_LINK`). Checked each time, so installing it works without a restart.
pub fn hevc_supported() -> bool {
    // Cached: "yes" for good, "no" for 3 s so installing the add-on is noticed.
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(bool, Instant)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((ok, at)) = *last {
        if ok || at.elapsed() < Duration::from_secs(3) {
            return ok;
        }
    }
    let ok = hevc_decoder_installed();
    *last = Some((ok, Instant::now()));
    ok
}

fn hevc_decoder_installed() -> bool {
    mf::init_thread();
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        if MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, flags, Some(&input), None, &mut list, &mut count).is_err() {
            return false;
        }
        if !list.is_null() {
            for i in 0..count as usize {
                drop(std::ptr::read(list.add(i)));
            }
            windows::Win32::System::Com::CoTaskMemFree(Some(list as *const _));
        }
    }
    count > 0
}

/// Microsoft's free "HEVC Video Extensions from Device Manufacturer" in the Store.
pub const HEVC_STORE_LINK: &str = "ms-windows-store://pdp/?ProductId=9N4WGH0Z6VHQ";

fn reader(path: &Path, rgb: bool) -> Result<IMFSourceReader> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        if rgb {
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        } else {
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        }
        Ok(MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &a).context("open clip")?)
    }
}

fn duration_of(r: &IMFSourceReader) -> f64 {
    unsafe {
        r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|v: PROPVARIANT| u64::try_from(&v).ok())
            .map(|d| d as f64 / SEC as f64)
            .unwrap_or(0.0)
    }
}

/// Indices of the reader's audio streams.
fn audio_streams(r: &IMFSourceReader) -> Vec<u32> {
    let mut out = Vec::new();
    for i in 0..16u32 {
        let t = unsafe { r.GetNativeMediaType(i, 0) };
        match t {
            Ok(t) => {
                if unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) }.map(|g| g == MFMediaType_Audio).unwrap_or(false) {
                    out.push(i);
                }
            }
            Err(_) => break,
        }
    }
    out
}

/// Names of a clip's audio tracks, in the order `read_audio` returns them
/// (Medal names them, e.g. "All Audio", "VALORANT-Win64-Shipping", "Discord",
/// "Microphone"). Empty strings when unnamed.
///
/// The names come from Media Foundation's stream descriptors, not from the
/// file's track order: Media Foundation hands Medal's tracks over reversed
/// (audio first, last track first), so file order would label them wrongly.
pub fn audio_track_names(path: &Path) -> Vec<String> {
    mf::init_thread();
    let Ok(r) = reader(path, false) else { return Vec::new() };
    let streams = audio_streams(&r);
    let names = stream_names(&r, &streams);
    // Luma before v0.2.8 wrote two unnamed tracks, game sound then mic, and
    // Windows reads them back the other way round: the first is the mic.
    // (Named tracks, Medal's and Luma's now, are used as named.)
    if names.len() == 2 && names.iter().all(|n| n.is_empty()) {
        return vec!["Mic".into(), "Game".into()];
    }
    names
}

/// The "All Audio" track of one of Luma's own clips that has game and mic
/// apart as well: it's there for other players. Luma plays the two, each at
/// its own volume, and doesn't list it.
pub fn spare_mix(names: &[String]) -> Option<usize> {
    let has = |n: &str| names.iter().position(|x| x == n);
    (names.len() == 3 && has("Game").is_some() && has("Mic").is_some()).then(|| has("All Audio")).flatten()
}

/// Each track's volume when nothing else is chosen: a clip with an "All
/// Audio" track (Medal's, beside the mic, game and voice-chat tracks it
/// already contains) plays just that one, so nothing is heard twice; any
/// other clip plays all its tracks (Luma's game and mic tracks).
pub fn default_volumes(names: &[String], tracks: usize) -> Vec<f32> {
    if let Some(spare) = spare_mix(names) {
        return (0..tracks).map(|k| if k == spare { 0.0 } else { 1.0 }).collect();
    }
    let all = names.iter().position(|n| n.eq_ignore_ascii_case("all audio") || n.eq_ignore_ascii_case("all"));
    (0..tracks)
        .map(|k| match all {
            Some(a) if tracks > 1 => if k == a { 1.0 } else { 0.0 },
            _ => 1.0,
        })
        .collect()
}

/// Streams a clip's audio from a web address as 48 kHz stereo float, starting
/// at `from` seconds: `out(time, samples)` gets each piece as it arrives and
/// returns false to stop. Plays "All Audio" when the clip has several tracks
/// (like the editor), else the first one. For watching Medal clips without
/// downloading them first.
pub fn stream_audio(url: &str, from: f64, stop: &AtomicBool, mut out: impl FnMut(f64, Vec<f32>) -> bool) -> Result<()> {
    let url = crate::win::https_url(url).ok_or_else(|| anyhow!("not a web video"))?;
    let mut r = AudioReader::open(Path::new(&url))?;
    if from > 0.05 {
        r.seek(from)?;
    }
    let w = r.width();
    while !stop.load(Ordering::Relaxed) {
        let Some((t, s)) = r.next()? else { break };
        // Several tracks side by side: add them up into one stereo signal.
        let s = if w == 2 { s } else { s.chunks_exact(w).flat_map(|f| { let (mut l, mut rr) = (0.0, 0.0); for k in 0..w / 2 { l += f[2 * k]; rr += f[2 * k + 1]; } [l, rr] }).collect() };
        if !out(t, s) {
            break;
        }
    }
    Ok(())
}

/// Reads one audio track of a clip (a file or a web address) as 48 kHz
/// stereo float, piece by piece, and can jump to any time. Picks "All Audio"
/// when the clip has several tracks (like the editor), else the first.
pub struct AudioReader {
    /// One reader per track played: just "All Audio" when the clip has it
    /// (Medal's clips: it's already the mix), else every track (Luma's own
    /// clips: game sound and mic, mixed by the player with each one's volume).
    parts: Vec<TrackPart>,
    /// Which of the clip's tracks (as `read_audio` numbers them) each part is.
    pub tracks: Vec<usize>,
    /// The time of the next frame `next` hands out (every part is lined up on it).
    pos: f64,
}

struct TrackPart {
    r: IMFSourceReader,
    stream: u32,
    /// Decoded frames from `pos` on.
    buf: std::collections::VecDeque<[f32; 2]>,
    ended: bool,
}

/// Frames handed out per `next` (about 21 ms).
const AUDIO_PIECE: usize = 1024;

impl AudioReader {
    pub fn open(path: &Path) -> Result<AudioReader> {
        mf::init_thread();
        let r = reader(path, false)?;
        let streams = audio_streams(&r);
        if streams.is_empty() {
            return Err(anyhow!("no sound in this clip"));
        }
        let names = stream_names(&r, &streams);
        let tracks: Vec<usize> = match (spare_mix(&names), names.iter().position(|n| n.eq_ignore_ascii_case("all audio"))) {
            (Some(spare), _) => (0..streams.len()).filter(|k| *k != spare).collect(),
            (None, Some(k)) => vec![k],
            (None, None) => (0..streams.len()).collect(),
        };
        let mut parts = Vec::new();
        for (i, &k) in tracks.iter().enumerate() {
            // The first part uses the reader already open; the others get their own.
            let r = if i == 0 { r.clone() } else { reader(path, false)? };
            let stream = streams[k];
            unsafe {
                r.SetStreamSelection(ANY_STREAM, false)?;
                r.SetStreamSelection(stream, true)?;
                r.SetCurrentMediaType(stream, None, &pcm_type()?)?;
            }
            parts.push(TrackPart { r, stream, buf: Default::default(), ended: false });
        }
        Ok(AudioReader { parts, tracks, pos: 0.0 })
    }

    /// Numbers per frame in what `next` hands out: left and right of each track.
    pub fn width(&self) -> usize {
        2 * self.parts.len()
    }

    pub fn seek(&mut self, secs: f64) -> Result<()> {
        let secs = secs.max(0.0);
        for p in &mut self.parts {
            unsafe { p.r.SetCurrentPosition(&windows::core::GUID::zeroed(), &PROPVARIANT::from((secs * SEC as f64) as i64))? };
            p.buf.clear();
            p.ended = false;
        }
        self.pos = secs;
        Ok(())
    }

    /// Decodes more of one part, lined up on the shared timeline: a gap before
    /// a piece becomes silence, sound from before where it should be is cut.
    fn fill(p: &mut TrackPart, pos: f64) {
        unsafe {
            loop {
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample = None;
                // (Medal clips can end with an error instead of "end of stream".)
                if p.r.ReadSample(p.stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    p.ended = true;
                    return;
                }
                let Some(sample) = sample else { continue };
                let Ok(bytes) = mf::sample_bytes(&sample) else { continue };
                let t = ts as f64 / SEC as f64;
                let expected = pos + p.buf.len() as f64 / 48_000.0;
                let mut skip = 0usize;
                if t > expected + 0.005 {
                    // (A damaged file can say anything: at most ten minutes at a time.)
                    let gap = ((t - expected).min(600.0) * 48_000.0) as usize;
                    p.buf.extend(std::iter::repeat([0.0f32; 2]).take(gap));
                } else if t < expected - 0.005 {
                    skip = ((expected - t) * 48_000.0) as usize;
                }
                p.buf.extend(frames(&bytes).skip(skip));
                return;
            }
        }
    }

    /// The next piece: (time in seconds, frames of `width()` numbers: each
    /// track's left and right side by side). None at the end.
    pub fn next(&mut self) -> Result<Option<(f64, Vec<f32>)>> {
        for p in &mut self.parts {
            while p.buf.len() < AUDIO_PIECE && !p.ended {
                Self::fill(p, self.pos);
            }
        }
        if self.parts.iter().all(|p| p.ended && p.buf.is_empty()) {
            return Ok(None);
        }
        let n = self.parts.len();
        let mut out = vec![0.0f32; AUDIO_PIECE * 2 * n];
        for (k, p) in self.parts.iter_mut().enumerate() {
            let take = p.buf.len().min(AUDIO_PIECE);
            for (i, f) in p.buf.drain(..take).enumerate() {
                out[(i * n + k) * 2] = f[0];
                out[(i * n + k) * 2 + 1] = f[1];
            }
        }
        let t = self.pos;
        self.pos += AUDIO_PIECE as f64 / 48_000.0;
        Ok(Some((t, out)))
    }
}

/// Each of `streams`' name, as Media Foundation reports it.
fn stream_names(r: &IMFSourceReader, streams: &[u32]) -> Vec<String> {
    let mut names = vec![String::new(); streams.len()];
    unsafe {
        let mut src: *mut std::ffi::c_void = std::ptr::null_mut();
        if r.GetServiceForStream(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &windows::core::GUID::zeroed(), &IMFMediaSource::IID, &mut src).is_err() {
            return names;
        }
        let source = IMFMediaSource::from_raw(src);
        let Ok(pd) = source.CreatePresentationDescriptor() else { return names };
        for (k, &s) in streams.iter().enumerate() {
            let mut selected = windows::core::BOOL::default();
            let mut sd = None;
            if pd.GetStreamDescriptorByIndex(s, &mut selected, &mut sd).is_err() {
                continue;
            }
            let Some(sd) = sd else { continue };
            let Ok(len) = sd.GetStringLength(&MF_SD_STREAM_NAME) else { continue };
            let mut buf = vec![0u16; len as usize + 1];
            if sd.GetString(&MF_SD_STREAM_NAME, &mut buf, None).is_ok() {
                names[k] = String::from_utf16_lossy(&buf[..len as usize]).trim().to_string();
            }
        }
    }
    names
}

pub fn info(path: &Path) -> Result<Info> {
    mf::init_thread();
    let r = reader(path, true)?;
    let mut info = Info { duration: duration_of(&r), ..Default::default() };
    unsafe {
        if let Ok(t) = r.GetNativeMediaType(FIRST_VIDEO, 0) {
            let (w, h) = unpack(t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0));
            let (n, d) = unpack(t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0));
            info.width = w;
            info.height = h;
            info.fps = if d > 0 { n as f64 / d as f64 } else { 0.0 };
            info.codec = match t.GetGUID(&MF_MT_SUBTYPE) {
                Ok(g) if g == MFVideoFormat_HEVC || g == MFVideoFormat_HEVC_ES => "HEVC".into(),
                Ok(g) if g == MFVideoFormat_H264 || g == MFVideoFormat_H264_ES => "H.264".into(),
                Ok(g) if g == MFVideoFormat_AV1 => "AV1".into(),
                _ => String::new(),
            };
        }
    }
    info.audio_tracks = audio_streams(&r).len() as u32;
    Ok(info)
}

/// Video frames as BGRA for the player and thumbnails.
pub struct FrameReader {
    r: IMFSourceReader,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    stride: i32,
    /// Keeps the GPU decoder's device alive (None when decoding on the CPU).
    _gpu: Option<(crate::capture::d3d::Gpu, IMFDXGIDeviceManager)>,
    pub hardware: bool,
}

pub struct Frame {
    pub time: f64,
    pub width: u32,
    pub height: u32,
    /// BGRA, tightly packed.
    pub bgra: Vec<u8>,
}

/// A source reader that decodes on the graphics card (H.264, HEVC, AV1),
/// colour-converts and scales there too.
pub unsafe fn gpu_reader(path: &Path) -> Result<(IMFSourceReader, crate::capture::d3d::Gpu, IMFDXGIDeviceManager)> {
    let gpu = crate::capture::d3d::Gpu::new("")?;
    let mut token = 0u32;
    let mut mgr = None;
    MFCreateDXGIDeviceManager(&mut token, &mut mgr)?;
    let mgr = mgr.ok_or_else(|| anyhow!("no DXGI manager"))?;
    mgr.ResetDevice(&gpu.device, token)?;
    let mut a = None;
    MFCreateAttributes(&mut a, 4)?;
    let a = a.unwrap();
    a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &mgr)?;
    a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
    a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
    let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &a).context("open clip")?;
    Ok((r, gpu, mgr))
}

/// The size frames are decoded at: the clip's size, at most `max_w` wide.
fn scaled(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    if w <= max_w || w == 0 {
        return (w & !1, h & !1);
    }
    let nh = (h as u64 * max_w as u64 / w as u64) as u32;
    (max_w & !1, nh.max(2) & !1)
}

impl FrameReader {
    /// Frames for the player and thumbnails, at most 1280 px wide.
    pub fn open(path: &Path) -> Result<FrameReader> {
        Self::open_scaled(path, 1280)
    }

    pub fn open_scaled(path: &Path, max_w: u32) -> Result<FrameReader> {
        mf::init_thread();
        // GPU first; if that can't be set up (old drivers, remote desktop…), the CPU.
        let gpu_try = unsafe { gpu_reader(path) }.and_then(|(r, gpu, mgr)| unsafe { Self::configure(r, max_w).map(|f| (f, gpu, mgr)) });
        match gpu_try {
            Ok((mut f, gpu, mgr)) => {
                f._gpu = Some((gpu, mgr));
                f.hardware = true;
                Ok(f)
            }
            Err(e) => {
                crate::paths::log(format!("GPU video decoding unavailable, using the CPU: {e:#}"));
                let r = reader(path, false)?;
                unsafe { Self::configure(r, max_w) }
            }
        }
    }

    unsafe fn configure(r: IMFSourceReader, max_w: u32) -> Result<FrameReader> {
        r.SetStreamSelection(ANY_STREAM, false)?;
        r.SetStreamSelection(FIRST_VIDEO, true)?;
        let native = r.GetNativeMediaType(FIRST_VIDEO, 0)?;
        let (nw, nh) = unpack(native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0));
        let (w, h) = scaled(nw, nh, max_w);
        let t = mf::media_type()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        if w > 0 && h > 0 {
            t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        }
        r.SetCurrentMediaType(FIRST_VIDEO, None, &t).context("decode to RGB")?;
        let cur = r.GetCurrentMediaType(FIRST_VIDEO)?;
        let (w, h) = unpack(cur.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or((w * 4) as i32);
        let duration = duration_of(&r);
        Ok(FrameReader { r, width: w, height: h, duration, stride, _gpu: None, hardware: false })
    }

    pub fn seek(&self, secs: f64) -> Result<()> {
        let v = PROPVARIANT::from((secs.max(0.0) * SEC as f64) as i64);
        unsafe { self.r.SetCurrentPosition(&windows::core::GUID::zeroed(), &v)? };
        Ok(())
    }

    /// The next frame, or None at the end.
    pub fn next(&self) -> Result<Option<Frame>> {
        self.next_from(f64::MIN)
    }

    /// The next frame; frames before `from` come back without their pixels
    /// (an empty `bgra`), which saves copying them off the GPU when they'd
    /// only be skipped.
    pub fn next_from(&self, from: f64) -> Result<Option<Frame>> {
        unsafe {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            self.r.ReadSample(FIRST_VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            let Some(sample) = sample else { return Ok(Some(Frame { time: ts as f64 / SEC as f64, width: 0, height: 0, bgra: Vec::new() })) };
            if (ts as f64 / SEC as f64) + 0.02 < from {
                return Ok(Some(Frame { time: ts as f64 / SEC as f64, width: 0, height: 0, bgra: Vec::new() }));
            }
            let (w, h) = (self.width as usize, self.height as usize);
            let mut out = vec![0u8; w * h * 4];
            let buf = sample.GetBufferByIndex(0)?;
            // GPU frames: read them with their real row pitch.
            let mut copied = false;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let mut scan0 = std::ptr::null_mut();
                let mut pitch = 0i32;
                if b2.Lock2D(&mut scan0, &mut pitch).is_ok() {
                    let fits = !scan0.is_null() && pitch.unsigned_abs() as usize >= w * 4;
                    for row in 0..if fits { h } else { 0 } {
                        let src = scan0.offset(row as isize * pitch as isize);
                        std::ptr::copy_nonoverlapping(src, out.as_mut_ptr().add(row * w * 4), w * 4);
                    }
                    let _ = b2.Unlock2D();
                    copied = fits;
                }
            }
            if !copied {
                let buf = sample.ConvertToContiguousBuffer()?;
                let mut ptr = std::ptr::null_mut();
                let mut len = 0u32;
                buf.Lock(&mut ptr, None, Some(&mut len))?;
                let stride = self.stride.unsigned_abs() as usize;
                for row in 0..h {
                    // A negative stride means the rows are stored bottom-up.
                    let src_row = if self.stride < 0 { h - 1 - row } else { row };
                    let off = src_row * stride;
                    if off + w * 4 <= len as usize {
                        std::ptr::copy_nonoverlapping(ptr.add(off), out.as_mut_ptr().add(row * w * 4), w * 4);
                    }
                }
                buf.Unlock()?;
            }
            for px in out.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Ok(Some(Frame { time: ts as f64 / SEC as f64, width: self.width, height: self.height, bgra: out }))
        }
    }

    /// The first frame at or after `secs`.
    pub fn frame_at(&self, secs: f64) -> Result<Option<Frame>> {
        self.seek(secs)?;
        for _ in 0..600 {
            match self.next_from(secs)? {
                Some(f) if f.bgra.is_empty() => continue,
                Some(f) if f.time + 0.02 >= secs => return Ok(Some(f)),
                Some(_) => continue,
                None => return Ok(None),
            }
        }
        Ok(None)
    }
}

pub fn thumb_path(clip: &Path) -> PathBuf {
    let h = blake3_like(clip.to_string_lossy().as_bytes());
    crate::paths::thumbs_dir().join(format!("{h:016x}.jpg"))
}

fn blake3_like(b: &[u8]) -> u64 {
    // FNV-1a: only needs to be stable, not secure.
    let mut h: u64 = 0xcbf29ce484222325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Makes (or reuses) a 320-px-wide JPEG thumbnail for a clip or screenshot.
pub fn thumbnail(clip: &Path, screenshot: bool) -> Result<PathBuf> {
    thumbnail_sized(clip, screenshot, 320)
}

/// A thumbnail `width` px wide (320 for tiles, 1280 for the big clip).
pub fn thumbnail_sized(clip: &Path, screenshot: bool, width: u32) -> Result<PathBuf> {
    let out = if width == 320 { thumb_path(clip) } else { thumb_path(clip).with_extension(format!("{width}.jpg")) };
    if out.exists() {
        return Ok(out);
    }
    let img = if screenshot {
        image::open(clip)?.to_rgb8()
    } else {
        // Decode directly at the target thumbnail width (much less GPU→CPU copy).
        let fr = FrameReader::open_scaled(clip, width)?;
        let at = (fr.duration * 0.3).min(2.0);
        // Only go back to the start when there's no frame at `at`.
        let f = match fr.frame_at(at)? {
            Some(f) => f,
            None => fr.frame_at(0.0)?.ok_or_else(|| anyhow!("no frames"))?,
        };
        let mut rgb = Vec::with_capacity((f.width * f.height * 3) as usize);
        for px in f.bgra.chunks_exact(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        image::RgbImage::from_raw(f.width, f.height, rgb).ok_or_else(|| anyhow!("bad frame"))?
    };
    let w = width.min(img.width().max(1));
    let h = ((img.height() as u64 * w as u64) / img.width().max(1) as u64).max(1) as u32;
    let small = if (w, h) == img.dimensions() { img } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle) };
    // Written whole, then renamed: a half-written file would be used as the
    // thumbnail for good (it's only made when missing).
    let tmp = out.with_extension("tmp");
    small.save_with_format(&tmp, image::ImageFormat::Jpeg)?;
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

/// All audio of a clip, per track, as 48 kHz stereo f32 (for the editor's waveform and playback).
/// Each track as 48 kHz stereo, 16-bit (half the memory of floats; long
/// multi-track clips stay reasonable).
pub fn read_audio(path: &Path) -> Result<Vec<Vec<[i16; 2]>>> {
    mf::init_thread();
    let r = reader(path, false)?;
    let streams = audio_streams(&r);
    let mut tracks = vec![Vec::new(); streams.len()];
    let longest = match duration_of(&r) {
        d if d > 0.0 => ((d + 60.0) * 48_000.0) as usize,
        _ => usize::MAX,
    };
    if streams.is_empty() {
        return Ok(tracks);
    }
    // Room for the whole clip up front: growing by doubling briefly needs up
    // to three times the audio's size (old copy, new copy, unused half).
    let secs = duration_of(&r);
    if secs > 0.0 && secs < 3.0 * 3600.0 {
        let room = (secs * 48_000.0) as usize + 4_800;
        for t in &mut tracks {
            t.reserve_exact(room);
        }
    }
    unsafe {
        r.SetStreamSelection(ANY_STREAM, false)?;
        for &s in &streams {
            r.SetStreamSelection(s, true)?;
            let t = pcm_type()?;
            r.SetCurrentMediaType(s, None, &t).with_context(|| format!("decode audio stream {s}"))?;
        }
        loop {
            let mut idx = 0u32;
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            if let Err(e) = r.ReadSample(ANY_STREAM, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut sample)) {
                // Some of Medal's clips end in a way Media Foundation reports as
                // an error rather than "end of stream", after all the audio has
                // been read: keep what's there instead of losing all of it.
                if tracks.iter().any(|t| !t.is_empty()) {
                    crate::paths::log(format!("audio read stopped early in {}: {e}", path.display()));
                    break;
                }
                return Err(anyhow::Error::from(e).context("read audio"));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 && sample.is_none() {
                // One stream ended; keep going until all have.
                if let Some(pos) = streams.iter().position(|&s| s == idx) {
                    r.SetStreamSelection(streams[pos], false)?;
                }
                let any_left = streams.iter().any(|&s| r.GetStreamSelection(s).map(|b| b.as_bool()).unwrap_or(false));
                if !any_left {
                    break;
                }
                continue;
            }
            let Some(sample) = sample else { continue };
            let Some(t) = streams.iter().position(|&s| s == idx) else { continue };
            let bytes = mf::sample_bytes(&sample)?;
            let q = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
            // Put the samples where their timestamp says: a track that starts late
            // or has a gap must not slide out of step with the others.
            let at = ((ts.max(0) as f64 / SEC as f64) * 48_000.0).round() as usize;
            // (Past the clip's end by a minute: a damaged file, not a late track.)
            if at > longest {
                continue;
            }
            let have = tracks[t].len();
            if at > have + 48 {
                tracks[t].resize(at, [0, 0]);
            }
            tracks[t].extend(frames(&bytes).map(|c| [q(c[0]), q(c[1])]));
        }
    }
    // The tracks grew by doubling: give back the unused half (up to 2x the
    // audio's size, which adds up on long recordings).
    for t in &mut tracks {
        t.shrink_to_fit();
    }
    Ok(tracks)
}

/// Decoded sound's frames, left and right (see `pcm_type`).
fn frames(bytes: &[u8]) -> impl Iterator<Item = [f32; 2]> + '_ {
    let f = |b: &[u8]| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
    bytes.chunks_exact(8).map(move |b| [f(&b[..4]), f(&b[4..])])
}

fn pcm_type() -> Result<IMFMediaType> {
    let t = mf::media_type()?;
    unsafe {
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 48_000 * 8)?;
    }
    Ok(t)
}

/// What the editor asks for.
#[derive(Clone, Debug)]
pub struct ExportJob {
    pub input: PathBuf,
    pub output: PathBuf,
    /// Parts of the clip to keep, in order (seconds).
    pub keep: Vec<(f64, f64)>,
    /// Volume per audio track (0 mutes it). Tracks are mixed into one.
    pub volumes: Vec<f32>,
    /// Output height (0 = same as the clip).
    pub height: u32,
    /// Video bitrate, kilobits per second.
    pub bitrate_kbps: u32,
    /// Captions to draw into the picture.
    pub captions: Option<crate::captions::Captions>,
}

/// Sets `r` to hand out the video as NV12 frames of exactly `w`x`h`.
unsafe fn export_reader(r: IMFSourceReader, w: u32, h: u32, fps: u32) -> Result<IMFSourceReader> {
    r.SetStreamSelection(ANY_STREAM, false)?;
    r.SetStreamSelection(FIRST_VIDEO, true)?;
    let vt = mf::media_type()?;
    vt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    vt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
    // Always ask for the exact size, even when it's the clip's own: then
    // the frames come out plain and tightly packed. Left to itself, the
    // decoder hands over Medal's clips with its padding, which the encoder
    // refuses ("The parameter is incorrect").
    vt.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
    vt.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
    vt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    r.SetCurrentMediaType(FIRST_VIDEO, None, &vt).context("decode video as NV12")?;
    Ok(r)
}

/// Re-encodes the kept parts into a new MP4. `progress` goes 0..=1000.
pub fn export(job: &ExportJob, progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    // LUMA_EXPORT_CPU: the CPU path, for comparing.
    let cpu = std::env::var_os("LUMA_EXPORT_CPU").is_some();
    let r = match export_on(job, cpu, progress, cancel) {
        // A card that can't draw captions onto its frames: do without it.
        Err(e) if !cpu && job.captions.is_some() && !cancel.load(Ordering::Relaxed) => {
            crate::paths::log(format!("export with captions: {e:#}; again on the CPU"));
            progress.store(0, Ordering::Relaxed);
            export_on(job, true, progress, cancel)
        }
        r => r,
    };
    if r.is_err() {
        // (Under this name until it's done.)
        let _ = std::fs::remove_file(job.output.with_extension("part.mp4"));
    }
    r
}

fn export_on(job: &ExportJob, cpu: bool, progress: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    mf::init_thread();
    let src = info(&job.input)?;
    let (w, h) = crate::capture::d3d::output_size((src.width, src.height), job.height, "original");
    let fps = if src.fps > 1.0 { src.fps.round() as u32 } else { 60 };
    let frame_dur = SEC / fps as i64;
    // Decoded (and resized) on the graphics card when it can: on the CPU,
    // resizing 1080p to 720p made decoding 6x slower than encoding.
    let gpu = if cpu { Err(anyhow!("turned off")) } else { unsafe { gpu_reader(&job.input) } };
    let (r, _gpu) = match unsafe { gpu.and_then(|(r, gpu, mgr)| export_reader(r, w, h, fps).map(|r| (r, Some((gpu, mgr))))) } {
        Ok(v) => v,
        Err(e) => {
            crate::paths::log(format!("export: GPU decoding unavailable, using the CPU: {e:#}"));
            (unsafe { export_reader(reader(&job.input, false)?, w, h, fps)? }, None)
        }
    };
    let all_streams = audio_streams(&r);
    // No volumes given (copies, trims for upload): the editor's defaults.
    let raw_volumes = if job.volumes.is_empty() { default_volumes(&audio_track_names(&job.input), all_streams.len()) } else { job.volumes.clone() };
    let (streams, volumes): (Vec<u32>, Vec<f32>) = all_streams
        .into_iter()
        .enumerate()
        .filter_map(|(k, s)| {
            let v = raw_volumes.get(k).copied().unwrap_or(1.0);
            (v > 0.0).then_some((s, v))
        })
        .unzip();
    unsafe {
        for &s in &streams {
            r.SetStreamSelection(s, true)?;
            r.SetCurrentMediaType(s, None, &pcm_type()?).context("decode audio as PCM")?;
        }
        let cur_v = r.GetCurrentMediaType(FIRST_VIDEO)?;
        let (rw, rh) = unpack(cur_v.GetUINT64(&MF_MT_FRAME_SIZE)?);

        let mut burn = job.captions.as_ref().map(|c| crate::captions::burn::Burn::new(c, rw, rh, _gpu.as_ref().map(|g| &g.0))).transpose().context("captions")?;

        let tmp = job.output.with_extension("part.mp4");
        let mut a = None;
        MFCreateAttributes(&mut a, 3)?;
        let a = a.unwrap();
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        // Audio for each part is mixed and written after its video, so the
        // writer must not hold video back waiting for it (it blocks for good).
        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        // Frames decoded on the graphics card go to its encoder as they are:
        // reading each one back into memory took 7 ms a frame.
        if let Some((_, mgr)) = &_gpu {
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, mgr)?;
        }
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &a).context("create writer")?;

        let out_v = mf::media_type()?;
        out_v.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out_v.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out_v.SetUINT32(&MF_MT_AVG_BITRATE, job.bitrate_kbps.clamp(100, 100_000) * 1_000)?;
        out_v.SetUINT64(&MF_MT_FRAME_SIZE, pack(rw, rh))?;
        out_v.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        out_v.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        out_v.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out_v.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        let vs = writer.AddStream(&out_v).context("add H.264 stream")?;
        let in_v = mf::media_type()?;
        in_v.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        in_v.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        in_v.SetUINT64(&MF_MT_FRAME_SIZE, pack(rw, rh))?;
        in_v.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        in_v.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        in_v.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        writer.SetInputMediaType(vs, &in_v, None).context("video encoder input")?;

        let has_audio = !streams.is_empty();
        let as_ = if has_audio {
            let out_a = mf::media_type()?;
            out_a.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_a.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out_a.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out_a.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            out_a.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            out_a.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
            let s = writer.AddStream(&out_a).context("add AAC stream")?;
            let in_a = mf::media_type()?;
            in_a.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            in_a.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            in_a.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            in_a.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            in_a.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            in_a.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            in_a.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
            writer.SetInputMediaType(s, &in_a, None).context("audio encoder input")?;
            Some(s)
        } else {
            None
        };
        writer.BeginWriting().context("begin writing")?;

        let mut gate = EncoderGate::new();
        let total: f64 = job.keep.iter().map(|(a, b)| (b - a).max(0.0)).sum::<f64>().max(0.001);
        let mut out_t: i64 = 0; // where the current part starts in the output
        // Seconds spent reading (decoding), copying frames, and encoding.
        let mut perf = (0f64, 0f64, 0f64);
        for &(start, end) in &job.keep {
            let end = end.min(src.duration);
            if end <= start + 0.01 {
                continue;
            }
            // Streams were switched off at the end of the last part: on again before seeking.
            for &s in &streams {
                r.SetStreamSelection(s, true)?;
            }
            r.SetStreamSelection(FIRST_VIDEO, true)?;
            let pos = PROPVARIANT::from((start * SEC as f64) as i64);
            r.SetCurrentPosition(&windows::core::GUID::zeroed(), &pos).context("seek")?;
            let (s0, s1) = ((start * SEC as f64) as i64, (end * SEC as f64) as i64);
            let mut mix: Vec<VecDeque<[f32; 2]>> = vec![VecDeque::new(); streams.len()];
            let mut mix_base: Vec<usize> = vec![0; streams.len()];
            let mut audio_start: Vec<Option<i64>> = vec![None; streams.len()];
            let mut video_frames = 0i64;
            let mut active: Vec<u32> = streams.iter().copied().chain([FIRST_VIDEO]).collect();
            let part_len = (end - start).min(src.duration - start).max(0.0);
            let part_frames = (part_len * 48_000.0) as usize;
            // Audio frames of this part already written. The audio goes out
            // as soon as every track has it, a tenth of a second at a time:
            // the MP4 writer won't encode video far ahead of the audio, so
            // holding the audio back to the end of the part kept every
            // decoded frame waiting in RAM and the encoder idle.
            let mut audio_written = 0usize;
            while !active.is_empty() {
                if cancel.load(Ordering::Relaxed) {
                    let _ = writer.Finalize();
                    let _ = std::fs::remove_file(&tmp);
                    return Err(anyhow!("cancelled"));
                }
                let mut idx = 0u32;
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample = None;
                let t_read = std::time::Instant::now();
                let read = r.ReadSample(ANY_STREAM, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut sample));
                perf.0 += t_read.elapsed().as_secs_f64();
                if let Err(e) = read {
                    // Medal clips can report an error at their very end instead of
                    // "end of stream" (see read_audio): treat it as the end.
                    if video_frames > 0 {
                        crate::paths::log(format!("export read stopped early: {e}"));
                        break;
                    }
                    return Err(anyhow::Error::from(e).context("read"));
                }
                let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                let is_video = streams.iter().all(|&s| s != idx);
                if ended || ts >= s1 {
                    if let Some(p) = active.iter().position(|&s| s == idx || (is_video && s == FIRST_VIDEO)) {
                        let s = active.remove(p);
                        r.SetStreamSelection(s, false)?;
                    }
                    continue;
                }
                let Some(sample) = sample else { continue };
                if is_video {
                    if ts + frame_dur <= s0 {
                        continue; // decoded from the keyframe before the cut
                    }
                    let t = out_t + video_frames * frame_dur;
                    sample.SetSampleTime(t)?;
                    sample.SetSampleDuration(frame_dur)?;
                    let t_copy = std::time::Instant::now();
                    let at = ts.max(s0) as f64 / SEC as f64;
                    let sample = match &mut burn {
                        Some(b) if _gpu.is_some() => b.on_gpu(at, sample).context("draw caption")?,
                        _ if _gpu.is_some() => sample,
                        b => packed_nv12(&sample, rw, rh, t, frame_dur, b.as_mut().map(|b| (b, at))).context("copy video frame")?,
                    };
                    perf.1 += t_copy.elapsed().as_secs_f64();
                    let t_write = std::time::Instant::now();
                    writer.WriteSample(vs, &sample).context("write video")?;
                    if let Some(as_) = as_ {
                        let ready = streams
                            .iter()
                            .enumerate()
                            .map(|(k, s)| match audio_start[k] {
                                _ if !active.contains(s) => usize::MAX,
                                Some(_) => mix_base[k] + mix[k].len(),
                                // Nothing from it yet: files have a second or so of each
                                // track at a time, so what's well behind the picture is
                                // silence. (Held until its first sound, all the other
                                // tracks' sound would wait in memory.)
                                None => audio_offset(ts.max(s0), s0).saturating_sub(5 * 48_000),
                            })
                            .min()
                            .unwrap_or(usize::MAX)
                            .min(part_frames);
                        let upto = audio_written + ready.saturating_sub(audio_written) / AUDIO_CHUNK * AUDIO_CHUNK;
                        if upto > audio_written {
                            write_mixed(&writer, as_, &mut mix, &mut mix_base, &volumes, audio_written, upto, out_t)?;
                            audio_written = upto;
                        }
                    }
                    gate.wait(&writer, vs, cancel);
                    perf.2 += t_write.elapsed().as_secs_f64();
                    video_frames += 1;
                    let done = (out_t as f64 / SEC as f64) + (ts - s0) as f64 / SEC as f64;
                    progress.store(((done / total) * 1000.0).min(999.0) as u32, Ordering::Relaxed);
                } else if let Some(k) = streams.iter().position(|&s| s == idx) {
                    let bytes = mf::sample_bytes(&sample)?;
                    // Drop audio before the cut point.
                    let skip = if ts < s0 { (((s0 - ts) as f64 / SEC as f64) * 48_000.0) as usize } else { 0 };
                    if audio_start[k].is_none() {
                        let t = ts.max(s0);
                        audio_start[k] = Some(t);
                        mix_base[k] = audio_offset(t, s0);
                    }
                    mix[k].extend(frames(&bytes).skip(skip));
                }
            }
            if let Some(as_) = as_ {
                write_mixed(&writer, as_, &mut mix, &mut mix_base, &volumes, audio_written, part_frames, out_t)?;
            }
            out_t += video_frames.max((part_len * fps as f64) as i64) * frame_dur;
        }
        let t_fin = std::time::Instant::now();
        writer.Finalize().context("finish file")?;
        if std::env::var_os("LUMA_PERF").is_some() {
            crate::paths::log(format!("perf export: read/decode {:.1}s, copy {:.1}s, encode/write {:.1}s, finish {:.1}s", perf.0, perf.1, perf.2, t_fin.elapsed().as_secs_f64()));
        }
        std::fs::rename(&tmp, &job.output)?;
    }
    progress.store(1000, Ordering::Relaxed);
    Ok(())
}

/// Audio is written a tenth of a second (of 48 kHz frames) at a time.
const AUDIO_CHUNK: usize = 48_000 / 10;

/// Where a track's first sample (at `t`) lands in the part starting at `s0`, in 48 kHz frames.
fn audio_offset(t: i64, s0: i64) -> usize {
    (((t - s0) as f64 / SEC as f64) * 48_000.0) as usize
}

/// Mixes the tracks' frames `from..to` of the part (at their volumes),
/// writes them as 16-bit PCM a tenth of a second per sample, and drains
/// consumed frames from each queue so export RAM stays bounded.
#[allow(clippy::too_many_arguments)]
unsafe fn write_mixed(writer: &IMFSinkWriter, stream: u32, mix: &mut [VecDeque<[f32; 2]>], mix_base: &mut [usize], volumes: &[f32], from: usize, to: usize, out_t: i64) -> Result<()> {
    let mut at = from;
    while at < to {
        let next = (at + AUDIO_CHUNK).min(to);
        let mut pcm = Vec::with_capacity((next - at) * 2);
        for i in at..next {
            let (mut l, mut r) = (0f32, 0f32);
            for (k, tr) in mix.iter().enumerate() {
                let v = volumes.get(k).copied().unwrap_or(1.0);
                if let Some(s) = i.checked_sub(mix_base[k]).and_then(|j| tr.get(j)) {
                    l += s[0] * v;
                    r += s[1] * v;
                }
            }
            pcm.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
            pcm.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        let bytes = std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 2);
        let t = out_t + at as i64 * SEC / 48_000;
        let d = (next - at) as i64 * SEC / 48_000;
        writer.WriteSample(stream, &mf::sample_from_bytes(bytes, t, d)?)?;
        at = next;
    }
    drain_mixed(mix, mix_base, to);
    Ok(())
}

/// Drops frames strictly before `to` from each track queue and advances its base index.
fn drain_mixed(mix: &mut [VecDeque<[f32; 2]>], mix_base: &mut [usize], to: usize) {
    for (tr, base) in mix.iter_mut().zip(mix_base.iter_mut()) {
        if to > *base {
            let drop_n = (to - *base).min(tr.len());
            tr.drain(..drop_n);
            *base += drop_n;
        }
    }
}

/// Keeps the export from reading far ahead of the encoder. Throttling is off
/// (see `MF_SINK_WRITER_DISABLE_THROTTLING`), so `WriteSample` never waits:
/// without this, every frame not yet encoded waits in RAM uncompressed
/// (about 3 MB each at 1080p), which used gigabytes on long clips and made
/// the export seem done while the encoder was still catching up.
struct EncoderGate {
    /// Most frames allowed to wait for the encoder.
    limit: u64,
}

impl EncoderGate {
    const START_LIMIT: u64 = 16;
    /// How long the encoder may make no progress before the limit goes up.
    const STALL: std::time::Duration = std::time::Duration::from_secs(2);

    fn new() -> Self {
        EncoderGate { limit: Self::START_LIMIT }
    }

    /// Waits until at most `limit` frames are waiting to be encoded. An encoder
    /// that holds more frames back (look-ahead) raises the limit instead of
    /// stalling the export.
    fn wait(&mut self, writer: &IMFSinkWriter, stream: u32, cancel: &AtomicBool) {
        let mut last_encoded = u64::MAX;
        let mut since = std::time::Instant::now();
        loop {
            let mut st: MF_SINK_WRITER_STATISTICS = unsafe { std::mem::zeroed() };
            st.cb = std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32;
            if unsafe { writer.GetStatistics(stream, &mut st) }.is_err() {
                return;
            }
            let queued = st.qwNumSamplesReceived.saturating_sub(st.qwNumSamplesEncoded);
            if queued <= self.limit || cancel.load(Ordering::Relaxed) {
                return;
            }
            if st.qwNumSamplesEncoded != last_encoded {
                last_encoded = st.qwNumSamplesEncoded;
                since = std::time::Instant::now();
            } else if since.elapsed() > Self::STALL {
                self.limit = queued + Self::START_LIMIT;
                crate::paths::log(format!("export: the encoder holds {queued} frames back; waiting queue raised to {}", self.limit));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

/// Copies a decoded NV12 frame into a plain system-memory sample of exactly
/// `w`×`h`. Some decoders (the AV1 one with Luma's own recordings) hand over
/// 2D buffers whose current length is 0, or rows with padding: the H.264
/// encoder refuses both with "The parameter is incorrect".
unsafe fn packed_nv12(sample: &IMFSample, w: u32, h: u32, time: i64, dur: i64, burn: Option<(&mut crate::captions::burn::Burn, f64)>) -> Result<IMFSample> {
    let size = (w * h * 3 / 2) as usize;
    // Straight into the sample the encoder gets: one copy per frame.
    let out = MFCreateMemoryBuffer(size as u32)?;
    let mut dst = std::ptr::null_mut();
    out.Lock(&mut dst, None, None)?;
    let dst = std::slice::from_raw_parts_mut(dst, size);
    let buf = sample.GetBufferByIndex(0)?;
    let mut copied = false;
    if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
        // The buffer knows its own plane layout (and reads GPU frames back).
        if b2.GetContiguousLength().map(|n| n as usize == size).unwrap_or(false) {
            copied = b2.ContiguousCopyTo(dst).is_ok();
        }
    }
    let r = if copied {
        Ok(())
    } else {
        match mf::sample_bytes(sample) {
            Ok(bytes) if bytes.len() >= size => {
                dst.copy_from_slice(&bytes[..size]);
                Ok(())
            }
            Ok(bytes) => Err(anyhow!("frame is {} bytes, expected {size}", bytes.len())),
            Err(e) => Err(e),
        }
    };
    let r = r.and_then(|_| burn.map_or(Ok(()), |(b, t)| b.in_memory(t, dst)));
    out.Unlock()?;
    r?;
    out.SetCurrentLength(size as u32)?;
    let s = MFCreateSample()?;
    s.AddBuffer(&out)?;
    s.SetSampleTime(time)?;
    s.SetSampleDuration(dur)?;
    Ok(s)
}

/// A background export the UI can watch.
pub struct ExportTask {
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<parking_lot::Mutex<Option<Result<PathBuf, String>>>>,
}

pub fn spawn_export(job: ExportJob) -> ExportTask {
    let t = ExportTask { progress: Arc::default(), cancel: Arc::default(), result: Arc::default() };
    let (p, c, res) = (t.progress.clone(), t.cancel.clone(), t.result.clone());
    std::thread::spawn(move || {
        let r = export(&job, &p, &c).map(|_| job.output.clone()).map_err(|e| format!("{e:#}"));
        *res.lock() = Some(r);
    });
    t
}

/// Writes the frame under the player to a PNG.
pub fn save_frame(frame: &Frame, path: &Path) -> Result<()> {
    let mut rgba = frame.bgra.clone();
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    image::save_buffer(path, &rgba, frame.width, frame.height, image::ColorType::Rgba8)?;
    Ok(())
}

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send>() {}
    is_send::<ExportJob>();
    let _ = IMFSample::IID;
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{default_volumes, drain_mixed};

    #[test]
    fn default_track_volumes() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Medal: "All Audio" already holds the others, so only it plays.
        assert_eq!(default_volumes(&names(&["Discord", "VALORANT", "Microphone", "All Audio"]), 4), vec![0.0, 0.0, 0.0, 1.0]);
        // Luma: game and mic are separate, both play.
        assert_eq!(default_volumes(&names(&["Game", "Mic"]), 2), vec![1.0, 1.0]);
        // With the mix for other players: still the two.
        assert_eq!(default_volumes(&names(&["Mic", "Game", "All Audio"]), 3), vec![1.0, 1.0, 0.0]);
        // One track, or names unknown: everything plays.
        assert_eq!(default_volumes(&names(&["All Audio"]), 1), vec![1.0]);
        assert_eq!(default_volumes(&[], 3), vec![1.0, 1.0, 1.0]);
    }

    #[test]
    fn drain_mixed_tracks_offsets_and_bounds() {
        let mk = |vals: &[f32]| vals.iter().map(|&v| [v, v]).collect::<VecDeque<_>>();
        let mut mix = vec![
            mk(&[0., 1., 2., 3., 4., 5.]), // aligned at 0
            mk(&[10., 11., 12., 13.]),     // starts late at 3
            mk(&[20., 21.]),               // short track ending at 2
        ];
        let mut base = vec![0, 3, 0];

        // Drain up to 4: track 0 drops 4 (leaves [4, 5] at base 4),
        // track 1 drops 1 (leaves [11, 12, 13] at base 4),
        // track 2 drops all 2 (empty at base 2).
        drain_mixed(&mut mix, &mut base, 4);
        assert_eq!(base, vec![4, 4, 2]);
        assert_eq!(mix[0].iter().map(|s| s[0]).collect::<Vec<_>>(), vec![4., 5.]);
        assert_eq!(mix[1].iter().map(|s| s[0]).collect::<Vec<_>>(), vec![11., 12., 13.]);
        assert!(mix[2].is_empty());

        // Drain with to=3 (behind base 4) does nothing to tracks 0 & 1.
        drain_mixed(&mut mix, &mut base, 3);
        assert_eq!(base, vec![4, 4, 2]);
        assert_eq!(mix[0].len(), 2);
        assert_eq!(mix[1].len(), 3);
    }
}
