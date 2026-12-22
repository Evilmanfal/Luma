//! Sound alerts (Medal's "Sound alerts" settings): short sounds for clip
//! saved, bookmark, recording start/stop, auto-clip, screenshot, low disk
//! space and notifications, at the chosen volume, or a custom .wav file for
//! "clip saved". Built-in sounds are generated, no files needed.

use std::sync::Mutex;

use crate::settings::SoundAlerts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    ClipSaved,
    Bookmark,
    SessionStart,
    SessionStop,
    AutoClip,
    Screenshot,
    DiskFull,
    Notification,
}

impl Alert {
    fn enabled(self, s: &SoundAlerts) -> bool {
        s.enabled
            && match self {
                Alert::ClipSaved => s.clip_saved,
                Alert::Bookmark => s.bookmark,
                Alert::SessionStart | Alert::SessionStop => s.session_toggle,
                Alert::AutoClip => s.auto_clip,
                Alert::Screenshot => s.screenshot,
                Alert::DiskFull => s.disk_full,
                Alert::Notification => s.notifications,
            }
    }

    /// Notes (Hz, ms) of the built-in sound.
    fn notes(self) -> &'static [(f32, u32)] {
        match self {
            Alert::ClipSaved => &[(880.0, 70), (1320.0, 110)],
            Alert::Bookmark => &[(988.0, 90)],
            Alert::SessionStart => &[(660.0, 80), (990.0, 120)],
            Alert::SessionStop => &[(990.0, 80), (660.0, 120)],
            Alert::AutoClip => &[(1047.0, 60), (1319.0, 60), (1568.0, 100)],
            Alert::Screenshot => &[(1760.0, 50)],
            Alert::DiskFull => &[(440.0, 180), (330.0, 220)],
            Alert::Notification => &[(1175.0, 70), (1568.0, 90)],
        }
    }
}

/// The WAV being played must stay alive while Windows plays it.
static PLAYING: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

fn synth(notes: &[(f32, u32)], volume: f32) -> Vec<u8> {
    let rate = 44_100u32;
    let mut out = Vec::new();
    for &(hz, ms) in notes {
        let n = (rate * ms / 1000) as usize;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            // Soft attack and decay so it doesn't click.
            let env = (i as f32 / 200.0).min(1.0) * (1.0 - i as f32 / n as f32).powf(1.5);
            let v = (t * hz * std::f32::consts::TAU).sin() * 0.5 + (t * hz * 2.0 * std::f32::consts::TAU).sin() * 0.12;
            out.push((v * env * volume * 0.6 * 32767.0) as i16);
        }
    }
    wav(&out, rate)
}

/// A user's .wav file, with its 16-bit PCM samples scaled by `volume`.
fn custom(path: &str, volume: f32) -> Option<Vec<u8>> {
    // (An alert, not an album: 50 MB is minutes long.)
    if std::fs::metadata(path).ok()?.len() > 50_000_000 {
        return None;
    }
    let mut b = std::fs::read(path).ok()?;
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    // Find the fmt and data chunks.
    let mut i = 12;
    let mut bits = 16u16;
    let mut pcm = true;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        if id == b"fmt " && i + 24 <= b.len() {
            pcm = u16::from_le_bytes([b[i + 8], b[i + 9]]) == 1;
            bits = u16::from_le_bytes([b[i + 22], b[i + 23]]);
        }
        if id == b"data" {
            if pcm && bits == 16 {
                let end = (i + 8 + len).min(b.len());
                for c in b[i + 8..end].chunks_exact_mut(2) {
                    let v = (i16::from_le_bytes([c[0], c[1]]) as f32 * volume) as i16;
                    c.copy_from_slice(&v.to_le_bytes());
                }
            }
            return Some(b);
        }
        i += 8 + len + (len & 1);
    }
    None
}

pub fn play(alert: Alert, s: &SoundAlerts) {
    if !alert.enabled(s) {
        return;
    }
    let volume = (s.volume.min(100) as f32 / 100.0).powf(1.5);
    if volume <= 0.0 {
        return;
    }
    let bytes = if alert == Alert::ClipSaved && !s.custom_sound.is_empty() {
        custom(&s.custom_sound, volume).unwrap_or_else(|| synth(alert.notes(), volume))
    } else {
        synth(alert.notes(), volume)
    };
    // Windows can take seconds to open a slow sound device (some headsets and
    // audio "enhancement" drivers), even for an async sound: that wait used to
    // freeze the whole window when a recording started or stopped.
    let _ = player().send(bytes);
}

/// The thread that plays the alerts, one after another.
fn player() -> &'static std::sync::mpsc::Sender<Vec<u8>> {
    static TX: std::sync::OnceLock<std::sync::mpsc::Sender<Vec<u8>>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("alert sounds".into())
            .spawn(move || {
                use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_PURGE};
                while let Ok(mut bytes) = rx.recv() {
                    // Only the newest of several waiting.
                    while let Ok(b) = rx.try_recv() {
                        bytes = b;
                    }
                    let Ok(mut playing) = PLAYING.lock() else { return };
                    let t = std::time::Instant::now();
                    unsafe {
                        // Stop the previous sound before its memory is replaced.
                        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), SND_PURGE);
                        *playing = bytes;
                        PlaySoundW(playing.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
                    }
                    if t.elapsed().as_millis() > 300 {
                        crate::paths::log(format!("alert sound: the sound device took {} ms to open", t.elapsed().as_millis()));
                    }
                }
            })
            .ok();
        tx
    })
}
