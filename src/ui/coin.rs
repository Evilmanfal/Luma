//! The coin on the Medal dashboard: your picture on the front, your clip
//! count on the back, drawn as a real 3D object. GPUI only draws flat
//! shapes, so each frame is ray traced here into a picture: a short cylinder
//! with a raised metal rim and a ridged edge, lit by a small studio (a soft
//! key light, a strip light to one side, a brighter sky) whose reflections
//! slide over the faces and the rim as it turns.
//!
//! Uses only `image` and `resvg`, so it can be tried outside the app.

use std::path::Path;

use image::RgbaImage;

/// Pixels across each face picture.
pub const TEX: u32 = 256;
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
/// The rim's metal (Luma's accent, as a warm metal).
const METAL: [f32; 3] = [1.0, 0.42, 0.26];

/// The two face pictures (RGBA, `TEX` square, straight alpha).
pub struct Faces {
    pub front: RgbaImage,
    pub back: RgbaImage,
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

/// The back: Luma's star, the clip count and "clips on Medal", dark on the
/// accent colour. `fonts`: Inter Tight's font files.
pub fn back_face(count: &str, fonts: &[&[u8]]) -> Option<RgbaImage> {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
<rect width="100" height="100" fill="#ff5a3c"/>
<g transform="translate(39 15) scale(0.92)" fill="#0a0a0b"><path d="M12 1.5C12.9 8.2 15.8 11.1 22.5 12 15.8 12.9 12.9 15.8 12 22.5 11.1 15.8 8.2 12.9 1.5 12 8.2 11.1 11.1 8.2 12 1.5z"/></g>
<text x="50" y="63" text-anchor="middle" font-family="Inter Tight" font-weight="800" font-size="{size}" fill="#0a0a0b">{count}</text>
<text x="50" y="75" text-anchor="middle" font-family="Inter Tight" font-weight="700" font-size="7.5" fill="#0a0a0b">clips on Medal</text>
</svg>"##,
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

/// What a ray hit: 1 = a face picture, 2 = the rim, 3 = the edge.
type Region = u8;

/// The colour seen along one camera ray and what it hit, or None if it
/// misses the coin. `(sin, cos)`: the coin's turn about the upright axis.
fn trace(faces: &Faces, wx: f32, wy: f32, sin: f32, cos: f32) -> Option<([f32; 3], Region)> {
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
            let n = to_world(V(0., 0., side));
            let lit = 0.62 + 0.38 * n.dot(light).max(0.);
            let refl = dir.reflect(n);
            let fresnel = 0.05 + 0.95 * (1. - n.dot(view).max(0.)).powi(5);
            // A soft band of reflected light that slides across as it turns.
            let band = (-((p.0 * 0.8 + p.1 * 0.6 - sin * 1.9 * side) / 0.32).powi(2)).exp() * 0.16;
            let gloss = fresnel * studio(refl) + refl.dot(light).max(0.).powi(90) * 0.55 + band;
            // A faint inner shadow next to the raised rim.
            let lip = 1. - 0.28 * smooth(INNER - 0.06, INNER, r);
            return Some((base.map(|c| (c * lit * lip + gloss).min(1.)), 1));
        }
        // The raised rim: its normal leans in on the inner slope and out on
        // the outer one, so it catches light like a rounded bead.
        let s = (r - INNER) / (1. - INNER);
        let lean = (s * std::f32::consts::PI).cos() * 0.75;
        let n = to_world(V(-p.0 / r * lean, -p.1 / r * lean, side).norm());
        return Some((metal(dir, n, light), 2));
    }
    // The edge, with fine ridges around it.
    let ang = p.1.atan2(p.0);
    let ridge = (ang * 120.).sin() * 0.18;
    let (ca, sa) = ((ang + ridge).cos(), (ang + ridge).sin());
    let n = to_world(V(ca, sa, 0.));
    Some((metal(dir, n, light).map(|c| c * 0.85), 3))
}

fn metal(dir: V, n: V, light: V) -> [f32; 3] {
    let refl = dir.reflect(n);
    let env = studio(refl);
    let diffuse = 0.18 + 0.3 * n.dot(light).max(0.);
    let spark = refl.dot(light).max(0.).powi(60) * 0.9;
    METAL.map(|m| (m * (diffuse + env * 0.95) + spark).min(1.))
}

/// The coin turned `angle` degrees, as a `px` × `px` picture in BGRA with
/// straight alpha (what GPUI's `RenderImage` takes). One ray a pixel, and
/// four where what's hit changes (the outline, the rim's edges), so the
/// lines are smooth. Rows are shared out between the CPU's cores.
pub fn draw(faces: &Faces, angle: f32, px: u32) -> RgbaImage {
    let (sin, cos) = angle.to_radians().sin_cos();
    let n = px as usize;
    let step = 2. * EXTENT / px as f32;
    let at = |x: f32, y: f32| trace(faces, -EXTENT + x * step, EXTENT - y * step, sin, cos);
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(1).clamp(1, 8);
    let rows_each = n.div_ceil(threads).max(1);

    // Pass 1: the ray through each pixel's centre.
    let mut first: Vec<Option<([f32; 3], Region)>> = vec![None; n * n];
    std::thread::scope(|sc| {
        for (ci, chunk) in first.chunks_mut(rows_each * n).enumerate() {
            sc.spawn(move || {
                for (i, slot) in chunk.iter_mut().enumerate() {
                    let (x, y) = (i % n, ci * rows_each + i / n);
                    *slot = at(x as f32 + 0.5, y as f32 + 0.5);
                }
            });
        }
    });

    // Pass 2: pixels next to a change get four rays.
    let region = |x: usize, y: usize| first[y * n + x].map(|(_, r)| r).unwrap_or(0);
    let mut out = vec![0u8; n * n * 4];
    std::thread::scope(|sc| {
        for (ci, chunk) in out.chunks_mut(rows_each * n * 4).enumerate() {
            let (first, region) = (&first, &region);
            sc.spawn(move || {
                const OFFS: [(f32, f32); 4] = [(0.375, 0.125), (0.875, 0.375), (0.125, 0.625), (0.625, 0.875)];
                for (i, px_out) in chunk.chunks_mut(4).enumerate() {
                    let (x, y) = (i % n, ci * rows_each + i / n);
                    let me = region(x, y);
                    let edge = (x > 0 && region(x - 1, y) != me) || (x + 1 < n && region(x + 1, y) != me) || (y > 0 && region(x, y - 1) != me) || (y + 1 < n && region(x, y + 1) != me);
                    let (sum, hits) = if edge {
                        let mut sum = [0.; 3];
                        let mut hits = 0u32;
                        for (ox, oy) in OFFS {
                            if let Some((c, _)) = at(x as f32 + ox, y as f32 + oy) {
                                for k in 0..3 {
                                    sum[k] += c[k];
                                }
                                hits += 1;
                            }
                        }
                        (sum, hits)
                    } else {
                        match first[y * n + x] {
                            Some((c, _)) => (c.map(|v| v * 4.), 4),
                            None => ([0.; 3], 0),
                        }
                    };
                    if hits > 0 {
                        let k = 255. / hits as f32;
                        px_out.copy_from_slice(&[(sum[2] * k) as u8, (sum[1] * k) as u8, (sum[0] * k) as u8, (hits * 255 / 4) as u8]);
                    }
                }
            });
        }
    });
    RgbaImage::from_raw(px, px, out).unwrap_or_else(|| RgbaImage::new(px, px))
}
