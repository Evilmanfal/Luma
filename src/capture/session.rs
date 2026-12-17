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
/// A full recording stopped before its first picture with sound.
pub const CANCELLED: &str = "stopped before it started";

pub fn write(path: PathBuf, ring: Arc<Mutex<Ring>>, rx: Receiver<(u8, Packet)>, started: impl FnOnce()) -> Result<(PathBuf, f64)> {
    let mut started = Some(started);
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
    // opening (a Bluetooth headset can take seconds): a track missing here
    // would be left out of the whole file. Wait for the tracks this recording
    // started, up to 10 s (what's recorded meanwhile waits in the channel).
    let (want_sys, want_mic) = {
        let r = ring.lock();
        (r.expect_system, r.expect_mic)
    };
    for _ in 0..200 {
        if (sf.is_some() || !want_sys) && (mf_.is_some() || !want_mic) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        let r = ring.lock();
        sf = sf.or_else(|| r.system.format.clone());
        mf_ = mf_.or_else(|| r.mic.format.clone());
    }
    let (names, all) = {
        let r = ring.lock();
        (r.track_names(), r.all.format.clone())
    };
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
        // Both mixed first: most players only play a file's first sound track.
        let all_s = match &all {
            Some(f) => Some(add(f, Some("All Audio"))?),
            None => None,
        };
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
        // When each audio track first delivered sound, and the first video seen.
        let (mut first_sys, mut first_mic, mut first_video): (Option<i64>, Option<i64>, Option<i64>) = (None, None, None);
        // Sound that arrived before the start was chosen (it may belong just after it),
        // and packets waiting to be written.
        let mut early: Vec<(u8, super::ring::Packet)> = Vec::new();
        let mut pending: std::collections::VecDeque<(u8, super::ring::Packet)> = Default::default();
        loop {
            let (kind, p) = match pending.pop_front() {
                Some(x) => x,
                None => match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(x) => x,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            // Start on a video keyframe, once every audio track is capturing.
            // Started with the recording itself, a sound device can take a few
            // seconds to wake up (Bluetooth headsets especially): starting at
            // the first picture left the file's start silent (and played that
            // way in Luma, while some players shift the sound to 0:00 and put
            // it out of sync). A device that never delivers is waited for at
            // most 10 s.
            if t0.is_none() {
                match kind {
                    1..=3 => {
                        match kind {
                            1 => drop(first_sys.get_or_insert(p.time)),
                            2 => drop(first_mic.get_or_insert(p.time)),
                            _ => {}
                        }
                        // Keep the last few seconds of it.
                        let newest = p.time;
                        early.push((kind, p));
                        early.retain(|(_, e)| newest - e.time < 3 * 10_000_000);
                        continue;
                    }
                    _ => {
                        let first = *first_video.get_or_insert(p.time);
                        let sound_from = [ss.map(|_| first_sys), ms.map(|_| first_mic)].into_iter().flatten().collect::<Option<Vec<i64>>>().map(|v| v.into_iter().max().unwrap_or(0));
                        let gave_up = p.time - first > 10 * 10_000_000;
                        let ready = match sound_from {
                            Some(from) => p.time >= from,
                            None => gave_up,
                        };
                        if p.key && ready {
                            t0 = Some(p.time);
                            // Now it's really recording: tell Luma (start sound, timer).
                            if let Some(f) = started.take() {
                                f();
                            }
                            // The early sound from the start on goes in too.
                            pending.extend(early.drain(..));
                        }
                    }
                }
                if t0.is_none() {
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
                2 => ms,
                _ => all_s,
            };
            let Some(stream) = stream else { continue };
            let s = mf::sample_from_bytes(&p.data, t, p.dur)?;
            if kind == 0 && p.key {
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            w.WriteSample(stream, &s)?;
            last_time = last_time.max(t + p.dur);
        }
        let stopped = std::time::Instant::now();
        if t0.is_none() {
            // Never started: no file.
            drop(w);
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow!(CANCELLED));
        }
        let _hurry = mf::Hurry::start();
        w.Finalize().context("finish recording file")?;
        // Name the audio tracks (in the order they were added).
        let added: Vec<&str> = [all_s.map(|_| "All Audio"), ss.map(|_| names.0), ms.map(|_| names.1)].into_iter().flatten().collect();
        if let Err(e) = super::mux::name_audio_tracks(&tmp, &added) {
            crate::paths::log(format!("couldn't name the audio tracks: {e:#}"));
        }
        crate::paths::log(format!("full recording saved in {:.2} s", stopped.elapsed().as_secs_f64()));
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
