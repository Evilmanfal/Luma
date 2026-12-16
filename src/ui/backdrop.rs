//! The theme packs' moving backdrops, behind every page: maple leaves for
//! Samurai, petals for Anime, neon rain for Cyberpunk and grey rain for Noir.
//!
//! Each falling thing is a small picture, made once from SVG for the screen's
//! scale; leaves and petals have a frame for each turn of their tumble. Where
//! each one is comes from the time alone (and its number), so nothing is kept
//! between frames. It moves only while Luma's window is active and animations
//! are on (Settings → App → Animations, and not Performance mode); otherwise
//! it holds still, so a game in front of Luma costs nothing.

use super::mark;
use super::theme::{self, Decor};
use gpui::{canvas, point, px, size, Bounds, Corners, RenderImage, Window};
use std::cell::{Cell, RefCell};
use std::f32::consts::TAU;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// How a backdrop's things look and move.
struct Look {
    /// Each picture's colour and opacity; things take turns.
    colors: [(u32, f32); 3],
    /// How many there are on a 1000 × 1000 px page.
    per_page: f32,
    /// Size on screen (the long side, logical px): smallest, biggest.
    size: (f32, f32),
    /// Falling speed (px a second) of the smallest; bigger ones fall faster.
    fall: (f32, f32),
    /// How far they drift from side to side (px).
    sway: f32,
    /// Lean from upright, in degrees (rain only); they fall along it.
    slant: f32,
}

/// Frames of a leaf's or petal's turn.
const TUMBLE: usize = 24;
/// The pictures' long side at scale 1, before the screen's scale.
const SPRITE: f32 = 40.;
/// A rain streak's picture: wide, long (units at scale 1).
const STREAK: (f32, f32) = (10., 120.);
/// The most things on a page, however big it is.
const MOST: usize = 140;

fn look(decor: Decor) -> Option<Look> {
    let pack = |key| theme::find(key).map(theme::Theme::colors);
    // Colour roles, as in theme::ROLES.
    let (text, accent, accent_hover, red, gold, blue) = (7, 10, 11, 12, 13, 14);
    Some(match decor {
        Decor::Leaves => {
            let c = pack("samurai")?;
            Look { colors: [(c[accent], 0.5), (c[red], 0.36), (c[gold], 0.32)], per_page: 26., size: (14., 30.), fall: (28., 60.), sway: 40., slant: 0. }
        }
        Decor::Petals => {
            let c = pack("anime")?;
            Look { colors: [(c[accent], 0.5), (c[accent_hover], 0.4), (c[text], 0.3)], per_page: 40., size: (9., 18.), fall: (24., 48.), sway: 46., slant: 0. }
        }
        Decor::NeonRain => {
            let c = pack("cyberpunk")?;
            Look { colors: [(c[blue], 0.4), (c[gold], 0.34), (c[accent], 0.28)], per_page: 60., size: (50., 110.), fall: (520., 900.), sway: 0., slant: 0. }
        }
        Decor::Rain => {
            let c = pack("noir")?;
            Look { colors: [(c[text], 0.13), (c[text], 0.09), (c[accent], 0.1)], per_page: 90., size: (40., 90.), fall: (650., 1000.), sway: 0., slant: 9. }
        }
        Decor::None | Decor::Dragons => return None,
    })
}

fn is_rain(decor: Decor) -> bool {
    matches!(decor, Decor::NeonRain | Decor::Rain)
}

/// One picture's SVG: a leaf or petal turned to `frame`, or a rain streak.
fn sprite_svg(decor: Decor, (color, alpha): (u32, f32), frame: usize) -> String {
    let hex = format!("#{color:06x}");
    if is_rain(decor) {
        let (w, h) = STREAK;
        let glow = if decor == Decor::NeonRain { format!(r#"<line x1="{x}" y1="8" x2="{x}" y2="{y}" stroke="url(#s)" stroke-width="6" stroke-linecap="round" opacity=".35"/>"#, x = w / 2., y = h - 4.) } else { String::new() };
        return format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs><linearGradient id="s" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hex}" stop-opacity="0"/><stop offset="1" stop-color="{hex}" stop-opacity="{alpha}"/></linearGradient></defs>{glow}<line x1="{x}" y1="4" x2="{x}" y2="{y}" stroke="url(#s)" stroke-width="2" stroke-linecap="round"/></svg>"#,
            x = w / 2.,
            y = h - 4.
        );
    }
    // Turning round, and side-on now and then (a flutter).
    let turn = frame as f32 * 360. / TUMBLE as f32;
    let flat = 0.3 + 0.7 * (frame as f32 * TAU / TUMBLE as f32 * 2.).cos().abs();
    let shape = match decor {
        Decor::Leaves => format!(r#"<path d="{}" transform="scale(.9)"/>"#, mark::MAPLE),
        _ => format!(r#"<path d="{}" transform="translate(0 30) scale(1.15)"/>"#, mark::PETAL),
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SPRITE}" height="{SPRITE}" viewBox="-70 -70 140 140"><g fill="{hex}" fill-opacity="{alpha}" transform="rotate({turn}) scale({flat} 1)">{shape}</g></svg>"#
    )
}

/// The pictures for a backdrop, `scale` pixels to a unit: one a colour, each
/// with its frames (GPUI's BGRA).
fn sprites(decor: Decor, look: &Look, scale: f32) -> Vec<Arc<RenderImage>> {
    let (w, h) = if is_rain(decor) { STREAK } else { (SPRITE, SPRITE) };
    let frames = if is_rain(decor) { 1 } else { TUMBLE };
    look.colors
        .iter()
        .map(|&color| {
            let frames: Vec<image::Frame> = (0..frames)
                .filter_map(|f| {
                    let tree = resvg::usvg::Tree::from_str(&sprite_svg(decor, color, f), &resvg::usvg::Options::default()).ok()?;
                    let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
                    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw.max(1), ph.max(1))?;
                    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
                    // Premultiplied RGBA to straight BGRA.
                    let bytes = pixmap.pixels().iter().flat_map(|p| {
                        let c = p.demultiply();
                        [c.blue(), c.green(), c.red(), c.alpha()]
                    });
                    image::RgbaImage::from_raw(pw, ph, bytes.collect()).map(image::Frame::new)
                })
                .collect();
            Arc::new(RenderImage::new(frames))
        })
        .collect()
}

/// A number in [0, 1) for thing `i`'s `k`th trait (always the same).
fn rnd(i: usize, k: u64) -> f32 {
    let mut z = (i as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ k.wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Where thing `i` is at `t` seconds on a `w` × `h` page: its box's top
/// left, its size, its picture and frame.
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sprite: usize,
    frame: usize,
}

fn spot(decor: Decor, look: &Look, i: usize, t: f32, w: f32, h: f32) -> Spot {
    let near = rnd(i, 1);
    let long = look.size.0 + (look.size.1 - look.size.0) * near;
    let (bw, bh) = if is_rain(decor) { (long * STREAK.0 / STREAK.1, long) } else { (long, long) };
    // Nearer (bigger) ones fall faster, so the page has depth.
    let speed = look.fall.0 + (look.fall.1 - look.fall.0) * (0.6 * near + 0.4 * rnd(i, 2));
    let lean = look.slant.to_radians().tan();
    let margin = bh + h * lean.abs();
    let fall = h + 2. * margin;
    let y = (t * speed + rnd(i, 3) * fall).rem_euclid(fall) - margin;
    let sway = look.sway * (0.5 + 0.5 * near) * (t * (0.4 + 0.5 * rnd(i, 4)) + rnd(i, 5) * TAU).sin();
    let across = w + 2. * bw;
    let x = (rnd(i, 6) * across + sway - y * lean).rem_euclid(across) - bw;
    let spin = (0.15 + 0.35 * rnd(i, 7)) * if rnd(i, 8) < 0.5 { 1. } else { -1. };
    let frame = ((t * spin + rnd(i, 9)) * TUMBLE as f32).rem_euclid(TUMBLE as f32) as usize % TUMBLE;
    Spot { x, y, w: bw, h: bh, sprite: i % 3, frame: if is_rain(decor) { 0 } else { frame } }
}

thread_local! {
    /// The pictures drawn last, for which backdrop and scale.
    static KEPT: RefCell<Option<(Decor, u32, Vec<Arc<RenderImage>>)>> = const { RefCell::new(None) };
    /// The time drawn last, to hold still at while not moving.
    static HELD: Cell<f32> = const { Cell::new(30.) };
}

/// The picked theme's moving backdrop, to put behind the page (None: it
/// has none).
pub fn layer(window: &Window) -> Option<gpui::Canvas<()>> {
    let decor = theme::decor();
    look(decor)?;
    let moving = super::settings_page::animating() && window.is_window_active();
    Some(
        canvas(|_, _, _| (), move |bounds, _, window, _| {
            let Some(look) = look(decor) else { return };
            static START: OnceLock<Instant> = OnceLock::new();
            let t = if moving { START.get_or_init(Instant::now).elapsed().as_secs_f32() + 30. } else { HELD.get() };
            HELD.set(t);
            let scale = window.scale_factor();
            let key = (scale * 100.).round() as u32;
            let pictures = KEPT.with(|kept| {
                let mut kept = kept.borrow_mut();
                if !kept.as_ref().is_some_and(|(d, s, _)| *d == decor && *s == key) {
                    if let Some((_, _, old)) = kept.replace((decor, key, sprites(decor, &look, scale))) {
                        old.into_iter().for_each(|p| drop(window.drop_image(p)));
                    }
                }
                kept.as_ref().map(|(_, _, p)| p.clone()).unwrap_or_default()
            });
            if pictures.is_empty() {
                return;
            }
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let count = ((w * h / 1_000_000. * look.per_page).round() as usize).min(MOST);
            for i in 0..count {
                let s = spot(decor, &look, i, t, w, h);
                let Some(picture) = pictures.get(s.sprite) else { continue };
                let at = Bounds { origin: bounds.origin + point(px(s.x), px(s.y)), size: size(px(s.w), px(s.h)) };
                let _ = window.paint_image(at, Corners::default(), picture.clone(), s.frame, false);
            }
            if moving {
                window.request_animation_frame();
            }
        })
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pack's things are drawn, and stay near the page as they move.
    #[test]
    fn falls_on_the_page() {
        for decor in [Decor::Leaves, Decor::Petals, Decor::NeonRain, Decor::Rain] {
            let look = look(decor).unwrap();
            for color in look.colors {
                assert!(resvg::usvg::Tree::from_str(&sprite_svg(decor, color, 5), &resvg::usvg::Options::default()).is_ok());
            }
            for i in 0..50 {
                for t in [0., 1.5, 99.] {
                    let s = spot(decor, &look, i, t, 1280., 800.);
                    assert!(s.x >= -s.w - 1. && s.x <= 1280. + s.w, "{decor:?} {i} x {}", s.x);
                    assert!(s.y >= -400. && s.y <= 1200., "{decor:?} {i} y {}", s.y);
                    assert!(s.frame < TUMBLE);
                }
            }
        }
    }
}
