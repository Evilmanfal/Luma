//! Valorant kill detection from the screen, with nothing to teach.
//!
//! Every kill shows a banner at the bottom centre of the screen. Its art
//! depends on the player's gun skin, and so does the decoration that counts
//! kills. What every banner has in common is a thin white ring of the same
//! size in the same place. This module looks for that ring in frames Luma
//! already captures, and reports a kill each time the ring appears.
//!
//! After you die, you watch a teammate and see *their* kill banners. Your
//! own death shows in the killfeed (top right) as an entry with a
//! yellow-green bar beside the victim's portrait; kills by or of others never
//! have it there. Seeing that bar sends a Death event, and the auto-clipper
//! ignores banners until the round ends.
//!
//! Nothing here touches the game, so Vanguard has nothing to see.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{EventKind, GameEvent};
use crate::capture::video::VideoShared;

/// The part of the frame to read (x, y, w, h as fractions of the frame).
/// It holds the banner's ring with room for small layout differences.
pub const REGION: (f32, f32, f32, f32) = (0.42, 0.71, 0.16, 0.18);

/// The killfeed's right edge, where your death's yellow-green bar shows.
pub const KILLFEED: (f32, f32, f32, f32) = (0.955, 0.07, 0.045, 0.27);

/// Your death's bar in the killfeed, in 1080p pixels from the right edge of
/// the frame (measured: 17 to 30 px). Only its middle is checked, so things
/// just beside it (the "Shooting Error" graph's yellow bars) stay out.
const BAR_FROM_RIGHT: (f32, f32) = (19.0, 28.0);
/// The bar runs the full height of a killfeed entry (about 30 px at 1080p).
const BAR_MIN_RUN: f32 = 18.0;

/// Is your own death's bar in the killfeed? It's a solid yellow-green block:
/// nearly every pixel across its width, for most of an entry's height.
pub fn own_death_bar(c: &Crop) -> bool {
    let (fw, fh) = (c.frame.0 as f32, c.frame.1 as f32);
    let s = fh / 1080.0;
    let mut x_scales = vec![1.0f32];
    if fw / fh > 1.5 {
        // 4:3 stretched onto a 16:9 frame widens everything horizontally.
        x_scales.push((fw / fh) / (4.0 / 3.0));
    }
    let need = (BAR_MIN_RUN * s).round() as u32;
    x_scales.into_iter().any(|xs| {
        let x0 = (fw - BAR_FROM_RIGHT.1 * s * xs).round().max(c.rect.0 as f32) as u32;
        let x1 = (fw - BAR_FROM_RIGHT.0 * s * xs).round().min((c.rect.0 + c.rect.2) as f32) as u32;
        if x1 <= x0 {
            return false;
        }
        let width = x1 - x0;
        let mut run = 0;
        for y in c.rect.1..c.rect.1 + c.rect.3 {
            let yellow = (x0..x1).filter(|&x| c.rgb(x, y).map(|(r, g, b)| is_bar_yellow(r, g, b)).unwrap_or(false)).count() as u32;
            run = if yellow * 10 >= width * 8 { run + 1 } else { 0 };
            if run >= need {
                return true;
            }
        }
        false
    })
}

/// The death bar's yellow-green (measured about 232, 242, 122): red and
/// green high, blue well below them.
fn is_bar_yellow(r: f32, g: f32, b: f32) -> bool {
    r > 185.0 && g > 205.0 && b < 175.0 && (r + g) / 2.0 - b > 70.0 && g + 25.0 >= r
}

/// Ring centre height and the range of ring radii, as fractions of the
/// frame height (measured on 1080p footage: 51 to 60 px, by banner style).
const CENTER_Y: f32 = 0.799;
const RADIUS_MIN: f32 = 0.0435;
const RADIUS_MAX: f32 = 0.0595;
/// Radii tried between the two (about 2 px apart at 1080p).
const RADII: usize = 8;
/// Angles sampled around the ring.
const ANGLES: usize = 72;

/// A frame region from the capture, with where it sits in the frame.
pub struct Crop<'a> {
    pub bgra: &'a [u8],
    /// Region position and size in frame pixels.
    pub rect: (u32, u32, u32, u32),
    /// Full frame size.
    pub frame: (u32, u32),
}

impl Crop<'_> {
    /// Luminance and saturation (max - min) at frame coordinates, if inside the region.
    fn pixel(&self, fx: f32, fy: f32) -> Option<(f32, f32)> {
        let x = fx.round() as i64 - self.rect.0 as i64;
        let y = fy.round() as i64 - self.rect.1 as i64;
        if x < 0 || y < 0 || x >= self.rect.2 as i64 || y >= self.rect.3 as i64 {
            return None;
        }
        let i = (y as usize * self.rect.2 as usize + x as usize) * 4;
        let p = self.bgra.get(i..i + 3)?;
        let (b, g, r) = (p[0] as f32, p[1] as f32, p[2] as f32);
        Some((0.114 * b + 0.587 * g + 0.299 * r, r.max(g).max(b) - r.min(g).min(b)))
    }

    /// Red, green, blue at frame coordinates, if inside the region.
    fn rgb(&self, fx: u32, fy: u32) -> Option<(f32, f32, f32)> {
        let x = fx.checked_sub(self.rect.0)?;
        let y = fy.checked_sub(self.rect.1)?;
        if x >= self.rect.2 || y >= self.rect.3 {
            return None;
        }
        let i = (y as usize * self.rect.2 as usize + x as usize) * 4;
        let p = self.bgra.get(i..i + 3)?;
        Some((p[2] as f32, p[1] as f32, p[0] as f32))
    }
}

/// How much of the banner ring is on screen, 0..1.
///
/// For each angle, the ring line must be bright and nearly white, with
/// darker pixels just inside and just outside it. Stretched resolutions
/// (4:3 shown on a 16:9 frame) turn the ring into an ellipse, so a wider
/// horizontal radius is tried too.
pub fn ring_score(c: &Crop) -> f32 {
    ring_best(c).0
}

/// Best score and the radius (1080p pixels) it was found at.
fn ring_best(c: &Crop) -> (f32, f32) {
    let (fw, fh) = (c.frame.0 as f32, c.frame.1 as f32);
    let s = fh / 1080.0;
    let mut x_scales = vec![1.0f32];
    if fw / fh > 1.5 {
        x_scales.push((fw / fh) / (4.0 / 3.0));
    }
    let mut best = (0f32, 0f32);
    for xs in x_scales {
        // Small vertical tolerance for layout and capture differences.
        for dy in [-2.0f32, 0.0, 2.0] {
            // Banner styles draw their ring at slightly different sizes (about 52–60 px at 1080p).
            for k in 0..=RADII {
                let r = (RADIUS_MIN + (RADIUS_MAX - RADIUS_MIN) * k as f32 / RADII as f32) * fh;
                let score = ring_at(c, fw / 2.0, CENTER_Y * fh + dy * s, r, xs, s);
                if score > best.0 {
                    best = (score, r / s);
                }
            }
        }
    }
    best
}

fn ring_at(c: &Crop, cx: f32, cy: f32, r: f32, xs: f32, s: f32) -> f32 {
    let mut hits = 0;
    for k in 0..ANGLES {
        let a = k as f32 / ANGLES as f32 * std::f32::consts::TAU;
        let (dx, dy) = (a.cos() * xs, a.sin());
        let at = |d: f32| c.pixel(cx + dx * d, cy + dy * d);
        // The line itself: the brightest sample across its width.
        let mut line: Option<(f32, f32)> = None;
        let mut d = r - 2.0 * s;
        while d <= r + 2.0 * s {
            if let Some(p) = at(d) {
                if line.map(|l| p.0 > l.0).unwrap_or(true) {
                    line = Some(p);
                }
            }
            d += 0.5_f32.max(0.5 * s);
        }
        let (Some((lum, sat)), Some(inner), Some(outer)) = (line, at(r - 6.0 * s), at(r + 6.0 * s)) else { continue };
        if lum >= 160.0 && sat <= 70.0 && lum - inner.0 >= 30.0 && lum - outer.0 >= 30.0 {
            hits += 1;
        }
    }
    hits as f32 / ANGLES as f32
}

/// Ring score at or above this means the banner is showing. On 27 labelled
/// clips, frames without a banner scored under 0.3 (none in 0.3–0.5), and
/// banners with a broken ring (the gold "X" style) score about 0.45–0.55.
pub const ON: f32 = 0.45;
/// Below this the banner is gone.
pub const OFF: f32 = 0.30;

/// A banner's intro animation can flicker the ring; real kills in a row are
/// at least this far apart (seconds).
const MIN_GAP: f32 = 0.55;

/// Turns ring scores over time into one kill per banner.
#[derive(Default)]
pub struct Tracker {
    showing: bool,
    /// Consecutive samples above `ON` while hidden / below `OFF` while showing.
    seen: u32,
    missed: u32,
    last_kill: Option<f32>,
}

impl Tracker {
    /// Feed one score taken at `t` seconds; true when a new banner just appeared.
    pub fn push(&mut self, t: f32, score: f32) -> bool {
        let fired = self.step(score);
        if fired && self.last_kill.map(|k| t - k < MIN_GAP).unwrap_or(false) {
            // Same banner flickering, not a new kill.
            return false;
        }
        if fired {
            self.last_kill = Some(t);
        }
        fired
    }

    fn step(&mut self, score: f32) -> bool {
        if self.showing {
            if score < OFF {
                self.missed += 1;
                // The banner replays its intro for each new kill, which hides
                // the ring for a moment; one low sample is enough to re-arm.
                if self.missed >= 1 {
                    self.showing = false;
                    self.seen = 0;
                }
            } else {
                self.missed = 0;
            }
            return false;
        }
        if score >= ON {
            self.seen += 1;
            // Two samples in a row, or one very clear one.
            if self.seen >= 2 || score >= 0.8 {
                self.showing = true;
                self.missed = 0;
                return true;
            }
        } else {
            self.seen = 0;
        }
        false
    }
}

/// Turns "is your death bar in the killfeed" over time into one death per
/// entry (an entry stays up for several seconds).
#[derive(Default)]
pub struct DeathTracker {
    seen: u32,
    showing: bool,
    last: Option<f32>,
}

/// A killfeed entry stays up 5–7 s and fades out; while fading, the bar can
/// dip and come back. Nobody dies twice this fast.
const DEATH_COOLDOWN: f32 = 8.0;

impl DeathTracker {
    /// Feed one sample taken at `t` seconds; true when your death just showed.
    pub fn push(&mut self, t: f32, bar: bool) -> bool {
        if !bar {
            self.seen = 0;
            self.showing = false;
            return false;
        }
        self.seen += 1;
        // Two samples in a row, so a stray yellow flash doesn't count.
        if self.seen >= 2 && !self.showing {
            self.showing = true;
            if self.last.map(|l| t - l < DEATH_COOLDOWN).unwrap_or(false) {
                return false;
            }
            self.last = Some(t);
            return true;
        }
        false
    }
}

pub fn run(game: String, tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>, shared: Arc<VideoShared>) {
    shared.probe_regions.lock().extend([REGION, KILLFEED]);
    let mut kills = Tracker::default();
    let mut deaths = DeathTracker::default();
    let started = Instant::now();
    let mut last_probe_time = 0i64;
    let send = |kind: EventKind| {
        let _ = tx.try_send(GameEvent { kind, at: Instant::now(), game: game.clone() });
    };
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(30));
        let (score, bar) = {
            let p = shared.probes.lock();
            let Some(p) = p.as_ref() else { continue };
            if p.time == last_probe_time {
                continue;
            }
            last_probe_time = p.time;
            let find = |f: (f32, f32, f32, f32)| {
                let want_x = (f.0 * p.size.0 as f32) as u32;
                p.regions.iter().find(|(r, _)| r.0.abs_diff(want_x) <= 1).map(|(rect, px)| Crop { bgra: px, rect: *rect, frame: p.size })
            };
            (find(REGION).map(|c| ring_score(&c)), find(KILLFEED).map(|c| own_death_bar(&c)))
        };
        if let Some(score) = score {
            if kills.push(started.elapsed().as_secs_f32(), score) {
                send(EventKind::Kill);
            }
        }
        if let Some(bar) = bar {
            if deaths.push(started.elapsed().as_secs_f32(), bar) {
                send(EventKind::Death);
            }
        }
    }
    shared.probe_regions.lock().retain(|r| *r != REGION && *r != KILLFEED);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a white ring on a dark frame where the banner would be.
    fn frame_with_ring(w: u32, h: u32, ring: bool) -> (Vec<u8>, (u32, u32, u32, u32)) {
        let rect = region_rect(REGION, w, h);
        let mut px = vec![0u8; (rect.2 * rect.3 * 4) as usize];
        let (cx, cy, r) = (w as f32 / 2.0, CENTER_Y * h as f32, 0.0482 * h as f32);
        let thick = 2.0 * h as f32 / 1080.0;
        for y in 0..rect.3 {
            for x in 0..rect.2 {
                let (fx, fy) = ((rect.0 + x) as f32, (rect.1 + y) as f32);
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                let v = if ring && (d - r).abs() <= thick { 240 } else { 60 };
                let i = ((y * rect.2 + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        (px, rect)
    }

    /// Same rounding as the capture's probe reader.
    fn region_rect(f: (f32, f32, f32, f32), sw: u32, sh: u32) -> (u32, u32, u32, u32) {
        let x = ((f.0 * sw as f32) as u32).min(sw - 1);
        let y = ((f.1 * sh as f32) as u32).min(sh - 1);
        (x, y, ((f.2 * sw as f32) as u32).min(sw - x), ((f.3 * sh as f32) as u32).min(sh - y))
    }

    #[test]
    fn finds_ring_at_common_sizes() {
        for (w, h) in [(1920, 1080), (2560, 1440), (1280, 720), (3840, 2160)] {
            let (px, rect) = frame_with_ring(w, h, true);
            let s = ring_score(&Crop { bgra: &px, rect, frame: (w, h) });
            assert!(s > 0.9, "{w}x{h}: {s}");
            let (px, rect) = frame_with_ring(w, h, false);
            let s = ring_score(&Crop { bgra: &px, rect, frame: (w, h) });
            assert!(s < 0.05, "{w}x{h} empty: {s}");
        }
    }

    #[test]
    fn one_kill_per_banner() {
        let mut t = Tracker::default();
        // 5 samples a second.
        let scores = [0.0, 0.6, 0.7, 0.9, 0.9, 0.5, 0.9, 0.1, 0.0, 0.85, 0.9, 0.0];
        let kills: Vec<usize> = scores.iter().enumerate().filter(|(i, s)| t.push(*i as f32 * 0.2, **s)).map(|(i, _)| i).collect();
        assert_eq!(kills, vec![2, 9]);
    }

    #[test]
    fn flicker_is_not_a_second_kill() {
        let mut t = Tracker::default();
        // 10 samples a second: a dip 0.3 s after the banner appears.
        let scores = [0.0, 0.9, 0.9, 0.1, 0.9, 0.9, 0.9];
        let kills = scores.iter().enumerate().filter(|(i, s)| t.push(*i as f32 * 0.1, **s)).count();
        assert_eq!(kills, 1);
    }

    /// Scores the detector against Medal's labelled Valorant clips.
    /// `LUMA_VAL_LABELS=labels.json cargo test valorant::tests::scan -- --ignored --nocapture`
    /// (needs ffmpeg on PATH; labels: [{path, events: [{t, name}]}]).
    #[test]
    #[ignore]
    fn scan() {
        use std::io::Read;
        let Ok(labels) = std::env::var("LUMA_VAL_LABELS") else { return };
        let fps: f32 = std::env::var("LUMA_VAL_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(5.0);
        let verbose = std::env::var("LUMA_VAL_VERBOSE").is_ok();
        let clips: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(labels).unwrap()).unwrap();
        let (mut tp, mut fp, mut fneg) = (0, 0, 0);
        // Scores of frames far from any labelled kill, in tenths.
        let mut far_hist = [0usize; 11];
        for clip in clips {
            let path = clip["path"].as_str().unwrap();
            let kills: Vec<f32> = clip["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| {
                    let n = e["name"].as_str().unwrap_or("");
                    n == "Kill" || n == "Ace" || (n.len() == 2 && n.ends_with('K'))
                })
                .map(|e| e["t"].as_f64().unwrap() as f32)
                .collect();
            let (w, h) = (1920u32, 1080u32);
            let rect = region_rect(REGION, w, h);
            let mut child = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-i", path, "-vf"])
                .arg(format!("fps={fps},scale={w}:{h},crop={}:{}:{}:{}", rect.2, rect.3, rect.0, rect.1))
                .args(["-pix_fmt", "bgra", "-f", "rawvideo", "-"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("ffmpeg");
            let mut out = child.stdout.take().unwrap();
            let mut buf = vec![0u8; (rect.2 * rect.3 * 4) as usize];
            let mut tracker = Tracker::default();
            let mut found = Vec::new();
            let mut i = 0;
            let mut trace = String::new();
            while out.read_exact(&mut buf).is_ok() {
                let t = i as f32 / fps;
                let (s, r) = ring_best(&Crop { bgra: &buf, rect, frame: (w, h) });
                if kills.iter().all(|k| (t - k).abs() > 4.0) {
                    far_hist[(s * 10.0).floor().clamp(0.0, 10.0) as usize] += 1;
                }
                if verbose && s > 0.2 {
                    trace.push_str(&format!("{:.1}:{:.2}@{:.0} ", t, s, r));
                }
                if tracker.push(t, s) {
                    found.push(t);
                }
                i += 1;
            }
            let _ = child.wait();
            // A detection matches a labelled kill if it lands 0..2.5 s after it.
            let mut used = vec![false; found.len()];
            let mut missed = Vec::new();
            for k in &kills {
                match found.iter().enumerate().position(|(j, f)| !used[j] && *f >= k - 0.3 && *f <= k + 2.5) {
                    Some(j) => {
                        used[j] = true;
                        tp += 1;
                    }
                    None => {
                        fneg += 1;
                        missed.push(*k);
                    }
                }
            }
            let extra: Vec<f32> = found.iter().zip(&used).filter(|(_, u)| !**u).map(|(f, _)| *f).collect();
            fp += extra.len();
            let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy();
            println!("{name}: labels {kills:?} found {found:?} missed {missed:?} extra {extra:?}");
            if verbose {
                println!("  {trace}");
            }
        }
        println!("far-from-kill score histogram (0.0..1.0 by tenths): {far_hist:?}");
        println!("TP {tp}  FP {fp}  FN {fneg}  recall {:.2}  precision {:.2}", tp as f32 / (tp + fneg).max(1) as f32, tp as f32 / (tp + fp).max(1) as f32);
    }

    /// A killfeed strip: a dark background with, optionally, one entry
    /// whose bar beside the victim portrait has the given colour.
    fn killfeed(w: u32, h: u32, bar: Option<[u8; 3]>) -> (Vec<u8>, (u32, u32, u32, u32)) {
        let rect = region_rect(KILLFEED, w, h);
        let mut px = vec![0u8; (rect.2 * rect.3 * 4) as usize];
        let s = h as f32 / 1080.0;
        for y in 0..rect.3 {
            for x in 0..rect.2 {
                let (fx, fy) = ((rect.0 + x) as f32, (rect.1 + y) as f32);
                let in_bar = fx >= w as f32 - 30.0 * s && fx < w as f32 - 17.0 * s && fy >= 140.0 * s && fy < 170.0 * s;
                let [r, g, b] = match bar {
                    Some(c) if in_bar => c,
                    _ => [40, 40, 50],
                };
                let i = ((y * rect.2 + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        (px, rect)
    }

    #[test]
    fn finds_own_death_bar() {
        for (w, h) in [(1920, 1080), (2560, 1440), (1280, 720)] {
            let check = |bar| {
                let (px, rect) = killfeed(w, h, bar);
                own_death_bar(&Crop { bgra: &px, rect, frame: (w, h) })
            };
            // Measured on real deaths.
            assert!(check(Some([232, 242, 122])), "{w}x{h}");
            // An ally dying (teal) or an enemy dying (red) is not you.
            assert!(!check(Some([125, 200, 170])), "{w}x{h} teal");
            assert!(!check(Some([241, 173, 153])), "{w}x{h} red");
            assert!(!check(None));
        }
    }

    #[test]
    fn one_death_per_entry() {
        let mut d = DeathTracker::default();
        // 5 samples a second; the entry fades and the bar dips then returns.
        let bars = [false, true, true, true, true, false, false, true, true, true, false];
        let deaths: Vec<usize> = bars.iter().enumerate().filter(|(i, b)| d.push(*i as f32 * 0.2, **b)).map(|(i, _)| i).collect();
        assert_eq!(deaths, vec![2]);
        // A real second death later in the match (after a revive) still counts.
        assert!(!d.push(20.0, true));
        assert!(d.push(20.2, true));
    }

    /// Scores the death detector against Medal's "Death" labels (same setup as `scan`).
    #[test]
    #[ignore]
    fn scan_deaths() {
        use std::io::Read;
        let Ok(labels) = std::env::var("LUMA_VAL_LABELS") else { return };
        let fps = 5.0f32;
        let clips: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(labels).unwrap()).unwrap();
        let (mut tp, mut fp, mut fneg) = (0, 0, 0);
        for clip in clips {
            let path = clip["path"].as_str().unwrap();
            let deaths: Vec<f32> =
                clip["events"].as_array().unwrap().iter().filter(|e| e["name"].as_str() == Some("Death")).map(|e| e["t"].as_f64().unwrap() as f32).collect();
            let (w, h) = (1920u32, 1080u32);
            let rect = region_rect(KILLFEED, w, h);
            let mut child = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-i", path, "-vf"])
                .arg(format!("fps={fps},scale={w}:{h},crop={}:{}:{}:{}", rect.2, rect.3, rect.0, rect.1))
                .args(["-pix_fmt", "bgra", "-f", "rawvideo", "-"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("ffmpeg");
            let mut out = child.stdout.take().unwrap();
            let mut buf = vec![0u8; (rect.2 * rect.3 * 4) as usize];
            let mut tracker = DeathTracker::default();
            let mut found = Vec::new();
            let mut i = 0;
            while out.read_exact(&mut buf).is_ok() {
                let t = i as f32 / fps;
                if tracker.push(t, own_death_bar(&Crop { bgra: &buf, rect, frame: (w, h) })) {
                    found.push(t);
                }
                i += 1;
            }
            let _ = child.wait();
            let mut used = vec![false; found.len()];
            for d in &deaths {
                match found.iter().enumerate().position(|(j, f)| !used[j] && *f >= d - 0.3 && *f <= d + 2.0) {
                    Some(j) => {
                        used[j] = true;
                        tp += 1;
                    }
                    None => fneg += 1,
                }
            }
            let extra: Vec<f32> = found.iter().zip(&used).filter(|(_, u)| !**u).map(|(f, _)| *f).collect();
            fp += extra.len();
            if !deaths.is_empty() || !extra.is_empty() {
                let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy();
                println!("{name}: deaths {deaths:?} found {found:?} extra {extra:?}");
            }
        }
        println!("deaths TP {tp}  FP {fp}  FN {fneg}");
    }
}
