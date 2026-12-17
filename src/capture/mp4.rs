//! Writes a clip's MP4 file. Everything in it is encoded already, so this is
//! only copying it into place and writing the index after it, in one go on
//! one thread.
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

/// One track on its way into the file.
struct Track<'a> {
    packets: &'a [Packet],
    /// How its packets go in the file (None: as they are).
    codec: Option<Codec>,
    scale: i64,
    name: Option<&'a str>,
    /// Each packet's size in the file.
    sizes: Vec<u32>,
    /// Each piece: where it is, and how many packets.
    pieces: Vec<(u64, u32)>,
    next: usize,
}

impl Track<'_> {
    /// A packet's time in the track's units.
    fn at(&self, time: i64) -> i64 {
        (time.max(0) * self.scale + SEC / 2) / SEC
    }

    /// When each packet starts, and the last one ends.
    fn times(&self) -> Vec<i64> {
        let end = self.packets.last().map(|p| p.time.max(0) + p.dur.max(1));
        self.packets.iter().map(|p| p.time).chain(end).map(|t| self.at(t)).collect()
    }
}

/// Where each NAL unit in `data` is (without its start code). None when it
/// doesn't begin with one.
fn nal_units(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < data.len() {
        // (Most bytes are looked at once in three.)
        match data[i + 2] {
            0 => i += 1,
            1 if data[i] == 0 && data[i + 1] == 0 => {
                starts.push(i);
                i += 3;
            }
            _ => i += 3,
        }
    }
    if starts.first().is_none_or(|&s| data[..s].iter().any(|b| *b != 0)) {
        return None;
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &s) in starts.iter().enumerate() {
        let from = s + 3;
        let mut to = starts.get(k + 1).copied().unwrap_or(data.len());
        // Zeros after a unit belong to the next start code (or pad it).
        while to > from && data[to - 1] == 0 {
            to -= 1;
        }
        if to > from {
            out.push((from, to));
        }
    }
    Some(out)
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
            for (a, b) in nal_units(data).context("a picture without start codes")? {
                if !describes(codec, &data[a..b]) {
                    out.write_all(&((b - a) as u32).to_be_bytes())?;
                    out.write_all(&data[a..b])?;
                    size += 4 + b - a;
                }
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
        slot.copy_from_slice(&u32::try_from(duration)?.to_be_bytes());
    }
    Ok(b)
}

/// A track's entry in the index. `like`: the same track's in the sample file.
fn trak(t: &Track, like: &[u8], movie_scale: i64) -> Result<Vec<u8>> {
    let times = t.times();
    let (first, end) = (times[0], *times.last().unwrap());
    let length = end - first;
    let to_movie = |v: i64| v * movie_scale / t.scale;
    let mdia = find(like, b"mdia")?;
    let minf = find(mdia, b"minf")?;
    let stbl = find(minf, b"stbl")?;

    // How long each packet lasts, equal ones counted together.
    let mut lasts: Vec<(u32, u32)> = Vec::new();
    for w in times.windows(2) {
        let d = u32::try_from(w[1] - w[0]).context("pictures out of order")?;
        match lasts.last_mut() {
            Some((n, same)) if *same == d => *n += 1,
            _ => lasts.push((1, d)),
        }
    }
    let stts = table(b"stts", lasts.len(), lasts.iter().flat_map(|(n, d)| [*n, *d]));
    // Where a player can start.
    let keys: Vec<u32> = t.packets.iter().zip(1..).filter(|(p, _)| p.key).map(|(_, i)| i).collect();
    let stss = if keys.len() == t.packets.len() { Vec::new() } else { table(b"stss", keys.len(), keys.into_iter()) };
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
    let stbl = make(b"stbl", &[&make(b"stsd", &[find(stbl, b"stsd")?]), &stts, &stss, &stsc, &stsz, &places]);

    let mut inside: Vec<u8> = Vec::new();
    for (kind, b) in boxes(minf)?.into_iter().filter(|(k, _)| k != b"stbl") {
        inside.extend(make(&kind, &[b]));
    }
    // Version 1 (wide times), "und"etermined language.
    let mdhd = make(b"mdhd", &[&[1, 0, 0, 0], &[0; 16], &(t.scale as u32).to_be_bytes(), &(length as u64).to_be_bytes(), &[0x55, 0xc4, 0, 0]]);
    let mdia = make(b"mdia", &[&mdhd, &make(b"hdlr", &[find(mdia, b"hdlr")?]), &make(b"minf", &[&inside, &stbl])]);

    // Starts a little after the clip does: that long nothing, then the track.
    let delay = to_movie(first);
    let mut edits = Vec::new();
    if delay > 0 {
        edits.extend((delay as u64).to_be_bytes());
        edits.extend((-1i64).to_be_bytes());
        edits.extend([0, 1, 0, 0]);
    }
    edits.extend((to_movie(length) as u64).to_be_bytes());
    edits.extend(0i64.to_be_bytes());
    edits.extend([0, 1, 0, 0]);
    let elst = make(b"elst", &[&[1, 0, 0, 0], &(edits.len() as u32 / 20).to_be_bytes(), &edits]);
    let tkhd = with_duration(find(like, b"tkhd")?, true, delay + to_movie(length))?;
    // (Players, Luma and Medal's included, go by the name.)
    let udta = t.name.map(|n| make(b"udta", &[&make(b"name", &[n.as_bytes()])])).unwrap_or_default();
    Ok(make(b"trak", &[&make(b"tkhd", &[&tkhd]), &make(b"edts", &[&elst]), &mdia, &udta]))
}

/// Writes `clip` to `path`. `sample`: an MP4 of the same formats, tracks in
/// the same order, to copy their descriptions from.
pub fn write(path: &Path, clip: &ClipData, sample: &[u8]) -> Result<()> {
    let StreamFormat::Video { codec, .. } = clip.video.0 else { bail!("no video") };
    let track = |packets, codec, scale, name| Track { packets, codec, scale, name, sizes: Vec::new(), pieces: Vec::new(), next: 0 };
    let mut tracks = vec![track(&clip.video.1[..], Some(codec), VIDEO_SCALE, None)];
    for (format, packets, name) in &clip.audio {
        let StreamFormat::Aac { rate, .. } = format else { bail!("sound that isn't AAC") };
        tracks.push(track(&packets[..], None, *rate as i64, Some(*name)));
    }
    for t in &tracks {
        if t.packets.is_empty() || t.packets.windows(2).any(|w| w[1].time < w[0].time) {
            bail!("a track with nothing in it, or out of order");
        }
    }
    let moov = find(sample, b"moov")?;
    let likes: Vec<&[u8]> = boxes(moov)?.into_iter().filter(|(k, _)| k == b"trak").map(|(_, b)| b).collect();
    if likes.len() != tracks.len() {
        bail!("{} tracks in the sample, not {}", likes.len(), tracks.len());
    }
    for (t, like) in tracks.iter().zip(&likes) {
        let is = if t.codec.is_some() { b"vide" } else { b"soun" };
        if find(find(like, b"mdia")?, b"hdlr")?.get(8..12) != Some(&is[..]) {
            bail!("the sample's tracks are in another order");
        }
    }
    let mvhd = find(moov, b"mvhd")?;
    let scale_at = if mvhd.first() == Some(&1) { 20 } else { 12 };
    let movie_scale = mvhd.get(scale_at..scale_at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as i64).filter(|s| *s > 0).context("no timescale")?;

    let mut out = BufWriter::with_capacity(1 << 20, std::fs::File::create(path)?);
    let ftyp = make(b"ftyp", &[find(sample, b"ftyp")?]);
    out.write_all(&ftyp)?;
    // Its size is filled in at the end (wide: clips can be over 4 GB).
    out.write_all(&[0, 0, 0, 1])?;
    out.write_all(b"mdat")?;
    out.write_all(&[0; 8])?;
    let data_at = ftyp.len() as u64;
    let mut at = data_at + 16;
    // Half a second of each track at a time, so it plays while it loads.
    let mut until = PIECE;
    while tracks.iter().any(|t| t.next < t.packets.len()) {
        for t in &mut tracks {
            let (from, start) = (t.next, at);
            while let Some(p) = t.packets.get(t.next).filter(|p| p.time < until) {
                let size = put(&mut out, &p.data, t.codec)?;
                t.sizes.push(size);
                at += size as u64;
                t.next += 1;
            }
            if t.next > from {
                t.pieces.push((start, (t.next - from) as u32));
            }
        }
        until += PIECE;
    }

    let mut traks = Vec::new();
    let mut duration = 0;
    for (t, like) in tracks.iter().zip(likes) {
        duration = duration.max(*t.times().last().unwrap() * movie_scale / t.scale);
        traks.extend(trak(t, like, movie_scale)?);
    }
    out.write_all(&make(b"moov", &[&make(b"mvhd", &[&with_duration(mvhd, false, duration)?]), &traks]))?;
    let mut file = out.into_inner().map_err(|e| e.into_error())?;
    file.seek(SeekFrom::Start(data_at + 8))?;
    file.write_all(&(at - data_at).to_be_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_units() {
        let data = [0, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x68, 0, 0, 3, 1, 0, 0, 0, 1, 0x65, 9, 9];
        let units: Vec<&[u8]> = nal_units(&data).unwrap().into_iter().map(|(a, b)| &data[a..b]).collect();
        assert_eq!(units, [&[0x67, 5][..], &[0x68, 0, 0, 3, 1], &[0x65, 9, 9]]);
        assert!(nal_units(&[0, 0, 0, 2, 0x65, 1]).is_none(), "lengths, not start codes");
        let mut out = Vec::new();
        assert_eq!(put(&mut out, &data, Some(Codec::H264)).unwrap() as usize, out.len());
        // (Only the picture: the first two describe the stream.)
        assert_eq!(out, [0, 0, 0, 3, 0x65, 9, 9]);
        out.clear();
        assert_eq!(put(&mut out, &data, Some(Codec::Av1)).unwrap() as usize, data.len());
        assert_eq!(out, data);
    }

    #[test]
    fn reads_boxes() {
        let b = [make(b"free", &[&[1, 2]]), make(b"moov", &[&make(b"mvhd", &[&[9; 4]])])].concat();
        assert_eq!(find(find(&b, b"moov").unwrap(), b"mvhd").unwrap(), [9; 4]);
        assert!(find(&b, b"mdat").is_err());
        assert!(boxes(&[0, 0, 0, 99, b'f', b'r', b'e', b'e']).is_err());
    }
}
