//! Clips from both sides of the game's window growing (a small window while
//! it loads, or windowed and then full screen): the smaller video is made to
//! fit the biggest size, so the clip is one file at that size. What was
//! recorded at that size goes in as it is, without losing anything.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::*;

use super::mf::{self, pack};
use super::mux;
use super::ring::{ClipData, Packet, StreamFormat};
use super::video;

/// Makes `clip` one format throughout. `scratch` is where the parts go while
/// they're converted. Only called for clips with a `before`.
pub fn join(clip: ClipData, scratch: &Path) -> Result<ClipData> {
    let ClipData { before, video: last, audio, duration } = clip;
    let StreamFormat::Video { seq_header: header, codec, .. } = &last.0 else { return Err(anyhow!("not a video")) };
    let (format, mut packets) = fit(&before, &last.0, scratch)?;
    let StreamFormat::Video { seq_header, codec: made, .. } = &format else { return Err(anyhow!("not a video")) };
    if made == codec && (seq_header == header || seq_header.is_empty() || header.is_empty()) {
        let start = last.1.first().map(|p| p.time).unwrap_or(i64::MAX);
        packets.retain(|p| p.time < start);
        packets.extend(last.1);
        return Ok(ClipData { before: Vec::new(), video: (last.0, packets), audio, duration });
    }
    // The encoder set itself up another way this time: one file can't hold
    // both, so all of it goes through.
    crate::paths::log("clip of two sizes: converting all of it");
    let target = last.0.clone();
    let mut all = before;
    all.push(last);
    Ok(ClipData { before: Vec::new(), video: fit(&all, &target, scratch)?, audio, duration })
}

/// Converts `parts` to `target`'s size, keeping when each picture is shown.
fn fit(parts: &[(StreamFormat, Vec<Packet>)], target: &StreamFormat, scratch: &Path) -> Result<(StreamFormat, Vec<Packet>)> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut out: Option<(StreamFormat, Vec<Packet>)> = None;
    for (format, packets) in parts {
        let Some(start) = packets.first().map(|p| p.time) else { continue };
        let file = scratch.join(format!("join-{}-{}.mp4", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let moved = packets.iter().cloned().map(|mut p| {
            p.time -= start;
            p
        });
        let r = mux::write_mp4(&file, &ClipData { before: Vec::new(), video: (format.clone(), moved.collect()), audio: Vec::new(), duration: 0 }).and_then(|_| convert(&file, format, target, start));
        let _ = std::fs::remove_file(&file);
        let (format, packets) = r?;
        match &mut out {
            None => out = Some((format, packets)),
            Some((_, all)) => {
                let from = packets.first().map(|p| p.time).unwrap_or(i64::MAX);
                all.retain(|p| p.time < from);
                all.extend(packets);
            }
        }
    }
    out.ok_or_else(|| anyhow!("nothing to convert"))
}

/// Reads `file` back on the graphics card and encodes it at `target`'s size.
fn convert(file: &Path, from: &StreamFormat, target: &StreamFormat, start: i64) -> Result<(StreamFormat, Vec<Packet>)> {
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let StreamFormat::Video { width, height, .. } = *from else { return Err(anyhow!("not a video")) };
    let (reader, gpu, manager) = unsafe { crate::media::gpu_reader(file)? };
    unsafe {
        let t = mf::media_type()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        // As it's decoded: through RGB, Windows takes small videos for old
        // TV ones and shifts their colours.
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
        reader.SetCurrentMediaType(VIDEO, None, &t).context("read the smaller part back")?;
    }
    let picture = gpu.texture(width, height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, false)?;
    let mut next = || -> Result<Option<(ID3D11Texture2D, i64, i64)>> {
        loop {
            let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
            unsafe { reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
            let Some(sample) = sample else {
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                continue;
            };
            unsafe {
                let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast().context("the picture isn't on the graphics card")?;
                let mut tex: Option<ID3D11Texture2D> = None;
                buffer.GetResource(&ID3D11Texture2D::IID, &mut tex as *mut _ as *mut *mut _)?;
                let tex = tex.ok_or_else(|| anyhow!("no picture"))?;
                let area = D3D11_BOX { left: 0, top: 0, front: 0, right: width, bottom: height, back: 1 };
                gpu.context.CopySubresourceRegion(&picture, 0, 0, 0, 0, &tex, buffer.GetSubresourceIndex()?, Some(&area));
                return Ok(Some((picture.clone(), start + time, sample.GetSampleDuration().unwrap_or(0))));
            }
        }
    };
    video::encode_all(&gpu, &manager, target, &mut next)
}
