//! Writes a slice of the replay buffer to an MP4 file without re-encoding
//! (Media Foundation sink writer in pass-through mode).

use std::path::Path;

use anyhow::{Context, Result};
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

use super::mf::{self, pack};
use super::ring::{ClipData, StreamFormat};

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

/// Writes `clip` to `path` (MP4). The first audio track is system sound,
/// the second the microphone.
pub fn write_mp4(path: &Path, clip: &ClipData) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("part.mp4");
    unsafe {
        let attrs = {
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            a.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
            a
        };
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &attrs).context("create MP4 writer")?;
        let vt = media_type_for(&clip.video.0)?;
        let vs = writer.AddStream(&vt).context("add video stream")?;
        writer.SetInputMediaType(vs, &vt, None)?;
        let mut audio_streams = Vec::new();
        for (fmt, _) in &clip.audio {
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
    std::fs::rename(&tmp, path)?;
    Ok(())
}
