//! The coin on the Medal dashboard: your picture on the front, your clip
//! count on the back, drawn as a real 3D object. GPUI only draws flat
//! shapes, so each frame is ray traced here into a picture: a short cylinder
//! cut from tinted crystal (a faceted, see-through rim and edge, glinting
//! facets over the faces, rainbow fire where light catches a cut), lit by a
//! small studio (a soft key light, a strip light to one side, a brighter
//! sky) whose reflections slide over it as it turns.
//!
//! Uses only `image` and `resvg`, so it can be tried outside the app.

use std::path::Path;

use image::RgbaImage;

/// Pixels across each face picture.
pub const TEX: u32 = 512;
/// The face pictures cover the disc inside the rim (rim is the outer 14%).
const INNER: f32 = 0.86;
/// Half the coin's thickness (its radius is 1).
const HALF_THICK: f32 = 0.085;
/// Camera distance: close enough for a little perspective, so the
/// reflections move across a face instead of lighting it all at once.
const CAMERA: f32 = 6.;
/// The picture covers ±EXTENT around the coin's centre (a little more than
/// the radius: perspective makes the near edge slightly bigger).
const EXTENT: f32 = 1.04;
/// A coin tier: the coin upgrades as you post more clips on Medal.
pub struct Tier {
    pub name: &'static str,
    /// Clips needed to reach it.
    pub min: i64,
    /// The crystal's tint (0..1 RGB).
    metal: [f32; 3],
    /// The back's colour, and the ink drawn on it (SVG colours).
    back: &'static str,
    ink: &'static str,
    /// The UI colour for its name (0xRRGGBB).
    pub color: u32,
    /// Facets cut around the rim (twice as many on the edge): finer cuts
    /// on the higher tiers.
    facets: u32,
}

/// Lowest first.
pub const TIERS: [Tier; 6] = [
    Tier { name: "Bronze", min: 0, metal: [0.78, 0.46, 0.26], back: "#b8733f", ink: "#1a0f07", color: 0xcd8a55, facets: 16 },
    Tier { name: "Silver", min: 25, metal: [0.78, 0.80, 0.84], back: "#c3c7cf", ink: "#121317", color: 0xc9ccd3, facets: 20 },
    Tier { name: "Gold", min: 100, metal: [1.0, 0.76, 0.28], back: "#f2c14e", ink: "#1c1404", color: 0xf2c14e, facets: 24 },
    Tier { name: "Platinum", min: 250, metal: [0.72, 0.90, 0.92], back: "#a9dfe4", ink: "#0b1a1c", color: 0xa9dfe4, facets: 28 },
    Tier { name: "Diamond", min: 500, metal: [0.55, 0.74, 1.0], back: "#7cc4ff", ink: "#06121f", color: 0x7cc4ff, facets: 32 },
    // Ruby: deep red with a hint of pink, light writing on the back.
    Tier { name: "Luma", min: 1000, metal: [0.86, 0.06, 0.24], back: "#b80f3f", ink: "#ffe6ee", color: 0xe0245e, facets: 36 },
];

/// The tier for `clips` clips (its index in `TIERS`).
pub fn tier_for(clips: i64) -> usize {
    TIERS.iter().rposition(|t| clips >= t.min).unwrap_or(0)
}

fn tier(i: usize) -> &'static Tier {
    &TIERS[i.min(TIERS.len() - 1)]
}

/// The two face pictures (RGBA, `TEX` square, straight alpha), and the
/// tier (index in `TIERS`) the coin is made in.
pub struct Faces {
    pub front: RgbaImage,
    pub back: RgbaImage,
    pub tier: usize,
    /// The wings behind it (see `wings`).
    pub wings: Option<RgbaImage>,
}

/// The front: your picture, cut to a centred square.
pub fn front_face(picture: &Path) -> Option<RgbaImage> {
    let img = image::open(picture).ok()?;
    let side = img.width().min(img.height());
    let sq = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    Some(sq.resize_exact(TEX, TEX, image::imageops::FilterType::CatmullRom).to_rgba8())
}

/// A plain front for when there's no picture (yet).
pub fn blank_face() -> RgbaImage {
    RgbaImage::from_pixel(TEX, TEX, image::Rgba([0x2a, 0x2a, 0x2e, 255]))
}

/// The back: your username across the top, then the clip count, "clips on
/// Medal" and the tier's name over the tier's engraving, in its colours.
/// (The stars sit on the rim: see `wings_svg`.) `user`: the name without
/// the @, "" for none. `fonts`: Inter Tight's font files.
pub fn back_face(user: &str, count: &str, tier_i: usize, fonts: &[&[u8]]) -> Option<RgbaImage> {
    let t = tier(tier_i);
    // Long names are cut short and get smaller, so they stay inside the
    // circle near the top, where it's narrower.
    let user = {
        let chars: Vec<char> = user.chars().collect();
        if chars.len() > 16 { format!("{}…", chars[..15].iter().collect::<String>()) } else { user.to_string() }
    };
    let user_line = if user.is_empty() {
        String::new()
    } else {
        format!(
            r#"<text x="50" y="31" text-anchor="middle" font-family="Inter Tight" font-weight="700" font-size="{size}" fill="{ink}">@{name}</text>"#,
            size = if user.chars().count() > 11 { 6.5 } else { 8. },
            ink = t.ink,
            name = user.replace('&', "&amp;").replace('<', "&lt;"),
        )
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
<rect width="100" height="100" fill="{bg}"/>
<g fill="none" stroke="{ink}">{texture}</g>
{user_line}
<text x="50" y="55" text-anchor="middle" font-family="Inter Tight" font-weight="800" font-size="{size}" fill="{ink}">{count}</text>
<text x="50" y="66" text-anchor="middle" font-family="Inter Tight" font-weight="700" font-size="7.5" fill="{ink}">clips on Medal</text>
<text x="50" y="78" text-anchor="middle" font-family="Inter Tight" font-weight="800" font-size="6.5" letter-spacing="1.2" fill="{ink}" fill-opacity="0.7">{name}</text>
</svg>"##,
        bg = t.back,
        ink = t.ink,
        texture = back_texture(tier_i),
        name = t.name.to_uppercase(),
        // Long counts get smaller, so they stay inside the circle.
        size = if count.chars().count() > 4 { 17 } else { 20 },
        count = count.replace('&', "&amp;").replace('<', "&lt;"),
    );
    let mut opt = resvg::usvg::Options::default();
    for f in fonts {
        opt.fontdb_mut().load_font_data(f.to_vec());
    }
    let tree = resvg::usvg::Tree::from_str(&svg, &opt).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(TEX, TEX)?;
    let s = TEX as f32 / 100.;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(s, s), &mut pix.as_mut());
    // tiny-skia keeps premultiplied pixels; the background is opaque, so
    // they're the same as straight ones.
    RgbaImage::from_raw(TEX, TEX, pix.take())
}

/// The engraving on the back, under the writing (SVG strokes, drawn in the
/// tier's ink): brushed lines on Bronze and Silver, guilloché rings on
/// Gold, a hex grid on Platinum, a diamond lattice on Diamond, and a
/// sunburst with rings on Luma. The face is 100 across, centred on 50, 50.
fn back_texture(tier_i: usize) -> String {
    let mut s = String::new();
    let line = |x1: f32, y1: f32, x2: f32, y2: f32, o: f32, w: f32| {
        format!(r#"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke-opacity="{o}" stroke-width="{w}"/>"#)
    };
    match tier_i {
        // Brushed: thin lines across, uneven, denser on Silver.
        0 | 1 => {
            let step = if tier_i == 0 { 2.2 } else { 1.4 };
            let mut y = 0.5;
            let mut k = 0u32;
            while y < 100. {
                let o = 0.05 + 0.05 * ((k * 7919 % 13) as f32 / 13.);
                s.push_str(&line(0., y, 100., y, o, 0.35));
                y += step;
                k += 1;
            }
        }
        // Guilloché: rings whose radius waves around the circle, each a
        // little turned from the last.
        2 => {
            for ring in 0..9 {
                let base = 22. + ring as f32 * 3.2;
                let mut d = String::new();
                for i in 0..=120 {
                    let a = i as f32 / 120. * std::f32::consts::TAU;
                    let r = base + 1.6 * (a * 12. + ring as f32 * 0.6).sin();
                    d.push_str(&format!("{}{:.2} {:.2} ", if i == 0 { "M" } else { "L" }, 50. + r * a.cos(), 50. + r * a.sin()));
                }
                s.push_str(&format!(r#"<path d="{d}Z" stroke-opacity="0.16" stroke-width="0.4"/>"#));
            }
        }
        // Hex grid.
        3 => {
            let r = 5.;
            let (w, h) = (r * 3f32.sqrt(), r * 1.5);
            for row in -1..15 {
                for col in -1..13 {
                    let cx = col as f32 * w + if row % 2 == 0 { 0. } else { w / 2. };
                    let cy = row as f32 * h;
                    let mut d = String::new();
                    for i in 0..6 {
                        let a = (60. * i as f32 - 30.).to_radians();
                        d.push_str(&format!("{}{:.2} {:.2} ", if i == 0 { "M" } else { "L" }, cx + r * a.cos(), cy + r * a.sin()));
                    }
                    s.push_str(&format!(r#"<path d="{d}Z" stroke-opacity="0.13" stroke-width="0.35"/>"#));
                }
            }
        }
        // Diamond lattice: diagonals both ways.
        4 => {
            let mut c = -100.;
            while c < 200. {
                s.push_str(&line(c, 0., c + 100., 100., 0.14, 0.4));
                s.push_str(&line(c, 100., c + 100., 0., 0.14, 0.4));
                c += 7.;
            }
        }
        // Sunburst and rings.
        _ => {
            for i in 0..48 {
                let a = i as f32 / 48. * std::f32::consts::TAU;
                s.push_str(&line(50. + 8. * a.cos(), 50. + 8. * a.sin(), 50. + 52. * a.cos(), 50. + 52. * a.sin(), if i % 2 == 0 { 0.16 } else { 0.08 }, 0.6));
            }
            for r in [30., 38., 46.] {
                s.push_str(&format!(r#"<circle cx="50" cy="50" r="{r}" stroke-opacity="0.18" stroke-width="0.5"/>"#));
            }
        }
    }
    s
}

/// Bladed wings through the coin: sharp bevelled metal blades sweeping up
/// from each side, one more blade each tier (one on Bronze, six on Luma).
/// Raised stars sit along the top of the rim (see `rim_stars`). Platinum
/// adds a spur under the blades, Gold a point under the coin, Diamond
/// sparkles, Luma a halo. A
/// picture `WINGS_W` × `WINGS_H` (height, slope across, slope down, and
/// coverage, straight alpha), which `trace`
/// lays on a sheet through the coin. In the drawing (0 to 210 across,
/// `-WING_TOP` to 120 down) the coin's centre is `WING_CENTRE` and its
/// radius `WING_UNIT`.
pub fn wings(tier_i: usize) -> Option<RgbaImage> {
    let svg = wings_svg(tier_i)?;
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(WINGS_W, WINGS_H)?;
    let s = WINGS_W as f32 / 210.;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(s, s), &mut pix.as_mut());
    // tiny-skia's pixels are premultiplied, so red is already height times
    // coverage: what the slope is worked out from (the outer edges round
    // off too). Done once here, not for every ray.
    let src = pix.take();
    let (w, h) = (WINGS_W as usize, WINGS_H as usize);
    let hp = |x: usize, y: usize| src[(y * w + x) * 4] as f32 / 255.;
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let a = src[i + 3];
            if a == 0 {
                continue;
            }
            // Height (straight), then the slope across and down (scaled to
            // the drawing, so it's the same at any picture size), stored
            // around 128.
            let height = ((src[i] as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            let gx = (hp((x + 1).min(w - 1), y) - hp(x.saturating_sub(1), y)) * SLOPE_SCALE;
            let gy = (hp(x, (y + 1).min(h - 1)) - hp(x, y.saturating_sub(1))) * SLOPE_SCALE;
            let enc = |g: f32| (128. + g * 127.).round().clamp(0., 255.) as u8;
            data[i..i + 4].copy_from_slice(&[height, enc(gx), enc(gy), a]);
        }
    }
    RgbaImage::from_raw(WINGS_W, WINGS_H, data)
}

/// A slope stored by `wings` (0..1 as sampled) back to −1..1.
fn slope(enc: f32) -> f32 {
    (enc * 255. - 128.) / 127.
}

/// The wings picture's size: the 210 × (120 + `WING_TOP`) drawing at 5×, sharp
/// enough for the enlarged coin.
pub const WINGS_W: u32 = 1050;
pub const WINGS_H: u32 = 800;
/// The slope's scale per neighbouring pixel, tuned at 700 across.
const SLOPE_SCALE: f32 = 1.5 * WINGS_W as f32 / 700.;
/// Room in the wings drawing above its top edge (y 0), for blade tips
/// that sweep up past it.
const WING_TOP: f32 = 40.;

/// A ridge across a strip, for the height map: 0 at one edge, 1 at the
/// other, as a gradient in the strip's own coordinates (`id` must be
/// unique in the drawing).
fn ridge(id: &str, x1: f32, y1: f32, x2: f32, y2: f32) -> String {
    format!(r##"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}"><stop offset="0" stop-color="#000000"/><stop offset="1" stop-color="#ffffff"/></linearGradient>"##)
}

/// One blade, root at (`rx`, `ry`), pointing left and turned `ang` degrees
/// up, `l` long and `w` half as wide at the root; its tip curls upwards.
/// Drawn as height: low at its edges, high along its spine, so the
/// tracer sees two bevelled faces meeting in a ridge. `id` names its
/// gradients.
fn blade(id: usize, rx: f32, ry: f32, ang: f32, l: f32, w: f32) -> String {
    let (tx, ty) = (-l, -0.22 * l);
    let (ctx, cty) = (-0.55 * l, -w - 0.08 * l);
    let (cbx, cby) = (-0.6 * l, 0.55 * w);
    let (csx, csy) = (-0.57 * l, (cty + cby) / 2.);
    format!(
        r##"<g transform="translate({rx:.2} {ry:.2}) rotate({ang:.2})"><defs>{up}{down}</defs><path d="M0 {nw:.2} Q{ctx:.2} {cty:.2} {tx:.2} {ty:.2} Q{csx:.2} {csy:.2} 0 0Z" fill="url(#b{id}u)"/><path d="M0 0 Q{csx:.2} {csy:.2} {tx:.2} {ty:.2} Q{cbx:.2} {cby:.2} 0 {w:.2}Z" fill="url(#b{id}d)"/></g>"##,
        nw = -w,
        // Across the blade, square to the line from root to tip (which the
        // spine roughly follows): an edge (0) up to that line (1).
        up = ridge(&format!("b{id}u"), CHORD_N.0 * w, CHORD_N.1 * w, 0., 0.),
        down = ridge(&format!("b{id}d"), -CHORD_N.0 * (0.5 * w + 0.12 * l), -CHORD_N.1 * (0.5 * w + 0.12 * l), 0., 0.),
    )
}

/// Square to a blade's root-to-tip line (−1, −0.22), on its upper side.
const CHORD_N: (f32, f32) = (0.2149, -0.9766);

/// The stars along the top of the rim, for the height map: one per tier
/// (one on Bronze, six on Luma), fanned round the rim and always
/// symmetrical about the top. An odd number has a big star in the middle;
/// an even number a pair either side of it. They get smaller away from
/// the middle. Each is raised, highest in the middle,
/// with a ridge round its edge (the rim), so `trace` lights it as a little
/// bevelled metal star. They sit just outside the coin, so the coin
/// covers only their feet.
fn rim_stars(tier_i: usize) -> String {
    const STAR: &str = "M12 1.5C12.9 8.2 15.8 11.1 22.5 12 15.8 12.9 12.9 15.8 12 22.5 11.1 15.8 8.2 12.9 1.5 12 8.2 11.1 11.1 8.2 12 1.5z";
    // Centre the star's 24-unit box on (x, y), `size` units across, leaned
    // `lean` degrees to follow the rim.
    let star = |x: f32, y: f32, size: f32, lean: f32| {
        let s = size / 24.;
        format!(
            r##"<g transform="translate({x:.2} {y:.2}) rotate({lean:.2}) scale({s:.4}) translate(-12 -12)"><path d="{STAR}" fill="url(#rimstar)" stroke="#ffffff" stroke-width="{rim:.2}" stroke-linejoin="round"/></g>"##,
            rim = 1.4 / s.max(0.3),
        )
    };
    let (cx, cy) = WING_CENTRE;
    // On a circle a little outside the coin's edge (its radius is 50).
    let on_rim = |deg: f32, r: f32| {
        let a = deg.to_radians();
        (cx + r * a.sin(), cy - r * a.cos())
    };
    let mut out = String::from(r##"<defs><radialGradient id="rimstar"><stop offset="0" stop-color="#ffffff"/><stop offset="0.55" stop-color="#9a9a9a"/><stop offset="1" stop-color="#6a6a6a"/></radialGradient></defs>"##);
    let n = tier_i.min(TIERS.len() - 1) + 1;
    // Size by distance from the middle, counted in stars (0 the middle
    // one, 0.5 each of a middle pair, then 1, 1.5, …).
    let size = |dist: f32| (19. - 6. * dist).max(10.);
    // Bigger stars sit a little further out, so only their feet are behind
    // the coin.
    let radius = |size: f32| 50. + size * 0.32;
    const GAP: f32 = 1.5;
    // One side's stars, middle outwards: (degrees from the top, size).
    let mut side: Vec<(f32, f32)> = Vec::new();
    let (mut deg, mut prev) = if n % 2 == 1 { (0., size(0.)) } else { (0., 0.) };
    let first = if n % 2 == 1 { 1 } else { 0 };
    for k in first..n.div_ceil(2) {
        let dist = if n % 2 == 1 { k as f32 } else { k as f32 + 0.5 };
        let sz = size(dist);
        // Along the rim, half of each star plus a gap apart (half of this
        // one and the gap from the middle, for a middle pair).
        let along = if n % 2 == 0 && k == 0 { (sz + GAP) / 2. } else { (prev + sz) / 2. + GAP };
        deg += (along / radius(sz)).to_degrees();
        side.push((deg, sz));
        prev = sz;
    }
    // Outermost first, so the bigger middle ones lie over their tips.
    for &(deg, sz) in side.iter().rev() {
        for d in [-deg, deg] {
            let (x, y) = on_rim(d, radius(sz));
            out.push_str(&star(x, y, sz, d));
        }
    }
    if n % 2 == 1 {
        let sz = size(0.);
        let (x, y) = on_rim(0., radius(sz));
        out.push_str(&star(x, y, sz, 0.));
    }
    out
}


/// The wings as a height map: grey is height (black the edges, white the
/// ridges), alpha is where there's metal. `trace` works out the surface's
/// slope from it and shades it as metal in the tier's colour.
fn wings_svg(tier_i: usize) -> Option<String> {
    let n = tier_i.min(TIERS.len() - 1) + 1;
    let longest = 34. + 9.6 * tier_i as f32;
    // One wing (the left); the right is its mirror. Top (longest) blade
    // first, so the lower ones lie over it like overlapping plates.
    let mut wing = String::new();
    if tier_i >= 3 {
        // A short spur angled down under the blades.
        wing.push_str(&blade(99, 74., 76., -32., longest * 0.42, 4.));
    }
    for k in (0..n).rev() {
        let q = if n == 1 { 1. } else { k as f32 / (n - 1) as f32 };
        wing.push_str(&blade(k, 70. + 2. * q, 68. - 16. * q, -8. + 52. * q, longest * (0.62 + 0.38 * q), 6. + 1.5 * (1. - q)));
    }
    let mut front = String::new();
    if tier_i >= 2 {
        // A point under the coin.
        front.push_str(&format!(
            r##"<defs>{}{}</defs><path d="M90 100 L105 119 L105 108Z" fill="url(#pl)"/><path d="M105 108 L105 119 L120 100Z" fill="url(#pr)"/>"##,
            ridge("pl", 90., 100., 105., 108.),
            ridge("pr", 120., 100., 105., 108.),
        ));
    }
    front.push_str(&rim_stars(tier_i));
    if tier_i >= 4 {
        // Little four-point stars off the wingtips, raised in the middle.
        const STAR: &str = "M12 1.5C12.9 8.2 15.8 11.1 22.5 12 15.8 12.9 12.9 15.8 12 22.5 11.1 15.8 8.2 12.9 1.5 12 8.2 11.1 11.1 8.2 12 1.5z";
        front.push_str(r##"<defs><radialGradient id="st"><stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#000000"/></radialGradient></defs>"##);
        for (x, y, sc) in [(10., 18., 0.36), (26., 6., 0.24), (200., 18., 0.36), (184., 6., 0.24)] {
            front.push_str(&format!(r##"<g transform="translate({:.2} {:.2}) scale({sc})"><path d="{STAR}" fill="url(#st)"/></g>"##, x - 12. * sc, y - 12. * sc));
        }
    }
    let halo = if tier_i >= 5 {
        // A thin raised ring around the coin.
        r##"<circle cx="105" cy="60" r="55" fill="none" stroke="#b0b0b0" stroke-width="2.2"/><circle cx="105" cy="60" r="55" fill="none" stroke="#ffffff" stroke-width="0.8"/>"##.to_string()
    } else {
        String::new()
    };
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="210" height="160" viewBox="0 -40 210 160">
{halo}
<g>{wing}</g>
<g transform="translate(210 0) scale(-1 1)">{wing}</g>
{front}
</svg>"##,
    ))
}


#[derive(Clone, Copy)]
struct V(f32, f32, f32);

impl V {
    fn dot(self, o: V) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn norm(self) -> V {
        let l = self.dot(self).sqrt().max(1e-6);
        V(self.0 / l, self.1 / l, self.2 / l)
    }
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
    fn scale(self, k: f32) -> V {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
    /// Mirrors this direction about the normal `n`.
    fn reflect(self, n: V) -> V {
        self.sub(n.scale(2. * self.dot(n)))
    }
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// How bright the studio is in direction `r` (world space, +y up, +z
/// toward the camera).
fn studio(r: V) -> f32 {
    let key = V(-0.45, 0.62, 0.64).norm();
    let sky = 0.16 + 0.34 * smooth(-0.6, 0.9, r.1);
    let soft_box = r.dot(key).max(0.).powi(28) * 2.4;
    // A tall strip light to the right and a little behind the camera.
    let strip = (-((r.0 - 0.62) / 0.11).powi(2)).exp() * smooth(-0.2, 0.4, r.2) * (1. - smooth(0.4, 0.95, r.1.abs())) * 1.3;
    sky + soft_box + strip
}

/// Bilinear sample of a face picture at (u, v) in 0..1, as linear-ish floats.
fn sample(tex: &RgbaImage, u: f32, v: f32) -> [f32; 3] {
    let (w, h) = (tex.width() as f32, tex.height() as f32);
    let x = (u * w - 0.5).clamp(0., w - 1.);
    let y = (v * h - 0.5).clamp(0., h - 1.);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(tex.width() - 1), (y0 + 1).min(tex.height() - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let p = |x, y| {
        let px = tex.get_pixel(x, y).0;
        [px[0] as f32 / 255., px[1] as f32 / 255., px[2] as f32 / 255.]
    };
    let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
    let mut out = [0.; 3];
    for i in 0..3 {
        out[i] = (a[i] * (1. - fx) + b[i] * fx) * (1. - fy) + (c[i] * (1. - fx) + d[i] * fx) * fy;
    }
    out
}

/// What a ray hit, down to the facet, so the lines between facets get
/// smoothed too: 1..=8 a face's glinting sector, 10.. a rim facet, 100..
/// an edge facet.
type Region = u8;

/// Sectors the glinting cuts over each face are split into.
const FACE_CUTS: u32 = 8;

/// A rainbow colour for `h` (wraps every 1.0), for the crystal's fire.
fn rainbow(h: f32) -> [f32; 3] {
    let tau = std::f32::consts::TAU;
    [0.5 + 0.5 * (tau * h).cos(), 0.5 + 0.5 * (tau * (h - 1. / 3.)).cos(), 0.5 + 0.5 * (tau * (h - 2. / 3.)).cos()]
}

/// Which of `n` equal slices around the circle the angle `ang` is in, and
/// the angle at the middle of that slice.
fn facet(ang: f32, n: u32) -> (u32, f32) {
    let w = std::f32::consts::TAU / n as f32;
    let i = ((ang.rem_euclid(std::f32::consts::TAU)) / w).floor() as u32 % n;
    (i, (i as f32 + 0.5) * w)
}

/// What a ray sees: colour, how opaque, what it hit.
type Hit = ([f32; 3], f32, Region);

/// `front` laid over `back` (straight alpha), keeping the front's region.
fn over(front: Hit, back: Hit) -> Hit {
    let (fc, fa, fr) = front;
    let (bc, ba, _) = back;
    let a = fa + ba * (1. - fa);
    if a <= 0. {
        return front;
    }
    let mut c = [0.; 3];
    for k in 0..3 {
        c[k] = (fc[k] * fa + bc[k] * ba * (1. - fa)) / a;
    }
    (c, a, fr)
}

/// The wings drawing's units for one coin radius, and where the coin's
/// centre is in it (see `wings_svg`).
const WING_UNIT: f32 = 50.;
const WING_CENTRE: (f32, f32) = (105., 60.);

/// The colour seen along one camera ray, how opaque it is, and what it
/// hit, or None if it misses everything. The wings are a flat sheet
/// through the middle of the coin (z = 0 in its own space), so they turn,
/// foreshorten and catch the light with it. `(sin, cos)`: the coin's turn
/// about the upright axis.
fn trace(faces: &Faces, wx: f32, wy: f32, sin: f32, cos: f32) -> Option<Hit> {
    let coin = trace_coin(faces, wx, wy, sin, cos);
    let wing = faces.wings.as_ref().and_then(|tex| {
        let cam = V(0., 0., CAMERA);
        let dir = V(wx, wy, 0.).sub(cam).norm();
        let to_local = |v: V| V(v.0 * cos - v.2 * sin, v.1, v.0 * sin + v.2 * cos);
        let to_world = |v: V| V(v.0 * cos + v.2 * sin, v.1, -v.0 * sin + v.2 * cos);
        let (o, d) = (to_local(cam), to_local(dir));
        if d.2.abs() < 1e-6 {
            return None;
        }
        let t = -o.2 / d.2;
        if t <= 0. {
            return None;
        }
        let (px, py) = (o.0 + d.0 * t, o.1 + d.1 * t);
        let u = (px * WING_UNIT + WING_CENTRE.0) / 210.;
        let v = (WING_CENTRE.1 + WING_TOP - py * WING_UNIT) / (120. + WING_TOP);
        if !(0. ..=1.).contains(&u) || !(0. ..=1.).contains(&v) {
            return None;
        }
        let [h, sx, sy, a] = sample_rgba(tex, u, v);
        if a < 0.01 {
            return None;
        }
        // The surface's slope, worked out by `wings`: each blade's two
        // bevels meet in a ridge, and plates step where they overlap.
        let (gx, gy) = (slope(sx), slope(sy));
        const BEVEL: f32 = 4.5;
        // Raised on both sides: the back's surface leans the same way
        // across, facing −z.
        let side = if d.2 < 0. { 1. } else { -1. };
        let n = to_world(V(-gx * BEVEL, gy * BEVEL, side).norm());
        let view = dir.scale(-1.);
        let light = V(-0.45, 0.62, 0.64).norm();
        // Polished metal in the tier's colour: mostly reflection of the
        // studio, a tight hot highlight and a broader glow around it.
        let tint = tier(faces.tier).metal.map(|m| 0.25 + 0.75 * m);
        let refl = dir.reflect(n);
        let fresnel = 0.55 + 0.45 * (1. - n.dot(view).abs()).powi(5);
        let env = studio(refl);
        let diffuse = 0.08 + 0.2 * n.dot(light).max(0.);
        let spec = refl.dot(light).max(0.).powi(80) * 1.8;
        let glow = refl.dot(light).max(0.).powi(10) * 0.35;
        // Diamond and up: a little rainbow fire in the highlights.
        let fire = if faces.tier >= 4 { rainbow(refl.0 * 2.4 + refl.1 * 1.6).map(|c| c * (spec * 0.4 + glow * 0.5)) } else { [0.; 3] };
        // Darker down in the grooves between bevels and plates.
        let groove = 0.5 + 0.5 * smooth(0., 0.35, h);
        let back = if side > 0. { 1. } else { 0.85 };
        let mut c = [0.; 3];
        for k in 0..3 {
            c[k] = ((tint[k] * (diffuse + env * fresnel * 1.1 + glow) + fire[k]) * groove * back + spec).min(1.);
        }
        Some(((c, a, 200), t))
    });
    match (coin, wing) {
        (Some((c, ct)), Some((w, wt))) => Some(if wt < ct { over(w, c) } else { over(c, w) }),
        (Some((c, _)), None) => Some(c),
        (None, Some((w, _))) => Some(w),
        (None, None) => None,
    }
}

/// Bilinear sample of an RGBA picture at (u, v) in 0..1, alpha included.
fn sample_rgba(tex: &RgbaImage, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (tex.width() as f32, tex.height() as f32);
    let x = (u * w - 0.5).clamp(0., w - 1.);
    let y = (v * h - 0.5).clamp(0., h - 1.);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(tex.width() - 1), (y0 + 1).min(tex.height() - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    // Interpolated premultiplied, so see-through pixels' colours don't bleed.
    let mut acc = [0.; 4];
    for (px, py, wgt) in [(x0, y0, (1. - fx) * (1. - fy)), (x1, y0, fx * (1. - fy)), (x0, y1, (1. - fx) * fy), (x1, y1, fx * fy)] {
        let p = tex.get_pixel(px, py).0;
        let a = p[3] as f32 / 255.;
        for k in 0..3 {
            acc[k] += p[k] as f32 / 255. * a * wgt;
        }
        acc[3] += a * wgt;
    }
    if acc[3] > 0. {
        for k in 0..3 {
            acc[k] /= acc[3];
        }
    }
    acc
}

/// How far the drawn picture reaches from the coin's centre (the coin's
/// radius is 1): either side, up, and down. With wings it's wider, and
/// taller above than below (the blades sweep up), with a little to spare
/// for perspective.
fn reach(faces: &Faces) -> (f32, f32, f32) {
    if faces.wings.is_some() {
        let to = |units: f32| units / WING_UNIT * 1.04;
        (to(WING_CENTRE.0), to(WING_CENTRE.1 + WING_TOP), to(120. - WING_CENTRE.1))
    } else {
        (EXTENT, EXTENT, EXTENT)
    }
}

/// Where the drawn picture goes, measured in coin widths from the coin's
/// top left corner: (left, top, width, height). The coin alone is
/// (0, 0, 1, 1); wings make it spill out round it.
pub fn picture_rect(faces: &Faces) -> (f32, f32, f32, f32) {
    let (x, up, down) = reach(faces);
    let unit = 2. * EXTENT;
    (0.5 - x / unit, 0.5 - up / unit, 2. * x / unit, (up + down) / unit)
}

/// The drawn picture for a coin `px` pixels across: its width and height
/// in pixels, the size of a pixel, and how far it reaches left and up from
/// the coin's centre (the coin's radius is 1). Shared with the GPU path.
pub(super) fn picture_size(faces: &Faces, px: u32) -> (u32, u32, f32, f32, f32) {
    let step = 2. * EXTENT / px as f32;
    let (ex, up, down) = reach(faces);
    (((2. * ex / step).round() as u32).max(1), (((up + down) / step).round() as u32).max(1), step, ex, up)
}

/// The tier's crystal and metal tint, and its rim facets, for the GPU path.
pub(super) fn tier_look(faces: &Faces) -> ([f32; 3], u32) {
    let t = tier(faces.tier);
    (t.metal, t.facets)
}

/// The coin alone: like `trace`, with how far along the ray it was hit.
fn trace_coin(faces: &Faces, wx: f32, wy: f32, sin: f32, cos: f32) -> Option<(Hit, f32)> {
    let cam = V(0., 0., CAMERA);
    let dir = V(wx, wy, 0.).sub(cam).norm();
    // Into the coin's own space (turned back by the coin's angle).
    let to_local = |v: V| V(v.0 * cos - v.2 * sin, v.1, v.0 * sin + v.2 * cos);
    let to_world = |v: V| V(v.0 * cos + v.2 * sin, v.1, -v.0 * sin + v.2 * cos);
    let (o, d) = (to_local(cam), to_local(dir));

    // Between the two face planes…
    if d.2.abs() < 1e-6 {
        return None;
    }
    let (ta, tb) = ((-HALF_THICK - o.2) / d.2, (HALF_THICK - o.2) / d.2);
    let (slab_in, slab_out) = (ta.min(tb), ta.max(tb));
    // …and inside the round edge.
    let a = d.0 * d.0 + d.1 * d.1;
    let b = 2. * (o.0 * d.0 + o.1 * d.1);
    let c = o.0 * o.0 + o.1 * o.1 - 1.;
    let disc = b * b - 4. * a * c;
    if disc < 0. || a < 1e-9 {
        return None;
    }
    let sq = disc.sqrt();
    let (cyl_in, cyl_out) = ((-b - sq) / (2. * a), (-b + sq) / (2. * a));
    let t = slab_in.max(cyl_in);
    if t >= slab_out.min(cyl_out) || t <= 0. {
        return None;
    }
    let p = V(o.0 + d.0 * t, o.1 + d.1 * t, o.2 + d.2 * t);
    let view = dir.scale(-1.);
    let light = V(-0.45, 0.62, 0.64).norm();

    if slab_in >= cyl_in {
        // A face: the front (+z) or the back (−z).
        let front = d.2 < 0.;
        let side = if front { 1. } else { -1. };
        let r = (p.0 * p.0 + p.1 * p.1).sqrt();
        if r < INNER {
            // The picture, under a glossy clear coat.
            let u = 0.5 + side * p.0 / (2. * INNER);
            let v = 0.5 - p.1 / (2. * INNER);
            let base = sample(if front { &faces.front } else { &faces.back }, u, v);
            let lit = 0.62 + 0.38 * to_world(V(0., 0., side)).dot(light).max(0.);
            // The crystal over the picture is cut into sectors, each tilted
            // a little outwards, so they flash one at a time as it turns.
            let (cut, mid) = facet(p.1.atan2(p.0), FACE_CUTS);
            let tilt = 0.16 * smooth(0.12, 0.4, r);
            let n = to_world(V(mid.cos() * tilt, mid.sin() * tilt, side).norm());
            let refl = dir.reflect(n);
            let fresnel = 0.05 + 0.95 * (1. - n.dot(view).max(0.)).powi(5);
            // A soft band of reflected light that slides across as it turns.
            let band = (-((p.0 * 0.8 + p.1 * 0.6 - sin * 1.9 * side) / 0.32).powi(2)).exp() * 0.16;
            let glint = refl.dot(light).max(0.).powi(40);
            let fire = rainbow(refl.0 * 2.2 + refl.1 * 1.4 + cut as f32 * 0.13).map(|c| c * glint * 0.5);
            let gloss = fresnel * studio(refl) + glint * 0.45 + band;
            // A faint inner shadow next to the raised rim.
            let lip = 1. - 0.28 * smooth(INNER - 0.06, INNER, r);
            let mut out = [0.; 3];
            for k in 0..3 {
                out[k] = (base[k] * lit * lip + gloss + fire[k]).min(1.);
            }
            return Some(((out, 1., 1 + cut as Region), t));
        }
        // The raised rim: crown facets around it, each a flat cut that
        // leans in on the inner half and out on the outer one.
        let s = (r - INNER) / (1. - INNER);
        let (cut, mid) = facet(p.1.atan2(p.0), tier(faces.tier).facets);
        let outer = s > 0.5;
        let lean = if outer { -0.55 } else { 0.55 };
        let n = to_world(V(mid.cos() * -lean, mid.sin() * -lean, side).norm());
        return Some((crystal(faces, dir, view, n, light, 10 + (cut * 2 + outer as u32) as Region), t));
    }
    // The edge: a ring of flat facets.
    let (cut, mid) = facet(p.1.atan2(p.0), tier(faces.tier).facets * 2);
    let n = to_world(V(mid.cos(), mid.sin(), 0.));
    let (c, a, region) = crystal(faces, dir, view, n, light, 100 + cut as Region);
    Some(((c.map(|c| c * 0.9), a, region), t))
}

/// Tinted crystal seen along `dir` on a cut with normal `n`: reflections
/// that grow towards grazing angles, the studio seen through it (bent and
/// tinted), a sharp sparkle where the light catches the cut, and rainbow
/// fire around it. Partly see-through, more opaque where it reflects.
fn crystal(faces: &Faces, dir: V, view: V, n: V, light: V, region: Region) -> ([f32; 3], f32, Region) {
    let tint = tier(faces.tier).metal.map(|m| 0.35 + 0.65 * m);
    let refl = dir.reflect(n);
    let facing = n.dot(view).abs();
    let fresnel = 0.1 + 0.9 * (1. - facing).powi(3);
    // Through the glass: bent towards the inside, darker and tinted.
    let through = studio(dir.sub(n.scale(0.45)).norm()) * 0.55;
    let env = studio(refl);
    let spark = refl.dot(light).max(0.).powi(70) * 2.2;
    let glow = refl.dot(light).max(0.).powi(12);
    let fire = rainbow(refl.0 * 2.6 + refl.1 * 1.7 + refl.2 * 0.9 + region as f32 * 0.17);
    let mut c = [0.; 3];
    for k in 0..3 {
        c[k] = (tint[k] * (through * (1. - fresnel) + 0.12) + env * fresnel * (0.6 + 0.4 * tint[k]) + fire[k] * glow * 0.55 + spark).min(1.);
    }
    let alpha = (0.62 + 0.38 * fresnel + spark + glow * 0.3).min(1.);
    (c, alpha, region)
}

/// The coin turned `angle` degrees, `px` pixels across the coin, as a
/// picture in BGRA with straight alpha (what GPUI's `RenderImage` takes):
/// square for the coin alone, wider and taller with wings (see
/// `picture_rect`). One ray a pixel, and four where what's hit changes
/// (the outline, the rim's edges), so the lines are smooth. Rows are
/// shared out between the CPU's cores.
pub fn draw(faces: &Faces, angle: f32, px: u32) -> RgbaImage {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (nx, ny, step, ex, up) = picture_size(faces, px);
    let (nx, ny) = (nx as usize, ny as usize);
    let at = |x: f32, y: f32| trace(faces, -ex + x * step, up - y * step, sin, cos);
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(1).clamp(1, 8);
    let rows_each = ny.div_ceil(threads).max(1);

    // Pass 1: the ray through each pixel's centre.
    let mut first: Vec<Option<Hit>> = vec![None; nx * ny];
    std::thread::scope(|sc| {
        for (ci, chunk) in first.chunks_mut(rows_each * nx).enumerate() {
            sc.spawn(move || {
                for (i, slot) in chunk.iter_mut().enumerate() {
                    let (x, y) = (i % nx, ci * rows_each + i / nx);
                    *slot = at(x as f32 + 0.5, y as f32 + 0.5);
                }
            });
        }
    });

    // Pass 2: pixels next to a change get four rays. A change is a new
    // surface (the outline, the rim's cuts), or a jump in brightness or
    // opacity: the wings' and stars' outlines, their ridges, and the sharp
    // highlights on them, which one ray a pixel leaves stair-stepped.
    let looks: Vec<(Region, f32, f32)> = first
        .iter()
        .map(|h| match h {
            Some((c, a, r)) => (*r, (0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]) * a, *a),
            None => (0, 0., 0.),
        })
        .collect();
    let differs = |a: (Region, f32, f32), b: (Region, f32, f32)| a.0 != b.0 || (a.1 - b.1).abs() > 0.09 || (a.2 - b.2).abs() > 0.2;
    let mut out = vec![0u8; nx * ny * 4];
    std::thread::scope(|sc| {
        for (ci, chunk) in out.chunks_mut(rows_each * nx * 4).enumerate() {
            let (first, looks, differs) = (&first, &looks, &differs);
            sc.spawn(move || {
                const OFFS: [(f32, f32); 4] = [(0.375, 0.125), (0.875, 0.375), (0.125, 0.625), (0.625, 0.875)];
                for (i, px_out) in chunk.chunks_mut(4).enumerate() {
                    let (x, y) = (i % nx, ci * rows_each + i / nx);
                    let me = looks[y * nx + x];
                    let at_n = |x: usize, y: usize| differs(me, looks[y * nx + x]);
                    let edge = (x > 0 && at_n(x - 1, y)) || (x + 1 < nx && at_n(x + 1, y)) || (y > 0 && at_n(x, y - 1)) || (y + 1 < ny && at_n(x, y + 1));
                    // (colour sum, opacity sum, samples): 5 where smoothed,
                    // the four extra rays and the centre one already traced.
                    let (sum, cover, samples) = if edge {
                        let (mut sum, mut cover) = match first[y * nx + x] {
                            Some((c, a, _)) => (c.map(|v| v * a), a),
                            None => ([0.; 3], 0.),
                        };
                        for (ox, oy) in OFFS {
                            if let Some((c, a, _)) = at(x as f32 + ox, y as f32 + oy) {
                                for k in 0..3 {
                                    sum[k] += c[k] * a;
                                }
                                cover += a;
                            }
                        }
                        (sum, cover, 5.)
                    } else {
                        match first[y * nx + x] {
                            Some((c, a, _)) => (c.map(|v| v * a), a, 1.),
                            None => ([0.; 3], 0., 1.),
                        }
                    };
                    if cover > 0. {
                        let k = 255. / cover;
                        let a = (cover / samples * 255.).min(255.);
                        px_out.copy_from_slice(&[(sum[2] * k) as u8, (sum[1] * k) as u8, (sum[0] * k) as u8, a as u8]);
                    }
                }
            });
        }
    });
    RgbaImage::from_raw(nx as u32, ny as u32, out).unwrap_or_else(|| RgbaImage::new(px, px))
}
