//! Pictures in the UI: local thumbnails (made in the background) and
//! remote images from Medal (downloaded once into the cache folder).
//! Both end up as files that GPUI's `img(path)` draws.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{div, img, prelude::*, px, AnyElement, App, Global, ObjectFit};

use super::theme::*;

#[derive(Default)]
struct Images {
    /// None = still being made / downloaded, or failed.
    files: HashMap<String, Option<PathBuf>>,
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
    if let Some(s) = state(cx).files.get(&key) {
        return s.clone();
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
        let small = img.resize(320, 320 * img.height() / img.width().max(1), image::imageops::FilterType::Triangle);
        small.to_rgb8().save_with_format(&out, image::ImageFormat::Jpeg).ok()?;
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

/// Forgets a clip's thumbnail (after an edit).
pub fn forget_thumb(clip: &Path, cx: &mut App) {
    state(cx).files.remove(&format!("clip:{}", clip.display()));
}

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
        let bytes = reqwest::blocking::get(&url).ok()?.bytes().ok()?;
        // Shrink to what the page shows (≤ 480 px wide) so drawing stays fast,
        // and store as JPEG (Medal serves webp/png too).
        let img = image::load_from_memory(&bytes).ok()?;
        let img = if img.width() > 480 { img.resize(480, 480 * img.height() / img.width().max(1), image::imageops::FilterType::Triangle) } else { img };
        img.to_rgb8().save_with_format(&out, image::ImageFormat::Jpeg).ok()?;
        Some(out)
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
    let files: Vec<PathBuf> = state(cx).files.drain().filter_map(|(_, p)| p).collect();
    for p in files.into_iter().chain(extra) {
        gpui::ImageSource::from(p.as_path()).remove_asset(cx);
    }
}
