//! Writes a slice of the replay buffer to an MP4 file without re-encoding.

use std::path::Path;

use anyhow::{Context, Result};
use windows::core::{Interface, HSTRING};
use windows::Win32::Media::MediaFoundation::*;

use super::mf::{self, pack};
use super::ring::{ClipData, Data, Packet, StreamFormat, SEC};

pub fn media_type_for(fmt: &StreamFormat) -> Result<IMFMediaType> {
    let t = mf::media_type()?;
    unsafe {
        match fmt {
            StreamFormat::Video { codec, width, height, fps, bitrate, seq_header } => {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, &super::video::subtype(*codec))?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pack(*width, *height))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pack(*fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_AVG_BITRATE, *bitrate)?;
                if !seq_header.is_empty() {
                    t.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, seq_header)?;
                }
            }
            StreamFormat::Aac { rate, channels, bitrate, user_data } => {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, *rate)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, *channels)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate / 8)?;
                t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
                if !user_data.is_empty() {
                    t.SetBlob(&MF_MT_USER_DATA, user_data)?;
                }
            }
        }
    }
    Ok(t)
}

/// Writes `clip` to `path` (MP4), its audio tracks in the order it has them.
pub fn write_mp4(path: &Path, clip: &ClipData) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("part.mp4");
    let _hurry = mf::Hurry::start();
    let t = std::time::Instant::now();
    if let Err(e) = write_directly(&tmp, clip) {
        // Something it doesn't know: Windows' writer takes longer, but any of it.
        crate::paths::log(format!("leaving the clip's file to Windows: {e:#}"));
        write_by_windows(&tmp, clip)?;
    }
    std::fs::rename(&tmp, path)?;
    if std::env::var_os("LUMA_PERF").is_some() {
        crate::paths::log(format!("perf save: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
    }
    Ok(())
}

/// Writes the file ourselves (see `mp4`).
fn write_directly(tmp: &Path, clip: &ClipData) -> Result<()> {
    let first = clip.video.1.first().context("no pictures")?;
    let audio: Vec<_> = clip.audio.iter().map(|(f, _, n)| (f.clone(), *n)).collect();
    super::mp4::write(tmp, clip, sample(tmp, &clip.video.0, first, &audio)?)
}

/// Windows' writer's descriptions of these tracks: the file it makes of the
/// first picture (a keyframe) and a bit of sound each. Beside `path`, for a
/// moment. Cached by `(video, audio)` formats to skip MF startup on every clip.
pub fn sample(path: &Path, video: &StreamFormat, first: &Packet, audio: &[(StreamFormat, &'static str)]) -> Result<Vec<u8>> {
    use parking_lot::Mutex;
    type SampleCache = Mutex<Vec<(StreamFormat, Vec<StreamFormat>, Vec<u8>)>>;
    static CACHE: std::sync::OnceLock<SampleCache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let audio_fmts: Vec<StreamFormat> = audio.iter().map(|(f, _)| f.clone()).collect();
    if let Some((_, _, bytes)) = cache.lock().iter().find(|(v, a, _)| v == video && a == &audio_fmts) {
        return Ok(bytes.clone());
    }
    let twice = |p: &Packet| (0..2).map(|i| Packet { time: i * p.dur.max(1), ..p.clone() }).collect::<Vec<_>>();
    // (What's in it doesn't matter: sound is described by its format.)
    let sound = Packet { data: Data::copy_from(&[0x21, 0x10, 4, 0x60, 0x8c, 0x1c]), time: 0, dur: SEC * 1024 / 48_000, key: true };
    let moment = ClipData {
        before: Vec::new(),
        video: (video.clone(), twice(first)),
        audio: audio.iter().map(|(f, n)| (f.clone(), twice(&sound), *n)).collect(),
        duration: 0,
    };
    // (Ends in ".part.mp4": the clips folder's scan leaves those alone.)
    let file = path.with_extension("sample.part.mp4");
    let sample = write_by_windows_inner(&file, &moment, false).and_then(|_| Ok(std::fs::read(&file)?));
    let _ = std::fs::remove_file(&file);
    if let Ok(ref bytes) = sample {
        let mut g = cache.lock();
        if g.len() >= 8 {
            g.remove(0);
        }
        g.push((video.clone(), audio_fmts, bytes.clone()));
    }
    sample
}

/// Writes `clip` to `tmp` with Media Foundation's sink writer, in pass-through.
pub fn write_by_windows(tmp: &Path, clip: &ClipData) -> Result<()> {
    write_by_windows_inner(tmp, clip, true)
}

fn write_by_windows_inner(tmp: &Path, clip: &ClipData, name_tracks: bool) -> Result<()> {
    unsafe {
        let attrs = {
            let mut a = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            a.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
            // Else it holds up whoever writes to it, and the less a clip has in
            // it (menus, a still picture) the longer: 2.5 s for a 8 MB one.
            // (Nothing to hold up for: all of the clip is in memory already.)
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            a
        };
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &attrs).context("create MP4 writer")?;
        let vt = media_type_for(&clip.video.0)?;
        let vs = writer.AddStream(&vt).context("add video stream")?;
        writer.SetInputMediaType(vs, &vt, None)?;
        let mut audio_streams = Vec::new();
        for (fmt, _, _) in &clip.audio {
            let at = media_type_for(fmt)?;
            let s = writer.AddStream(&at).context("add audio stream")?;
            writer.SetInputMediaType(s, &at, None)?;
            audio_streams.push(s);
        }
        writer.BeginWriting()?;
        // Interleave by time so the file plays smoothly while streaming.
        let mut cursors = vec![0usize; 1 + clip.audio.len()];
        loop {
            let mut best: Option<(usize, i64)> = None;
            for (k, c) in cursors.iter().enumerate() {
                let list = if k == 0 { &clip.video.1 } else { &clip.audio[k - 1].1 };
                if let Some(p) = list.get(*c) {
                    if best.map(|(_, t)| p.time < t).unwrap_or(true) {
                        best = Some((k, p.time));
                    }
                }
            }
            let Some((k, _)) = best else { break };
            let (list, stream) = if k == 0 { (&clip.video.1, vs) } else { (&clip.audio[k - 1].1, audio_streams[k - 1]) };
            let p = &list[cursors[k]];
            cursors[k] += 1;
            let s = mf::sample_from_bytes(&p.data, p.time.max(0), p.dur)?;
            if k == 0 && p.key {
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            writer.WriteSample(stream, &s)?;
        }
        writer.Finalize().context("finish MP4")?;
    }
    if name_tracks {
        let names: Vec<&str> = clip.audio.iter().map(|(_, _, n)| *n).collect();
        if let Err(e) = name_audio_tracks(tmp, &names) {
            crate::paths::log(format!("couldn't name the audio tracks: {e:#}"));
        }
    }
    Ok(())
}

/// A clip's packets read back out of its file, as the buffer had them (for
/// `--mux-bench`).
pub fn read_mp4(path: &Path) -> Result<ClipData> {
    let mut streams = Vec::new();
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        for i in 0.. {
            let Ok(t) = r.GetNativeMediaType(i, 0) else { break };
            let blob = |k| mf::blob(&t.cast().unwrap(), k).unwrap_or_default();
            let num = |k| t.GetUINT32(k).unwrap_or(0);
            let pair = |k| t.GetUINT64(k).map(|v| ((v >> 32) as u32, v as u32)).unwrap_or((0, 1));
            let format = if t.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Video {
                use crate::settings::Codec::*;
                let sub = t.GetGUID(&MF_MT_SUBTYPE)?;
                let codec = if sub == MFVideoFormat_AV1 { Av1 } else if sub == MFVideoFormat_H264 { H264 } else { Hevc };
                let ((width, height), (n, d)) = (pair(&MF_MT_FRAME_SIZE), pair(&MF_MT_FRAME_RATE));
                StreamFormat::Video { codec, width, height, fps: (n as f64 / d.max(1) as f64).round() as u32, bitrate: num(&MF_MT_AVG_BITRATE), seq_header: blob(&MF_MT_MPEG_SEQUENCE_HEADER) }
            } else {
                StreamFormat::Aac { rate: num(&MF_MT_AUDIO_SAMPLES_PER_SECOND), channels: num(&MF_MT_AUDIO_NUM_CHANNELS), bitrate: num(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND) * 8, user_data: blob(&MF_MT_USER_DATA) }
            };
            // A reader each: one for all would hold the others' packets meanwhile.
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
            r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            r.SetStreamSelection(i, true)?;
            let mut packets = Vec::new();
            loop {
                let (mut flags, mut time, mut s) = (0u32, 0i64, None);
                r.ReadSample(i, 0, None, Some(&mut flags), Some(&mut time), Some(&mut s))?;
                if let Some(s) = s {
                    let key = s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1;
                    packets.push(Packet { data: mf::sample_data(&s)?, time, dur: s.GetSampleDuration().unwrap_or(0), key });
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
            streams.push((format, packets));
        }
    }
    let at = streams.iter().position(|(f, _)| matches!(f, StreamFormat::Video { .. })).context("no video")?;
    let video: (StreamFormat, Vec<Packet>) = streams.remove(at);
    let duration = video.1.last().map(|p| p.time + p.dur).unwrap_or(0);
    let names: &[&'static str] = if streams.len() == 2 { &["Game", "Mic"] } else { &["All Audio", "Game", "Mic"] };
    Ok(ClipData { before: Vec::new(), video, audio: streams.into_iter().zip(names).map(|((f, p), n)| (f, p, *n)).collect(), duration })
}

/// Names the audio tracks of a finished MP4 (`names` in the order the tracks
/// were added), the way Medal's files do: a `udta/name` box in each track.
/// Windows' MP4 writer can't write these, and without them players (Luma,
/// Medal) guess which track is which by position, and Windows can hand the
/// tracks back in another order. Also turns off the tracks other apps
/// shouldn't play (see `mp4::plays`). Only rewrites the track index (`moov`),
/// and only when it's at the end of the file, where Windows' writer puts it.
pub fn name_audio_tracks(path: &Path, names: &[&str]) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    if names.is_empty() {
        return Ok(());
    }
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    // Find the top-level moov box.
    let mut off = 0u64;
    let mut moov = None;
    while off + 8 <= len {
        f.seek(SeekFrom::Start(off))?;
        let mut h = [0u8; 8];
        f.read_exact(&mut h)?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        if size == 1 {
            let mut big = [0u8; 8];
            f.read_exact(&mut big)?;
            size = u64::from_be_bytes(big);
        } else if size == 0 {
            size = len - off;
        }
        if size < 8 {
            break;
        }
        if &h[4..8] == b"moov" {
            moov = Some((off, size));
        }
        off += size;
    }
    let Some((moov_at, moov_size)) = moov else { return Ok(()) };
    if moov_at + moov_size != len || moov_size > 64 << 20 {
        return Ok(()); // not at the end (or odd): leave the file alone
    }
    let mut buf = vec![0u8; moov_size as usize];
    f.seek(SeekFrom::Start(moov_at))?;
    f.read_exact(&mut buf)?;
    // The boxes directly inside buf[start..end]: (type, offset, size).
    fn children(buf: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
        let mut out = Vec::new();
        let mut o = start;
        while o + 8 <= end {
            let size = u32::from_be_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]) as usize;
            if size < 8 || o + size > end {
                break;
            }
            out.push(([buf[o + 4], buf[o + 5], buf[o + 6], buf[o + 7]], o, size));
            o += size;
        }
        out
    }
    let is_audio = |t_off: usize, t_size: usize| -> bool {
        children(&buf, t_off + 8, t_off + t_size).iter().filter(|c| &c.0 == b"mdia").any(|m| {
            children(&buf, m.1 + 8, m.1 + m.2).iter().any(|c| &c.0 == b"hdlr" && c.2 >= 20 && &buf[c.1 + 16..c.1 + 20] == b"soun")
        })
    };
    let mut out: Vec<u8> = Vec::with_capacity(buf.len() + names.len() * 64);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(b"moov");
    let mut k = 0;
    for (typ, o, size) in children(&buf, 8, buf.len()) {
        let name = (&typ == b"trak" && is_audio(o, size)).then(|| {
            k += 1;
            names.get(k - 1).copied()
        });
        match name.flatten() {
            Some(n) => {
                let mut trak = buf[o..o + size].to_vec();
                if let Some(tkhd) = children(&trak, 8, size).into_iter().find(|c| &c.0 == b"tkhd") {
                    super::mp4::set_enabled(&mut trak[tkhd.1 + 8..tkhd.1 + tkhd.2], super::mp4::plays(names, n));
                }
                let n = n.as_bytes();
                let name_box = 8 + n.len();
                let udta = 8 + name_box;
                out.extend_from_slice(&((size + udta) as u32).to_be_bytes());
                out.extend_from_slice(&trak[4..]);
                out.extend_from_slice(&(udta as u32).to_be_bytes());
                out.extend_from_slice(b"udta");
                out.extend_from_slice(&(name_box as u32).to_be_bytes());
                out.extend_from_slice(b"name");
                out.extend_from_slice(n);
            }
            None => out.extend_from_slice(&buf[o..o + size]),
        }
    }
    if k == 0 {
        return Ok(());
    }
    let total = out.len() as u32;
    out[0..4].copy_from_slice(&total.to_be_bytes());
    super::mp4::favor_playing_audio(&mut out);
    let mut put = |index: &[u8]| -> std::io::Result<()> {
        f.seek(SeekFrom::Start(moov_at))?;
        f.write_all(index)?;
        f.set_len(moov_at + index.len() as u64)
    };
    if let Err(e) = put(&out) {
        // (A full disk, say.) The file plays without the names, not without its index.
        put(&buf).context("put the index back")?;
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long recording, over 4 GB: LUMA_TEST_CLIP over and over, as
    /// LUMA_TEST_OUT (`cargo test big_file -- --ignored`).
    #[test]
    #[ignore]
    fn big_file() {
        mf::init_thread();
        let path = |v: &str| std::path::PathBuf::from(std::env::var(v).unwrap());
        let (clip, out) = (read_mp4(&path("LUMA_TEST_CLIP")).unwrap(), path("LUMA_TEST_OUT"));
        let audio: Vec<_> = clip.audio.iter().map(|(f, _, n)| (f.clone(), *n)).collect();
        let sample = sample(&out, &clip.video.0, &clip.video.1[0], &audio).unwrap();
        let mut w = super::super::mp4::Writer::start(&out, &clip.video.0, &audio, sample).unwrap();
        let mut bytes = 0;
        let mut at = 0;
        while bytes < 5_500_000_000u64 {
            for (k, p) in std::iter::once(&clip.video.1).chain(clip.audio.iter().map(|a| &a.1)).enumerate() {
                for p in p.iter().take_while(|p| p.time < clip.duration) {
                    bytes += p.data.len() as u64;
                    w.push(k, &Packet { time: p.time + at, ..p.clone() }).unwrap();
                }
            }
            at += clip.duration;
        }
        let t = std::time::Instant::now();
        w.finish().unwrap();
        println!("{:.1} GB, {:.0} min, finished in {:.2} s", bytes as f64 / 1e9, at as f64 / SEC as f64 / 60., t.elapsed().as_secs_f64());
    }
}
