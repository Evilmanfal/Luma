//! The replay buffer: the last N seconds of encoded video and audio, kept
//! in memory. Saving a clip copies a time range out of it (no re-encoding).

use std::collections::VecDeque;

pub use super::heap::Data;

/// 100-nanosecond units, Media Foundation's time base.
pub const SEC: i64 = 10_000_000;

#[derive(Clone)]
pub struct Packet {
    /// On the packet heap (see `heap.rs`), not the process heap.
    pub data: Data,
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

#[derive(Clone, Debug, PartialEq, Eq)]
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
        self.drop_old(newest, keep);
        if self.max_bytes > 0 && self.bytes > self.max_bytes {
            self.enforce_size_limit();
        }
    }

    /// Drops what's more than `keep` older than `newest`.
    fn drop_old(&mut self, newest: i64, keep: i64) {
        // Drop whole old packets but always keep a keyframe at the front.
        while let Some(front) = self.packets.front() {
            if newest - front.time <= keep {
                break;
            }
            // For video, only drop up to the next keyframe that is still old enough.
            // (Only looked for when the front is a keyframe: a scan per packet.)
            let droppable = !front.key || self.packets.iter().skip(1).find(|p| p.key).map(|k| newest - k.time >= keep).unwrap_or(false);
            if droppable {
                let p = self.packets.pop_front().unwrap();
                self.bytes -= p.data.len();
            } else {
                break;
            }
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

/// The packets' bytes, moved out to a file while the buffer is on hold for
/// long. The file goes with it.
pub struct Parked {
    path: std::path::PathBuf,
    /// Each packet's size, in the order they're in the file: video, system, mic, both.
    lens: Vec<usize>,
}

impl Drop for Parked {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A different number for every buffer, so a file made from one that has
/// been emptied since is never taken for the new one's.
fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Default)]
pub struct Ring {
    pub video: Track,
    /// Video from before the recording grew with the game's window, smaller:
    /// oldest first, each in its own format (see `retire_video`).
    older: Vec<Track>,
    /// `join::catch_up` is making `older` fit.
    converting: bool,
    pub system: Track,
    pub mic: Track,
    /// The two mixed, for players that only play a file's first sound track.
    pub all: Track,
    /// How much to keep (100 ns).
    pub keep: i64,
    /// While a full-length recording runs, every new packet is also sent here
    /// (kinds as for `add`).
    pub tap: Option<std::sync::mpsc::Sender<(u8, Packet)>>,
    /// The audio tracks this recording started (system sound, mic): a full
    /// recording waits for these before it lays out its file.
    pub expect_system: bool,
    pub expect_mic: bool,
    /// On hold (the game is away): nothing is added, so nothing is pushed
    /// out either. See `hold`.
    held: bool,
    /// Off hold again, until the first picture that can follow on.
    resuming: bool,
    /// Sound from before this moment isn't added (it's from the time away).
    resumed_at: i64,
    /// How far the packets have been moved on in all, to close such gaps.
    pub shifted: i64,
    id: u64,
    parked: Option<Parked>,
}

/// Some of the older video, for `join::catch_up`.
pub struct Piece {
    pub format: StreamFormat,
    pub packets: Vec<Packet>,
    /// What it has to become.
    pub target: StreamFormat,
    end: i64,
    id: u64,
    shifted: i64,
}

pub enum Next {
    Piece(Piece),
    /// Not now (on hold, or the new encoder has given nothing yet).
    Wait,
    Done,
}

/// Moves the bytes of a buffer on hold to a file in `dir`, freeing their
/// memory (times and keyframes stay). Writes without keeping the buffer locked.
pub fn park(ring: &parking_lot::Mutex<Ring>, dir: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let (id, data) = {
        let r = ring.lock();
        if !r.held || r.parked.is_some() {
            return Ok(());
        }
        (r.id, r.packets().map(|p| p.data.clone()).collect::<Vec<_>>())
    };
    std::fs::create_dir_all(dir)?;
    let parked = Parked { path: dir.join(format!("buffer-{}-{id}.tmp", std::process::id())), lens: data.iter().map(|d| d.len()).collect() };
    let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&parked.path)?);
    for d in &data {
        f.write_all(d)?;
    }
    f.into_inner().map_err(|e| e.into_error())?;
    let mut r = ring.lock();
    let r = &mut *r;
    // (Only if it's still just what was written: the same packets, in the same
    // order. Else the file's bytes would go back to the wrong ones.)
    let same = r.packets().map(|p| p.data.as_ptr()).eq(data.iter().map(|d| d.as_ptr()));
    if r.id == id && r.held && same {
        let none = Data::copy_from(&[]);
        for t in r.tracks_mut() {
            t.packets.iter_mut().for_each(|p| p.data = none.clone());
            t.bytes = 0;
        }
        r.parked = Some(parked);
    }
    Ok(())
}

/// Brings a parked buffer's bytes back. If the file can't be read, the
/// buffer is emptied: it starts over, as if nothing had been kept.
pub fn unpark(ring: &parking_lot::Mutex<Ring>) -> std::io::Result<()> {
    let (id, path, lens) = {
        let r = ring.lock();
        let Some(p) = &r.parked else { return Ok(()) };
        (r.id, p.path.clone(), p.lens.clone())
    };
    let data: std::io::Result<Vec<Data>> = (|| {
        let file = std::fs::File::open(&path)?;
        let expected: u64 = lens.iter().map(|&n| n as u64).sum();
        if file.metadata()?.len() != expected {
            return Err(std::io::Error::other("the buffer's file is the wrong size"));
        }
        let mut reader = std::io::BufReader::with_capacity(1 << 20, file);
        let mut out = Vec::with_capacity(lens.len());
        for n in lens {
            out.push(Data::read_from(&mut reader, n)?);
        }
        Ok(out)
    })();
    let mut r = ring.lock();
    let r = &mut *r;
    if r.id != id {
        return Ok(());
    }
    r.parked = None;
    match data {
        Ok(data) => {
            let mut data = data.into_iter();
            for t in r.tracks_mut() {
                t.bytes = 0;
                for p in t.packets.iter_mut() {
                    p.data = data.next().unwrap_or_else(|| Data::copy_from(&[]));
                    t.bytes += p.data.len();
                }
            }
            Ok(())
        }
        Err(e) => {
            r.clear();
            Err(e)
        }
    }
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
        let mut ring = Ring { keep: secs as i64 * SEC, id: next_id(), ..Default::default() };
        ring.video.max_bytes = (2 * secs * video_bitrate as usize / 8).max(64_000_000);
        ring
    }

    /// Puts the buffer on hold, or takes it off: what comes in meanwhile is
    /// left out, and what's there moves on by as long, so a clip goes
    /// straight from the last moment before to the first one after.
    pub fn hold(&mut self, on: bool) {
        if self.held && !on {
            self.resuming = true;
        }
        self.held = on;
    }

    /// Where the buffer ends while it stands still, on hold or just off it.
    pub fn held_at(&self) -> Option<i64> {
        (self.held || self.resuming).then(|| self.video_end()).flatten()
    }

    /// The format of an audio track (its kind as for `add`), once it's known.
    pub fn set_audio_format(&mut self, kind: u8, format: StreamFormat) {
        let t = match kind {
            1 => &mut self.system,
            2 => &mut self.mic,
            _ => &mut self.all,
        };
        t.format = Some(format);
    }

    /// Adds a packet (0 = video, 1 = system audio, 2 = mic, 3 = both), to the
    /// full-length recording too if one runs.
    pub fn add(&mut self, kind: u8, p: Packet) {
        if self.held {
            return;
        }
        if self.resuming {
            if kind != 0 || !p.key {
                return;
            }
            self.resuming = false;
            self.resumed_at = p.time;
            if let Some(end) = self.video_end() {
                let by = p.time - end;
                self.shifted += by;
                for t in self.tracks_mut() {
                    t.packets.iter_mut().for_each(|p| p.time += by);
                }
                for t in [&mut self.system, &mut self.mic, &mut self.all] {
                    while t.packets.back().is_some_and(|a| a.time + a.dur > p.time) {
                        t.bytes -= t.packets.pop_back().map(|a| a.data.len()).unwrap_or(0);
                    }
                }
            }
        }
        if kind != 0 && p.time < self.resumed_at {
            return;
        }
        self.send_tap(kind, &p);
        let keep = self.keep;
        match kind {
            0 => {
                let newest = p.time;
                self.video.push(p, keep);
                for t in &mut self.older {
                    t.drop_old(newest, keep);
                }
                // (Its last keyframe is always kept: gone once the whole of it is too old.)
                self.older.retain(|t| t.newest_time().is_some_and(|end| newest - end <= keep));
            }
            1 => self.system.push(p, keep),
            2 => self.mic.push(p, keep),
            _ => self.all.push(p, keep),
        }
    }

    pub fn memory_bytes(&self) -> usize {
        self.older.iter().chain([&self.video, &self.system, &self.mic, &self.all]).map(|t| t.bytes()).sum()
    }

    /// The recording goes on in another format (a bigger picture): the video
    /// so far is kept beside it. Not under a full-length recording, whose
    /// file has the one format: returns false then.
    pub fn retire_video(&mut self) -> bool {
        if self.tap.is_some() {
            return false;
        }
        let fresh = Track { max_bytes: self.video.max_bytes, ..Default::default() };
        let old = std::mem::replace(&mut self.video, fresh);
        if !old.packets.is_empty() {
            self.older.push(old);
        }
        true
    }

    /// Whether to start making the older video fit now (false: it's being done).
    pub fn start_converting(&mut self) -> bool {
        !self.older.is_empty() && !std::mem::replace(&mut self.converting, true)
    }

    pub fn stop_converting(&mut self) {
        self.converting = false;
    }

    /// The newest `length` or so of the older video, to be made to fit the
    /// recording's format (newest first: the oldest may be dropped by then).
    pub fn next_piece(&mut self, length: i64) -> Next {
        // On hold, or on its way to or from a file: left as it is.
        if self.held || self.resuming || self.parked.is_some() {
            return Next::Wait;
        }
        self.older.retain(|t| t.format.is_some() && !t.packets.is_empty());
        let Some(last) = self.older.last() else {
            self.converting = false;
            return Next::Done;
        };
        let (Some(target), Some(format), Some(end)) = (&self.video.format, &last.format, last.newest_time()) else { return Next::Wait };
        if self.video.packets.is_empty() {
            return Next::Wait;
        }
        let keys = || last.packets.iter().enumerate().filter(|(_, p)| p.key);
        let Some((from, _)) = keys().find(|(_, p)| p.time >= end - length).or_else(|| keys().last()) else {
            // Nothing in it can be decoded.
            self.older.pop();
            return Next::Wait;
        };
        Next::Piece(Piece { format: format.clone(), packets: last.packets.iter().skip(from).cloned().collect(), target: target.clone(), end, id: self.id, shifted: self.shifted })
    }

    /// Puts a piece's converted `packets` in its place, at the start of the
    /// recording's own video. Not if the buffer has moved on from it since.
    pub fn put_piece(&mut self, piece: &Piece, packets: Vec<Packet>) {
        let by = self.shifted - piece.shifted;
        let size = |f: &StreamFormat| if let StreamFormat::Video { width, height, .. } = f { (*width, *height) } else { (0, 0) };
        let (Some(start), Some(first)) = (piece.packets.first().map(|p| p.time + by), self.video.packets.front().map(|p| p.time)) else { return };
        if self.id != piece.id || self.held || self.parked.is_some() || self.video.format.as_ref().map(size) != Some(size(&piece.target)) {
            return;
        }
        let Some(old) = self.older.last_mut().filter(|t| t.newest_time() == Some(piece.end + by)) else { return };
        while old.packets.back().is_some_and(|p| p.time >= start) {
            old.bytes -= old.packets.pop_back().map(|p| p.data.len()).unwrap_or(0);
        }
        if old.packets.is_empty() {
            self.older.pop();
        }
        for mut p in packets.into_iter().rev() {
            p.time += by;
            if p.time < first {
                self.video.bytes += p.data.len();
                self.video.packets.push_front(p);
            }
        }
    }

    /// Whether everything up to `at` is in: the encoders run a little behind.
    pub fn complete_to(&self, at: i64) -> bool {
        self.video_end().is_some_and(|end| end >= at) && [&self.system, &self.mic, &self.all].iter().all(|t| t.format.is_none() || t.newest_time().is_none_or(|end| end >= at))
    }

    /// When the video in the buffer starts and ends.
    pub fn video_start(&self) -> Option<i64> {
        self.older.iter().chain([&self.video]).find_map(|t| t.packets.front()).map(|p| p.time)
    }

    pub fn video_end(&self) -> Option<i64> {
        self.video.newest_time().or_else(|| self.older.last().and_then(|t| t.newest_time()))
    }

    /// In the order of `packets`.
    fn tracks_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.older.iter_mut().chain([&mut self.video, &mut self.system, &mut self.mic, &mut self.all])
    }

    /// Every packet, in the order `Parked` has them.
    fn packets(&self) -> impl Iterator<Item = &Packet> {
        self.older.iter().chain([&self.video, &self.system, &self.mic, &self.all]).flat_map(|t| &t.packets)
    }

    pub fn is_parked(&self) -> bool {
        self.parked.is_some()
    }

    pub fn clear(&mut self) {
        self.id = next_id();
        self.parked = None;
        self.older.clear();
        self.video.clear();
        self.system.clear();
        self.mic.clear();
        self.all.clear();
    }
}

/// What a saved clip needs: each stream's format plus its packets, with
/// times rebased so the clip starts at 0.
pub struct ClipData {
    /// Video from before the recording grew, smaller, in order: to be made
    /// to fit `video`'s format before the clip is written (see `join.rs`).
    pub before: Vec<(StreamFormat, Vec<Packet>)>,
    pub video: (StreamFormat, Vec<Packet>),
    /// Each audio track with its name ("All Audio", then "Game" and "Mic" when
    /// they have their own), in the order they're written.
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
        let mut parts: Vec<(StreamFormat, Vec<Packet>)> = Vec::new();
        let tracks: Vec<&Track> = self.older.iter().chain([&self.video]).filter(|t| t.format.is_some() && !t.packets.is_empty()).collect();
        for (i, t) in tracks.iter().enumerate() {
            // (One that ended before `from`: only if there's nothing after it.)
            if i + 1 < tracks.len() && t.newest_time().is_some_and(|end| end <= from) {
                continue;
            }
            let packets = t.range(from, to, true);
            if !packets.is_empty() {
                parts.push((t.format.clone()?, packets));
            }
        }
        let t0 = parts.first()?.1.first()?.time;
        for p in parts.iter_mut().flat_map(|(_, packets)| packets) {
            p.time -= t0;
        }
        let video = parts.pop()?;
        let end = video.1.last().map(|p| p.time + p.dur).unwrap_or(0);
        let mut audio = Vec::new();
        let names = self.track_names();
        for (track, name) in [(&self.all, "All Audio"), (&self.system, names.0), (&self.mic, names.1)] {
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
        Some(ClipData { before: parts, video, audio, duration: end })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(t: i64, key: bool) -> Packet {
        Packet { data: Data::copy_from(&[0u8; 10]), time: t, dur: SEC / 60, key }
    }

    /// Ten seconds of play, twenty minutes away, two more seconds.
    #[test]
    fn on_hold_nothing_is_lost_and_no_gap_is_left() {
        let mut r = Ring::new(30, 0);
        r.video.format = Some(StreamFormat::Video { codec: crate::settings::Codec::H264, width: 2, height: 2, fps: 60, bitrate: 0, seq_header: Vec::new() });
        let sound = |t: i64| Packet { data: Data::copy_from(&[0u8; 4]), time: t, dur: SEC / 50, key: true };
        for i in 0..600 {
            r.add(0, pkt(i * SEC / 60, i % 60 == 0));
        }
        for i in 0..500 {
            r.add(1, sound(i * SEC / 50));
        }
        r.hold(true);
        let end = r.held_at().unwrap();
        assert!((end - 10 * SEC).abs() < SEC / 100);
        for i in 600..(1210 * 60) {
            r.add(0, pkt(i * SEC / 60, i % 60 == 0));
            r.add(1, sound(i * SEC / 60));
        }
        assert_eq!(r.held_at(), Some(end), "stood still");
        r.hold(false);
        // Back in the middle of a second: pictures count from the next keyframe.
        let back = 1210 * 60 + 30;
        for i in back..back + 150 {
            r.add(1, sound(i * SEC / 60));
            r.add(0, pkt(i * SEC / 60, i % 60 == 0));
        }
        assert_eq!(r.held_at(), None);
        let first = r.video.packets.front().unwrap().time;
        let length = r.video.newest_time().unwrap() - first;
        assert!((length - 12 * SEC).abs() < SEC / 10, "10 s before and 2 after, joined: {length}");
        assert_eq!(r.video.packets.len(), 600 + 120);
        for t in [&r.video, &r.system] {
            for (a, b) in t.packets.iter().zip(t.packets.iter().skip(1)) {
                assert!(b.time > a.time && b.time - a.time < SEC / 10, "in order, no gap: {} {}", a.time, b.time);
            }
        }
        let clip = r.snapshot(r.video.newest_time().unwrap() - 12 * SEC, i64::MAX).unwrap();
        assert!((clip.duration - 12 * SEC).abs() < SEC / 10);
        assert_eq!(r.system.bytes(), r.system.packets.len() * 4);
    }

    fn size(width: u32) -> Option<StreamFormat> {
        Some(StreamFormat::Video { codec: crate::settings::Codec::H264, width, height: width, fps: 60, bitrate: 0, seq_header: Vec::new() })
    }

    /// A small window for ten seconds, then the game's own.
    #[test]
    fn grows_with_the_window() {
        let widths = |c: &ClipData| c.before.iter().chain([&c.video]).map(|(f, p)| (matches!(f, StreamFormat::Video { width, .. } if *width == 100), p.len())).collect::<Vec<_>>();
        let mut r = Ring::new(30, 0);
        r.video.format = size(10);
        let mut i = 0;
        let mut play = |r: &mut Ring, frames: i64| {
            for _ in 0..frames {
                r.add(0, pkt(i * SEC / 60, i % 60 == 0));
                r.add(1, Packet { data: Data::copy_from(&[0u8; 4]), time: i * SEC / 60, dur: SEC / 60, key: true });
                i += 1;
            }
        };
        play(&mut r, 600);
        assert!(r.retire_video());
        assert!(r.held_at().is_none() && r.video_end().is_some(), "nothing lost while the new one starts");
        r.video.format = size(100);
        play(&mut r, 300);
        assert_eq!(r.video_start(), Some(0));
        let end = r.video_end().unwrap();
        // All of it; then only what's after the switch; then across it.
        let all = r.snapshot(end - 30 * SEC, end).unwrap();
        assert_eq!(widths(&all), [(false, 600), (true, 300)]);
        assert!((all.duration - 15 * SEC).abs() < SEC / 10);
        assert_eq!(widths(&r.snapshot(end - 4 * SEC + SEC / 10, end).unwrap()), [(true, 240)]);
        assert_eq!(widths(&r.snapshot(end - 7 * SEC + SEC / 10, end).unwrap()), [(false, 120), (true, 300)]);
        // On hold and into a file and back, both parts.
        let dir = std::env::temp_dir().join(format!("luma-grow-{}", std::process::id()));
        let ring = parking_lot::Mutex::new(r);
        ring.lock().hold(true);
        let before = ring.lock().memory_bytes();
        park(&ring, &dir).unwrap();
        assert_eq!(ring.lock().memory_bytes(), 0);
        unpark(&ring).unwrap();
        assert_eq!(ring.lock().memory_bytes(), before);
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = ring.into_inner();
        r.hold(false);
        // The small part goes once it's older than the buffer is long.
        play(&mut r, 60 * 40);
        assert!(r.older.is_empty());
        let end = r.video_end().unwrap();
        assert_eq!(widths(&r.snapshot(end - 30 * SEC, end).unwrap()).len(), 1);
    }

    /// The older video converted piece by piece, also across a hold.
    #[test]
    fn catches_up() {
        let mut r = Ring::new(60, 0);
        let mut t = 0;
        let mut play = |r: &mut Ring, frames: i64| {
            for _ in 0..frames {
                r.add(0, pkt(t * SEC / 60, t % 60 == 0));
                t += 1;
            }
        };
        r.video.format = size(10);
        play(&mut r, 12 * 60);
        assert!(!r.start_converting(), "nothing to do");
        r.retire_video();
        assert!(r.start_converting() && !r.start_converting());
        assert!(matches!(r.next_piece(5 * SEC), Next::Wait), "nothing from the new encoder yet");
        r.video.format = size(100);
        play(&mut r, 60);
        let bytes = r.memory_bytes();
        let Next::Piece(p) = r.next_piece(5 * SEC) else { panic!() };
        assert_eq!(p.packets.len(), 300);
        // Put in its place once, though it's been moved on meanwhile.
        r.hold(true);
        assert!(matches!(r.next_piece(5 * SEC), Next::Wait));
        r.hold(false);
        r.add(0, pkt(100 * SEC, true));
        r.put_piece(&p, p.packets.clone());
        r.put_piece(&p, p.packets.clone());
        let mut pieces = 1;
        while let Next::Piece(p) = r.next_piece(5 * SEC) {
            r.put_piece(&p, p.packets.clone());
            pieces += 1;
        }
        assert_eq!((pieces, r.older.len(), r.converting), (3, 0, false));
        assert_eq!((r.video.packets.len(), r.memory_bytes()), (13 * 60 + 1, bytes + 10));
        let times: Vec<i64> = r.video.packets.iter().map(|p| p.time).collect();
        assert!(times.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] <= SEC / 60 + 1), "in order, no gap");
        let c = r.snapshot(0, i64::MAX).unwrap();
        assert!(c.before.is_empty(), "a clip has nothing left to convert");
    }

    #[test]
    fn parked_and_back() {
        let dir = std::env::temp_dir().join(format!("luma-park-{}", std::process::id()));
        let files = || std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
        let ring = parking_lot::Mutex::new(Ring::new(30, 0));
        for i in 0..300u32 {
            let data = Data::copy_from(&vec![(i % 251) as u8; 100 + i as usize]);
            ring.lock().add(0, Packet { data, time: i as i64 * SEC / 60, dur: SEC / 60, key: i % 60 == 0 });
        }
        let before = ring.lock().memory_bytes();
        park(&ring, &dir).unwrap();
        assert!(!ring.lock().is_parked() && files() == 0, "only on hold");
        ring.lock().hold(true);
        let end = ring.lock().held_at();
        park(&ring, &dir).unwrap();
        assert!(ring.lock().is_parked() && files() == 1);
        assert_eq!(ring.lock().memory_bytes(), 0);
        assert_eq!(ring.lock().held_at(), end, "as long as before");
        unpark(&ring).unwrap();
        assert_eq!((ring.lock().memory_bytes(), files()), (before, 0));
        for (i, p) in ring.lock().video.packets.iter().enumerate() {
            assert!(p.data.len() == 100 + i && p.data.iter().all(|b| *b == (i % 251) as u8), "packet {i}");
        }
        // Emptied while parked (another game): the file goes too.
        park(&ring, &dir).unwrap();
        ring.lock().clear();
        assert_eq!(files(), 0);
        unpark(&ring).unwrap();
        assert!(ring.lock().video.packets.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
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
