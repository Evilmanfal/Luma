//! Winter Wonderland background layer:
//! - Top half (strictly below the header): realistic, silky-smooth volumetric
//!   Aurora Borealis glow evaluated directly as continuous 2D atmospheric light
//!   fields (oxygen emerald-green lower glow → glacial teal-cyan mid veil →
//!   northern indigo-violet upper plumes) cached once as GPU textures
//!   (`RenderImage`) that gently drift and breathe at ~20 FPS inside an
//!   isolated `Entity<WinterBgView>` (zero lines, zero harsh edges, zero CPU
//!   path tessellation, never re-renders `AppView`, pauses to 0% CPU when
//!   unfocused or in Performance mode).
//! - Bottom edge: a handcrafted, randomized storybook Winter Village inspired by
//!   cozy alpine watercolor illustrations, rasterized ONCE into a cached
//!   `RenderImage` via `resvg` (0% per-frame CPU).

use std::fmt::Write as _;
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
/// Logical height of the bottom winter village backdrop (includes tall fading sky headroom).
const VILLAGE_H: f32 = 380.0;
/// Rasterized resolution of the cached village backdrop (rendered once per activation).
const VILLAGE_SVG_W: u32 = 1600;
const VILLAGE_SVG_H: u32 = 520;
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

    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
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

/// Isolated GPUI view for the Winter Wonderland background (smooth glowing
/// Aurora Borealis veils + cached randomized storybook Winter Village).
pub struct WinterBgView {
    active: bool,
    animate: bool,
    focused: bool,
    header_visible: bool,
    show_village: bool,
    timer_running: bool,
    elapsed: f32,
    last_tick: Option<Instant>,
    aurora: Arc<AuroraScene>,
    aurora_layers: [Option<Arc<RenderImage>>; AURORA_LAYERS],
    village: Option<Arc<RenderImage>>,
    seed: u64,
}

impl WinterBgView {
    pub fn new() -> Self {
        let mut rng = Rng::from_entropy();
        let seed = rng.next_u64();
        let aurora = Arc::new(AuroraScene::new(&mut rng));
        Self {
            active: false,
            animate: true,
            focused: false,
            header_visible: true,
            show_village: true,
            timer_running: false,
            elapsed: 0.0,
            last_tick: None,
            aurora,
            aurora_layers: [None, None, None, None],
            village: None,
            seed,
        }
    }

    fn rebuild_textures(&mut self, window: &mut Window) {
        self.drop_textures(window);
        for i in 0..AURORA_LAYERS {
            self.aurora_layers[i] = render_aurora_layer(self.seed, i, AURORA_TEX_W, AURORA_TEX_H);
        }
        if self.show_village {
            self.village = render_village_image(self.seed, VILLAGE_SVG_W, VILLAGE_SVG_H);
        }
    }

    fn drop_textures(&mut self, window: &mut Window) {
        for slot in &mut self.aurora_layers {
            if let Some(old) = slot.take() {
                let _ = window.drop_image(old);
            }
        }
        if let Some(old) = self.village.take() {
            let _ = window.drop_image(old);
        }
    }

    /// Updates visibility, focus, and animation flags from `AppView::render`.
    /// Generates fresh randomized aurora & village textures when entering Winter
    /// Wonderland, and frees them when leaving.
    pub fn sync(&mut self, active: bool, animate: bool, focused: bool, header_visible: bool, show_village: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entering = active && !self.active;
        let leaving = !active && self.active;
        let changed = self.active != active || self.animate != animate || self.focused != focused || self.header_visible != header_visible || self.show_village != show_village;

        self.active = active;
        self.animate = animate;
        self.focused = focused;
        self.header_visible = header_visible;
        self.show_village = show_village;

        if leaving {
            self.drop_textures(window);
            self.last_tick = None;
            return;
        }
        if !active {
            return;
        }
        if !show_village {
            if let Some(old) = self.village.take() {
                let _ = window.drop_image(old);
            }
        }
        if entering {
            let mut rng = Rng::from_entropy();
            self.seed = rng.next_u64();
            self.aurora = Arc::new(AuroraScene::new(&mut rng));
            self.rebuild_textures(window);
            self.last_tick = Some(Instant::now());
        } else if self.aurora_layers[0].is_none() {
            self.rebuild_textures(window);
        } else if show_village && self.village.is_none() {
            self.village = render_village_image(self.seed, VILLAGE_SVG_W, VILLAGE_SVG_H);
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

impl Render for WinterBgView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !self.active {
            return div().into_any_element();
        }

        let top_offset = if self.header_visible { super::HEADER_H } else { 0.0 };
        let t = self.elapsed;
        let aurora = self.aurora.clone();

        // Subtle twinkling stars across the upper sky (smoothly thinning toward the hills).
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
        // seamlessly all the way down into the village twilight sky with zero cutoff line.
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

        // Bottom side: cached, randomized storybook Winter Village whose twilight sky
        // rises softly upward and merges seamlessly into the aurora glow above.
        let village_el = if self.show_village {
            self.village.clone().map(|img| {
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(VILLAGE_H))
                    .opacity(0.68)
                    .child(gpui::img(img).size_full().object_fit(gpui::ObjectFit::Cover))
            })
        } else {
            None
        };

        div()
            .absolute()
            .top(px(top_offset))
            .left_0()
            .right_0()
            .bottom_0()
            .overflow_hidden()
            .children(village_el)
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

/// Evaluates the Figma-matched Aurora Borealis glow layers (layered rotated
/// Gaussian radial blooms with Screen blending + soft edge dissolve — zero
/// lines, zero waves, pure silky northern-lights glow).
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
        // Ultra-smooth long bottom fade reaching exact 0 well before the texture edge
        // so the aurora dissolves seamlessly into the rising village twilight sky.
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

/// Rasterizes an SVG string into a straight-BGRA GPUI `RenderImage`.
fn render_svg_image(svg: &str, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    // GPUI RenderImage expects straight BGRA.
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

/// Renders the randomized storybook Winter Village SVG once into a BGRA `RenderImage`.
fn render_village_image(seed: u64, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let svg = build_village_svg(seed, width, height);
    render_svg_image(&svg, width, height)
}

/// Procedurally generates a richly illustrated, storybook Winter Village SVG
/// inspired by cozy alpine watercolor villages: misty forested mountains,
/// tall brushstroke evergreens, moonlit rolling snow hills, varied storybook
/// cottages (red barn, two-tone blue/stone, sage, ochre) with thick curved snow
/// roofs, puffy chimney smoke & glowing amber window pools, bare winter birch
/// branches, an organic frozen skating pond with ice reflections & skate rings,
/// a skating couple holding hands, tiny villagers, a cute orange fox, and a pup.
pub fn build_village_svg(seed: u64, width: u32, height: u32) -> String {
    let mut rng = Rng::from_seed(seed);
    let w = width as f32;
    let h = height as f32;
    let mut s = String::with_capacity(44_000);

    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs>
  <linearGradient id="top-fade-mask-grad" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#ffffff" stop-opacity="0"/>
    <stop offset="22%" stop-color="#ffffff" stop-opacity="0.32"/>
    <stop offset="44%" stop-color="#ffffff" stop-opacity="0.82"/>
    <stop offset="62%" stop-color="#ffffff" stop-opacity="1"/>
    <stop offset="100%" stop-color="#ffffff" stop-opacity="1"/>
  </linearGradient>
  <linearGradient id="village-sky" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#112438" stop-opacity="0"/>
    <stop offset="36%" stop-color="#14293f" stop-opacity="0.58"/>
    <stop offset="72%" stop-color="#19324a" stop-opacity="0.72"/>
    <stop offset="100%" stop-color="#102030" stop-opacity="0.85"/>
  </linearGradient>
  <mask id="top-fade">
    <rect width="{width}" height="{height}" fill="url(#top-fade-mask-grad)"/>
  </mask>
  <linearGradient id="mtn-far" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#1d354d" stop-opacity="0.92"/>
    <stop offset="100%" stop-color="#102030" stop-opacity="0.98"/>
  </linearGradient>
  <linearGradient id="mtn-mid" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#27435e" stop-opacity="0.95"/>
    <stop offset="100%" stop-color="#15273a"/>
  </linearGradient>
  <linearGradient id="snow-back" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#5d7f9f"/>
    <stop offset="45%" stop-color="#3c5a78"/>
    <stop offset="100%" stop-color="#253b52"/>
  </linearGradient>
  <linearGradient id="snow-front" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#7c9eb9"/>
    <stop offset="32%" stop-color="#5a7c9c"/>
    <stop offset="76%" stop-color="#3b5875"/>
    <stop offset="100%" stop-color="#283f57"/>
  </linearGradient>
  <linearGradient id="pond-ice" x1="0.1" y1="0" x2="0.9" y2="1">
    <stop offset="0%" stop-color="#486e8f"/>
    <stop offset="38%" stop-color="#769fc0"/>
    <stop offset="68%" stop-color="#5c84a6"/>
    <stop offset="100%" stop-color="#365674"/>
  </linearGradient>
  <radialGradient id="win-glow" cx="50%" cy="50%" r="50%">
    <stop offset="0%" stop-color="#ffe082" stop-opacity="0.58"/>
    <stop offset="55%" stop-color="#f7b955" stop-opacity="0.18"/>
    <stop offset="100%" stop-color="#f7b955" stop-opacity="0"/>
  </radialGradient>
  <radialGradient id="snow-spill" cx="50%" cy="50%" r="50%">
    <stop offset="0%" stop-color="#ffd97d" stop-opacity="0.22"/>
    <stop offset="100%" stop-color="#ffd97d" stop-opacity="0"/>
  </radialGradient>
  <linearGradient id="roof-snow" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0%" stop-color="#edf5fc"/>
    <stop offset="72%" stop-color="#cfe2f3"/>
    <stop offset="100%" stop-color="#a2c0db"/>
  </linearGradient>
</defs>
<g mask="url(#top-fade)">
<rect width="{width}" height="{height}" fill="url(#village-sky)"/>
"##
    );

    // 1. Far misty alpine mountain ridge with soft organic treeline.
    let f1 = rng.range(0.30, 0.38) * h;
    let f2 = rng.range(0.24, 0.33) * h;
    let f3 = rng.range(0.32, 0.40) * h;
    let f4 = rng.range(0.24, 0.32) * h;
    let _ = write!(
        s,
        r##"<path d="M0 {h:.0} L0 {f1:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {f2:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {f3:.1} C{:.1} {:.1} {:.1} {:.1} {w:.0} {f4:.1} L{w:.0} {h:.0} Z" fill="url(#mtn-far)"/>"##,
        w * 0.12,
        f1 - 28.0,
        w * 0.22,
        f2 - 14.0,
        w * 0.34,
        w * 0.48,
        f2 + 24.0,
        w * 0.56,
        f3 - 10.0,
        w * 0.68,
        w * 0.80,
        f3 - 30.0,
        w * 0.90,
        f4 + 8.0,
    );

    // Soft painterly alpine forest texture along the distant ridge.
    for i in 0..42 {
        let tx = (i as f32 + rng.range(0.0, 0.95)) * (w / 42.0);
        let ridge = f1 * 0.5 + f2 * 0.5 + (tx / w * std::f32::consts::TAU * 1.45).sin() * 22.0 + rng.range(-6.0, 14.0);
        let th = rng.range(18.0, 38.0);
        let tw = th * rng.range(0.32, 0.48);
        let _ = write!(
            s,
            r##"<path d="M{tx:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1} L{:.1} {:.1} Q{:.1} {:.1} {tx:.1} {:.1} Z" fill="#183242" opacity="0.72"/>"##,
            ridge - th,
            tx - tw * 0.45,
            ridge - th * 0.35,
            tx - tw * 0.55,
            ridge + 8.0,
            tx + tw * 0.55,
            ridge + 8.0,
            tx + tw * 0.45,
            ridge - th * 0.35,
            ridge - th,
        );
    }

    // 2. Mid-distant forested hill + subtle amber autumn/pine brush tufts (echoing the illustration!).
    let md1 = rng.range(0.40, 0.46) * h;
    let md2 = rng.range(0.44, 0.50) * h;
    let _ = write!(
        s,
        r##"<path d="M0 {h:.0} L0 {md1:.1} Q{:.1} {:.1} {:.1} {md2:.1} T{w:.0} {:.1} L{w:.0} {h:.0} Z" fill="url(#mtn-mid)"/>"##,
        w * 0.26,
        md1 - 24.0,
        w * 0.54,
        md1 + 6.0,
    );

    // Tall storybook brushstroke dark-teal spruce trios (like the iconic tall conifers behind the barn!).
    let trio_x = w * rng.range(0.14, 0.28);
    draw_brush_spruce(&mut s, trio_x - 36.0, md1 + 58.0, rng.range(92.0, 118.0), "#163b3e", &mut rng);
    draw_brush_spruce(&mut s, trio_x, md1 + 52.0, rng.range(110.0, 136.0), "#1b4546", &mut rng);
    draw_brush_spruce(&mut s, trio_x + 38.0, md1 + 60.0, rng.range(98.0, 124.0), "#15363a", &mut rng);

    let trio2_x = w * rng.range(0.72, 0.86);
    draw_brush_spruce(&mut s, trio2_x - 28.0, md2 + 44.0, rng.range(86.0, 112.0), "#193e40", &mut rng);
    draw_brush_spruce(&mut s, trio2_x + 12.0, md2 + 48.0, rng.range(96.0, 122.0), "#16373b", &mut rng);

    // 3. Upper snowy village terrace.
    let back_y = h * rng.range(0.52, 0.56);
    let _ = write!(
        s,
        r##"<path d="M0 {h:.0} L0 {:.1} Q{:.1} {:.1} {:.1} {:.1} T{w:.0} {:.1} L{w:.0} {h:.0} Z" fill="url(#snow-back)"/>
<path d="M0 {:.1} Q{:.1} {:.1} {:.1} {:.1} T{w:.0} {:.1}" fill="none" stroke="#a6c6e0" stroke-width="2" opacity="0.28"/>"##,
        back_y + 10.0,
        w * 0.28,
        back_y - 22.0,
        w * 0.56,
        back_y + 6.0,
        back_y - 8.0,
        back_y + 10.0,
        w * 0.28,
        back_y - 22.0,
        w * 0.56,
        back_y + 6.0,
        back_y - 8.0,
    );

    // 4. Back-row storybook cottages (red barn, powder blue, sage green, warm ochre).
    let back_slots = [0.11, 0.28, 0.47, 0.65, 0.85];
    let back_kinds = [CottageStyle::Barn, CottageStyle::Blue, CottageStyle::Sage, CottageStyle::Ochre, CottageStyle::Stone];
    let shift = (rng.next_u64() as usize) % back_kinds.len();
    for (idx, &frac) in back_slots.iter().enumerate() {
        let cx = w * frac + rng.range(-28.0, 28.0);
        let cy = back_y + rng.range(18.0, 36.0);
        if rng.chance(0.75) {
            let side = if rng.chance(0.5) { -1.0 } else { 1.0 };
            draw_layered_pine(&mut s, cx + side * rng.range(54.0, 82.0), cy + 6.0, rng.range(56.0, 84.0), &mut rng);
        }
        if rng.chance(0.84) {
            let style = back_kinds[(idx + shift) % back_kinds.len()];
            draw_storybook_cottage(&mut s, cx, cy, rng.range(0.84, 1.02), style, &mut rng);
        } else {
            draw_brush_spruce(&mut s, cx, cy + 8.0, rng.range(72.0, 96.0), "#1c4545", &mut rng);
        }
    }

    // 5. Sweeping foreground snowy meadow.
    let fg_y = h * 0.67;
    let _ = write!(
        s,
        r##"<path d="M0 {h:.0} L0 {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {w:.0} {:.1} L{w:.0} {h:.0} Z" fill="url(#snow-front)"/>
<path d="M0 {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {w:.0} {:.1}" fill="none" stroke="#c8dff2" stroke-width="2.2" opacity="0.32"/>"##,
        fg_y + 6.0,
        w * 0.20,
        fg_y - 24.0,
        w * 0.42,
        fg_y - 16.0,
        w * 0.56,
        fg_y + 4.0,
        w * 0.72,
        fg_y + 20.0,
        w * 0.88,
        fg_y - 18.0,
        fg_y - 6.0,
        fg_y + 6.0,
        w * 0.20,
        fg_y - 24.0,
        w * 0.42,
        fg_y - 16.0,
        w * 0.56,
        fg_y + 4.0,
        w * 0.72,
        fg_y + 20.0,
        w * 0.88,
        fg_y - 18.0,
        fg_y - 6.0,
    );

    // 6. Front-row cozy cottages (including the signature two-tone cottage!) + bare birch branches.
    let pond_cx = w * rng.range(0.38, 0.62);
    let pond_cy = h * 0.84;
    let pond_rx = rng.range(205.0, 265.0);
    let pond_ry = rng.range(45.0, 56.0);

    let front_plan: [(f32, CottageStyle); 5] = [
        (0.08, CottageStyle::Stone),
        (0.24, CottageStyle::TwoTone),
        (0.50, CottageStyle::TwoTone),
        (0.77, CottageStyle::Blue),
        (0.93, CottageStyle::Ochre),
    ];
    for &(frac, style) in &front_plan {
        let cx = w * frac + rng.range(-24.0, 24.0);
        // Leave breathing room above the widest part of the pond, or place the centerpiece cottage cleanly behind it.
        let near_pond = (cx - pond_cx).abs() < pond_rx * 0.48;
        let cy = if near_pond { fg_y + rng.range(6.0, 14.0) } else { fg_y + rng.range(18.0, 34.0) };
        if rng.chance(0.86) {
            draw_storybook_cottage(&mut s, cx, cy, rng.range(0.96, 1.15), style, &mut rng);
            if rng.chance(0.72) {
                let side = if cx < w * 0.5 { 1.0 } else { -1.0 };
                draw_winter_birch(&mut s, cx + side * rng.range(56.0, 78.0), cy + 6.0, rng.range(48.0, 68.0), &mut rng);
            }
        } else {
            draw_layered_pine(&mut s, cx, cy + 8.0, rng.range(60.0, 86.0), &mut rng);
        }
    }

    // Extra tucked evergreen pines beside the pond bank.
    draw_layered_pine(&mut s, pond_cx - pond_rx * 0.92, pond_cy - 18.0, rng.range(42.0, 62.0), &mut rng);
    draw_layered_pine(&mut s, pond_cx + pond_rx * 0.96, pond_cy - 14.0, rng.range(46.0, 68.0), &mut rng);

    // 7. Organic frozen skating pond with shoreline rim, ice sheen, warm reflections & skate rings.
    draw_frozen_pond(&mut s, pond_cx, pond_cy, pond_rx, pond_ry, &mut rng);

    // 8. Centerpiece skating couple holding hands + solo skaters + strolling villagers.
    let couple_x = pond_cx + rng.range(-pond_rx * 0.25, pond_rx * 0.18);
    let couple_y = pond_cy + rng.range(4.0, pond_ry * 0.34);
    draw_skating_couple(&mut s, couple_x, couple_y, &mut rng);

    let solo_skaters = 4 + (rng.next_u64() % 3) as usize;
    for _ in 0..solo_skaters {
        let sx = pond_cx + rng.range(-pond_rx * 0.72, pond_rx * 0.72);
        let sy = pond_cy + rng.range(-pond_ry * 0.45, pond_ry * 0.46);
        if (sx - couple_x).abs() < 34.0 && (sy - couple_y).abs() < 18.0 {
            continue;
        }
        draw_villager(&mut s, sx, sy, true, &mut rng);
    }

    for _ in 0..3 {
        let vx = rng.range(85.0, w - 85.0);
        if (vx - pond_cx).abs() < pond_rx * 0.88 {
            continue;
        }
        let vy = h * rng.range(0.77, 0.91);
        draw_villager(&mut s, vx, vy, false, &mut rng);
    }

    // 9. Cute orange fox + tiny brown pup strolling in the foreground snow.
    let fox_on_left = pond_cx > w * 0.48;
    let fox_x = if fox_on_left { rng.range(72.0, (pond_cx - pond_rx - 28.0).max(110.0)) } else { rng.range((pond_cx + pond_rx + 28.0).min(w - 110.0), w - 72.0) };
    let fox_y = h * rng.range(0.85, 0.93);
    draw_fox(&mut s, fox_x, fox_y, fox_on_left);

    let pup_x = if fox_on_left { rng.range((pond_cx + pond_rx + 20.0).min(w - 130.0), w - 80.0) } else { rng.range(80.0, (pond_cx - pond_rx - 20.0).max(130.0)) };
    let pup_y = h * rng.range(0.86, 0.93);
    draw_pup(&mut s, pup_x, pup_y, !fox_on_left);

    // 10. Delicate foreground framing birch twigs & corner spruce silhouettes.
    draw_winter_birch(&mut s, rng.range(18.0, 44.0), h * 0.98, rng.range(76.0, 104.0), &mut rng);
    draw_winter_birch(&mut s, w - rng.range(18.0, 44.0), h * 0.98, rng.range(72.0, 98.0), &mut rng);

    s.push_str("</g></svg>");
    s
}

#[derive(Clone, Copy)]
enum CottageStyle {
    Barn,
    TwoTone,
    Sage,
    Blue,
    Ochre,
    Stone,
}

fn draw_storybook_cottage(s: &mut String, cx: f32, base_y: f32, scale: f32, style: CottageStyle, rng: &mut Rng) {
    let (front_col, side_col, door_col, has_loft) = match style {
        CottageStyle::Barn => ("#7d343a", "#5c2328", "#3a1b19", true),
        CottageStyle::TwoTone => ("#6d6160", "#497191", "#252933", false),
        CottageStyle::Sage => ("#3a655d", "#294a44", "#234740", false),
        CottageStyle::Blue => ("#466c8c", "#32506b", "#9e5a67", false),
        CottageStyle::Ochre => ("#856845", "#634c31", "#542a26", false),
        CottageStyle::Stone => ("#5a6472", "#414a56", "#7d2e35", false),
    };

    let bw = rng.range(64.0, 82.0) * scale;
    let bh = rng.range(38.0, 52.0) * scale;
    let roof_h = rng.range(26.0, 35.0) * scale;
    let x = cx - bw * 0.5;
    let y = base_y - bh;

    // Soft grounding snow shadow beneath the cottage.
    let _ = write!(
        s,
        r##"<ellipse cx="{cx:.1}" cy="{:.1}" rx="{:.1}" ry="{:.1}" fill="#17283b" opacity="0.34"/>"##,
        base_y + 2.0 * scale,
        bw * 0.58,
        5.5 * scale
    );

    // Warm golden light spill softly cast onto the snow in front of the cottage.
    let _ = write!(
        s,
        r##"<ellipse cx="{cx:.1}" cy="{:.1}" rx="{:.1}" ry="{:.1}" fill="url(#snow-spill)"/>"##,
        base_y + 3.0 * scale,
        bw * 0.52,
        11.0 * scale
    );

    // Brick chimney + puffy layered storybook smoke clouds drifting in the breeze.
    let chim_side = if rng.chance(0.5) { 0.20 } else { 0.74 };
    let ch_x = x + bw * chim_side;
    let ch_w = 8.5 * scale;
    let ch_y = y - roof_h * 0.76;
    let _ = write!(
        s,
        r##"<rect x="{ch_x:.1}" y="{ch_y:.1}" width="{ch_w:.1}" height="{:.1}" rx="1.2" fill="#46373b"/>
<rect x="{:.1}" y="{ch_y:.1}" width="{:.1}" height="{:.1}" rx="1" fill="#823b40"/>"##,
        roof_h * 0.72,
        ch_x - 1.2 * scale,
        ch_w + 2.4 * scale,
        3.0 * scale
    );
    if rng.chance(0.82) {
        let sx = ch_x + ch_w * 0.5;
        for puff in 0..4 {
            let pf = puff as f32;
            let px = sx + pf * 4.5 * scale + (pf * 1.4).sin() * 2.5 * scale;
            let py = ch_y - (6.0 + pf * 8.5) * scale;
            let pr = (3.4 + pf * 1.8) * scale;
            let op = (0.36 - pf * 0.075).max(0.06);
            let _ = write!(s, r##"<circle cx="{px:.1}" cy="{py:.1}" r="{pr:.1}" fill="#dcebf8" opacity="{op:.2}"/>"##);
        }
    }

    // Two-tone / perspective cottage body.
    let gable_w = bw * 0.34;
    let _ = write!(
        s,
        r##"<rect x="{x:.1}" y="{y:.1}" width="{bw:.1}" height="{bh:.1}" rx="1.5" fill="{front_col}"/>
<rect x="{x:.1}" y="{y:.1}" width="{gable_w:.1}" height="{bh:.1}" rx="1.2" fill="{side_col}"/>"##,
    );

    // Subtle timber vertical slats + loft railing on the barn style.
    if has_loft {
        for slat in 1..6 {
            let lx = x + bw * (slat as f32 / 6.0);
            let _ = write!(s, r##"<line x1="{lx:.1}" y1="{y:.1}" x2="{lx:.1}" y2="{base_y:.1}" stroke="#44171b" stroke-width="0.9" opacity="0.45"/>"##);
        }
        let ry = y + bh * 0.44;
        let _ = write!(
            s,
            r##"<line x1="{:.1}" y1="{ry:.1}" x2="{:.1}" y2="{ry:.1}" stroke="#3d181a" stroke-width="1.8"/>"##,
            x + 4.0 * scale,
            x + bw - 4.0 * scale
        );
    }

    // Thick pillowy curved snow-draped pitched roof with cool underside shadow.
    let over = 8.0 * scale;
    let peak_x = cx - bw * 0.06;
    let peak_y = y - roof_h;
    let _ = write!(
        s,
        r##"<polygon points="{peak_x:.1},{peak_y:.1} {:.1},{:.1} {:.1},{:.1}" fill="#8baac6"/>
<path d="M{:.1} {:.1} L{peak_x:.1} {peak_y:.1} L{:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1} Z" fill="url(#roof-snow)"/>"##,
        x - over,
        y + 4.5 * scale,
        x + bw + over,
        y + 4.5 * scale,
        x - over,
        y + 2.0 * scale,
        x + bw + over,
        y + 2.0 * scale,
        x + bw * 0.80,
        y + 6.5 * scale,
        x + bw * 0.62,
        y + 3.0 * scale,
        x + bw * 0.40,
        y + 6.5 * scale,
        x + bw * 0.18,
        y + 2.8 * scale,
        x - over * 0.4,
        y + 5.8 * scale,
        x - over,
        y + 2.0 * scale,
    );

    // Cute front door with tiny snowy threshold.
    let dw = 10.5 * scale;
    let dh = 17.0 * scale;
    let dx = x + gable_w + (bw - gable_w) * 0.5 - dw * 0.5;
    let dy = base_y - dh;
    let _ = write!(
        s,
        r##"<rect x="{dx:.1}" y="{dy:.1}" width="{dw:.1}" height="{dh:.1}" rx="1.4" fill="{door_col}" stroke="#1c2733" stroke-width="0.8"/>
<circle cx="{:.1}" cy="{:.1}" r="{:.1}" fill="#f5d380"/>"##,
        dx + dw * 0.76,
        dy + dh * 0.55,
        1.1 * scale
    );

    // Warm glowing 4-pane storybook windows across both facade and gable side.
    let ww = 9.2 * scale;
    let wh = 10.8 * scale;
    let window_spots: [(f32, f32); 5] = [
        (x + gable_w * 0.5, y + bh * 0.54),
        (x + gable_w + (bw - gable_w) * 0.24, y + bh * 0.30),
        (x + gable_w + (bw - gable_w) * 0.76, y + bh * 0.30),
        (x + gable_w + (bw - gable_w) * 0.24, y + bh * 0.68),
        (x + gable_w + (bw - gable_w) * 0.76, y + bh * 0.68),
    ];

    for &(wcx, wcy) in &window_spots {
        let wx = wcx - ww * 0.5;
        let wy = wcy - wh * 0.5;
        if (wx + ww > dx - 2.5 && wx < dx + dw + 2.5) && (wy + wh > dy - 2.0) {
            continue;
        }
        let lit = rng.chance(0.88);
        if lit {
            let glow_r = ww * 1.9;
            let _ = write!(s, r##"<circle cx="{wcx:.1}" cy="{wcy:.1}" r="{glow_r:.1}" fill="url(#win-glow)"/>"##);
        }
        let pane = if lit { *rng.pick(&["#ffe38a", "#f8c967", "#ffd875"]) } else { "#1a2b3c" };
        let _ = write!(
            s,
            r##"<rect x="{wx:.1}" y="{wy:.1}" width="{ww:.1}" height="{wh:.1}" rx="1" fill="{pane}" stroke="#1d2835" stroke-width="1"/>
<line x1="{wcx:.1}" y1="{wy:.1}" x2="{wcx:.1}" y2="{:.1}" stroke="#1d2835" stroke-width="0.9"/>
<line x1="{wx:.1}" y1="{wcy:.1}" x2="{:.1}" y2="{wcy:.1}" stroke="#1d2835" stroke-width="0.9"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#cfe2f3" stroke-width="1.3" stroke-linecap="round"/>"##,
            wy + wh,
            wx + ww,
            wx - 1.0 * scale,
            wy + wh + 0.8 * scale,
            wx + ww + 1.0 * scale,
            wy + wh + 0.8 * scale,
        );
    }
}

/// Tall smooth brushstroke conical evergreen (inspired by the tall dark-teal pines in the illustration).
fn draw_brush_spruce(s: &mut String, cx: f32, base_y: f32, height: f32, color: &str, rng: &mut Rng) {
    let w = height * rng.range(0.32, 0.40);
    let tip_y = base_y - height;
    let _ = write!(
        s,
        r##"<path d="M{cx:.1} {tip_y:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {base_y:.1} Q{cx:.1} {:.1} {:.1} {base_y:.1} C{:.1} {:.1} {:.1} {:.1} {cx:.1} {tip_y:.1} Z" fill="{color}"/>
<path d="M{cx:.1} {tip_y:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} Q{cx:.1} {:.1} {:.1} {:.1} Z" fill="#b8d4ea" opacity="0.22"/>"##,
        cx - w * 0.24,
        tip_y + height * 0.36,
        cx - w * 0.52,
        base_y - height * 0.22,
        cx - w * 0.48,
        base_y + 5.0,
        cx + w * 0.48,
        cx + w * 0.52,
        base_y - height * 0.22,
        cx + w * 0.24,
        tip_y + height * 0.36,
        cx - w * 0.14,
        tip_y + height * 0.16,
        cx - w * 0.22,
        tip_y + height * 0.28,
        cx - w * 0.18,
        tip_y + height * 0.30,
        tip_y + height * 0.25,
        cx + w * 0.18,
        tip_y + height * 0.30,
    );
}

fn draw_layered_pine(s: &mut String, cx: f32, base_y: f32, height: f32, rng: &mut Rng) {
    let w = height * rng.range(0.40, 0.52);
    let col = *rng.pick(&["#1e4644", "#25524c", "#1a3c3e", "#2b594f"]);
    let _ = write!(
        s,
        r##"<ellipse cx="{cx:.1}" cy="{:.1}" rx="{:.1}" ry="3.2" fill="#17283b" opacity="0.3"/>
<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="#3a281f"/>"##,
        base_y + 1.5,
        w * 0.38,
        cx - w * 0.08,
        base_y - height * 0.15,
        w * 0.16,
        height * 0.16
    );
    for tier in 0..3 {
        let t = tier as f32;
        let ty = base_y - height * (0.12 + t * 0.26);
        let tip_y = ty - height * (0.45 - t * 0.06);
        let tw = w * (1.0 - t * 0.24);
        let _ = write!(
            s,
            r##"<path d="M{cx:.1} {tip_y:.1} Q{:.1} {:.1} {:.1} {ty:.1} Q{cx:.1} {:.1} {:.1} {ty:.1} Q{:.1} {:.1} {cx:.1} {tip_y:.1} Z" fill="{col}"/>
<path d="M{cx:.1} {tip_y:.1} L{:.1} {:.1} Q{cx:.1} {:.1} {:.1} {:.1} Z" fill="#d8eaf8" opacity="0.46"/>"##,
            cx - tw * 0.32,
            tip_y + (ty - tip_y) * 0.65,
            cx - tw * 0.52,
            ty + 3.5,
            cx + tw * 0.52,
            cx + tw * 0.32,
            tip_y + (ty - tip_y) * 0.65,
            cx - tw * 0.24,
            tip_y + (ty - tip_y) * 0.36,
            tip_y + (ty - tip_y) * 0.28,
            cx + tw * 0.24,
            tip_y + (ty - tip_y) * 0.36,
        );
    }
}

fn draw_winter_birch(s: &mut String, cx: f32, base_y: f32, height: f32, rng: &mut Rng) {
    let col = if rng.chance(0.55) { "#bdd5e8" } else { "#2c3f52" };
    let top_y = base_y - height;
    let _ = write!(
        s,
        r##"<path d="M{cx:.1} {base_y:.1} Q{:.1} {:.1} {cx:.1} {:.1}
M{cx:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1}
M{cx:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1}
M{cx:.1} {:.1} L{:.1} {:.1}
M{cx:.1} {:.1} L{:.1} {:.1}" fill="none" stroke="{col}" stroke-width="1.35" stroke-linecap="round" opacity="0.68"/>"##,
        cx - 3.0,
        base_y - height * 0.5,
        top_y + height * 0.12,
        base_y - height * 0.38,
        cx - height * 0.16,
        base_y - height * 0.58,
        cx - height * 0.30,
        base_y - height * 0.78,
        base_y - height * 0.48,
        cx + height * 0.15,
        base_y - height * 0.66,
        cx + height * 0.28,
        base_y - height * 0.86,
        base_y - height * 0.68,
        cx - height * 0.18,
        top_y + 4.0,
        base_y - height * 0.72,
        cx + height * 0.14,
        top_y,
    );
}

fn draw_frozen_pond(s: &mut String, cx: f32, cy: f32, rx: f32, ry: f32, rng: &mut Rng) {
    // Organic curved ice pond silhouette (closer to the painterly pond in the illustration).
    let d = format!(
        "M{:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} Z",
        cx - rx * 0.96,
        cy + ry * 0.08,
        cx - rx * 0.92,
        cy - ry * 0.88,
        cx - rx * 0.25,
        cy - ry * 1.08,
        cx + rx * 0.22,
        cy - ry * 0.92,
        cx + rx * 0.76,
        cy - ry * 0.74,
        cx + rx * 1.06,
        cy - ry * 0.22,
        cx + rx * 0.96,
        cy + ry * 0.34,
        cx + rx * 0.86,
        cy + ry * 0.94,
        cx + rx * 0.20,
        cy + ry * 1.02,
        cx - rx * 0.34,
        cy + ry * 0.96,
        cx - rx * 0.84,
        cy + ry * 0.90,
        cx - rx * 1.00,
        cy + ry * 0.56,
        cx - rx * 0.96,
        cy + ry * 0.08,
    );
    let _ = write!(
        s,
        r##"<path d="{d}" fill="url(#pond-ice)" stroke="#b3d1ea" stroke-width="2.2" stroke-opacity="0.52"/>
<ellipse cx="{:.1}" cy="{:.1}" rx="{:.1}" ry="{:.1}" fill="#d6ebfa" opacity="0.2"/>
<ellipse cx="{:.1}" cy="{:.1}" rx="{:.1}" ry="{:.1}" fill="#ffe18c" opacity="0.09"/>"##,
        cx - rx * 0.18,
        cy - ry * 0.14,
        rx * 0.46,
        ry * 0.42,
        cx + rx * 0.16,
        cy - ry * 0.25,
        rx * 0.32,
        ry * 0.26,
    );
    // Delicate figure-8 skate rings etched into the ice.
    for _ in 0..3 {
        let sx = cx + rng.range(-rx * 0.62, rx * 0.56);
        let sy = cy + rng.range(-ry * 0.38, ry * 0.44);
        let r = rng.range(14.0, 24.0);
        let _ = write!(
            s,
            r##"<ellipse cx="{sx:.1}" cy="{sy:.1}" rx="{r:.1}" ry="{:.1}" fill="none" stroke="#e2f2ff" stroke-width="1" opacity="0.32"/>"##,
            r * 0.28
        );
    }
}

/// Centerpiece skating couple holding hands (directly echoing the storybook illustration!).
fn draw_skating_couple(s: &mut String, cx: f32, y: f32, rng: &mut Rng) {
    let lx = cx - 9.0;
    let rx = cx + 9.0;
    let coat_l = *rng.pick(&["#7d2e35", "#944658", "#b35842"]);
    let coat_r = *rng.pick(&["#2c5563", "#365e73", "#395d52"]);
    // Subtle ice reflection shadow under skates.
    let _ = write!(s, r##"<ellipse cx="{cx:.1}" cy="{:.1}" rx="15" ry="2.6" fill="#1b3045" opacity="0.28"/>"##, y + 1.5);
    // Joined hands between the two skaters.
    let _ = write!(
        s,
        r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#1a2634" stroke-width="1.5" stroke-linecap="round"/>"##,
        lx + 2.0,
        y - 11.0,
        rx - 2.0,
        y - 11.5,
    );
    // Left skater (with flowing red scarf).
    let _ = write!(
        s,
        r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<path d="M{lx:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1} Z" fill="{coat_l}"/>
<circle cx="{lx:.1}" cy="{:.1}" r="3.3" fill="#eccfb6"/>
<path d="M{:.1} {:.1} Q{lx:.1} {:.1} {:.1} {:.1}" fill="#c4454d"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#c4454d" stroke-width="1.8" stroke-linecap="round"/>"##,
        lx - 1.5,
        y - 6.0,
        lx - 3.5,
        lx + 1.5,
        y - 6.0,
        lx + 2.5,
        y - 0.5,
        y - 14.5,
        lx - 5.2,
        y - 4.5,
        lx + 5.0,
        y - 4.5,
        y - 17.5,
        lx - 3.3,
        y - 18.6,
        y - 22.4,
        lx + 3.3,
        y - 18.6,
        lx - 2.0,
        y - 14.2,
        lx - 6.5,
        y - 12.2,
    );
    // Right skater.
    let _ = write!(
        s,
        r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<path d="M{rx:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1} Z" fill="{coat_r}"/>
<circle cx="{rx:.1}" cy="{:.1}" r="3.3" fill="#e6c4a8"/>
<path d="M{:.1} {:.1} Q{rx:.1} {:.1} {:.1} {:.1}" fill="#d6a44e"/>"##,
        rx - 1.5,
        y - 6.0,
        rx - 2.0,
        rx + 1.5,
        y - 6.0,
        rx + 4.5,
        y - 1.2,
        y - 15.0,
        rx - 4.8,
        y - 4.8,
        rx + 5.2,
        y - 4.8,
        y - 18.0,
        rx - 3.2,
        y - 19.0,
        y - 22.8,
        rx + 3.2,
        y - 19.0,
    );
}

fn draw_villager(s: &mut String, x: f32, y: f32, skating: bool, rng: &mut Rng) {
    const COATS: [&str; 6] = ["#c04c52", "#daa246", "#58a18b", "#5685b8", "#966080", "#cf7246"];
    let coat = *rng.pick(&COATS);
    let head_y = y - 16.5;
    let dir = if rng.chance(0.5) { 1.0 } else { -1.0 };
    let leg2_x = if skating { x + dir * 5.5 } else { x + 2.0 };
    let leg2_y = if skating { y - 2.2 } else { y };
    let _ = write!(
        s,
        r##"<ellipse cx="{x:.1}" cy="{:.1}" rx="5.5" ry="1.8" fill="#1b3045" opacity="0.24"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<line x1="{:.1}" y1="{:.1}" x2="{leg2_x:.1}" y2="{leg2_y:.1}" stroke="#1a2634" stroke-width="1.8" stroke-linecap="round"/>
<path d="M{x:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1} Z" fill="{coat}"/>
<circle cx="{x:.1}" cy="{head_y:.1}" r="3.1" fill="#eccfb6"/>
<path d="M{:.1} {:.1} Q{x:.1} {:.1} {:.1} {:.1}" fill="{coat}"/>"##,
        y + 1.0,
        x - 1.4,
        y - 6.0,
        x - 2.0,
        x + 1.4,
        y - 6.0,
        head_y + 2.5,
        x - 4.9,
        y - 4.5,
        x + 4.9,
        y - 4.5,
        x - 3.2,
        head_y - 1.0,
        head_y - 4.8,
        x + 3.2,
        head_y - 1.0,
    );
    if skating {
        // Outstretched balancing arms.
        let _ = write!(
            s,
            r##"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{coat}" stroke-width="1.7" stroke-linecap="round"/>"##,
            x - 7.5,
            head_y + 5.8,
            x + 7.5,
            head_y + 4.2,
        );
    }
}

fn draw_fox(s: &mut String, x: f32, y: f32, face_right: bool) {
    let dir = if face_right { 1.0 } else { -1.0 };
    let _ = write!(
        s,
        r##"<ellipse cx="{x:.1}" cy="{:.1}" rx="10" ry="2.2" fill="#17283b" opacity="0.28"/>
<path d="M{:.1} {:.1} Q{:.1} {:.1} {:.1} {:.1}" fill="none" stroke="#dc7635" stroke-width="4.2" stroke-linecap="round"/>
<circle cx="{:.1}" cy="{:.1}" r="2.4" fill="#f4f9ff"/>
<ellipse cx="{x:.1}" cy="{:.1}" rx="8.2" ry="4.0" fill="#dc7635"/>
<circle cx="{:.1}" cy="{:.1}" r="4.0" fill="#e58242"/>
<polygon points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}" fill="#dc7635"/>
<polygon points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}" fill="#c46024"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#3b2214" stroke-width="1.6"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#3b2214" stroke-width="1.6"/>"##,
        y + 1.0,
        x - dir * 6.5,
        y - 4.8,
        x - dir * 13.5,
        y - 8.2,
        x - dir * 17.5,
        y - 5.2,
        x - dir * 17.5,
        y - 5.2,
        y - 4.8,
        x + dir * 7.5,
        y - 7.8,
        x + dir * 6.0,
        y - 13.8,
        x + dir * 4.5,
        y - 9.4,
        x + dir * 8.6,
        y - 9.8,
        x + dir * 8.2,
        y - 13.0,
        x + dir * 6.8,
        y - 9.5,
        x + dir * 10.2,
        y - 9.4,
        x - dir * 4.2,
        y - 3.0,
        x - dir * 4.8,
        x + dir * 4.2,
        y - 3.0,
        x + dir * 4.8,
    );
}

fn draw_pup(s: &mut String, x: f32, y: f32, face_right: bool) {
    let dir = if face_right { 1.0 } else { -1.0 };
    let _ = write!(
        s,
        r##"<ellipse cx="{x:.1}" cy="{:.1}" rx="6.5" ry="1.8" fill="#17283b" opacity="0.24"/>
<ellipse cx="{x:.1}" cy="{:.1}" rx="5.5" ry="3.0" fill="#6b442b"/>
<circle cx="{:.1}" cy="{:.1}" r="2.9" fill="#7a4e32"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="#6b442b" stroke-width="2" stroke-linecap="round"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#4a2e1d" stroke-width="1.4"/>
<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{y:.1}" stroke="#4a2e1d" stroke-width="1.4"/>"##,
        y + 0.8,
        y - 3.8,
        x + dir * 5.0,
        y - 6.0,
        x - dir * 4.8,
        y - 4.2,
        x - dir * 8.5,
        y - 7.0,
        x - dir * 2.8,
        y - 2.5,
        x - dir * 3.2,
        x + dir * 2.8,
        y - 2.5,
        x + dir * 3.2,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn village_svg_renders_cleanly_and_randomizes() {
        let svg_a = build_village_svg(101, 400, 120);
        let svg_b = build_village_svg(202, 400, 120);
        assert_ne!(svg_a, svg_b, "different seeds should produce different villages");
        let img = render_village_image(101, 320, 100);
        assert!(img.is_some(), "village SVG should rasterize via resvg");
    }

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

    /// Saves a visual composite preview of the aurora + village on Luma's dark
    /// background when `LUMA_WINTER_PREVIEW` is set (for visual inspection).
    #[test]
    #[ignore]
    fn write_winter_preview() {
        let out = std::env::var("LUMA_WINTER_PREVIEW").expect("set LUMA_WINTER_PREVIEW path");
        let (w, h) = (1280u32, 760u32);
        let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba([0x0a, 0x12, 0x1c, 255]));
        let blend_over = |dst: &mut image::RgbaImage, src: &image::RgbaImage, dx: u32, dy: u32, sw: u32, sh: u32, op: f32| {
            let resized = image::imageops::resize(src, sw, sh, image::imageops::FilterType::Triangle);
            for y in 0..sh {
                for x in 0..sw {
                    let tx = dx + x;
                    let ty = dy + y;
                    if tx >= dst.width() || ty >= dst.height() {
                        continue;
                    }
                    let s = resized.get_pixel(x, y);
                    let a = (s[3] as f32 / 255.0) * op;
                    if a <= 0.001 {
                        continue;
                    }
                    let d = dst.get_pixel_mut(tx, ty);
                    for c in 0..3 {
                        d[c] = (d[c] as f32 * (1.0 - a) + s[c] as f32 * a).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        };

        // Header bar separator at y = 56.
        for x in 0..w {
            canvas.put_pixel(x, 56, image::Rgba([0x1a, 0x2b, 0x3d, 255]));
        }
        // Winter village along bottom 380 px (sky rising softly into the aurora).
        let svg = build_village_svg(2026_1218, VILLAGE_SVG_W, VILLAGE_SVG_H);
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pix = resvg::tiny_skia::Pixmap::new(VILLAGE_SVG_W, VILLAGE_SVG_H).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pix.as_mut());
        let v_bytes: Vec<u8> = pix
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        let v_img = image::RgbaImage::from_raw(VILLAGE_SVG_W, VILLAGE_SVG_H, v_bytes).unwrap();
        blend_over(&mut canvas, &v_img, 0, h - 380, w, 380, 0.68);
        // Aurora layers spanning upper 82% below header (zero mid-screen cutoff).
        let ah = ((h - 56) as f32 * 0.82) as u32;
        for (layer, op) in [(0, 0.78), (1, 0.74), (2, 0.72), (3, 0.52)] {
            let a_img = generate_aurora_rgba(2026_1218, layer, AURORA_TEX_W, AURORA_TEX_H);
            blend_over(&mut canvas, &a_img, 0, 56, w, ah, op);
        }

        canvas.save(&out).unwrap();
    }
}
