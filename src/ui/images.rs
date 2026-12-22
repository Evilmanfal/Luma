//! Pictures in the UI: local thumbnails (made in the background) and
//! remote images from Medal (downloaded once into the cache folder).
//! Both end up as files that GPUI's `img(path)` draws.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{div, img, prelude::*, px, AnyElement, App, Global, ObjectFit};

use super::theme::*;

/// How many pictures stay decoded (in memory and on the GPU) at once. A
/// screen of the clips grid shows a few dozen; past this, the ones drawn
/// longest ago are let go and read from their files again if scrolled back to.
/// About 230 KB each for a 320 px thumbnail.
const KEEP_DECODED: usize = 240;
/// Pictures are let go in batches, so it isn't a scan on every draw.
const EVICT_BATCH: usize = 40;

#[derive(Default)]
struct Images {
    /// None = still being made / downloaded, or failed.
    files: HashMap<String, Option<PathBuf>>,
    /// Picture file → when it was last drawn (a counter), for the ones GPUI
    /// may have decoded.
    used: HashMap<PathBuf, u64>,
    clock: u64,
}

impl Global for Images {}

fn state(cx: &mut App) -> &mut Images {
    if !cx.has_global::<Images>() {
        cx.set_global(Images::default());
    }
    cx.global_mut::<Images>()
}

fn hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn request(key: String, cx: &mut App, make: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> Option<PathBuf> {
    if let Some(s) = state(cx).files.get(&key).cloned() {
        if let Some(p) = &s {
            touch(p, cx);
        }
        return s;
    }
    state(cx).files.insert(key.clone(), None);
    cx.spawn(async move |cx| {
        let path = cx.background_executor().spawn(async move { make() }).await;
        let _ = cx.update(|cx| {
            if path.is_some() {
                state(cx).files.insert(key, path);
                cx.refresh_windows();
            }
        });
    })
    .detach();
    None
}

/// Marks a picture as drawn now, and lets go of the ones drawn longest ago
/// once more than `KEEP_DECODED` are held.
pub fn touch(path: &Path, cx: &mut App) {
    let st = state(cx);
    st.clock += 1;
    let now = st.clock;
    st.used.insert(path.to_path_buf(), now);
    if st.used.len() <= KEEP_DECODED + EVICT_BATCH {
        return;
    }
    let mut by_age: Vec<(u64, PathBuf)> = st.used.iter().map(|(p, t)| (*t, p.clone())).collect();
    by_age.sort_unstable_by_key(|(t, _)| *t);
    let n = st.used.len() - KEEP_DECODED;
    let drop: Vec<PathBuf> = by_age.into_iter().take(n).map(|(_, p)| p).collect();
    for p in &drop {
        st.used.remove(p);
    }
    // After this draw: the window being drawn is out of GPUI's window list
    // until it's done, so freeing now would leave its texture behind.
    cx.defer(move |cx| {
        for p in drop {
            // Drawn again in the meantime? Keep it.
            if !state(cx).used.contains_key(&p) {
                gpui::ImageSource::from(p.as_path()).free(cx);
            }
        }
    });
}

/// A clip's thumbnail file (made in the background the first time).
pub fn clip_thumb(clip: &Path, screenshot: bool, cx: &mut App) -> Option<PathBuf> {
    let key = format!("clip:{}", clip.display());
    let clip = clip.to_path_buf();
    request(key, cx, move || {
        crate::capture::mf::init_thread();
        crate::media::thumbnail(&clip, screenshot).ok()
    })
}

/// A small (320 px) copy of a big picture — Medal's thumbnails are 1680 px,
/// and hundreds of those at full size would use gigabytes of memory.
pub fn small_copy(src: &Path, cx: &mut App) -> Option<PathBuf> {
    let key = format!("small:{}", src.display());
    let src = src.to_path_buf();
    request(key, cx, move || {
        let out = crate::paths::thumbs_dir().join(format!("{:016x}.s.jpg", hash(&src.to_string_lossy())));
        let fresh = |o: &Path| -> bool {
            let (Ok(a), Ok(b)) = (std::fs::metadata(o).and_then(|m| m.modified()), std::fs::metadata(&src).and_then(|m| m.modified())) else { return false };
            a >= b
        };
        if fresh(&out) {
            return Some(out);
        }
        let img = image::open(&src).ok()?;
        let small = img.resize(320, tall(&img, 320), image::imageops::FilterType::Triangle);
        let tmp = out.with_extension("tmp");
        small.to_rgb8().save_with_format(&tmp, image::ImageFormat::Jpeg).ok()?;
        std::fs::rename(&tmp, &out).ok()?;
        Some(out)
    })
}

/// A large, sharp picture of a clip for the featured spot (1280 px wide).
pub fn clip_hero(clip: &Path, screenshot: bool, cx: &mut App) -> Option<PathBuf> {
    let key = format!("hero:{}", clip.display());
    let clip = clip.to_path_buf();
    request(key, cx, move || {
        crate::capture::mf::init_thread();
        crate::media::thumbnail_sized(&clip, screenshot, 1280).ok()
    })
}

/// Forgets a clip's thumbnail and hero image (after an edit) and frees their decoded textures.
pub fn forget_thumb(clip: &Path, cx: &mut App) {
    let mut drop = Vec::new();
    let st = state(cx);
    for key in [format!("clip:{}", clip.display()), format!("hero:{}", clip.display())] {
        if let Some(Some(p)) = st.files.remove(&key) {
            st.used.remove(&p);
            drop.push(p);
        }
    }
    if drop.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for p in drop {
            if !state(cx).used.contains_key(&p) {
                gpui::ImageSource::from(p.as_path()).free(cx);
            }
        }
    });
}

/// How tall a picture is once it's `w` wide.
fn tall(img: &image::DynamicImage, w: u32) -> u32 {
    (w as u64 * img.height() as u64 / img.width().max(1) as u64).clamp(1, 16_384) as u32
}

/// The biggest picture that's downloaded.
const MOST_BYTES: u64 = 32 * 1024 * 1024;

/// A remote image, cached on disk.
pub fn remote(url: &str, cx: &mut App) -> Option<PathBuf> {
    if url.is_empty() {
        return None;
    }
    let key = format!("url:{url}");
    let url = url.to_string();
    request(key, cx, move || {
        let out = crate::paths::cache_dir().join(format!("{:016x}.jpg", hash(&url)));
        if out.exists() {
            return Some(out);
        }
        // (Whatever an address leads to: a web picture, of a size one can be.)
        let answer = http().get(crate::win::https_url(&url)?).send().ok()?.error_for_status().ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(answer, MOST_BYTES + 1), &mut bytes).ok()?;
        if bytes.len() as u64 > MOST_BYTES {
            return None;
        }
        // Shrink to what the page shows (≤ 480 px wide) so drawing stays fast,
        // and store as JPEG (Medal serves webp/png too).
        let mut read = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(8192), Some(8192), Some(300_000_000));
        read.limits(limits);
        let img = read.decode().ok()?;
        let img = if img.width() > 480 { img.resize(480, tall(&img, 480), image::imageops::FilterType::Triangle) } else { img };
        // Written whole, then renamed: a half-written file would be used for good.
        let tmp = out.with_extension(format!("{}.tmp", std::process::id()));
        img.to_rgb8().save_with_format(&tmp, image::ImageFormat::Jpeg).ok()?;
        std::fs::rename(&tmp, &out).ok()?;
        Some(out)
    })
}

/// One HTTP client for every picture download: connections and TLS sessions
/// are reused (a Medal page loads dozens of avatars and thumbnails), and a
/// stalled download can't hold a background thread for good.
fn http() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new())
    })
}

/// A picture filling a box, with a dark placeholder while it loads.
pub fn picture(path: Option<PathBuf>, w: f32, h: f32, radius: f32) -> AnyElement {
    match path {
        Some(p) => img(p).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover).rounded(px(radius)).flex_none().into_any_element(),
        None => div().w(px(w)).h(px(h)).rounded(px(radius)).bg(rgb(PANEL_2)).flex_none().into_any_element(),
    }
}

pub fn avatar(url: &str, size: f32, cx: &mut App) -> AnyElement {
    let p = remote(url, cx);
    match p {
        Some(p) => img(p).size(px(size)).rounded(px(size)).flex_none().into_any_element(),
        None => div().size(px(size)).rounded(px(size)).bg(rgb(PANEL_2)).flex_none().into_any_element(),
    }
}

/// Forgets every picture GPUI has decoded (Luma went to the tray): they're
/// read from their files again the next time they're shown. `extra`: other
/// picture files drawn straight from disk (Medal's own thumbnails).
pub fn free_all(extra: Vec<PathBuf>, cx: &mut App) {
    state(cx).used.clear();
    let files: Vec<PathBuf> = state(cx).files.drain().filter_map(|(_, p)| p).collect();
    for p in files.into_iter().chain(extra) {
        gpui::ImageSource::from(p.as_path()).remove_asset(cx);
    }
}
