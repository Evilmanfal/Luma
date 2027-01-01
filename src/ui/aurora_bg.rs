//! Aurora Borealis background layer:
//! - Realistic, silky-smooth volumetric Aurora Borealis glow evaluated directly
//!   as continuous 2D atmospheric light fields (oxygen emerald-green lower glow →
//!   glacial teal-cyan mid veil → northern indigo-violet upper plumes) cached
//!   once as GPU textures (`RenderImage`) that gently drift and breathe at
//!   ~25 FPS inside an isolated `Entity<AuroraBgView>` (zero lines, zero harsh
//!   edges, zero CPU path tessellation, never re-renders `AppView`, pauses to
//!   0% CPU when unfocused or in Performance mode), paired with subtle twinkling
//!   stars across the upper sky.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{bounds, canvas, div, fill, point, prelude::*, px, rgba, size, Context, Corners, IntoElement, RenderImage, Window};

/// Aurora animation cadence (~25 FPS — silky flowing motion with tiny CPU cost).
const AURORA_FRAME_MS: u64 = 40;
/// Number of independent animated aurora glow layers.
const AURORA_LAYERS: usize = 4;
/// Resolution of each continuous 2D volumetric aurora glow texture (GPU bilinear-upscaled).
const AURORA_TEX_W: u32 = 384;
const AURORA_TEX_H: u32 = 176;
/// Number of delicate stars scattered across the upper aurora sky.
const STAR_COUNT: usize = 26;

struct Rng(u64);

impl Rng {
    fn from_entropy() -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x2026_1218);
        let seed = nanos ^ (nanos.rotate_left(29)) ^ 0x9e37_79b9_7f4a_7c15;
        Self(if seed == 0 { 0x2026_1218 } else { seed })
    }

    fn from_seed(seed: u64) -> Self {
        Self(if seed == 0 { 1 } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn unit(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next_u64() as usize) % items.len()]
    }
}

#[derive(Clone, Copy)]
struct Star {
    x: f32,
    y: f32,
    r: f32,
    phase: f32,
    alpha: f32,
    tint: u32,
}

/// Randomized aurora drift phases & starfield (seeded once per activation).
#[derive(Clone)]
struct AuroraScene {
    phases: [f32; AURORA_LAYERS],
    stars: Vec<Star>,
}

impl AuroraScene {
    fn new(rng: &mut Rng) -> Self {
        const STAR_TINTS: [u32; 3] = [0xf0f9ff, 0xd8f3ff, 0xd1fae5];
        let mut stars = Vec::with_capacity(STAR_COUNT);
        for _ in 0..STAR_COUNT {
            stars.push(Star {
                x: rng.range(0.03, 0.97),
                y: rng.range(0.04, 0.56),
                r: rng.range(0.8, 1.35),
                phase: rng.range(0.0, std::f32::consts::TAU),
                alpha: rng.range(0.28, 0.68),
                tint: *rng.pick(&STAR_TINTS),
            });
        }
        Self {
            phases: [
                rng.range(0.0, std::f32::consts::TAU),
                rng.range(0.0, std::f32::consts::TAU),
                rng.range(0.0, std::f32::consts::TAU),
                rng.range(0.0, std::f32::consts::TAU),
            ],
            stars,
        }
    }
}

/// Isolated GPUI view for the Aurora Borealis background (smooth glowing
/// volumetric aurora veils + twinkling stars).
pub struct AuroraBgView {
    active: bool,
    animate: bool,
    focused: bool,
    header_visible: bool,
    timer_running: bool,
    elapsed: f32,
    last_tick: Option<Instant>,
    aurora: Arc<AuroraScene>,
    aurora_layers: [Option<Arc<RenderImage>>; AURORA_LAYERS],
    seed: u64,
}

impl AuroraBgView {
    pub fn new() -> Self {
        let mut rng = Rng::from_entropy();
        let seed = rng.next_u64();
        let aurora = Arc::new(AuroraScene::new(&mut rng));
        Self {
            active: false,
            animate: true,
            focused: false,
            header_visible: true,
            timer_running: false,
            elapsed: 0.0,
            last_tick: None,
            aurora,
            aurora_layers: [None, None, None, None],
            seed,
        }
    }

    fn rebuild_textures(&mut self, window: &mut Window) {
        self.drop_textures(window);
        for i in 0..AURORA_LAYERS {
            self.aurora_layers[i] = render_aurora_layer(self.seed, i, AURORA_TEX_W, AURORA_TEX_H);
        }
    }

    fn drop_textures(&mut self, window: &mut Window) {
        for slot in &mut self.aurora_layers {
            if let Some(old) = slot.take() {
                let _ = window.drop_image(old);
            }
        }
    }

    /// Updates visibility, focus, and animation flags from `AppView::render`.
    /// Generates fresh randomized aurora textures when entering Aurora
    /// Borealis, and frees them when leaving.
    pub fn sync(&mut self, active: bool, animate: bool, focused: bool, header_visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entering = active && !self.active;
        let leaving = !active && self.active;
        let changed = self.active != active || self.animate != animate || self.focused != focused || self.header_visible != header_visible;

        self.active = active;
        self.animate = animate;
        self.focused = focused;
        self.header_visible = header_visible;

        if leaving {
            self.drop_textures(window);
            self.last_tick = None;
            return;
        }
        if !active {
            return;
        }
        if entering {
            let mut rng = Rng::from_entropy();
            self.seed = rng.next_u64();
            self.aurora = Arc::new(AuroraScene::new(&mut rng));
            self.rebuild_textures(window);
            self.last_tick = Some(Instant::now());
        } else if self.aurora_layers[0].is_none() {
            self.rebuild_textures(window);
        }

        if !focused || !animate {
            self.last_tick = None;
        }
        if changed {
            cx.notify();
        }
        if focused && animate {
            self.ensure_timer(cx);
        }
    }

    fn ensure_timer(&mut self, cx: &mut Context<Self>) {
        if self.timer_running || !self.active || !self.focused || !self.animate {
            return;
        }
        self.timer_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(AURORA_FRAME_MS)).await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if !view.active || !view.focused || !view.animate {
                            view.timer_running = false;
                            view.last_tick = None;
                            return false;
                        }
                        let now = Instant::now();
                        let dt = view.last_tick.map(|t| now.duration_since(t).as_secs_f32().clamp(0.0, 0.1)).unwrap_or(0.05);
                        view.last_tick = Some(now);
                        view.elapsed += dt;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Render for AuroraBgView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !self.active {
            return div().into_any_element();
        }

        let top_offset = if self.header_visible { super::HEADER_H } else { 0.0 };
        let t = self.elapsed;
        let aurora = self.aurora.clone();

        // Subtle twinkling stars across the upper sky.
        let stars_canvas = div().absolute().top_0().left_0().right_0().h(gpui::relative(0.68)).child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    paint_stars(window, ox, oy, w, h, t, &aurora);
                },
            )
            .size_full(),
        );

        // 4 lively aurora glow layers: no mid-screen overflow clip, so they blend
        // seamlessly down into the dark arctic background with zero cutoff line.
        let motions: [(f32, f32, f32, f32, f32, f32, f32); AURORA_LAYERS] = [
            // (dx_amp, dy_amp, stretch_amp, speed_x, speed_y, base_opacity, pulse_opacity)
            (58.0, 14.0, 36.0, 0.36, 0.28, 0.78, 0.16),
            (-118.0, 22.0, 68.0, 0.58, 0.44, 0.74, 0.24),
            (132.0, -24.0, 72.0, 0.70, 0.50, 0.72, 0.25),
            (250.0, 18.0, 54.0, 0.48, 0.62, 0.52, 0.30),
        ];

        let mut aurora_box = div().absolute().top_0().left_0().right_0().bottom_0();
        for (i, layer) in self.aurora_layers.iter().enumerate() {
            let Some(img) = layer.clone() else { continue };
            let (dx_amp, dy_amp, stretch_amp, sx, sy, base_op, pulse_op) = motions[i];
            let ph = self.aurora.phases[i];
            let dx = (t * sx + ph).sin() * dx_amp + (t * (sx * 0.47) + ph * 1.7).cos() * (dx_amp * 0.28);
            let dy = (t * sy + ph * 1.3).cos() * dy_amp;
            let stretch = (t * (sx * 0.85) + ph * 0.6).sin() * stretch_amp;
            let opacity = (base_op + (t * (sx * 1.35) + ph * 0.9).sin() * pulse_op).clamp(0.20, 1.0);
            let pad_x = 180.0 + stretch;
            aurora_box = aurora_box.child(
                div()
                    .absolute()
                    .top(px(-28.0 + dy))
                    .h(gpui::relative(0.82))
                    .left(px(-pad_x + dx))
                    .right(px(-pad_x - dx))
                    .opacity(opacity)
                    .child(gpui::img(img).size_full().object_fit(gpui::ObjectFit::Fill)),
            );
        }

        div()
            .absolute()
            .top(px(top_offset))
            .left_0()
            .right_0()
            .bottom_0()
            .overflow_hidden()
            .child(aurora_box)
            .child(stars_canvas)
            .into_any_element()
    }
}

/// Paints delicate sparkling pinpoint stars across the upper night sky.
fn paint_stars(window: &mut Window, ox: f32, oy: f32, w: f32, h: f32, t: f32, scene: &AuroraScene) {
    if w < 10.0 || h < 10.0 {
        return;
    }
    for st in &scene.stars {
        let twinkle = 0.45 + 0.55 * (t * 2.3 + st.phase).sin().abs();
        let a = st.alpha * twinkle * (1.0 - (st.y * 0.72).powi(2));
        if a <= 0.03 {
            continue;
        }
        let r = st.r * (0.85 + 0.25 * twinkle);
        let sx = ox + st.x * w;
        let sy = oy + st.y * h;
        let d = r * 2.0;
        window.paint_quad(
            fill(bounds(point(px(sx - r), px(sy - r)), size(px(d), px(d))), with_alpha(st.tint, a)).corner_radii(Corners::all(px(r))),
        );
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy)]
struct GlowOrb {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    cos_a: f32,
    sin_a: f32,
    color: [f32; 3],
    strength: f32,
}

impl GlowOrb {
    fn new(cx: f32, cy: f32, rx: f32, ry: f32, deg: f32, hex_rgb: u32, strength: f32) -> Self {
        let rad = deg.to_radians();
        let color = [
            ((hex_rgb >> 16) & 0xff) as f32 / 255.0,
            ((hex_rgb >> 8) & 0xff) as f32 / 255.0,
            (hex_rgb & 0xff) as f32 / 255.0,
        ];
        Self { cx, cy, rx: rx.max(0.01), ry: ry.max(0.01), cos_a: rad.cos(), sin_a: rad.sin(), color, strength }
    }

    /// Evaluates a smooth rotated 2D Gaussian radial falloff (equivalent to Figma's
    /// RADIAL_GRADIENT + LAYER_BLUR ellipse) with zero hard edges.
    fn eval(&self, u: f32, v: f32) -> f32 {
        let dx = u - self.cx;
        let dy = v - self.cy;
        let lx = (dx * self.cos_a + dy * self.sin_a) / self.rx;
        let ly = (-dx * self.sin_a + dy * self.cos_a) / self.ry;
        let d2 = lx * lx + ly * ly;
        if d2 > 6.0 {
            return 0.0;
        }
        (-d2 * 1.45).exp() * self.strength
    }
}

/// Evaluates the Aurora Borealis glow layers (layered rotated Gaussian radial
/// blooms with Screen blending + soft edge dissolve — zero lines, zero waves,
/// pure silky northern-lights glow).
pub fn generate_aurora_rgba(seed: u64, layer: usize, width: u32, height: u32) -> image::RgbaImage {
    let mut rng = Rng::from_seed(seed ^ ((layer as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
    let jx = rng.range(-0.045, 0.045);
    let jy = rng.range(-0.025, 0.025);
    let ja = rng.range(-3.5, 3.5);

    // Layer 0: Deep arctic canopy wash + upper northern violet crowns
    // Layer 1: Sweeping aurora emerald & radiant mint glow (left to center)
    // Layer 2: Sweeping arctic cyan & glacier teal glow (center to right)
    // Layer 3: Traveling northern-lights surge bloom gliding across the sky
    let orbs: [GlowOrb; 3] = match layer {
        0 => [
            GlowOrb::new(0.50 + jx, 0.08 + jy, 0.62, 0.56, 0.0, 0x0f766e, 0.34),
            GlowOrb::new(0.38 + jx, 0.06 + jy, 0.34, 0.42, 8.0 + ja, 0x6366f1, 0.34),
            GlowOrb::new(0.72 + jx, 0.10 + jy, 0.36, 0.44, -7.0 + ja, 0x7c3aed, 0.32),
        ],
        1 => [
            GlowOrb::new(0.24 + jx, 0.14 + jy, 0.44, 0.36, 11.0 + ja, 0x10b981, 0.40),
            GlowOrb::new(0.29 + jx, 0.19 + jy, 0.30, 0.23, 9.0 + ja, 0x34d399, 0.36),
            GlowOrb::new(0.34 + jx, 0.22 + jy, 0.19, 0.15, 7.0 + ja, 0x5eead4, 0.28),
        ],
        2 => [
            GlowOrb::new(0.68 + jx, 0.22 + jy, 0.46, 0.38, -9.0 + ja, 0x0ea5e9, 0.38),
            GlowOrb::new(0.72 + jx, 0.26 + jy, 0.28, 0.22, -11.0 + ja, 0x38bdf8, 0.32),
            GlowOrb::new(0.86 + jx, 0.16 + jy, 0.28, 0.32, -14.0 + ja, 0x2dd4bf, 0.32),
        ],
        _ => [
            GlowOrb::new(0.48 + jx, 0.18 + jy, 0.24, 0.26, 12.0 + ja, 0x5eead4, 0.36),
            GlowOrb::new(0.56 + jx, 0.24 + jy, 0.22, 0.24, -10.0 + ja, 0x38bdf8, 0.32),
            GlowOrb::new(0.42 + jx, 0.14 + jy, 0.26, 0.30, 6.0 + ja, 0x818cf8, 0.26),
        ],
    };

    let mut buf = vec![0u8; (width * height * 4) as usize];
    let inv_w = 1.0 / (width.max(1) as f32);
    let inv_h = 1.0 / (height.max(1) as f32);

    for py in 0..height {
        let v = (py as f32 + 0.5) * inv_h;
        // Ultra-smooth long bottom fade reaching exact 0 well before the texture edge.
        let v_bottom_fade = (1.0 - smoothstep(0.26, 0.88, v)).powf(1.35);

        for px in 0..width {
            let u = (px as f32 + 0.5) * inv_w;
            // Thin soft fade at very outer 4% so drifting textures never expose an edge.
            let h_edge = smoothstep(0.0, 0.04, u) * smoothstep(0.0, 0.04, 1.0 - u);
            let env = h_edge * v_bottom_fade;
            if env <= 0.001 {
                continue;
            }

            // Screen-blend the orbs in linear light so overlapping glows look radiant, never muddy.
            let mut acc = [0.0f32; 3];
            let mut cov = 0.0f32;
            for orb in &orbs {
                let w_a = orb.eval(u, v) * env;
                if w_a <= 0.001 {
                    continue;
                }
                for c in 0..3 {
                    let src = orb.color[c] * w_a;
                    acc[c] = 1.0 - (1.0 - acc[c]) * (1.0 - src);
                }
                cov = 1.0 - (1.0 - cov) * (1.0 - w_a);
            }

            if cov <= 0.002 {
                continue;
            }
            // Convert premultiplied screen result to straight RGBA for GPUI RenderImage.
            let off = ((py * width + px) * 4) as usize;
            let inv_a = 1.0 / cov.max(0.001);
            buf[off] = ((acc[0] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 1] = ((acc[1] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 2] = ((acc[2] * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 3] = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    image::RgbaImage::from_raw(width, height, buf).expect("exact buffer size")
}

fn render_aurora_layer(seed: u64, layer: usize, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let mut img = generate_aurora_rgba(seed, layer, width, height);
    // GPUI RenderImage expects straight BGRA.
    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}

fn with_alpha(rgb: u32, alpha: f32) -> gpui::Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((rgb << 8) | a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aurora_glow_layers_render_cleanly_with_soft_edges() {
        for layer in 0..AURORA_LAYERS {
            let img = generate_aurora_rgba(42, layer, 192, 88);
            // Outer left, right, and bottom edges must be fully transparent (no hard seams).
            assert_eq!(img.get_pixel(0, 44)[3], 0, "layer {layer} left edge should be transparent");
            assert_eq!(img.get_pixel(191, 44)[3], 0, "layer {layer} right edge should be transparent");
            assert_eq!(img.get_pixel(96, 87)[3], 0, "layer {layer} bottom edge should be transparent");
            let max_a = img.pixels().map(|p| p[3]).max().unwrap_or(0);
            assert!(max_a > 40, "layer {layer} should have visible aurora glow (max_a={max_a})");
        }
        assert_ne!(generate_aurora_rgba(1, 1, 96, 48).as_raw(), generate_aurora_rgba(2, 1, 96, 48).as_raw());
    }
}
