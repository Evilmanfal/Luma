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
use super::mux::{self, media_type_for};
use super::ring::{Packet, Ring, StreamFormat};
use super::mp4;

/// The file being written: by us, or by Windows' writer for anything we don't
/// know. That one does a small job on other threads for every picture and bit
/// of sound, which piles up while a game uses the whole CPU.
enum Out {
    Ours(mp4::Writer),
    Windows(IMFSinkWriter, Vec<u32>),
}

impl Out {
    /// `first`: the first picture, a keyframe.
    fn start(tmp: &Path, video: &StreamFormat, first: &Packet, audio: &[(StreamFormat, &'static str)]) -> Result<Out> {
        let ours = mux::sample(tmp, video, first, audio).and_then(|s| {
            let w = mp4::Writer::start(tmp, video, audio, s)?;
            w.takes(first)?;
            Ok(w)
        });
        match ours {
            Ok(w) => return Ok(Out::Ours(w)),
            Err(e) => crate::paths::log(format!("leaving the recording's file to Windows: {e:#}")),
        }
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            a.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
            let w = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &a).context("create recording file")?;
            let mut streams = Vec::new();
            for f in std::iter::once(video).chain(audio.iter().map(|(f, _)| f)) {
                let t = media_type_for(f)?;
                let s = w.AddStream(&t)?;
                w.SetInputMediaType(s, &t, None)?;
                streams.push(s);
            }
            w.BeginWriting()?;
            Ok(Out::Windows(w, streams))
        }
    }

    /// The next packet of a track (0: the video, then the sounds in order).
    fn push(&mut self, track: usize, p: &Packet) -> Result<()> {
        match self {
            Out::Ours(w) => w.push(track, p),
            Out::Windows(w, streams) => unsafe {
                let s = mf::sample_from_bytes(&p.data, p.time, p.dur)?;
                if track == 0 && p.key {
                    s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                }
                Ok(w.WriteSample(streams[track], &s)?)
            },
        }
    }

    fn finish(self, tmp: &Path, audio: &[(StreamFormat, &'static str)]) -> Result<()> {
        match self {
            Out::Ours(w) => w.finish().context("finish recording file"),
            Out::Windows(w, _) => {
                unsafe { w.Finalize() }.context("finish recording file")?;
                // (In the order they were added.)
                let names: Vec<&str> = audio.iter().map(|(_, n)| *n).collect();
                if let Err(e) = mux::name_audio_tracks(tmp, &names) {
                    crate::paths::log(format!("couldn't name the audio tracks: {e:#}"));
                }
                Ok(())
            }
        }
    }
}

/// Writes packets from the ring's tap until the channel closes.
/// Returns the finished file's path and its length in seconds.
/// A full recording stopped before its first picture with sound.
pub const CANCELLED: &str = "stopped before it started";

pub fn write(path: PathBuf, ring: Arc<Mutex<Ring>>, rx: Receiver<(u8, Packet)>, started: impl FnOnce()) -> Result<(PathBuf, f64)> {
    let mut started = Some(started);
    mf::init_thread();
    // Formats are known once each encoder has produced something.
    let mut formats = None;
    // (Stopped again already?)
    let stopped = |r: &Ring| r.tap.is_none();
    for _ in 0..200 {
        {
            let r = ring.lock();
            if stopped(&r) {
                return Err(anyhow!(CANCELLED));
            }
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
        if stopped(&r) {
            return Err(anyhow!(CANCELLED));
        }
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
    // Both mixed first: most players only play a file's first sound track.
    let audio: Vec<(u8, (StreamFormat, &'static str))> =
        [(3, all, "All Audio"), (1, sf.clone(), names.0), (2, mf_.clone(), names.1)].into_iter().filter_map(|(kind, f, name)| Some((kind, (f?, name)))).collect();
    let (kinds, audio): (Vec<u8>, Vec<_>) = audio.into_iter().unzip();
    let mut out: Option<Out> = None;
    {
        let mut t0: Option<i64> = None;
        // When each audio track first delivered sound, and the first video seen.
        let (mut first_sys, mut first_mic, mut first_video): (Option<i64>, Option<i64>, Option<i64>) = (None, None, None);
        // Sound that arrived before the start was chosen (it may belong just after it),
        // and packets waiting to be written.
        let mut early: Vec<(u8, Packet)> = Vec::new();
        let mut pending: std::collections::VecDeque<(u8, Packet)> = Default::default();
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
                        let sound_from = [sf.as_ref().map(|_| first_sys), mf_.as_ref().map(|_| first_mic)].into_iter().flatten().collect::<Option<Vec<i64>>>().map(|v| v.into_iter().max().unwrap_or(0));
                        let gave_up = p.time - first > 10 * 10_000_000;
                        let ready = match sound_from {
                            Some(from) => p.time >= from,
                            None => gave_up,
                        };
                        if p.key && ready {
                            t0 = Some(p.time);
                            // The file is laid out with the first picture.
                            out = Some(Out::start(&tmp, &vf, &p, &audio)?);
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
            let Some(track) = (if kind == 0 { Some(0) } else { kinds.iter().position(|k| *k == kind).map(|i| i + 1) }) else { continue };
            let Some(out) = &mut out else { continue };
            if let Err(e) = out.push(track, &Packet { time: t, ..p.clone() }) {
                // What's recorded so far is worth keeping.
                crate::paths::log(format!("the full recording ends here: {e:#}"));
                break;
            }
            last_time = last_time.max(t + p.dur);
        }
        let stopped = std::time::Instant::now();
        if t0.is_none() {
            // Never started: no file.
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow!(CANCELLED));
        }
        let _hurry = mf::Hurry::start();
        if let Some(out) = out {
            out.finish(&tmp, &audio)?;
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

/// `dir/<game>/<name>.<ext>`, adding " (2)" etc. if it exists, or was given
/// out before: that one's file may only be on its way (two in one second).
pub fn unique_path(dir: &Path, game: &str, name: &str, ext: &str) -> PathBuf {
    static GIVEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let mut given = GIVEN.lock();
    let folder = dir.join(crate::paths::sanitize(game));
    let mut p = folder.join(format!("{name}.{ext}"));
    let mut n = 2;
    while p.exists() || given.contains(&p) {
        p = folder.join(format!("{name} ({n}).{ext}"));
        n += 1;
    }
    // (Names have the time in them: only the latest can come up again.)
    if given.len() >= 32 {
        given.remove(0);
    }
    given.push(p.clone());
    p
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_in_one_second() {
        let dir = std::env::temp_dir().join("luma-none");
        let a = super::unique_path(&dir, "G", "same time", "mp4");
        let b = super::unique_path(&dir, "G", "same time", "mp4");
        assert!(a != b && b.ends_with("same time (2).mp4"), "{b:?}");
        // The parts they're written to are each their own too.
        assert_ne!(a.with_extension("part.mp4"), b.with_extension("part.mp4"));
    }

    #[test]
    fn names() {
        let n = super::file_name("{game} - {event}", "VALORANT", "Ace");
        assert!(n.starts_with("VALORANT - Ace "), "{n}");
        assert!(!super::file_name("", "X", "").is_empty());
    }
}
