//! Notices when your mic isn't being recorded, while there's still time to do
//! something about it. Being quiet is no fault: it speaks up only when the mic
//! can't be reached, or when nothing at all has come from it since the start
//! (muted, or the wrong one), and once a recording for each.

use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It can't be opened, or it was unplugged or turned off.
    Gone,
    /// It's there, but not even its own noise came through.
    Silent,
}

/// Seconds it may be gone: a headset that reconnects isn't worth a word.
const GONE_AFTER: u32 = 10;
/// Seconds without a sound from the start.
const SILENT_AFTER: u32 = 120;
/// A mic's own noise is above this (-74 dB); a muted one is below.
const A_SOUND: f32 = 0.0002;

#[derive(Default)]
pub struct MicWatch {
    gone: u32,
    silent: u32,
    heard: bool,
    said: Vec<Trouble>,
    /// The recording it's about (when that started).
    since: Option<Instant>,
}

impl MicWatch {
    /// Once a second. `recording`: when one that should have the mic in it
    /// started (another start: the next game, looked at afresh). `here`:
    /// the mic is open. `peak`: the loudest it was since the last time.
    /// `worked`: this PC's mic was heard before (not everyone has one).
    pub fn second(&mut self, recording: Option<Instant>, here: bool, peak: f32, worked: bool) -> Option<Trouble> {
        if recording != self.since {
            *self = MicWatch { since: recording, ..Default::default() };
        }
        recording?;
        self.heard |= is_sound(peak);
        self.gone = if here { 0 } else { self.gone + 1 };
        self.silent = if here && !self.heard { self.silent + 1 } else { 0 };
        let now = if self.gone >= GONE_AFTER && worked {
            Trouble::Gone
        } else if self.silent >= SILENT_AFTER {
            Trouble::Silent
        } else {
            return None;
        };
        if self.said.contains(&now) {
            return None;
        }
        self.said.push(now);
        Some(now)
    }
}

/// Whether that's loud enough to be from a working mic.
pub fn is_sound(peak: f32) -> bool {
    peak > A_SOUND
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When it speaks up over `secs` seconds, each as `at` says: (here, peak).
    fn run(w: &mut MicWatch, secs: u32, worked: bool, at: impl Fn(u32) -> (bool, f32)) -> Vec<(u32, Trouble)> {
        let game = Instant::now();
        (1..=secs).filter_map(|s| { let (here, peak) = at(s); w.second(Some(game), here, peak, worked).map(|t| (s, t)) }).collect()
    }

    #[test]
    fn being_quiet_is_fine() {
        // Talked once, then a silent (noise-cancelled) mic for ten minutes.
        assert!(run(&mut MicWatch::default(), 600, true, |s| (true, if s == 100 { 0.1 } else { 0.0 })).is_empty());
        // Only the mic's own noise.
        assert!(run(&mut MicWatch::default(), 600, true, |_| (true, 0.0005)).is_empty());
    }

    #[test]
    fn muted_from_the_start() {
        let mut w = MicWatch::default();
        assert_eq!(run(&mut w, 900, false, |_| (true, 0.0)), [(120, Trouble::Silent)], "once");
        // (Straight from one game into another.)
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert_eq!(run(&mut w, 200, false, |_| (true, 0.0)), [(120, Trouble::Silent)], "again in the next game");
    }

    #[test]
    fn gone() {
        assert_eq!(run(&mut MicWatch::default(), 300, true, |s| (s < 50, 0.1)), [(59, Trouble::Gone)]);
        assert!(run(&mut MicWatch::default(), 300, true, |s| (s % 9 != 0, 0.1)).is_empty(), "back each time");
        assert!(run(&mut MicWatch::default(), 300, false, |_| (false, 0.0)).is_empty(), "never had one");
    }
}
