//! Anime · Tokyo City background layer:
//! - Top half (strictly below the header): silky volumetric Tokyo twilight dusk
//!   glows (indigo canopy, upper violet nebula, warm sakura horizon, coral Tower
//!   bloom, and Shibuya cyan bounce) cached once as GPU textures (`RenderImage`)
//!   that softly breathe and drift at ~25 FPS inside an isolated
//!   `Entity<TokyoBgView>`, paired with a luminous twilight moon and twinkling
//!   pinpoint stars. Never re-renders `AppView`, pauses to 0% CPU when unfocused
//!   or in Performance mode.
//! - Bottom edge: an illustrated Tokyo City skyline (Mt. Fuji with moonlit
//!   snowcap, Tokyo Tower with golden decks, Tokyo Skytree, curated lit city
//!   windows, neon roof trim, and painterly cherry blossom branches framing both
//!   corners), rasterized ONCE into a cached `RenderImage` via `resvg` (0%
//!   per-frame CPU).

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{bounds, canvas, div, fill, point, prelude::*, px, rgba, size, Context, Corners, IntoElement, RenderImage, Window};

/// Twilight glow animation cadence (~25 FPS — smooth gentle drift with tiny CPU cost).
const SKY_FRAME_MS: u64 = 40;
/// Number of independent animated twilight glow layers.
const SKY_LAYERS: usize = 4;
/// Resolution of each continuous 2D volumetric glow texture (GPU bilinear-upscaled).
const SKY_TEX_W: u32 = 384;
const SKY_TEX_H: u32 = 176;
/// Rasterized resolution of the cached panoramic skyline backdrop (rendered once per activation).
const SKYLINE_SVG_W: u32 = 2200;
const SKYLINE_SVG_H: u32 = 420;
/// Logical height bounds for the bottom-pinned skyline (scales with viewport width, never crops bottom).
const SKYLINE_MIN_H: f32 = 300.0;
const SKYLINE_MAX_H: f32 = 420.0;
/// Number of delicate twinkling stars scattered across the upper dusk sky.
const STAR_COUNT: usize = 24;

struct Rng(u64);

impl Rng {
    fn from_entropy() -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x2026_1219);
        let seed = nanos ^ (nanos.rotate_left(29)) ^ 0x9e37_79b9_7f4a_7c15;
        Self(if seed == 0 { 0x2026_1219 } else { seed })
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

/// Randomized twilight drift phases & starfield (seeded once per activation).
#[derive(Clone)]
struct TwilightScene {
    phases: [f32; SKY_LAYERS],
    stars: Vec<Star>,
}

impl TwilightScene {
    fn new(rng: &mut Rng) -> Self {
        const STAR_TINTS: [u32; 4] = [0xfff4fa, 0xffd9eb, 0xe3ecff, 0xd8e8ff];
        let mut stars = Vec::with_capacity(STAR_COUNT);
        for _ in 0..STAR_COUNT {
            let x = rng.range(0.03, 0.97);
            let y = rng.range(0.04, 0.56);
            // Keep stars out from directly behind the moon disc.
            if (x - 0.685).abs() < 0.045 && (y - 0.14).abs() < 0.09 {
                continue;
            }
            stars.push(Star {
                x,
                y,
                r: rng.range(0.85, 1.45),
                phase: rng.range(0.0, std::f32::consts::TAU),
                alpha: rng.range(0.28, 0.72),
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

/// Isolated GPUI view for the Anime · Tokyo City background (volumetric
/// twilight dusk glow + moon + stars + cached illustrated Tokyo skyline).
pub struct TokyoBgView {
    active: bool,
    animate: bool,
    focused: bool,
    header_visible: bool,
    show_skyline: bool,
    timer_running: bool,
    elapsed: f32,
    last_tick: Option<Instant>,
    scene: Arc<TwilightScene>,
    sky_layers: [Option<Arc<RenderImage>>; SKY_LAYERS],
    moon: Option<Arc<RenderImage>>,
    skyline: Option<Arc<RenderImage>>,
    seed: u64,
}

impl TokyoBgView {
    pub fn new() -> Self {
        let mut rng = Rng::from_entropy();
        let seed = rng.next_u64();
        let scene = Arc::new(TwilightScene::new(&mut rng));
        Self {
            active: false,
            animate: true,
            focused: false,
            header_visible: true,
            show_skyline: true,
            timer_running: false,
            elapsed: 0.0,
            last_tick: None,
            scene,
            sky_layers: [None, None, None, None],
            moon: None,
            skyline: None,
            seed,
        }
    }

    fn rebuild_textures(&mut self, window: &mut Window) {
        self.drop_textures(window);
        for i in 0..SKY_LAYERS {
            self.sky_layers[i] = render_twilight_layer(self.seed, i, SKY_TEX_W, SKY_TEX_H);
        }
        self.moon = render_moon_image(200);
        if self.show_skyline {
            self.skyline = render_skyline_image(self.seed, SKYLINE_SVG_W, SKYLINE_SVG_H);
        }
    }

    fn drop_textures(&mut self, window: &mut Window) {
        for slot in &mut self.sky_layers {
            if let Some(old) = slot.take() {
                let _ = window.drop_image(old);
            }
        }
        if let Some(old) = self.moon.take() {
            let _ = window.drop_image(old);
        }
        if let Some(old) = self.skyline.take() {
            let _ = window.drop_image(old);
        }
    }

    /// Updates visibility, focus, and animation flags from `AppView::render`.
    /// Generates fresh twilight & skyline textures when entering Anime · Tokyo City,
    /// and frees GPU textures when leaving.
    pub fn sync(&mut self, active: bool, animate: bool, focused: bool, header_visible: bool, show_skyline: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entering = active && !self.active;
        let leaving = !active && self.active;
        let changed = self.active != active || self.animate != animate || self.focused != focused || self.header_visible != header_visible || self.show_skyline != show_skyline;

        self.active = active;
        self.animate = animate;
        self.focused = focused;
        self.header_visible = header_visible;
        self.show_skyline = show_skyline;

        if leaving {
            self.drop_textures(window);
            self.last_tick = None;
            return;
        }
        if !active {
            return;
        }
        if !show_skyline {
            if let Some(old) = self.skyline.take() {
                let _ = window.drop_image(old);
            }
        }
        if entering {
            let mut rng = Rng::from_entropy();
            self.seed = rng.next_u64();
            self.scene = Arc::new(TwilightScene::new(&mut rng));
            self.rebuild_textures(window);
            self.last_tick = Some(Instant::now());
        } else if self.sky_layers[0].is_none() {
            self.rebuild_textures(window);
        } else if show_skyline && self.skyline.is_none() {
            self.skyline = render_skyline_image(self.seed, SKYLINE_SVG_W, SKYLINE_SVG_H);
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
                cx.background_executor().timer(Duration::from_millis(SKY_FRAME_MS)).await;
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

impl Render for TokyoBgView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !self.active {
            return div().into_any_element();
        }

        let top_offset = if self.header_visible { super::HEADER_H } else { 0.0 };
        let t = self.elapsed;
        let scene = self.scene.clone();
        let win_w = f32::from(window.viewport_size().width).max(1000.0);

        // Subtle twinkling stars strictly below the header.
        let stars_canvas = div().absolute().top_0().left_0().right_0().h_1_2().overflow_hidden().child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let (ox, oy) = (f32::from(b.origin.x), f32::from(b.size.height));
                    let (w, h) = (f32::from(b.size.width), oy);
                    paint_stars(window, ox, f32::from(b.origin.y), w, h, t, &scene);
                },
            )
            .size_full(),
        );

        // Smooth Gaussian twilight moon glow + crisp disc in the open upper-right sky gap.
        let moon_pulse = 0.94 + 0.06 * (t * 0.7).sin();
        let moon_el = self.moon.clone().map(|img| {
            div()
                .absolute()
                .top(px(-54.0))
                .left(gpui::relative(0.685))
                .ml(px(-100.0))
                .size(px(200.0))
                .opacity(moon_pulse)
                .child(gpui::img(img).size_full().object_fit(gpui::ObjectFit::Contain))
        });

        // 4 gently breathing Tokyo dusk sky layers (padded well past edges so seams never show).
        let motions: [(f32, f32, f32, f32, f32, f32, f32); SKY_LAYERS] = [
            (46.0, 12.0, 32.0, 0.28, 0.22, 0.76, 0.10),
            (-92.0, 18.0, 56.0, 0.42, 0.34, 0.68, 0.16),
            (88.0, -20.0, 52.0, 0.50, 0.38, 0.64, 0.16),
            (130.0, 14.0, 44.0, 0.36, 0.44, 0.50, 0.18),
        ];

        let mut sky_box = div().absolute().top_0().left_0().right_0().bottom_0().overflow_hidden();
        for (i, layer) in self.sky_layers.iter().enumerate() {
            let Some(img) = layer.clone() else { continue };
            let (dx_amp, dy_amp, stretch_amp, sx, sy, base_op, pulse_op) = motions[i];
            let ph = self.scene.phases[i];
            let dx = (t * sx + ph).sin() * dx_amp + (t * (sx * 0.45) + ph * 1.6).cos() * (dx_amp * 0.25);
            let dy = (t * sy + ph * 1.2).cos() * dy_amp;
            let stretch = (t * (sx * 0.8) + ph * 0.6).sin() * stretch_amp;
            let opacity = (base_op + (t * (sx * 1.2) + ph * 0.8).sin() * pulse_op).clamp(0.24, 1.0);
            let pad_x = 260.0 + stretch;
            sky_box = sky_box.child(
                div()
                    .absolute()
                    .top(px(-20.0 + dy))
                    .bottom(px(-20.0 - dy))
                    .left(px(-pad_x + dx))
                    .right(px(-pad_x - dx))
                    .opacity(opacity)
                    .child(gpui::img(img).size_full().object_fit(gpui::ObjectFit::Fill)),
            );
        }

        // Bottom-pinned panoramic Tokyo skyline (zero bottom cropping at any viewport width).
        let aspect = SKYLINE_SVG_W as f32 / SKYLINE_SVG_H as f32;
        let render_h = (win_w / aspect).clamp(SKYLINE_MIN_H, SKYLINE_MAX_H);
        let render_w = (render_h * aspect).max(win_w);
        let offset_x = (win_w - render_w) * 0.5;
        let skyline_el = self.skyline.clone().map(|img| {
            div()
                .absolute()
                .bottom_0()
                .left(px(offset_x))
                .w(px(render_w))
                .h(px(render_h))
                .overflow_hidden()
                .opacity(0.84)
                .child(gpui::img(img).size_full().object_fit(gpui::ObjectFit::Fill))
        });

        div()
            .absolute()
            .top(px(top_offset))
            .left_0()
            .right_0()
            .bottom_0()
            .overflow_hidden()
            .child(sky_box)
            .children(moon_el)
            .child(stars_canvas)
            .children(skyline_el)
            .into_any_element()
    }
}

/// Evaluates a smooth radial Gaussian twilight moon glow + crisp anti-aliased disc
/// (zero concentric banding rings).
pub fn generate_moon_rgba(size: u32) -> image::RgbaImage {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) * 0.5;
    let inv_r = 1.0 / (size as f32 * 0.5).max(1.0);
    let disc_r = 0.22; // normalized radius (22px at 200px texture)

    for py in 0..size {
        let dy = (py as f32 - center) * inv_r;
        for px in 0..size {
            let dx = (px as f32 - center) * inv_r;
            let r = (dx * dx + dy * dy).sqrt();
            if r >= 1.0 {
                continue;
            }
            let edge_fade = 1.0 - smoothstep(0.65, 1.0, r);
            // Smooth multi-falloff atmospheric halo (sakura-violet outer, warm blush inner).
            let halo_outer = (-r * r * 4.5).exp() * 0.34 * edge_fade;
            let halo_inner = (-r * r * 14.0).exp() * 0.42;
            let halo_a = (1.0 - (1.0 - halo_outer) * (1.0 - halo_inner)).clamp(0.0, 1.0);
            let disc_a = 1.0 - smoothstep(disc_r - 0.018, disc_r + 0.014, r);

            let halo_rgb = [
                255.0,
                182.0 + (228.0 - 182.0) * (-r * r * 8.0).exp(),
                218.0 + (242.0 - 218.0) * (-r * r * 8.0).exp(),
            ];
            let disc_rgb = [255.0, 246.0, 251.0];

            let out_a = (disc_a + halo_a * (1.0 - disc_a)).clamp(0.0, 1.0);
            if out_a <= 0.002 {
                continue;
            }
            let off = ((py * size + px) * 4) as usize;
            for c in 0..3 {
                let col = (disc_rgb[c] * disc_a + halo_rgb[c] * halo_a * (1.0 - disc_a)) / out_a.max(0.001);
                buf[off + c] = col.round().clamp(0.0, 255.0) as u8;
            }
            buf[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    image::RgbaImage::from_raw(size, size, buf).expect("exact moon buffer size")
}

fn render_moon_image(size: u32) -> Option<Arc<RenderImage>> {
    let mut img = generate_moon_rgba(size);
    // GPUI RenderImage expects straight BGRA.
    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}

/// Paints delicate twinkling pinpoint stars across the upper dusk sky.
fn paint_stars(window: &mut Window, ox: f32, oy: f32, w: f32, h: f32, t: f32, scene: &TwilightScene) {
    if w < 10.0 || h < 10.0 {
        return;
    }
    for st in &scene.stars {
        let twinkle = 0.42 + 0.58 * (t * 2.1 + st.phase).sin().abs();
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

/// Evaluates the Tokyo twilight volumetric dusk glow layers (rotated Gaussian
/// radial blooms with Screen blending + soft edge dissolve).
pub fn generate_twilight_rgba(seed: u64, layer: usize, width: u32, height: u32) -> image::RgbaImage {
    let mut rng = Rng::from_seed(seed ^ ((layer as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
    let jx = rng.range(-0.04, 0.04);
    let jy = rng.range(-0.025, 0.025);
    let ja = rng.range(-3.0, 3.0);

    // Layer 0: Deep indigo canopy + upper twilight violet
    // Layer 1: Warm rose-magenta dusk + sakura veil
    // Layer 2: Soft coral glow + sakura blush (kept higher so bottom dissolves cleanly)
    // Layer 3: Shibuya cyan neon bounce right + indigo veil
    let orbs: [GlowOrb; 3] = match layer {
        0 => [
            GlowOrb::new(0.50 + jx, 0.05 + jy, 0.68, 0.40, 0.0, 0x3b2373, 0.40),
            GlowOrb::new(0.24 + jx, 0.06 + jy, 0.40, 0.34, 8.0 + ja, 0x6d3fa0, 0.34),
            GlowOrb::new(0.76 + jx, 0.08 + jy, 0.40, 0.34, -7.0 + ja, 0x4c3094, 0.30),
        ],
        1 => [
            GlowOrb::new(0.20 + jx, 0.16 + jy, 0.44, 0.26, 6.0 + ja, 0xd452a4, 0.32),
            GlowOrb::new(0.52 + jx, 0.18 + jy, 0.50, 0.26, -4.0 + ja, 0xff5fa2, 0.30),
            GlowOrb::new(0.36 + jx, 0.14 + jy, 0.34, 0.22, 9.0 + ja, 0xa84c96, 0.26),
        ],
        2 => [
            GlowOrb::new(0.70 + jx, 0.18 + jy, 0.40, 0.24, -8.0 + ja, 0xff8076, 0.32),
            GlowOrb::new(0.62 + jx, 0.16 + jy, 0.32, 0.22, 5.0 + ja, 0xff8fbd, 0.28),
            GlowOrb::new(0.44 + jx, 0.22 + jy, 0.28, 0.20, -6.0 + ja, 0xff7ab5, 0.24),
        ],
        _ => [
            GlowOrb::new(0.82 + jx, 0.12 + jy, 0.36, 0.26, -12.0 + ja, 0x5cc8ff, 0.30),
            GlowOrb::new(0.74 + jx, 0.15 + jy, 0.30, 0.22, 8.0 + ja, 0x7b68ee, 0.26),
            GlowOrb::new(0.56 + jx, 0.11 + jy, 0.32, 0.22, 5.0 + ja, 0x6d5ce7, 0.24),
        ],
    };

    let mut buf = vec![0u8; (width * height * 4) as usize];
    let inv_w = 1.0 / (width.max(1) as f32);
    let inv_h = 1.0 / (height.max(1) as f32);

    for py in 0..height {
        let v = (py as f32 + 0.5) * inv_h;
        let vf = 1.0 - smoothstep(0.16, 0.68, v);
        let v_bottom_fade = vf * vf * vf;

        for px in 0..width {
            let u = (px as f32 + 0.5) * inv_w;
            let h_edge = smoothstep(0.0, 0.08, u) * smoothstep(0.0, 0.08, 1.0 - u);
            let env = h_edge * v_bottom_fade;
            if env <= 0.001 {
                continue;
            }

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
            // Subtle deterministic ±0.5/255 dither to kill 8-bit dark-purple alpha banding.
            let h_hash = ((px.wrapping_mul(374_761_393)) ^ (py.wrapping_mul(668_265_263))).wrapping_mul(1_274_126_177);
            let dither = (((h_hash >> 24) as f32) / 255.0 - 0.5) / 255.0;
            let off = ((py * width + px) * 4) as usize;
            let inv_a = 1.0 / cov.max(0.001);
            buf[off] = ((acc[0] * inv_a + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 1] = ((acc[1] * inv_a + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 2] = ((acc[2] * inv_a + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
            buf[off + 3] = ((cov + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    image::RgbaImage::from_raw(width, height, buf).expect("exact buffer size")
}

/// Rasterizes an SVG string into a straight-BGRA GPUI `RenderImage`.
fn render_svg_image(svg: &str, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    let bytes: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.blue(), c.green(), c.red(), c.alpha()]
        })
        .collect();
    let img = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), bytes)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}

fn render_twilight_layer(seed: u64, layer: usize, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let mut img = generate_twilight_rgba(seed, layer, width, height);
    // GPUI RenderImage expects straight BGRA.
    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new([image::Frame::new(img)])))
}

fn with_alpha(rgb: u32, alpha: f32) -> gpui::Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((rgb << 8) | a)
}

fn render_skyline_image(seed: u64, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let svg = build_skyline_svg(seed, width, height);
    render_svg_image(&svg, width, height)
}

/// Emits a painterly multi-tone cherry blossom cluster directly (no `<use>` so
/// `resvg` renders every puff cleanly).
fn draw_blossom_puff(s: &mut String, cx: f32, cy: f32, scale: f32, flip_x: bool) {
    let sx = if flip_x { -scale } else { scale };
    let _ = write!(
        s,
        r##"<g transform="translate({cx:.1} {cy:.1}) scale({sx:.3} {scale:.3})">
<circle cx="-11" cy="-3" r="9.5" fill="#d95c98" opacity="0.88"/>
<circle cx="9" cy="-5" r="8.5" fill="#e879ae" opacity="0.90"/>
<circle cx="0" cy="-11" r="9" fill="#ff8fbd" opacity="0.92"/>
<circle cx="-6" cy="-13" r="6" fill="#ffb7d5" opacity="0.92"/>
<circle cx="6" cy="-12" r="5.5" fill="#ffd2e6" opacity="0.88"/>
<circle cx="1" cy="2" r="7.5" fill="#c04582" opacity="0.82"/>
<circle cx="-14" cy="-10" r="5" fill="#ff9ac4" opacity="0.85"/>
<circle cx="14" cy="-2" r="5.5" fill="#ff8fbd" opacity="0.84"/>
<circle cx="-2" cy="-7" r="3.2" fill="#ffe8f3" opacity="0.90"/>
<circle cx="8" cy="-8" r="2.8" fill="#ffe8f3" opacity="0.82"/>
</g>"##
    );
}

/// Generates the panoramic illustrated Tokyo City skyline SVG scaled
/// proportionally to `(width, height)` from a `2200×420` composition canvas
/// so both windowed and fullscreen monitors show the full city, landmarks, and
/// sakura branches without bottom cropping.
pub fn build_skyline_svg(_seed: u64, width: u32, height: u32) -> String {
    let sx = width as f32 / 2200.0;
    let sy = height as f32 / 420.0;
    let mut s = String::with_capacity(32_000);

    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs>
  <linearGradient id="top-fade-mask-grad" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#ffffff" stop-opacity="0"/>
    <stop offset="16%" stop-color="#ffffff" stop-opacity="0.72"/>
    <stop offset="34%" stop-color="#ffffff" stop-opacity="1"/>
    <stop offset="100%" stop-color="#ffffff" stop-opacity="1"/>
  </linearGradient>
  <mask id="top-fade">
    <rect width="{width}" height="{height}" fill="url(#top-fade-mask-grad)"/>
  </mask>
  <linearGradient id="fuji-body" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#533670" stop-opacity="0.82"/>
    <stop offset="100%" stop-color="#20122c" stop-opacity="0.96"/>
  </linearGradient>
  <linearGradient id="fuji-snow" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#ffe7f3" stop-opacity="0.74"/>
    <stop offset="100%" stop-color="#c9a8d8" stop-opacity="0.24"/>
  </linearGradient>
  <linearGradient id="skyline-far" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#301c44" stop-opacity="0.84"/>
    <stop offset="100%" stop-color="#1c112a" stop-opacity="0.96"/>
  </linearGradient>
  <linearGradient id="skyline-mid" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#241536"/>
    <stop offset="100%" stop-color="#140c1f"/>
  </linearGradient>
  <linearGradient id="tower-grad" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#ffa8bc"/>
    <stop offset="45%" stop-color="#ff6b72"/>
    <stop offset="100%" stop-color="#d4456a"/>
  </linearGradient>
  <radialGradient id="tower-glow" cx="50%" cy="52%" r="50%">
    <stop offset="0%" stop-color="#ff868c" stop-opacity="0.46"/>
    <stop offset="35%" stop-color="#ff6b98" stop-opacity="0.22"/>
    <stop offset="55%" stop-color="#ff5fa2" stop-opacity="0.12"/>
    <stop offset="80%" stop-color="#ff5fa2" stop-opacity="0.03"/>
    <stop offset="100%" stop-color="#ff5fa2" stop-opacity="0"/>
  </radialGradient>
  <radialGradient id="skytree-glow" cx="50%" cy="48%" r="50%">
    <stop offset="0%" stop-color="#7cd2ff" stop-opacity="0.34"/>
    <stop offset="35%" stop-color="#7cd2ff" stop-opacity="0.18"/>
    <stop offset="55%" stop-color="#7cd2ff" stop-opacity="0.10"/>
    <stop offset="80%" stop-color="#7cd2ff" stop-opacity="0.02"/>
    <stop offset="100%" stop-color="#7cd2ff" stop-opacity="0"/>
  </radialGradient>
  <linearGradient id="horizon-mist" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#ff7ab5" stop-opacity="0"/>
    <stop offset="65%" stop-color="#ff7ab5" stop-opacity="0.20"/>
    <stop offset="100%" stop-color="#190e24" stop-opacity="0.72"/>
  </linearGradient>
  <linearGradient id="fg-roof" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#140c1e"/>
    <stop offset="100%" stop-color="#0d0714"/>
  </linearGradient>
</defs>
<g mask="url(#top-fade)">
<g transform="scale({sx:.5} {sy:.5})">
<rect x="0" y="110" width="2200" height="310" fill="url(#horizon-mist)"/>
"##
    );

    // Distant Mt. Fuji silhouette (left-center horizon at x ~ 580).
    s.push_str(
        r##"<path d="M296 420 C406 346 492 266 546 178 C568 176 594 176 616 178 C672 268 758 346 870 420 Z" fill="url(#fuji-body)"/>
<path d="M546 178 C568 176 594 176 616 178 C632 204 644 224 658 240 C638 230 626 236 614 226 C600 240 588 224 574 237 C558 224 548 236 534 226 C522 234 515 231 504 239 C518 220 532 202 546 178 Z" fill="url(#fuji-snow)"/>
<path d="M0 296 Q280 276 560 294 T1100 282 T1640 294 T2200 284 L2200 348 L0 348 Z" fill="#b46ca8" opacity="0.12"/>
<ellipse cx="1560" cy="242" rx="195" ry="185" fill="url(#tower-glow)"/>
<ellipse cx="1830" cy="212" rx="165" ry="180" fill="url(#skytree-glow)"/>
<path d="M0 420 L0 322 L42 322 L42 284 L92 284 L92 310 L138 310 L138 272 L188 272 L188 296 L238 296 L238 262 L292 262 L292 292 L344 292 L344 252 L398 252 L398 288 L446 288 L446 270 L498 270 L498 302 L552 302 L552 280 L602 280 L602 300 L664 300 L664 264 L718 264 L718 290 L772 290 L772 248 L828 248 L828 234 L876 234 L876 278 L930 278 L930 256 L990 256 L990 294 L1046 294 L1046 268 L1106 268 L1106 244 L1164 244 L1164 286 L1224 286 L1224 262 L1280 262 L1280 296 L1336 296 L1336 252 L1392 252 L1392 276 L1446 276 L1446 240 L1502 240 L1502 290 L1558 290 L1558 268 L1620 268 L1620 292 L1678 292 L1678 248 L1734 248 L1734 276 L1788 276 L1788 236 L1844 236 L1844 270 L1906 270 L1906 246 L1966 246 L1966 276 L2024 276 L2024 292 L2086 292 L2086 262 L2144 262 L2144 304 L2200 304 L2200 420 Z" fill="url(#skyline-far)"/>
"##,
    );

    // Tokyo Skytree (distant right at x = 1830).
    s.push_str(
        r##"<g opacity="0.90">
<line x1="1830" y1="68" x2="1830" y2="132" stroke="#c8ecff" stroke-width="2.2"/>
<circle cx="1830" cy="68" r="3.2" fill="#9ee0ff"/>
<path d="M1826 132 L1834 132 L1848 370 L1812 370 Z" fill="#2c2448" stroke="#7cd2ff" stroke-opacity="0.50" stroke-width="1"/>
<rect x="1817" y="202" width="26" height="10" rx="2" fill="#3a2f5e" stroke="#8fd0ff" stroke-opacity="0.86" stroke-width="1"/>
<rect x="1821" y="205" width="18" height="4" rx="1" fill="#b4e8ff" opacity="0.90"/>
<rect x="1821" y="152" width="18" height="7" rx="1.5" fill="#3a2f5e" stroke="#c09eff" stroke-opacity="0.82" stroke-width="1"/>
<rect x="1823" y="154" width="14" height="3" rx="0.8" fill="#e5d4ff" opacity="0.90"/>
</g>
"##,
    );

    // Continuous panoramic mid Tokyo Skyline across the entire 2200px width.
    s.push_str(
        r##"<g fill="url(#skyline-mid)">
<rect x="0" y="330" width="56" height="90"/>
<rect x="52" y="294" width="52" height="126"/>
<rect x="112" y="268" width="58" height="152"/>
<polygon points="112,268 170,256 170,268"/>
<rect x="178" y="314" width="54" height="106"/>
<rect x="240" y="286" width="60" height="134"/>
<rect x="260" y="270" width="20" height="16"/>
<rect x="308" y="324" width="52" height="96"/>
<rect x="366" y="298" width="48" height="122"/>
<rect x="422" y="276" width="58" height="144"/>
<polygon points="422,276 480,264 480,276"/>
<rect x="488" y="314" width="50" height="106"/>
<rect x="546" y="288" width="58" height="132"/>
<rect x="614" y="324" width="54" height="96"/>
<rect x="676" y="302" width="50" height="118"/>
<rect x="734" y="258" width="60" height="162"/>
<rect x="752" y="242" width="24" height="16"/>
<rect x="802" y="292" width="48" height="128"/>
<rect x="858" y="318" width="60" height="102"/>
<rect x="926" y="278" width="56" height="142"/>
<rect x="990" y="306" width="52" height="114"/>
<rect x="1050" y="262" width="62" height="158"/>
<polygon points="1050,262 1081,248 1112,262"/>
<rect x="1120" y="300" width="50" height="120"/>
<rect x="1178" y="268" width="56" height="152"/>
<rect x="1242" y="312" width="52" height="108"/>
<rect x="1302" y="282" width="54" height="138"/>
<rect x="1364" y="318" width="48" height="102"/>
<rect x="1420" y="292" width="56" height="128"/>
<rect x="1484" y="324" width="38" height="96"/>
<rect x="1616" y="298" width="56" height="122"/>
<rect x="1680" y="274" width="58" height="146"/>
<rect x="1746" y="314" width="50" height="106"/>
<rect x="1862" y="288" width="56" height="132"/>
<rect x="1926" y="308" width="48" height="112"/>
<rect x="1982" y="276" width="58" height="144"/>
<polygon points="1982,276 2011,262 2040,276"/>
<rect x="2048" y="306" width="52" height="114"/>
<rect x="2108" y="290" width="54" height="130"/>
<rect x="2168" y="326" width="32" height="94"/>
</g>
"##,
    );

    // Iconic Tokyo Tower (right-of-center at x = 1560).
    s.push_str(
        r##"<g>
<line x1="1560" y1="84" x2="1560" y2="144" stroke="#ffc0cc" stroke-width="2.4"/>
<circle cx="1560" cy="84" r="3.6" fill="#ff5e7e"/>
<circle cx="1560" cy="84" r="8.5" fill="#ff5e7e" opacity="0.30"/>
<path d="M1554 144 L1566 144 L1578 252 L1598 336 L1616 390 L1598 390 C1581 354 1539 354 1522 390 L1504 390 L1522 336 L1542 252 Z" fill="url(#tower-grad)" opacity="0.95"/>
<path d="M1526 390 C1540 344 1580 344 1594 390 Z" fill="#180e24"/>
<path d="M1544 326 L1576 326 L1568 280 L1552 280 Z" fill="#23122a" opacity="0.52"/>
<path d="M1552 260 L1568 260 L1564 218 L1556 218 Z" fill="#23122a" opacity="0.52"/>
<g stroke="#ffd8e0" stroke-opacity="0.48" stroke-width="1">
<line x1="1550" y1="228" x2="1570" y2="250"/>
<line x1="1570" y1="228" x2="1550" y2="250"/>
<line x1="1540" y1="284" x2="1580" y2="318"/>
<line x1="1580" y1="284" x2="1540" y2="318"/>
<line x1="1526" y1="336" x2="1594" y2="336"/>
</g>
<rect x="1550" y="198" width="20" height="8" rx="1.5" fill="#ffd27a" opacity="0.96"/>
<rect x="1536" y="260" width="48" height="12" rx="2" fill="#ffd27a" opacity="0.96"/>
<rect x="1533" y="258" width="54" height="3" rx="1" fill="#fff0c8" opacity="0.92"/>
<rect x="1526" y="336" width="68" height="4" rx="1" fill="#ffb7d5" opacity="0.58"/>
</g>
"##,
    );

    // Aviation beacons, curated lit windows spanning full width, neon trims, foreground roofs.
    s.push_str(
        r##"<circle cx="270" cy="264" r="2.2" fill="#5cc8ff"/>
<circle cx="764" cy="238" r="2.2" fill="#ff5f7e"/>
<circle cx="1081" cy="244" r="2.2" fill="#ff5f7e"/>
<circle cx="1709" cy="270" r="2.2" fill="#ff5f7e"/>
<circle cx="2011" cy="258" r="2.2" fill="#5cc8ff"/>
<g opacity="0.72">
<rect x="124" y="280" width="5" height="3" fill="#ffd89b"/><rect x="140" y="280" width="5" height="3" fill="#8fd0ff"/>
<rect x="124" y="294" width="5" height="3" fill="#ff9ec4"/><rect x="140" y="308" width="5" height="3" fill="#ffd89b"/>
<rect x="252" y="298" width="5" height="3" fill="#ffd89b"/><rect x="270" y="298" width="5" height="3" fill="#ff9ec4"/>
<rect x="252" y="314" width="5" height="3" fill="#8fd0ff"/><rect x="434" y="288" width="5" height="3" fill="#ffd89b"/>
<rect x="450" y="288" width="5" height="3" fill="#ffd89b"/><rect x="464" y="302" width="5" height="3" fill="#ff9ec4"/>
<rect x="558" y="300" width="5" height="3" fill="#8fd0ff"/><rect x="574" y="300" width="5" height="3" fill="#ffd89b"/>
<rect x="746" y="272" width="5" height="3" fill="#ffd89b"/><rect x="762" y="272" width="5" height="3" fill="#8fd0ff"/>
<rect x="776" y="286" width="5" height="3" fill="#ff9ec4"/><rect x="746" y="300" width="5" height="3" fill="#ffd89b"/>
<rect x="938" y="292" width="5" height="3" fill="#ffd89b"/><rect x="954" y="292" width="5" height="3" fill="#ff9ec4"/>
<rect x="1062" y="274" width="5" height="3" fill="#ffd89b"/><rect x="1078" y="274" width="5" height="3" fill="#ffd89b"/>
<rect x="1092" y="288" width="5" height="3" fill="#8fd0ff"/><rect x="1062" y="304" width="5" height="3" fill="#ff9ec4"/>
<rect x="1190" y="282" width="5" height="3" fill="#8fd0ff"/><rect x="1206" y="282" width="5" height="3" fill="#ffd89b"/>
<rect x="1314" y="296" width="5" height="3" fill="#ffd89b"/><rect x="1330" y="310" width="5" height="3" fill="#ff9ec4"/>
<rect x="1432" y="306" width="5" height="3" fill="#8fd0ff"/><rect x="1448" y="306" width="5" height="3" fill="#ffd89b"/>
<rect x="1628" y="312" width="5" height="3" fill="#ff9ec4"/><rect x="1644" y="312" width="5" height="3" fill="#ffd89b"/>
<rect x="1692" y="288" width="5" height="3" fill="#8fd0ff"/><rect x="1710" y="288" width="5" height="3" fill="#ffd89b"/>
<rect x="1874" y="302" width="5" height="3" fill="#ffd89b"/><rect x="1892" y="302" width="5" height="3" fill="#8fd0ff"/>
<rect x="1994" y="290" width="5" height="3" fill="#ffd89b"/><rect x="2010" y="290" width="5" height="3" fill="#ff9ec4"/>
<rect x="2120" y="304" width="5" height="3" fill="#8fd0ff"/><rect x="2136" y="304" width="5" height="3" fill="#ffd89b"/>
<rect x="640" y="384" width="5" height="3" fill="#ffd89b"/><rect x="656" y="384" width="5" height="3" fill="#ff9ec4"/>
<rect x="890" y="388" width="5" height="3" fill="#ffd89b"/><rect x="906" y="388" width="5" height="3" fill="#8fd0ff"/>
<rect x="1146" y="382" width="5" height="3" fill="#ff9ec4"/><rect x="1162" y="382" width="5" height="3" fill="#ffd89b"/>
<rect x="1410" y="386" width="5" height="3" fill="#8fd0ff"/><rect x="1426" y="386" width="5" height="3" fill="#ffd89b"/>
<rect x="1710" y="384" width="5" height="3" fill="#ff9ec4"/><rect x="1726" y="384" width="5" height="3" fill="#ffd89b"/>
</g>
<line x1="112" y1="268" x2="170" y2="256" stroke="#ff8fbd" stroke-width="1.5" opacity="0.58"/>
<line x1="422" y1="276" x2="480" y2="264" stroke="#8fd0ff" stroke-width="1.5" opacity="0.50"/>
<line x1="734" y1="258" x2="794" y2="258" stroke="#5cc8ff" stroke-width="1.5" opacity="0.50"/>
<line x1="1050" y1="262" x2="1081" y2="248" stroke="#ff8fbd" stroke-width="1.5" opacity="0.58"/>
<line x1="1680" y1="274" x2="1738" y2="274" stroke="#5cc8ff" stroke-width="1.5" opacity="0.58"/>
<line x1="1982" y1="276" x2="2011" y2="262" stroke="#ff8fbd" stroke-width="1.5" opacity="0.58"/>
<path d="M0 420 L0 374 L92 374 L92 362 L188 362 L188 380 L300 380 L300 368 L412 368 L412 388 L610 388 L610 376 L732 376 L732 390 L980 390 L980 374 L1116 374 L1116 386 L1380 386 L1380 370 L1506 370 L1506 384 L1688 384 L1688 368 L1840 368 L1840 382 L2018 382 L2018 366 L2134 366 L2134 378 L2200 378 L2200 420 Z" fill="url(#fg-roof)"/>
<line x1="412" y1="388" x2="610" y2="388" stroke="#ff8fbd" stroke-opacity="0.24" stroke-width="1"/>
<line x1="732" y1="390" x2="980" y2="390" stroke="#8fd0ff" stroke-opacity="0.24" stroke-width="1"/>
<line x1="1116" y1="386" x2="1380" y2="386" stroke="#ffd27a" stroke-opacity="0.22" stroke-width="1"/>
<line x1="1688" y1="368" x2="1840" y2="368" stroke="#5cc8ff" stroke-opacity="0.24" stroke-width="1"/>
"##,
    );

    // Painterly sakura cherry blossom branches (far-left edge, mid-left accent, mid-right accent, far-right edge).
    s.push_str(
        r##"<path d="M-8 422 C36 388 88 368 148 352 C192 342 232 330 274 314" fill="none" stroke="#241322" stroke-width="8.5" stroke-linecap="round"/>
<path d="M74 374 C106 348 134 326 168 308" fill="none" stroke="#241322" stroke-width="4.5" stroke-linecap="round"/>"##,
    );
    for &(cx, cy, sc) in &[
        (28.0, 382.0, 1.28),
        (86.0, 362.0, 1.12),
        (140.0, 344.0, 1.04),
        (170.0, 316.0, 0.85),
        (206.0, 342.0, 0.96),
        (258.0, 326.0, 0.80),
        (232.0, 376.0, 0.82),
        (124.0, 386.0, 0.86),
    ] {
        draw_blossom_puff(&mut s, cx, cy, sc, false);
    }

    // Subtle secondary sakura grove visible at windowed 1320px width (x ~ 330..500).
    for &(cx, cy, sc) in &[
        (356.0, 368.0, 0.88),
        (398.0, 352.0, 0.95),
        (444.0, 364.0, 0.82),
        (482.0, 350.0, 0.72),
    ] {
        draw_blossom_puff(&mut s, cx, cy, sc, false);
    }

    // Subtle secondary sakura grove on right visible at windowed width (x ~ 1680..1860).
    for &(cx, cy, sc) in &[
        (1700.0, 356.0, 0.84),
        (1748.0, 344.0, 0.92),
        (1796.0, 362.0, 0.78),
    ] {
        draw_blossom_puff(&mut s, cx, cy, sc, true);
    }

    s.push_str(
        r##"<path d="M2208 422 C2162 388 2108 366 2046 348 C2004 338 1968 326 1926 312" fill="none" stroke="#241322" stroke-width="8.5" stroke-linecap="round"/>
<path d="M2126 372 C2094 346 2070 326 2036 310" fill="none" stroke="#241322" stroke-width="4.5" stroke-linecap="round"/>"##,
    );
    for &(cx, cy, sc) in &[
        (2168.0, 378.0, 1.28),
        (2110.0, 358.0, 1.14),
        (2052.0, 340.0, 1.02),
        (2030.0, 316.0, 0.84),
        (1986.0, 338.0, 0.92),
        (1938.0, 326.0, 0.76),
        (2076.0, 384.0, 0.82),
    ] {
        draw_blossom_puff(&mut s, cx, cy, sc, true);
    }

    s.push_str("</g></g></svg>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skyline_svg_renders_cleanly() {
        let svg = build_skyline_svg(42, 400, 110);
        assert!(svg.contains("fuji-body"));
        assert!(svg.contains("tower-grad"));
        assert!(svg.contains("skytree-glow"));
        assert!(svg.contains("d95c98"));
        assert!(!svg.contains("<use"));
        let img = render_skyline_image(42, 400, 110);
        assert!(img.is_some(), "Tokyo skyline SVG should rasterize via resvg");
    }

    #[test]
    fn twilight_glow_layers_have_soft_edges() {
        for layer in 0..SKY_LAYERS {
            let img = generate_twilight_rgba(42, layer, 192, 88);
            assert_eq!(img.get_pixel(0, 44)[3], 0, "layer {layer} left edge should be transparent");
            assert_eq!(img.get_pixel(191, 44)[3], 0, "layer {layer} right edge should be transparent");
            assert_eq!(img.get_pixel(96, 87)[3], 0, "layer {layer} bottom edge should be transparent");
            let max_a = img.pixels().map(|p| p[3]).max().unwrap_or(0);
            assert!(max_a > 35, "layer {layer} should have visible twilight glow (max_a={max_a})");
        }
        assert_ne!(generate_twilight_rgba(1, 1, 96, 48).as_raw(), generate_twilight_rgba(2, 1, 96, 48).as_raw());
    }

    /// Writes a 1920×1080 fullscreen composite preview PNG when `LUMA_TOKYO_PREVIEW` is set.
    #[test]
    #[ignore]
    fn write_tokyo_preview() {
        let out = std::env::var("LUMA_TOKYO_PREVIEW").expect("set LUMA_TOKYO_PREVIEW path");
        let (w, h) = (1920u32, 1080u32);
        let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba([0x15, 0x0f, 0x19, 255]));
        let blend_over = |dst: &mut image::RgbaImage, src: &image::RgbaImage, dx: i32, dy: i32, sw: u32, sh: u32, op: f32| {
            let resized = image::imageops::resize(src, sw, sh, image::imageops::FilterType::Triangle);
            for y in 0..sh {
                let ty = dy + y as i32;
                if ty < 0 || ty >= dst.height() as i32 {
                    continue;
                }
                for x in 0..sw {
                    let tx = dx + x as i32;
                    if tx < 0 || tx >= dst.width() as i32 {
                        continue;
                    }
                    let s = resized.get_pixel(x, y);
                    let a = (s[3] as f32 / 255.0) * op;
                    if a <= 0.001 {
                        continue;
                    }
                    let d = dst.get_pixel_mut(tx as u32, ty as u32);
                    for c in 0..3 {
                        d[c] = (d[c] as f32 * (1.0 - a) + s[c] as f32 * a).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        };

        // Header divider line
        for x in 0..w {
            canvas.put_pixel(x, 56, image::Rgba([0x25, 0x1c, 0x2c, 255]));
        }
        // Twilight glow layers (full-height sky_box matching TokyoBgView::render)
        let sky_h = h - 56;
        for i in 0..SKY_LAYERS {
            let g = generate_twilight_rgba(42, i, SKY_TEX_W, SKY_TEX_H);
            blend_over(&mut canvas, &g, -260, 56, w + 520, sky_h, 0.72);
        }
        // Smooth radial Gaussian moon
        let moon = generate_moon_rgba(200);
        blend_over(&mut canvas, &moon, (w as f32 * 0.685) as i32 - 100, 56 - 54, 200, 200, 1.0);
        // Bottom-pinned panoramic skyline matching TokyoBgView::render math
        let aspect = SKYLINE_SVG_W as f32 / SKYLINE_SVG_H as f32;
        let render_h = (w as f32 / aspect).clamp(SKYLINE_MIN_H, SKYLINE_MAX_H);
        let render_w = (render_h * aspect).max(w as f32);
        let offset_x = ((w as f32 - render_w) * 0.5).round() as i32;
        let svg = build_skyline_svg(42, SKYLINE_SVG_W, SKYLINE_SVG_H);
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(SKYLINE_SVG_W, SKYLINE_SVG_H).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let bytes: Vec<u8> = pixmap.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
        let skyline = image::RgbaImage::from_raw(SKYLINE_SVG_W, SKYLINE_SVG_H, bytes).unwrap();
        blend_over(&mut canvas, &skyline, offset_x, h as i32 - render_h.round() as i32, render_w.round() as u32, render_h.round() as u32, 0.86);

        canvas.save(&out).unwrap();
    }
}
