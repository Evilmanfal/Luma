//! Screen-reading auto-clip for games without an event API (Valorant,
//! Fortnite, Apex, Overwatch...). It only looks at frames Luma already
//! captures; nothing touches the game.
//!
//! Each game has a screen area where its kill notice appears. Luma learns
//! what that notice looks like from examples the player "teaches" it
//! (Settings → Auto-clip → Teach, then press the teach hotkey right when the
//! notice is on screen). Afterwards a frame that matches a learned example
//! closely enough counts as a kill.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::{EventKind, GameEvent};
use crate::capture::video::VideoShared;

/// Downscaled template size.
const TW: usize = 64;
const TH: usize = 24;
/// How alike (normalized correlation) a frame must be to an example.
const MATCH: f32 = 0.82;

/// Where each game shows the "you got a kill" notice, as screen fractions (x, y, w, h).
pub fn kill_region(game: &str) -> (f32, f32, f32, f32) {
    match game {
        // Kill banner with the kill-count icons, bottom centre.
        "VALORANT" => (0.40, 0.70, 0.20, 0.14),
        // "ELIMINATED <name>" text, middle of the screen.
        "Fortnite" => (0.33, 0.62, 0.34, 0.08),
        // Kill notice, middle-lower.
        "Apex Legends" => (0.38, 0.56, 0.24, 0.10),
        // Elimination text under the crosshair.
        "Overwatch 2" => (0.38, 0.62, 0.24, 0.08),
        _ => (0.35, 0.62, 0.30, 0.16),
    }
}

/// Set by the "teach" hotkey: the next probe becomes an example.
pub static TEACH: AtomicBool = AtomicBool::new(false);
/// Bumped whenever templates are added or cleared so `vision::run` skips periodic disk reads.
static TEMPLATES_GEN: AtomicU64 = AtomicU64::new(0);
/// Last teach result for the UI.
pub static LAST_TEACH: Mutex<Option<String>> = Mutex::new(None);

pub fn templates_dir(game: &str) -> PathBuf {
    let d = crate::paths::data_dir().join("vision").join(crate::paths::sanitize(game));
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn template_count(game: &str) -> usize {
    std::fs::read_dir(templates_dir(game)).map(|r| r.flatten().filter(|e| e.path().extension().map(|x| x == "png").unwrap_or(false)).count()).unwrap_or(0)
}

pub fn clear_templates(game: &str) {
    let _ = std::fs::remove_dir_all(templates_dir(game));
    TEMPLATES_GEN.fetch_add(1, Ordering::Relaxed);
}

/// BGRA region → small grayscale vector, mean 0 / unit length (for correlation).
fn signature(bgra: &[u8], w: u32, h: u32) -> Vec<f32> {
    normalize(small_gray(bgra, w, h))
}

/// BGRA region → TW×TH grayscale (box-averaged).
fn small_gray(bgra: &[u8], w: u32, h: u32) -> Vec<f32> {
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![0f32; TW * TH];
    for ty in 0..TH {
        for tx in 0..TW {
            let (x0, x1) = (tx * w / TW, ((tx + 1) * w / TW).max(tx * w / TW + 1));
            let (y0, y1) = (ty * h / TH, ((ty + 1) * h / TH).max(ty * h / TH + 1));
            let mut sum = 0f32;
            let mut n = 0f32;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let i = (y * w + x) * 4;
                    if i + 2 < bgra.len() {
                        sum += 0.114 * bgra[i] as f32 + 0.587 * bgra[i + 1] as f32 + 0.299 * bgra[i + 2] as f32;
                        n += 1.0;
                    }
                }
            }
            out[ty * TW + tx] = if n > 0.0 { sum / n } else { 0.0 };
        }
    }
    out
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    for x in &mut v {
        *x -= mean;
    }
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len > 1e-3 {
        for x in &mut v {
            *x /= len;
        }
    }
    v
}

fn correlate(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn load_templates(game: &str) -> Vec<Vec<f32>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(templates_dir(game)) else { return out };
    for e in rd.flatten() {
        if let Ok(img) = image::open(e.path()) {
            let g = img.to_luma8();
            if g.width() as usize == TW && g.height() as usize == TH {
                out.push(normalize(g.into_raw().into_iter().map(|p| p as f32).collect()));
            }
        }
    }
    out
}

fn save_template(game: &str, bgra: &[u8], w: u32, h: u32) -> Result<PathBuf, String> {
    // Store the small grayscale image (not normalized) so it can be looked at.
    let gray: Vec<u8> = small_gray(bgra, w, h).into_iter().map(|v| v.clamp(0.0, 255.0) as u8).collect();
    let path = templates_dir(game).join(format!("{}.png", crate::paths::unix_now()));
    image::save_buffer(&path, &gray, TW as u32, TH as u32, image::ColorType::L8).map_err(|e| e.to_string())?;
    TEMPLATES_GEN.fetch_add(1, Ordering::Relaxed);
    Ok(path)
}

pub fn run(game: String, tx: async_channel::Sender<GameEvent>, stop: Arc<AtomicBool>, shared: Arc<VideoShared>) {
    let region = kill_region(&game);
    let mut templates = load_templates(&game);
    let mut seen_gen = TEMPLATES_GEN.load(Ordering::Relaxed);
    let mut probing = false;
    let set_probing = |on: bool, probing: &mut bool| {
        if on && !*probing {
            shared.probe_regions.lock().push(region);
            *probing = true;
        } else if !on && *probing {
            shared.probe_regions.lock().retain(|r| *r != region);
            *probing = false;
        }
    };
    let mut last_hit: Option<Instant> = None;
    let mut was_matching = false;
    let mut last_probe_time = 0i64;
    while !stop.load(Ordering::Relaxed) {
        let gen = TEMPLATES_GEN.load(Ordering::Relaxed);
        if gen != seen_gen {
            seen_gen = gen;
            templates = load_templates(&game);
        }
        let want_probe = !templates.is_empty() || TEACH.load(Ordering::Relaxed);
        set_probing(want_probe, &mut probing);
        if !want_probe {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        std::thread::sleep(Duration::from_millis(100));
        let probe = {
            let p = shared.probes.lock();
            match p.as_ref() {
                Some(p) if p.time != last_probe_time => {
                    last_probe_time = p.time;
                    p.regions.iter().find(|(r, _)| {
                        let fx = r.0 as f32 / p.size.0 as f32;
                        (fx - region.0).abs() < 0.01
                    }).map(|((_, _, w, h), px)| (*w, *h, px.clone()))
                }
                _ => None,
            }
        };
        let Some((w, h, px)) = probe else { continue };
        if TEACH.swap(false, Ordering::Relaxed) {
            let msg = match save_template(&game, &px, w, h) {
                Ok(_) => {
                    seen_gen = TEMPLATES_GEN.load(Ordering::Relaxed);
                    templates = load_templates(&game);
                    format!("Learned a kill notice for {game} ({} examples)", templates.len())
                }
                Err(e) => format!("Couldn't save the example: {e}"),
            };
            *LAST_TEACH.lock() = Some(msg);
            continue;
        }
        if templates.is_empty() {
            continue;
        }
        let sig = signature(&px, w, h);
        let best = templates.iter().map(|t| correlate(&sig, t)).fold(f32::MIN, f32::max);
        let matching = best >= MATCH;
        // A new notice = the region starts matching after not matching,
        // or keeps matching but changed (Valorant adds an icon per kill).
        let fresh = matching && (!was_matching || last_hit.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(true));
        if fresh {
            last_hit = Some(Instant::now());
            let _ = tx.try_send(GameEvent { kind: EventKind::Kill, at: Instant::now(), game: game.clone() });
        }
        was_matching = matching;
    }
    set_probing(false, &mut probing);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_image_matches() {
        let w = 200u32;
        let h = 80u32;
        let mut img = vec![0u8; (w * h * 4) as usize];
        for (i, p) in img.chunks_exact_mut(4).enumerate() {
            let v = ((i % 37) * 7) as u8;
            p.copy_from_slice(&[v, v, v, 255]);
        }
        let a = signature(&img, w, h);
        assert!(correlate(&a, &a) > 0.99);
    }
}
