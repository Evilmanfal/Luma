//! Full-length recording (Medal's "screen recording" / segment toggle):
//! while it runs, every encoded packet is also written straight to an MP4,
//! with no length limit. The replay buffer keeps running alongside it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

use super::mf;
use super::mux::media_type_for;
use super::ring::{Packet, Ring};

/// Writes packets from the ring's tap until the channel closes.
/// Returns the finished file's path and its length in seconds.
pub fn write(path: PathBuf, ring: Arc<Mutex<Ring>>, rx: Receiver<(u8, Packet)>) -> Result<(PathBuf, f64)> {
    mf::init_thread();
    // Formats are known once each encoder has produced something.
    let mut formats = None;
    for _ in 0..200 {
        {
            let r = ring.lock();
            if let Some(v) = r.video.format.clone() {
                formats = Some((v, r.system.format.clone(), r.mic.format.clone()));
            }
        }
        if formats.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (vf, mut sf, mut mf_) = formats.ok_or_else(|| anyhow!("recording hasn't started yet"))?;
    // Started together with the recording, the sound devices can still be
    // opening: a track missing here would be left out of the whole file. Give
    // them a moment (what's recorded meanwhile waits in the channel).
    for _ in 0..40 {
        if sf.is_some() && mf_.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        let r = ring.lock();
        sf = sf.or_else(|| r.system.format.clone());
        mf_ = mf_.or_else(|| r.mic.format.clone());
    }
    let names = ring.lock().track_names();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("part.mp4");
    let mut last_time = 0i64;
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        a.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &a).context("create recording file")?;
        let add = |f: &super::ring::StreamFormat, name: Option<&str>| -> Result<u32> {
            let t = media_type_for(f)?;
            let _ = name; // (named after writing: see mux::name_audio_tracks)
            let s = w.AddStream(&t)?;
            w.SetInputMediaType(s, &t, None)?;
            Ok(s)
        };
        let vs = add(&vf, None)?;
        let ss = match &sf {
            Some(f) => Some(add(f, Some(names.0))?),
            None => None,
        };
        let ms = match &mf_ {
            Some(f) => Some(add(f, Some(names.1))?),
            None => None,
        };
        w.BeginWriting()?;
        let mut t0: Option<i64> = None;
        loop {
            let (kind, p) = match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(x) => x,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // Start on a video keyframe.
            if t0.is_none() {
                if kind == 0 && p.key {
                    t0 = Some(p.time);
                } else {
                    continue;
                }
            }
            let t = p.time - t0.unwrap();
            if t < 0 {
                continue;
            }
            let stream = match kind {
                0 => Some(vs),
                1 => ss,
                _ => ms,
            };
            let Some(stream) = stream else { continue };
            let s = mf::sample_from_bytes(&p.data, t, p.dur)?;
            if kind == 0 && p.key {
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            w.WriteSample(stream, &s)?;
            last_time = last_time.max(t + p.dur);
        }
        w.Finalize().context("finish recording file")?;
        // Name the audio tracks (in the order they were added).
        let added: Vec<&str> = [ss.map(|_| names.0), ms.map(|_| names.1)].into_iter().flatten().collect();
        if let Err(e) = super::mux::name_audio_tracks(&tmp, &added) {
            crate::paths::log(format!("couldn't name the audio tracks: {e:#}"));
        }
    }
    std::fs::rename(&tmp, &path)?;
    Ok((path, last_time as f64 / 1e7))
}

/// Builds a file name from the Storage "file name" pattern.
/// Tokens: {game} {date} {time} {event}.
pub fn file_name(pattern: &str, game: &str, event: &str) -> String {
    let t = super::local_time();
    let date = format!("{:04}-{:02}-{:02}", t.0, t.1, t.2);
    let time = format!("{:02}-{:02}-{:02}", t.3, t.4, t.5);
    let p = if pattern.trim().is_empty() { "{game} {date} {time}" } else { pattern };
    let mut name = p.replace("{game}", game).replace("{date}", &date).replace("{time}", &time).replace("{event}", event);
    // Always unique and never empty.
    if !p.contains("{time}") {
        name.push_str(&format!(" {time}"));
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::paths::sanitize(&name)
}

/// `dir/<game>/<name>.<ext>`, adding " (2)" etc. if it exists.
pub fn unique_path(dir: &Path, game: &str, name: &str, ext: &str) -> PathBuf {
    let folder = dir.join(crate::paths::sanitize(game));
    let mut p = folder.join(format!("{name}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = folder.join(format!("{name} ({n}).{ext}"));
        n += 1;
    }
    p
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        let n = super::file_name("{game} - {event}", "VALORANT", "Ace");
        assert!(n.starts_with("VALORANT - Ace "), "{n}");
        assert!(!super::file_name("", "X", "").is_empty());
    }
}
