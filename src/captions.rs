//! Captions: what's said in a clip, as lines of text with times. They're made
//! on this PC (nothing is uploaded) by a small speech model that's downloaded
//! the first time, shown over the video, editable, drawn into exports and
//! saved as `.srt` files.
//!
//! - `hear`: the sound to words, in a short-lived helper process.
//! - `draw`: the text as a picture, the same for the player and for exports.
//! - `burn`: that picture onto an export's frames.

pub mod burn;
pub mod draw;
pub mod hear;

use serde::{Deserialize, Serialize};

use hear::Part;

/// One caption: its text, and when it shows (seconds into the whole clip).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// When each word of `text` starts, for showing one at a time.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<f64>,
    /// The speech model wasn't sure of it: marked, to be looked over.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

/// How captions look.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// One word at a time instead of whole lines.
    pub words: bool,
    /// 0 small, 1 medium, 2 large.
    pub size: u8,
    /// At the top of the picture instead of the bottom.
    pub top: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style { words: false, size: 1, top: false }
    }
}

/// A clip's captions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Captions {
    pub lines: Vec<Line>,
    /// Shown over the video, and drawn into exports.
    pub on: bool,
    pub style: Style,
}

impl Default for Captions {
    fn default() -> Self {
        Captions { lines: Vec::new(), on: true, style: Style::default() }
    }
}

/// Lines on screen at once, when people talk over each other.
const AT_ONCE: usize = 3;
/// A line is broken before it gets longer than this.
const LINE_CHARS: usize = 42;
const LINE_SECS: f64 = 5.0;
/// A silence this long starts a new line.
const PAUSE: f64 = 0.8;
/// Nobody takes longer over a word.
const WORD_SECS: f64 = 1.2;
/// The shortest time a line stays up.
const SHORTEST: f64 = 0.8;
/// Below the first the model is most likely making words out of a breath or
/// a key press, and they're left out; below the second the line is marked.
const SURE: (f32, f32) = (0.30, 0.50);

impl Captions {
    /// What's on screen at second `t` (lines of one text, one under the other).
    pub fn at(&self, t: f64) -> Option<String> {
        if !self.on {
            return None;
        }
        let now: Vec<String> = self
            .lines
            .iter()
            .filter(|l| t >= l.start && t < l.end)
            .filter_map(|l| if self.style.words { l.word_at(t).map(str::to_string) } else { Some(l.text.trim().to_string()) })
            .filter(|s| !s.is_empty())
            .collect();
        let skip = now.len().saturating_sub(AT_ONCE);
        (!now.is_empty()).then(|| now[skip..].join("\n"))
    }

    /// The captions of a file made of only `keep` parts of the clip.
    pub fn trimmed(&self, keep: &[(f64, f64)]) -> Captions {
        let mut lines = Vec::new();
        let mut before = 0.0;
        for &(a, b) in keep {
            for l in &self.lines {
                let (s, e) = (l.start.max(a), l.end.min(b));
                if e - s > 0.15 {
                    let to = |t: f64| before + t.clamp(a, b) - a;
                    lines.push(Line { start: to(s), end: to(e), words: l.words.iter().map(|w| to(*w)).collect(), ..l.clone() });
                }
            }
            before += b - a;
        }
        Captions { lines, ..self.clone() }
    }

    /// As a `.srt` subtitle file.
    pub fn srt(&self) -> String {
        let stamp = |t: f64| {
            let ms = (t.max(0.0) * 1000.0).round() as u64;
            format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
        };
        let mut out = String::new();
        for (i, l) in self.lines.iter().filter(|l| !l.text.trim().is_empty()).enumerate() {
            out += &format!("{}\r\n{} --> {}\r\n{}\r\n\r\n", i + 1, stamp(l.start), stamp(l.end), l.text.trim());
        }
        out
    }

    pub fn sort(&mut self) {
        self.lines.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
}

impl Line {
    fn word_at(&self, t: f64) -> Option<&str> {
        let n = self.text.split_whitespace().count();
        if n == 0 {
            return None;
        }
        let k = if self.words.len() == n {
            self.words.iter().rposition(|w| t >= *w).unwrap_or(0)
        } else {
            ((t - self.start) / (self.end - self.start).max(0.01) * n as f64).clamp(0.0, n as f64 - 1.0) as usize
        };
        self.text.split_whitespace().nth(k)
    }

    /// Changes the text. Its words keep their times when there are as many.
    pub fn retype(&mut self, text: &str) {
        let text = text.trim();
        if self.text == text {
            return;
        }
        if text.split_whitespace().count() != self.words.len() {
            self.words.clear();
        }
        self.text = text.to_string();
        self.unsure = false;
    }

    pub fn set_start(&mut self, t: f64) {
        self.start = t.clamp(0.0, (self.end - 0.2).max(0.0));
    }

    pub fn set_end(&mut self, t: f64) {
        self.end = t.max(self.start + 0.2);
    }
}

/// Things the model writes when there's no speech: it learned from videos
/// that end with them.
fn filler(text: &str) -> bool {
    let t: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
    matches!(t.trim(), "" | "you" | "bye" | "thank you" | "thanks" | "thanks for watching" | "thank you for watching" | "please subscribe" | "subscribe" | "im sorry")
}

/// Whether a track (by its name) has nothing but voices on it.
pub fn only_voices(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "mic" | "microphone" | "discord")
}

/// The tracks to listen to for everyone talking: the mic, and Discord when
/// it's apart (Medal's clips); else the game's too, which friends are on.
pub fn voice_tracks(names: &[String], n: usize) -> Vec<bool> {
    let is = |k: usize, what: &str| names.get(k).is_some_and(|s| s.eq_ignore_ascii_case(what));
    let apart = (0..n).any(|k| is(k, "discord"));
    let mix = |k: usize| n > 1 && (is(k, "all audio") || is(k, "all"));
    (0..n).map(|k| if apart { only_voices(&names[k]) } else { !mix(k) }).collect()
}

/// Text only a stuck model writes: "2-2-2-2-2-2…", or one phrase over and over.
fn stuck(said: &str) -> bool {
    let words: Vec<&str> = said.split_whitespace().collect();
    let different: std::collections::HashSet<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let long = |w: &&str| w.is_ascii() && w.len() > 24;
    words.iter().any(long) || (words.len() >= 12 && different.len() * 3 <= words.len())
}

/// A sentence in as few lines as it takes, all about as long.
fn split(words: &[(f64, f64, String)]) -> Vec<&[(f64, f64, String)]> {
    let (Some(first), Some(last)) = (words.first(), words.last()) else { return Vec::new() };
    let letters = |w: &[(f64, f64, String)]| w.iter().map(|w| w.2.chars().count()).sum::<usize>();
    let n = letters(words).div_ceil(LINE_CHARS).max(((last.1 - first.0) / LINE_SECS).ceil() as usize).clamp(1, words.len());
    let mut out = Vec::new();
    let mut rest = words;
    for left in (2..=n).rev() {
        let share = letters(rest) as f64 / left as f64;
        // The break nearest an even share, leaving a word for each line after.
        let at = (1..=rest.len() + 1 - left).min_by(|a, b| (letters(&rest[..*a]) as f64 - share).abs().total_cmp(&(letters(&rest[..*b]) as f64 - share).abs())).unwrap_or(1);
        out.push(&rest[..at]);
        rest = &rest[at..];
    }
    out.push(rest);
    out
}

/// Stars out slurs: a model this small mishears, and captions get shared.
/// Whoever made the clip can type the line as it was. True when it did.
fn star_out(text: &str) -> (String, bool) {
    const SLURS: [&str; 6] = ["nigg", "fagg", "kike", "chink", "tranny", "retard"];
    let mut starred = false;
    let words: Vec<String> = text
        .split(' ')
        .map(|w| {
            let plain = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            if !SLURS.iter().any(|s| plain.starts_with(s)) {
                return w.to_string();
            }
            starred = true;
            let mut first = true;
            w.chars().map(|c| if c.is_alphanumeric() && !std::mem::take(&mut first) { '*' } else { c }).collect()
        })
        .collect();
    (words.join(" "), starred)
}

/// Lines from the words heard.
pub fn lines_from(parts: &[Part]) -> Vec<Line> {
    let mut parts: Vec<&Part> = parts.iter().filter(|p| !p.words.is_empty()).collect();
    parts.sort_by(|a, b| a.words[0].start.total_cmp(&b.words[0].start));
    let mut lines: Vec<Line> = Vec::new();
    for p in parts {
        let said: String = p.words.iter().map(|w| w.text.as_str()).collect();
        // More words than anyone gets out in that time: made up.
        let too_many = said.split_whitespace().count() as f64 > p.voiced * 8.0 + 2.0;
        if too_many || stuck(&said) {
            continue;
        }
        // Whole words: a piece without a space before it belongs to the last.
        let mut words: Vec<(f64, f64, String)> = Vec::new();
        let sure_of = |from: f64, to: f64| {
            let s: Vec<f32> = p.words.iter().filter(|w| w.start >= from && w.start <= to).map(|w| w.sure).collect();
            s.iter().sum::<f32>() / s.len().max(1) as f32
        };
        for w in &p.words {
            match words.last_mut() {
                Some(l) if !w.text.starts_with(' ') && w.text.is_ascii() => {
                    l.1 = w.end;
                    l.2.push_str(&w.text);
                }
                _ => words.push((w.start, w.end, w.text.clone())),
            }
        }
        // (A word before a silence is given all of it.)
        for w in &mut words {
            w.1 = w.1.min(w.0 + WORD_SECS);
        }
        // Sentences: up to a full stop or a pause. Short exclamations share
        // one: "Oh, shit. Nice."
        let mut sentences: Vec<Vec<(f64, f64, String)>> = Vec::new();
        let mut open = false;
        for w in words {
            let letters = |s: &[(f64, f64, String)]| s.iter().map(|w| w.2.chars().count()).sum::<usize>();
            if !open || sentences.last().and_then(|s| s.last()).is_some_and(|l| w.0 - l.1 >= PAUSE) {
                sentences.push(Vec::new());
            }
            let ends = w.2.trim_end().ends_with(['.', '!', '?', '。', '！', '？']);
            let Some(s) = sentences.last_mut() else { continue };
            s.push(w);
            open = !ends || letters(s) < 13;
        }
        for l in sentences.iter().flat_map(|s| split(s)) {
            let (text, starred) = star_out(l.iter().map(|w| w.2.as_str()).collect::<String>().trim());
            let (Some(first), Some(last)) = (l.first(), l.last()) else { continue };
            let sure = sure_of(first.0, last.0);
            if sure < SURE.0 || (sure < 0.6 && filler(&text)) {
                continue;
            }
            let mut l = Line { start: first.0, end: last.1, text, words: l.iter().map(|w| w.0).collect(), unsure: sure < SURE.1 || starred };
            if l.text.split_whitespace().count() != l.words.len() {
                l.words.clear();
            }
            // The same line again straight away: once is enough.
            match lines.last_mut() {
                Some(prev) if prev.text.eq_ignore_ascii_case(&l.text) && (0.0..0.3).contains(&(l.start - prev.end)) => prev.end = l.end,
                _ => lines.push(l),
            }
        }
    }
    lines.retain(|l| l.text.chars().any(char::is_alphanumeric));
    lines.sort_by(|a, b| a.start.total_cmp(&b.start));
    // One voice on two of the tracks is written down twice: keep one.
    let plain = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let mut k = 1;
    while k < lines.len() {
        let l = &lines[k];
        if lines[..k].iter().rev().take(4).any(|o| l.start < o.end && l.start - o.start < 1.0 && plain(&o.text) == plain(&l.text)) {
            lines.remove(k);
        } else {
            k += 1;
        }
    }
    // Up long enough to read. Lines that follow each other don't overlap
    // because of it; people talking at once still do.
    for k in 0..lines.len() {
        let next = lines.get(k + 1).map_or(f64::MAX, |n| n.start);
        let l = &mut lines[k];
        let longer = (l.end + 0.25).max(l.start + SHORTEST);
        l.end = if next >= l.end { longer.min(next) } else { longer };
    }
    lines
}

/// `luma --captions-test`: the whole way, without the window.
pub fn test_clip(clip: &std::path::Path, dir: &std::path::Path, tracks: &str, lang: &str) -> anyhow::Result<String> {
    let (p, c) = (Default::default(), Default::default());
    let names = crate::media::audio_track_names(clip);
    let tracks: Vec<usize> = match tracks {
        "voices" => voice_tracks(&names, names.len()).iter().enumerate().filter(|(_, on)| **on).map(|(k, _)| k).collect(),
        list => list.split(',').filter_map(|t| t.parse().ok()).collect(),
    };
    let t = std::time::Instant::now();
    hear::get_model(&p, &c)?;
    let got = t.elapsed().as_secs_f64();
    let game = clip.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let parts = hear::hear(&hear::Ask { clip, tracks: &tracks, lang, game: &game, gently: false }, &p, &c)?;
    let heard = t.elapsed().as_secs_f64() - got;
    let captions = Captions { lines: lines_from(&parts), ..Default::default() };
    std::fs::write(dir.join("clip.srt"), captions.srt())?;
    let length = crate::media::info(clip)?.duration;
    let mut out = format!("tracks {names:?}, heard {tracks:?}\nmodel {got:.1} s, heard {length:.0} s of sound in {heard:.1} s: {} stretches, {} lines\n", parts.len(), captions.lines.len());
    for (name, captions) in [("plain.mp4", None), ("clip.mp4", Some(captions))] {
        let job = crate::media::ExportJob { input: clip.into(), output: dir.join(name), keep: vec![(0.0, length)], volumes: Vec::new(), height: 0, bitrate_kbps: 20_000, captions };
        let t = std::time::Instant::now();
        crate::media::export(&job, &p, &c)?;
        out += &format!("{name}: exported in {:.1} s\n", t.elapsed().as_secs_f64());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hear::Word;

    fn part(sure: f32, voiced: f64, words: &[(f64, f64, &str)]) -> Part {
        Part { track: 0, voiced, words: words.iter().map(|(a, b, t)| Word { start: *a, end: *b, text: t.to_string(), sure }).collect() }
    }

    #[test]
    fn words_become_lines() {
        let l = lines_from(&[
            part(0.8, 4.0, &[(1.0, 1.2, " Is"), (1.2, 1.3, " it"), (1.3, 1.8, " com"), (1.8, 2.0, "ing?"), (2.1, 2.4, " One"), (2.4, 2.6, " garage"), (4.0, 4.4, " Nice.")]),
            part(0.8, 4.0, &[(6.0, 6.2, " Oh."), (6.3, 6.6, " No.")]),
        ]);
        let t: Vec<&str> = l.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(t, ["Is it coming?", "One garage", "Nice.", "Oh. No."]);
        assert_eq!(l[0].words, [1.0, 1.2, 1.3]);
        assert!(l.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(l[2].end - l[2].start >= SHORTEST - 0.001);
    }

    #[test]
    fn long_sentences_split_evenly() {
        let said = " Can my soul go out please this guy is as slow as hell";
        let words: Vec<(f64, f64, String)> = said.split_inclusive(' ').filter(|w| *w != " ").enumerate().map(|(k, w)| (k as f64 * 0.2, k as f64 * 0.2 + 0.2, format!(" {}", w.trim()))).collect();
        let lengths: Vec<usize> = split(&words).iter().map(|l| l.iter().map(|w| w.2.len()).sum()).collect();
        assert!(lengths.len() == 2 && lengths.iter().sum::<usize>() == said.len() && lengths[0].abs_diff(lengths[1]) <= 8, "{lengths:?}");
        assert_eq!(split(&words[..1]).len(), 1);
        assert!(split(&[]).is_empty());
    }

    #[test]
    fn slurs_are_starred_out() {
        assert_eq!(star_out("what a Retard, bro"), ("what a R*****, bro".to_string(), true));
        assert_eq!(star_out("fuck, he's in the kitchen"), ("fuck, he's in the kitchen".to_string(), false));
    }

    #[test]
    fn people_talking_at_once_both_stay_up() {
        let l = lines_from(&[part(0.8, 4.0, &[(1.0, 2.0, " Rotate"), (2.0, 3.0, " now")]), part(0.8, 4.0, &[(2.0, 2.5, " What?")])]);
        assert!(l[0].end > 3.0 && l[1].end > 2.5);
        // The same voice on two tracks.
        let l = lines_from(&[part(0.8, 4.0, &[(1.0, 1.8, " Flashed!")]), part(0.8, 4.0, &[(1.1, 1.9, " flashed")])]);
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn made_up_lines_are_left_out() {
        // Not sure, a stock phrase, and more words than there was time for.
        assert!(lines_from(&[part(0.2, 2.0, &[(0.0, 0.5, " Oven.")])]).is_empty());
        assert!(lines_from(&[part(0.5, 0.6, &[(0.0, 0.3, " Thank"), (0.3, 0.6, " you.")])]).is_empty());
        let many: Vec<(f64, f64, &str)> = (0..12).map(|k| (k as f64 * 0.05, k as f64 * 0.05 + 0.05, " word")).collect();
        assert!(lines_from(&[part(0.9, 0.5, &many)]).is_empty());
        assert!(lines_from(&[part(0.4, 1.0, &[(0.0, 0.5, " Rush")])])[0].unsure);
        assert!(stuck(&"2-".repeat(40)) && stuck(&"we go ".repeat(8)));
        assert!(!stuck("Nice nice nice nice! Oh my god, oh my god") && !stuck("Okay, I'm not pushing this guy bro."));
    }

    #[test]
    fn listens_to_voices() {
        let t = |n: &[&str]| voice_tracks(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>(), n.len());
        assert_eq!(t(&["Mic", "Game", "All Audio"]), [true, true, false]);
        assert_eq!(t(&["Microphone", "RobloxPlayerBeta", "All Audio"]), [true, true, false]);
        assert_eq!(t(&["Microphone", "Discord", "VALORANT-Win64-Shipping", "All Audio"]), [true, true, false, false]);
        assert_eq!(t(&["All Audio"]), [true]);
        assert_eq!(t(&["", "", ""]), [true, true, true]);
    }

    #[test]
    fn shown_at_their_time() {
        let mut c = Captions {
            lines: vec![
                Line { start: 1.0, end: 2.0, text: "one two".into(), words: vec![1.0, 1.5], ..Default::default() },
                Line { start: 1.6, end: 3.0, text: "three".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        assert_eq!(c.at(0.9), None);
        assert_eq!(c.at(1.7).as_deref(), Some("one two\nthree"));
        assert_eq!(c.at(2.0).as_deref(), Some("three"));
        c.style.words = true;
        assert_eq!(c.at(1.2).as_deref(), Some("one"));
        assert_eq!(c.at(1.55).as_deref(), Some("two"));
        c.on = false;
        assert_eq!(c.at(1.2), None);
    }

    #[test]
    fn trimming_moves_them() {
        let c = Captions {
            lines: vec![
                Line { start: 4.0, end: 6.0, text: "a b".into(), words: vec![4.0, 5.5], ..Default::default() },
                Line { start: 11.0, end: 12.0, text: "c".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let t = c.trimmed(&[(5.0, 8.0), (10.0, 20.0)]);
        assert_eq!((t.lines[0].start, t.lines[0].end), (0.0, 1.0));
        assert_eq!(t.lines[0].words, vec![0.0, 0.5]);
        assert_eq!((t.lines[1].start, t.lines[1].end), (4.0, 5.0));
    }

    #[test]
    fn srt_file() {
        let c = Captions { lines: vec![Line { start: 61.5, end: 3662.25, text: " Hi ".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(c.srt(), "1\r\n00:01:01,500 --> 01:01:02,250\r\nHi\r\n\r\n");
    }

    #[test]
    fn retyping_keeps_the_times_it_can() {
        let mut l = Line { start: 0.0, end: 2.0, text: "wan tap".into(), words: vec![0.0, 1.0], unsure: true };
        l.retype("one tap");
        assert_eq!((l.words.len(), l.unsure), (2, false));
        l.retype("one tap lol");
        assert!(l.words.is_empty());
        assert_eq!(l.word_at(1.9), Some("lol"));
    }
}
