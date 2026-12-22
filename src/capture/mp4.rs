//! Writes MP4 files, of a clip or of a full-length recording as it's made.
//! Everything in them is encoded already, so this is only copying it into
//! place and writing the index after it, in one go on one thread.
//!
//! Windows' own writer does a small job on another thread for each picture
//! and each bit of sound. With the CPU maxed out every one waits its turn, and
//! a clip took up to half a minute to save. It's still used for the one part
//! that differs between codecs and encoders: it writes a file of a moment
//! (`sample`), whose descriptions of the tracks are copied.

use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};

use super::ring::{ClipData, Packet, StreamFormat, SEC};
use crate::settings::Codec;

/// Units a second the tracks' times are in. (Sound: its sample rate.)
const VIDEO_SCALE: i64 = 90_000;
/// How much of each track goes in one piece, then the next track's.
const PIECE: i64 = SEC / 2;

type Boxes<'a> = Vec<([u8; 4], &'a [u8])>;

/// The boxes in `b`: (type, contents).
fn boxes(mut b: &[u8]) -> Result<Boxes<'_>> {
    let mut out = Vec::new();
    while b.len() >= 8 {
        let kind = [b[4], b[5], b[6], b[7]];
        let (head, size) = match u32::from_be_bytes([b[0], b[1], b[2], b[3]]) {
            0 => (8, b.len()),
            1 if b.len() >= 16 => (16, u64::from_be_bytes(b[8..16].try_into().unwrap()) as usize),
            n => (8, n as usize),
        };
        if size < head || size > b.len() {
            bail!("a box of {size} bytes in {}", b.len());
        }
        out.push((kind, &b[head..size]));
        b = &b[size..];
    }
    Ok(out)
}

/// The contents of the first `kind` box in `b`.
fn find<'a>(b: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    boxes(b)?.into_iter().find(|(k, _)| k == kind).map(|(_, b)| b).with_context(|| format!("no {}", String::from_utf8_lossy(kind)))
}

/// A box of `parts` one after the other.
fn make(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(size as u32).to_be_bytes());
    out.extend_from_slice(kind);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// A table box: version and flags, how many, then the numbers.
fn table(kind: &[u8; 4], count: usize, numbers: impl Iterator<Item = u32>) -> Vec<u8> {
    let body: Vec<u8> = numbers.flat_map(|n| n.to_be_bytes()).collect();
    make(kind, &[&[0; 4], &(count as u32).to_be_bytes(), &body])
}

/// One track of the file.
struct Track {
    /// How its packets go in the file (None: as they are).
    codec: Option<Codec>,
    scale: i64,
    name: Option<&'static str>,
    /// Packets that came since the last piece was written.
    waiting: Vec<Packet>,
    /// When it starts and, so far, ends, in its own units. The last packet's
    /// start is kept: how long it lasts is only known from the next one.
    first: i64,
    last: i64,
    end: i64,
    /// How many packets last how long, equal ones counted together.
    lasts: Vec<(u32, u32)>,
    /// Each packet's size in the file.
    sizes: Vec<u32>,
    /// The packets a player can start at, if that isn't all of them.
    keys: Vec<u32>,
    /// Each piece: where it is, and how many packets.
    pieces: Vec<(u64, u32)>,
}

impl Track {
    /// Notes a packet that was just written.
    fn note(&mut self, p: &Packet, size: u32) {
        let scale = self.scale;
        let at = |time: i64| (time.max(0) * scale + SEC / 2) / SEC;
        // (Never before the one before it: the index has no way to say so.)
        let start = at(p.time).max(self.last);
        if self.sizes.is_empty() {
            self.first = start;
        } else {
            self.lasted((start - self.last) as u32);
        }
        self.last = start;
        self.end = at(p.time.max(0) + p.dur.max(1)).max(start + 1);
        self.sizes.push(size);
        if p.key {
            self.keys.push(self.sizes.len() as u32);
        }
    }

    fn lasted(&mut self, d: u32) {
        match self.lasts.last_mut() {
            Some((n, same)) if *same == d => *n += 1,
            _ => self.lasts.push((1, d)),
        }
    }
}

/// Calls `f(from, to)` for each NAL unit in `data` (without its start code).
/// Returns `false` when `data` doesn't begin with a start code. Zero allocations.
fn for_each_nal(data: &[u8], mut f: impl FnMut(usize, usize) -> Result<()>) -> Result<bool> {
    let len = data.len();
    let mut i = 0;
    let find_start = |mut i: usize| -> Option<usize> {
        while i + 2 < len {
            match data[i + 2] {
                0 => i += 1,
                1 if data[i] == 0 && data[i + 1] == 0 => return Some(i),
                _ => i += 3,
            }
        }
        None
    };
    let Some(mut cur) = find_start(i) else { return Ok(false) };
    if data[..cur].iter().any(|&b| b != 0) {
        return Ok(false);
    }
    loop {
        let from = cur + 3;
        i = from;
        let next = find_start(i);
        let mut to = next.unwrap_or(len);
        // Zeros after a unit belong to the next start code (or pad it).
        while to > from && data[to - 1] == 0 {
            to -= 1;
        }
        if to > from {
            f(from, to)?;
        }
        match next {
            Some(n) => cur = n,
            None => return Ok(true),
        }
    }
}

/// Whether a unit describes the stream rather than a picture. Those are in the
/// track's description already.
fn describes(codec: Codec, unit: &[u8]) -> bool {
    match codec {
        Codec::H264 => matches!(unit[0] & 31, 7..=9),
        Codec::Hevc => matches!(unit[0] >> 1 & 63, 32..=35),
        Codec::Av1 => false,
    }
}

/// Writes one packet the way its codec goes in an MP4. Returns its size.
fn put(out: &mut impl Write, data: &[u8], codec: Option<Codec>) -> Result<u32> {
    let mut size = 0;
    match codec {
        // Sound, and AV1: as they are.
        None | Some(Codec::Av1) => {
            out.write_all(data)?;
            size = data.len();
        }
        // H.264 and HEVC: each unit's length before it, not a start code.
        Some(codec) => {
            let ok = for_each_nal(data, |a, b| {
                if !describes(codec, &data[a..b]) {
                    out.write_all(&((b - a) as u32).to_be_bytes())?;
                    out.write_all(&data[a..b])?;
                    size += 4 + b - a;
                }
                Ok(())
            })?;
            if !ok {
                return Err(anyhow!("a picture without start codes"));
            }
        }
    }
    Ok(size as u32)
}

/// `b` (an `mvhd` or `tkhd`) with another duration.
fn with_duration(b: &[u8], track: bool, duration: i64) -> Result<Vec<u8>> {
    let mut b = b.to_vec();
    let wide = b.first() == Some(&1);
    // After version and flags: created, changed, then (timescale | id, 0).
    let at = 4 + if wide { 16 } else { 8 } + if track { 8 } else { 4 };
    let n = if wide { 8 } else { 4 };
    let slot = b.get_mut(at..at + n).ok_or_else(|| anyhow!("a short header"))?;
    if wide {
        slot.copy_from_slice(&(duration as u64).to_be_bytes());
    } else {
        // (Over 20 hours: as much as it can say. Players go by the tracks.)
        slot.copy_from_slice(&u32::try_from(duration).unwrap_or(u32::MAX).to_be_bytes());
    }
    Ok(b)
}

/// The name of the audio track with the game and mic mixed together.
pub const MIX: &str = "All Audio";

/// Whether the audio track named `name` plays in other apps, among audio
/// tracks named `names`. Beside the mix, the game and mic tracks are for
/// Luma's editor only. With all of them on, each player picks one its own
/// way, and the Windows player picks the last one: the mic.
pub fn plays(names: &[&str], name: &str) -> bool {
    name == MIX || names.len() < 2 || !names.contains(&MIX)
}

/// Turns a track header's (`tkhd`'s contents) "enabled" flag on or off.
/// (Players play the enabled tracks. Luma reads every track all the same.)
pub fn set_enabled(tkhd: &mut [u8], on: bool) {
    if let Some(flags) = tkhd.get_mut(3) {
        *flags = if on { *flags | 1 } else { *flags & !1 };
    }
}

/// The boxes directly inside `b[start..end]`: (type, where its contents
/// start, where it ends).
fn spans(b: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut o = start;
    while o + 8 <= end {
        let size = u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        if size < 8 || o + size > end {
            break;
        }
        out.push(([b[o + 4], b[o + 5], b[o + 6], b[o + 7]], o + 8, o + size));
        o += size;
    }
    out
}

/// Where an AAC track's bitrates (largest, then average: 4 bytes each) are
/// in `b`, given its `trak`'s contents.
fn aac_bitrates(b: &[u8], trak: (usize, usize)) -> Option<usize> {
    let inside = |(s, e): (usize, usize), kind: &[u8; 4]| spans(b, s, e).into_iter().find(|c| &c.0 == kind).map(|c| (c.1, c.2));
    let stsd = [b"mdia", b"minf", b"stbl", b"stsd"].into_iter().try_fold(trak, inside)?;
    // The first sample description: its 28 bytes of sound fields, then boxes.
    let entry = spans(b, stsd.0 + 8, stsd.1).into_iter().next()?;
    let esds = inside((entry.1 + 28, entry.2), b"esds")?;
    // ES descriptor (tag 3), then the decoder config (tag 4): type, stream
    // type, buffer size, then the bitrates.
    let mut p = esds.0 + 4;
    let length = |p: &mut usize| -> Option<()> {
        for _ in 0..4 {
            let v = *b.get(*p)?;
            *p += 1;
            if v & 0x80 == 0 {
                return Some(());
            }
        }
        Some(())
    };
    (*b.get(p)? == 3).then_some(())?;
    p += 1;
    length(&mut p)?;
    let flags = *b.get(p + 2)?;
    p += 3;
    if flags & 0x80 != 0 {
        p += 2;
    }
    if flags & 0x40 != 0 {
        p += 1 + *b.get(p)? as usize;
    }
    if flags & 0x20 != 0 {
        p += 2;
    }
    (*b.get(p)? == 4).then_some(())?;
    p += 1;
    length(&mut p)?;
    (p + 13 <= esds.1).then_some(p + 5)
}

/// Windows' players (Media Player, Films & TV, Explorer's preview) don't go
/// by which tracks are turned on (see `plays`): they play the sound track
/// that says it has the highest bitrate. A mic's track often does (noise
/// takes more to describe), so they played only the mic. This lowers the
/// turned-off tracks' bitrates below the lowest turned-on one's. `moov`: a
/// whole `moov` box. (Luma reads every track all the same.)
pub fn favor_playing_audio(moov: &mut [u8]) {
    let mut on = Vec::new();
    let mut off = Vec::new();
    for t in spans(moov, 8, moov.len()).into_iter().filter(|c| &c.0 == b"trak") {
        let Some(at) = aac_bitrates(moov, (t.1, t.2)) else { continue };
        let Some(tkhd) = spans(moov, t.1, t.2).into_iter().find(|c| &c.0 == b"tkhd") else { continue };
        let rate = u32::from_be_bytes(moov[at..at + 4].try_into().unwrap()).max(u32::from_be_bytes(moov[at + 4..at + 8].try_into().unwrap()));
        if moov.get(tkhd.1 + 3).is_some_and(|f| f & 1 != 0) { on.push(rate) } else { off.push(at) }
    }
    let Some(lowest) = on.into_iter().min() else { return };
    for at in off {
        for slot in [at, at + 4] {
            let v = u32::from_be_bytes(moov[slot..slot + 4].try_into().unwrap());
            moov[slot..slot + 4].copy_from_slice(&v.min(lowest / 2).to_be_bytes());
        }
    }
}

/// A track's entry in the index. `like`: the same track's in the sample file.
/// `enabled`: whether players play it (see `plays`).
fn trak(t: &mut Track, like: &[u8], movie_scale: i64, enabled: bool) -> Result<Vec<u8>> {
    t.lasted((t.end - t.last) as u32);
    let to_movie = |v: i64| v * movie_scale / t.scale;
    let mdia = find(like, b"mdia")?;
    let minf = find(mdia, b"minf")?;
    let stbl = find(minf, b"stbl")?;

    let stts = table(b"stts", t.lasts.len(), t.lasts.iter().flat_map(|(n, d)| [*n, *d]));
    // Starts a little after the file does: every packet plays that much later.
    // (As Windows' writer says it. Its reader, which Luma uses, doesn't go by
    // an edit list, the other way to.)
    let ctts = if t.first > 0 { table(b"ctts", 1, [t.sizes.len() as u32, u32::try_from(t.first)?].into_iter()) } else { Vec::new() };
    let stss = if t.keys.len() == t.sizes.len() { Vec::new() } else { table(b"stss", t.keys.len(), t.keys.iter().copied()) };
    let mut runs: Vec<[u32; 3]> = Vec::new();
    for ((_, n), i) in t.pieces.iter().zip(1..) {
        if runs.last().is_none_or(|r| r[1] != *n) {
            runs.push([i, *n, 1]);
        }
    }
    let stsc = table(b"stsc", runs.len(), runs.into_iter().flatten());
    let sizes: Vec<u8> = t.sizes.iter().flat_map(|n| n.to_be_bytes()).collect();
    let stsz = make(b"stsz", &[&[0; 8], &(t.sizes.len() as u32).to_be_bytes(), &sizes]);
    let far = t.pieces.last().is_some_and(|(at, _)| *at > u32::MAX as u64);
    let places = if far {
        table(b"co64", t.pieces.len(), t.pieces.iter().flat_map(|(at, _)| [(at >> 32) as u32, *at as u32]))
    } else {
        table(b"stco", t.pieces.len(), t.pieces.iter().map(|(at, _)| *at as u32))
    };
    let stbl = make(b"stbl", &[&make(b"stsd", &[find(stbl, b"stsd")?]), &stts, &ctts, &stss, &stsc, &stsz, &places]);

    let mut inside: Vec<u8> = Vec::new();
    for (kind, b) in boxes(minf)?.into_iter().filter(|(k, _)| k != b"stbl") {
        inside.extend(make(&kind, &[b]));
    }
    // "Und"etermined language. Wide times only when they're needed: not every
    // program reads those.
    let scale = (t.scale as u32).to_be_bytes();
    let mdhd = match u32::try_from(t.end) {
        Ok(end) => make(b"mdhd", &[&[0; 12], &scale, &end.to_be_bytes(), &[0x55, 0xc4, 0, 0]]),
        Err(_) => make(b"mdhd", &[&[1, 0, 0, 0], &[0; 16], &scale, &(t.end as u64).to_be_bytes(), &[0x55, 0xc4, 0, 0]]),
    };
    let mdia = make(b"mdia", &[&mdhd, &make(b"hdlr", &[find(mdia, b"hdlr")?]), &make(b"minf", &[&inside, &stbl])]);

    let mut tkhd = with_duration(find(like, b"tkhd")?, true, to_movie(t.end))?;
    set_enabled(&mut tkhd, enabled);
    // (Players, Luma and Medal's included, go by the name.)
    let udta = t.name.map(|n| make(b"udta", &[&make(b"name", &[n.as_bytes()])])).unwrap_or_default();
    Ok(make(b"trak", &[&make(b"tkhd", &[&tkhd]), &mdia, &udta]))
}

/// A file being written: `push` packets as they come, then `finish`.
pub struct Writer {
    out: BufWriter<std::fs::File>,
    tracks: Vec<Track>,
    sample: Vec<u8>,
    /// Where the data box is, and the next packet goes.
    data_at: u64,
    at: u64,
}

impl Writer {
    /// Starts a file with these tracks, the video first. `sample`: an MP4 of
    /// the same formats in the same order, to copy their descriptions from.
    pub fn start(path: &Path, video: &StreamFormat, audio: &[(StreamFormat, &'static str)], sample: Vec<u8>) -> Result<Writer> {
        let track = |codec, scale, name| Track {
            codec,
            scale,
            name,
            waiting: Vec::new(),
            first: 0,
            last: 0,
            end: 0,
            lasts: Vec::new(),
            sizes: Vec::new(),
            keys: Vec::new(),
            pieces: Vec::new(),
        };
        let StreamFormat::Video { codec, .. } = video else { bail!("no video") };
        let mut tracks = vec![track(Some(*codec), VIDEO_SCALE, None)];
        for (format, name) in audio {
            let StreamFormat::Aac { rate, .. } = format else { bail!("sound that isn't AAC") };
            tracks.push(track(None, *rate as i64, Some(*name)));
        }
        // Everything the index will need is there (looked at now: later, what's
        // been recorded would be lost).
        let (_, likes, _) = described(&sample)?;
        if likes.len() != tracks.len() {
            bail!("{} tracks in the sample, not {}", likes.len(), tracks.len());
        }
        for (t, like) in tracks.iter().zip(&likes) {
            let is = if t.codec.is_some() { b"vide" } else { b"soun" };
            let mdia = find(like, b"mdia")?;
            if find(mdia, b"hdlr")?.get(8..12) != Some(&is[..]) {
                bail!("the sample's tracks are in another order");
            }
            find(find(find(mdia, b"minf")?, b"stbl")?, b"stsd")?;
            with_duration(find(like, b"tkhd")?, true, 0)?;
        }

        let mut out = BufWriter::with_capacity(1 << 20, std::fs::File::create(path)?);
        let ftyp = make(b"ftyp", &[find(&sample, b"ftyp")?]);
        out.write_all(&ftyp)?;
        // Its size is filled in at the end (wide: it can be over 4 GB).
        out.write_all(&[0, 0, 0, 1])?;
        out.write_all(b"mdat")?;
        out.write_all(&[0; 8])?;
        let data_at = ftyp.len() as u64;
        Ok(Writer { out, tracks, sample, data_at, at: data_at + 16 })
    }

    /// Whether this picture is in a form that goes in a file (encoders differ).
    /// Asked of the first one, before there's anything to lose.
    pub fn takes(&self, p: &Packet) -> Result<()> {
        put(&mut std::io::sink(), &p.data, self.tracks[0].codec).map(drop)
    }

    /// The next packet of a track (in the order they were given).
    pub fn push(&mut self, track: usize, p: &Packet) -> Result<()> {
        let t = &mut self.tracks[track];
        t.waiting.push(p.clone());
        // Half a second of each track at a time, so it plays while it loads.
        if p.time - t.waiting[0].time >= PIECE { self.piece() } else { Ok(()) }
    }

    /// Writes what's waiting, one track after the other.
    fn piece(&mut self) -> Result<()> {
        for t in self.tracks.iter_mut().filter(|t| !t.waiting.is_empty()) {
            let (from, mut n) = (self.at, 0);
            let mut r = Ok(());
            for p in std::mem::take(&mut t.waiting) {
                // Whole or not at all: the index has to match what's in the file.
                let mut bytes = Vec::with_capacity(p.data.len() + 64);
                r = put(&mut bytes, &p.data, t.codec).and_then(|size| Ok(self.out.write_all(&bytes).map(|_| size)?)).map(|size| {
                    t.note(&p, size);
                    self.at += size as u64;
                    n += 1;
                });
                if r.is_err() {
                    break;
                }
            }
            if n > 0 {
                t.pieces.push((from, n));
            }
            r?;
        }
        Ok(())
    }

    /// Writes the rest and the index. A track nothing came for is left out.
    pub fn finish(mut self) -> Result<()> {
        self.piece()?;
        let (mvhd, likes, movie_scale) = described(&self.sample)?;
        let names: Vec<&str> = self.tracks.iter().filter(|t| !t.sizes.is_empty()).filter_map(|t| t.name).collect();
        let mut traks = Vec::new();
        let mut duration = 0;
        for (t, like) in self.tracks.iter_mut().zip(likes).filter(|(t, _)| !t.sizes.is_empty()) {
            duration = duration.max(t.end * movie_scale / t.scale);
            let enabled = t.name.is_none_or(|n| plays(&names, n));
            traks.extend(trak(t, like, movie_scale, enabled)?);
        }
        let mut moov = make(b"moov", &[&make(b"mvhd", &[&with_duration(mvhd, false, duration)?]), &traks]);
        favor_playing_audio(&mut moov);
        self.out.write_all(&moov)?;
        let mut file = self.out.into_inner().map_err(|e| e.into_error())?;
        file.seek(SeekFrom::Start(self.data_at + 8))?;
        file.write_all(&(self.at - self.data_at).to_be_bytes())?;
        Ok(())
    }
}

/// A sample file's movie header, its tracks, and the units a second the
/// header's times are in.
fn described(sample: &[u8]) -> Result<(&[u8], Vec<&[u8]>, i64)> {
    let moov = find(sample, b"moov")?;
    let mvhd = find(moov, b"mvhd")?;
    let at = if mvhd.first() == Some(&1) { 20 } else { 12 };
    let scale = mvhd.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as i64).filter(|s| *s > 0).context("no timescale")?;
    Ok((mvhd, boxes(moov)?.into_iter().filter(|(k, _)| k == b"trak").map(|(_, b)| b).collect(), scale))
}

/// Writes `clip` to `path` (`sample`: see `Writer::start`).
pub fn write(path: &Path, clip: &ClipData, sample: Vec<u8>) -> Result<()> {
    let tracks: Vec<&[Packet]> = std::iter::once(&clip.video.1[..]).chain(clip.audio.iter().map(|(_, p, _)| &p[..])).collect();
    if tracks.iter().any(|t| t.is_empty() || t.windows(2).any(|w| w[1].time < w[0].time)) {
        bail!("a track with nothing in it, or out of order");
    }
    let audio: Vec<(StreamFormat, &'static str)> = clip.audio.iter().map(|(f, _, n)| (f.clone(), *n)).collect();
    let mut w = Writer::start(path, &clip.video.0, &audio, sample)?;
    // In the order of time, as they'd come while recording.
    let mut next = vec![0; tracks.len()];
    while let Some((k, p)) = tracks.iter().zip(&next).enumerate().filter_map(|(k, (t, n))| Some((k, t.get(*n)?))).min_by_key(|(_, p)| p.time) {
        w.push(k, p)?;
        next[k] += 1;
    }
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_units() {
        let data = [0, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x68, 0, 0, 3, 1, 0, 0, 0, 1, 0x65, 9, 9];
        let mut units: Vec<&[u8]> = Vec::new();
        assert!(for_each_nal(&data, |a, b| {
            units.push(&data[a..b]);
            Ok(())
        })
        .unwrap());
        assert_eq!(units, [&[0x67, 5][..], &[0x68, 0, 0, 3, 1], &[0x65, 9, 9]]);
        assert!(!for_each_nal(&[0, 0, 0, 2, 0x65, 1], |_, _| Ok(())).unwrap(), "lengths, not start codes");
        let mut out = Vec::new();
        assert_eq!(put(&mut out, &data, Some(Codec::H264)).unwrap() as usize, out.len());
        // (Only the picture: the first two describe the stream.)
        assert_eq!(out, [0, 0, 0, 3, 0x65, 9, 9]);
        out.clear();
        assert_eq!(put(&mut out, &data, Some(Codec::Av1)).unwrap() as usize, data.len());
        assert_eq!(out, data);
    }

    /// Pictures that take turns with sound, one late: each lasts until the next.
    #[test]
    fn counts_time() {
        let mut t = Track { codec: None, scale: 1000, name: None, waiting: Vec::new(), first: 0, last: 0, end: 0, lasts: Vec::new(), sizes: Vec::new(), keys: Vec::new(), pieces: Vec::new() };
        for (i, ms) in [20, 40, 60, 100, 90].into_iter().enumerate() {
            t.note(&Packet { data: super::super::ring::Data::copy_from(&[0]), time: ms * SEC / 1000, dur: SEC / 50, key: i == 0 }, 1);
        }
        t.lasted((t.end - t.last) as u32);
        // (The one before its time counts as at the same time.)
        assert_eq!((t.first, t.end), (20, 110));
        assert_eq!(t.lasts, [(2, 20), (1, 40), (1, 0), (1, 10)]);
        assert_eq!(t.keys, [1]);
    }

    #[test]
    fn long_recordings() {
        // A day, in the sample's 60,000ths of a second.
        let b = with_duration(&[0; 100], false, 86_400 * 60_000).unwrap();
        assert_eq!(b[16..20], [255; 4]);
        assert_eq!(with_duration(&[0; 100], true, 5).unwrap()[20..24], [0, 0, 0, 5]);
    }

    /// A sound track's index entry, turned on or off, saying `rate` bit/s.
    fn sound_trak(on: bool, rate: u32) -> Vec<u8> {
        let mut esds = vec![0, 0, 0, 0, 3, 25, 0, 1, 0, 4, 17, 0x40, 0x15, 0, 0, 0];
        esds.extend_from_slice(&rate.to_be_bytes());
        esds.extend_from_slice(&rate.to_be_bytes());
        esds.extend_from_slice(&[5, 2, 0x11, 0x90, 6, 1, 2]);
        let mp4a = make(b"mp4a", &[&[0; 28], &make(b"esds", &[&esds])]);
        let stsd = make(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &mp4a]);
        let mdia = make(b"mdia", &[&make(b"minf", &[&make(b"stbl", &[&stsd])])]);
        make(b"trak", &[&make(b"tkhd", &[&[0, 0, 0, on as u8, 9]]), &mdia])
    }

    #[test]
    fn windows_plays_the_mix() {
        let mut moov = make(b"moov", &[&sound_trak(true, 160_000), &sound_trak(false, 192_000), &sound_trak(false, 90_000)]);
        favor_playing_audio(&mut moov);
        let traks: Vec<_> = spans(&moov, 8, moov.len()).into_iter().map(|t| {
            let at = aac_bitrates(&moov, (t.1, t.2)).unwrap();
            (u32::from_be_bytes(moov[at..at + 4].try_into().unwrap()), u32::from_be_bytes(moov[at + 4..at + 8].try_into().unwrap()))
        }).collect();
        assert_eq!(traks, [(160_000, 160_000), (80_000, 80_000), (80_000, 80_000)]);
    }

    #[test]
    fn only_the_mix_plays() {
        let all = [MIX, "Game", "Mic"];
        assert!(plays(&all, MIX) && !plays(&all, "Game") && !plays(&all, "Mic"));
        // Without a mix, every track plays.
        assert!(plays(&["Game", "Mic"], "Mic") && plays(&[MIX], MIX) && plays(&["Mic"], "Mic"));
        let mut tkhd = [0, 0, 0, 3, 9];
        set_enabled(&mut tkhd, false);
        assert_eq!(tkhd, [0, 0, 0, 2, 9]);
        set_enabled(&mut tkhd, true);
        assert_eq!(tkhd, [0, 0, 0, 3, 9]);
    }

    #[test]
    fn reads_boxes() {
        let b = [make(b"free", &[&[1, 2]]), make(b"moov", &[&make(b"mvhd", &[&[9; 4]])])].concat();
        assert_eq!(find(find(&b, b"moov").unwrap(), b"mvhd").unwrap(), [9; 4]);
        assert!(find(&b, b"mdat").is_err());
        assert!(boxes(&[0, 0, 0, 99, b'f', b'r', b'e', b'e']).is_err());
    }
}
