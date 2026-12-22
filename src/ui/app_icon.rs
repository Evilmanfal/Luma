//! Your own picture for Luma's icon in the top left (Settings → App → Look).
//!
//! The picture is checked when it's chosen (PNG or JPG, square, big enough to
//! stay sharp), and a copy is kept in Luma's data folder, so the original can
//! move or go. It's drawn by shrinking that copy once to exactly the icon's
//! pixel size with a high-quality filter: never stretched up (blurry) or
//! shrunk on the fly (blocky).

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use image::imageops::FilterType;

/// The smallest picture accepted: the icon is 26 px, so this stays sharp
/// even with Windows' display scaling at 300% (78 px).
pub const MIN_SIDE: u32 = 128;
/// The biggest accepted (anything larger only costs memory and time).
pub const MAX_SIDE: u32 = 2048;
/// The copy kept: plenty for any scaling, and small on disk.
const KEPT_SIDE: u32 = 256;

/// Bumped when the picture changes, so the drawn copy is made again.
static GENERATION: AtomicU32 = AtomicU32::new(0);

fn kept_path() -> std::path::PathBuf {
    crate::paths::data_dir().join("app-icon.png")
}

/// Uses the picture at `path` as Luma's icon, or says why it can't.
pub fn set_from(path: &Path) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return Err("Pick a PNG or JPG picture".into());
    }
    let cant = |e| format!("Couldn't open that picture: {e}");
    // Its size first: a huge one would take gigabytes just to say no to.
    let (w, h) = image::image_dimensions(path).map_err(cant)?;
    check_size(w, h)?;
    let img = image::open(path).map_err(cant)?;
    // Square it exactly (a pixel or two off is fine) and keep a 256 px copy.
    let side = w.min(h);
    let rgba = img.to_rgba8();
    let square = image::imageops::crop_imm(&rgba, (w - side) / 2, (h - side) / 2, side, side).to_image();
    let kept = if side > KEPT_SIDE { image::imageops::resize(&square, KEPT_SIDE, KEPT_SIDE, FilterType::Lanczos3) } else { square };
    kept.save(kept_path()).map_err(|e| format!("Couldn't save the icon: {e}"))?;
    GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// The size rules: square (within 2%), between MIN_SIDE and MAX_SIDE.
fn check_size(w: u32, h: u32) -> Result<(), String> {
    let (long, short) = (w.max(h), w.min(h));
    if (long - short) as f32 > long as f32 * 0.02 {
        return Err(format!("That picture is {w}×{h}: the icon needs a square one"));
    }
    if short < MIN_SIDE {
        return Err(format!("That picture is {w}×{h}: it needs to be at least {MIN_SIDE}×{MIN_SIDE} to stay sharp"));
    }
    if long > MAX_SIDE {
        return Err(format!("That picture is {w}×{h}: it can be at most {MAX_SIDE}×{MAX_SIDE}"));
    }
    Ok(())
}

/// Back to Luma's own icon.
pub fn clear() {
    let _ = std::fs::remove_file(kept_path());
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

type DrawnIcon = (u32, u32, Option<Arc<gpui::RenderImage>>);
static DRAWN: Mutex<Option<DrawnIcon>> = Mutex::new(None);

/// Releases the cached custom app icon texture.
pub fn release(window: &mut gpui::Window) {
    let old = DRAWN.lock().ok().and_then(|mut d| d.take()).and_then(|(_, _, img)| img);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
}

/// The icon picture, `px` pixels square, if one was chosen.
pub fn picture(window: &mut gpui::Window, px: u32) -> Option<Arc<gpui::RenderImage>> {
    let generation = GENERATION.load(Ordering::Relaxed);
    {
        let drawn = DRAWN.lock().ok()?;
        if let Some((size, g, picture)) = drawn.as_ref() {
            if *size == px && *g == generation {
                return picture.clone();
            }
        }
    }
    let picture = image::open(kept_path()).ok().map(|img| {
        let px = px.max(8);
        let mut small = image::imageops::resize(&img.to_rgba8(), px, px, FilterType::Lanczos3);
        // GPUI's pictures are BGRA.
        for p in small.pixels_mut() {
            p.0.swap(0, 2);
        }
        Arc::new(gpui::RenderImage::new([image::Frame::new(small)]))
    });
    let old = DRAWN.lock().ok()?.replace((px, generation, picture.clone())).and_then(|(_, _, img)| img);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::check_size;

    #[test]
    fn size_rules() {
        assert!(check_size(512, 512).is_ok());
        assert!(check_size(128, 128).is_ok());
        assert!(check_size(2048, 2048).is_ok());
        // A pixel or two off square is fine.
        assert!(check_size(512, 510).is_ok());
        assert!(check_size(127, 127).unwrap_err().contains("at least 128"));
        assert!(check_size(300, 200).unwrap_err().contains("square"));
        assert!(check_size(4000, 4000).unwrap_err().contains("at most 2048"));
    }
}
