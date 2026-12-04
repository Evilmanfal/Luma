//! The replay buffer: the last N seconds of encoded video and audio, kept
//! in memory. Saving a clip copies a time range out of it (no re-encoding).

use std::collections::VecDeque;
use std::sync::Arc;

/// 100-nanosecond units, Media Foundation's time base.
pub const SEC: i64 = 10_000_000;

#[derive(Clone)]
pub struct Packet {
    pub data: Arc<[u8]>,
    /// Presentation time since the recorder started (100 ns).
    pub time: i64,
    pub dur: i64,
    /// Video: a keyframe (a clip can start here). Audio: always true.
    pub key: bool,
}

/// One elementary stream (video, system audio or microphone).
#[derive(Default)]
pub struct Track {
    pub packets: VecDeque<Packet>,
    /// The encoder's output media type, serialized so a muxer can be
    /// set up for this stream later (see `mux.rs`).
    pub format: Option<StreamFormat>,
    bytes: usize,
    /// A hard size limit (0 = none). Normally the time limit keeps the track
    /// small; this only matters if the encoder stops sending keyframes, which
    /// would otherwise let the track grow without end.
    pub max_bytes: usize,
    /// The size limit was hit (logged once).
    overflowed: bool,
}

#[derive(Clone, Debug)]
pub enum StreamFormat {
    Video { codec: crate::settings::Codec, width: u32, height: u32, fps: u32, bitrate: u32, seq_header: Vec<u8> },
    Aac { rate: u32, channels: u32, bitrate: u32, user_data: Vec<u8> },
}

impl Track {
    pub fn push(&mut self, p: Packet, keep: i64) {
        // A jump longer than the whole buffer (the PC slept): everything before
        // it is too old for any clip. Kept, the last keyframe before the jump
        // made the next clip span the whole sleep as one frozen picture.
        if self.packets.back().map(|last| p.time - last.time > keep).unwrap_or(false) {
            self.clear();
        }
        self.bytes += p.data.len();
        self.packets.push_back(p);
        let newest = self.packets.back().map(|p| p.time).unwrap_or(0);
        // Drop whole old packets but always keep a keyframe at the front.
        while let Some(front) = self.packets.front() {
            if newest - front.time <= keep {
                break;
            }
            // For video, only drop up to the next keyframe that is still old enough.
            let next_key_ok = self
                .packets
                .iter()
                .skip(1)
                .find(|p| p.key)
                .map(|k| newest - k.time >= keep)
                .unwrap_or(false);
            if !front.key || next_key_ok {
                let p = self.packets.pop_front().unwrap();
                self.bytes -= p.data.len();
            } else {
                break;
            }
        }
        if self.max_bytes > 0 && self.bytes > self.max_bytes {
            self.enforce_size_limit();
        }
    }

    /// Drops the oldest packets, keyframe or not, until the track fits its
    /// size limit, then up to the next keyframe so clips still start on one.
    fn enforce_size_limit(&mut self) {
        if !self.overflowed {
            self.overflowed = true;
            #[cfg(not(test))]
            crate::paths::log(format!(
                "replay buffer hit its {} MB limit (the encoder may not be sending keyframes): dropping old video",
                self.max_bytes / 1_000_000
            ));
        }
        while self.bytes > self.max_bytes && self.packets.len() > 1 {
            let p = self.packets.pop_front().unwrap();
            self.bytes -= p.data.len();
        }
        if self.packets.iter().skip(1).any(|p| p.key) {
            while self.packets.front().map(|p| !p.key).unwrap_or(false) {
                let p = self.packets.pop_front().unwrap();
                self.bytes -= p.data.len();
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn newest_time(&self) -> Option<i64> {
        self.packets.back().map(|p| p.time + p.dur)
    }

    /// Packets in `[from, to)`; video starts at the last keyframe at or before `from`.
    pub fn range(&self, from: i64, to: i64, need_key: bool) -> Vec<Packet> {
        let mut start = None;
        for (i, p) in self.packets.iter().enumerate() {
            if p.time > from {
                break;
            }
            if !need_key || p.key {
                start = Some(i);
            }
        }
        // Nothing usable at or before `from` (the buffer starts after it, or
        // starts on a non-keyframe after the PC woke up): start at the first
        // usable packet, never on a picture that can't be decoded alone.
        let start = start.unwrap_or_else(|| if need_key { self.packets.iter().position(|p| p.key).unwrap_or(0) } else { 0 });
        self.packets.iter().skip(start).take_while(|p| p.time < to).cloned().collect()
    }

    pub fn clear(&mut self) {
        self.packets.clear();
        self.bytes = 0;
    }
}

#[derive(Default)]
pub struct Ring {
    pub video: Track,
    pub system: Track,
    pub mic: Track,
    /// How much to keep (100 ns).
    pub keep: i64,
    /// While a full-length recording runs, every new packet is also sent here
    /// (0 = video, 1 = system audio, 2 = mic).
    pub tap: Option<std::sync::mpsc::Sender<(u8, Packet)>>,
    /// The audio tracks this recording started (system sound, mic): a full
    /// recording waits for these before it lays out its file.
    pub expect_system: bool,
    pub expect_mic: bool,
}

impl Ring {
    pub fn send_tap(&mut self, kind: u8, p: &Packet) {
        if let Some(t) = &self.tap {
            if t.send((kind, p.clone())).is_err() {
                self.tap = None;
            }
        }
    }
}

impl Ring {
    /// `video_bitrate` (bit/s) sets the video track's size limit: twice what
    /// `keep_secs` should hold at that bitrate, and at least 64 MB.
    pub fn new(keep_secs: u32, video_bitrate: u32) -> Self {
        // Keep a little more than asked so a clip can start on a keyframe.
        let secs = keep_secs as usize + 3;
        let mut ring = Ring { keep: secs as i64 * SEC, ..Default::default() };
        ring.video.max_bytes = (2 * secs * video_bitrate as usize / 8).max(64_000_000);
        ring
    }

    /// Changes how much is kept without dropping what's there (a longer
    /// buffer fills up from now on; a shorter one trims on the next packet).
    pub fn resize(&mut self, keep_secs: u32, video_bitrate: u32) {
        let fresh = Ring::new(keep_secs, video_bitrate);
        self.keep = fresh.keep;
        self.video.max_bytes = fresh.video.max_bytes;
    }

    pub fn memory_bytes(&self) -> usize {
        self.video.bytes() + self.system.bytes() + self.mic.bytes()
    }

    pub fn clear(&mut self) {
        self.video.clear();
        self.system.clear();
        self.mic.clear();
    }
}

/// What a saved clip needs: each stream's format plus its packets, with
/// times rebased so the clip starts at 0.
pub struct ClipData {
    pub video: (StreamFormat, Vec<Packet>),
    /// Each audio track with its name ("Game", "Mic", or "All Audio" when the
    /// mic is mixed into the game sound), in the order they're written.
    pub audio: Vec<(StreamFormat, Vec<Packet>, &'static str)>,
    pub duration: i64,
}

impl Ring {
    /// The names written for the system-sound and mic tracks. Players (Luma,
    /// Medal) go by these: without names they guess by position, and Windows
    /// can hand the tracks back in another order. With no mic track, the
    /// system track holds everything (the mic mixed in, or no mic at all).
    pub fn track_names(&self) -> (&'static str, &'static str) {
        if self.mic.format.is_some() { ("Game", "Mic") } else { ("All Audio", "Mic") }
    }

    /// Copies `[from, to)` out of the buffer. `None` if there's no video yet.
    pub fn snapshot(&self, from: i64, to: i64) -> Option<ClipData> {
        let vfmt = self.video.format.clone()?;
        let mut video = self.video.range(from, to, true);
        let t0 = video.first()?.time;
        for p in &mut video {
            p.time -= t0;
        }
        let end = video.last().map(|p| p.time + p.dur).unwrap_or(0);
        let mut audio = Vec::new();
        let names = self.track_names();
        for (track, name) in [(&self.system, names.0), (&self.mic, names.1)] {
            if let Some(fmt) = track.format.clone() {
                let mut packets: Vec<Packet> =
                    track.range(t0, t0 + end, false).into_iter().filter(|p| p.time >= t0).collect();
                for p in &mut packets {
                    p.time -= t0;
                }
                if !packets.is_empty() {
                    audio.push((fmt, packets, name));
                }
            }
        }
        Some(ClipData { video: (vfmt, video), audio, duration: end })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(t: i64, key: bool) -> Packet {
        Packet { data: Arc::from(vec![0u8; 10]), time: t, dur: SEC / 60, key }
    }

    #[test]
    fn keeps_a_keyframe_at_the_front() {
        let mut t = Track::default();
        for i in 0..600 {
            t.push(pkt(i * SEC / 60, i % 60 == 0), 5 * SEC);
        }
        assert!(t.packets.front().unwrap().key);
        let span = t.packets.back().unwrap().time - t.packets.front().unwrap().time;
        assert!(span >= 5 * SEC && span <= 6 * SEC + SEC / 60, "span {span}");
    }

    #[test]
    fn resize_keeps_what_is_buffered() {
        let mut r = Ring::new(30, 25_000_000);
        let push = |r: &mut Ring, from: i64, to: i64| {
            for i in from..to {
                let keep = r.keep;
                r.video.push(pkt(i * SEC / 60, i % 60 == 0), keep);
            }
        };
        // 40 s into a 30 s buffer: about 33 s kept (30 + 3 spare).
        push(&mut r, 0, 40 * 60);
        let span = |r: &Ring| (r.video.packets.back().unwrap().time - r.video.packets.front().unwrap().time) / SEC;
        assert_eq!(span(&r), 33);
        // Growing keeps those 33 s and fills up from there.
        r.resize(120, 25_000_000);
        assert_eq!(span(&r), 33);
        push(&mut r, 40 * 60, 100 * 60);
        // Everything since 7 s: nothing was dropped when it grew.
        assert_eq!(span(&r), 93);
        // Shrinking back trims on the next packet; a 30 s clip still fits.
        r.resize(30, 25_000_000);
        push(&mut r, 100 * 60, 101 * 60);
        assert_eq!(span(&r), 33);
        assert!(r.video.packets.front().unwrap().key);
    }

    #[test]
    fn size_limit_holds_without_keyframes() {
        let mut t = Track { max_bytes: 1_000, ..Default::default() };
        // Only the first packet is a keyframe: the time limit alone can't drop anything.
        for i in 0..600 {
            t.push(pkt(i * SEC / 60, i == 0), 5 * SEC);
        }
        assert!(t.bytes() <= 1_000, "bytes {}", t.bytes());
    }

    #[test]
    fn size_limit_starts_on_a_keyframe() {
        let mut t = Track { max_bytes: 1_000, ..Default::default() };
        for i in 0..600 {
            t.push(pkt(i * SEC / 60, i % 30 == 0), 100 * SEC);
        }
        assert!(t.bytes() <= 1_000, "bytes {}", t.bytes());
        assert!(t.packets.front().unwrap().key);
    }

    #[test]
    fn a_jump_in_time_drops_what_came_before() {
        let mut t = Track::default();
        for i in 0..120 {
            t.push(pkt(i * SEC / 60, i % 60 == 0), 5 * SEC);
        }
        // The PC sleeps for 44 minutes; the first picture after it isn't a keyframe.
        let wake = 44 * 60 * SEC;
        for i in 0..120 {
            t.push(pkt(wake + i * SEC / 60, i % 60 == 30), 5 * SEC);
        }
        assert!(t.packets.iter().all(|p| p.time >= wake));
        // A clip from just after waking starts on the first keyframe after it.
        let r = t.range(wake, wake + 2 * SEC, true);
        assert!(r[0].key && r[0].time >= wake);
    }

    #[test]
    fn range_starts_on_keyframe() {
        let mut t = Track::default();
        for i in 0..600 {
            t.push(pkt(i * SEC / 60, i % 60 == 0), 100 * SEC);
        }
        let r = t.range(3 * SEC + SEC / 2, 5 * SEC, true);
        assert!(r[0].key);
        assert_eq!(r[0].time, 3 * SEC);
    }
}
