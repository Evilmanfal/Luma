//! Lightweight animated snowfall, accumulating snowbank, and interactive
//! pixelated snow shovel for the Winter Wonderland theme.
//!
//! Architecture for low CPU usage:
//! - Runs inside its own isolated `Entity<SnowView>` so animation ticks and
//!   shovel mouse moves never re-layout or re-render `AppView`.
//! - Self-paced adaptive timer: ~30 FPS for gentle falling snow, ~60 FPS only
//!   while actively shoveling or while chunks / a thrown shovel are in flight,
//!   and completely stopped (0% CPU) when unfocused, disabled, or in
//!   Performance mode.
//! - Caches the tessellated `Path<Pixels>` snowdrift meshes so `lyon` only
//!   re-tessellates when heights actually change (throttled during passive
//!   snowfall, immediate during shoveling).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    bounds, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgba, size, AnyElement, Context, Corners, CursorStyle, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, Path, PathBuilder, Pixels, SharedString, Window,
};

use super::icons::icon;
use super::settings_page::animating;
use super::theme::{self, button, icon_button, primary, rgb, ACCENT, ACCENT_HOVER, BORDER, BORDER_2, MUTED, PANEL, PANEL_2, SOFT, SURFACE, TEXT};
use super::{AppView, Tip};

/// Number of live falling snowflakes (airy and lightweight).
const MAX_FLAKES: usize = 54;
/// Maximum number of pixelated flying snow chunks launched by the shovel.
const MAX_CHUNKS: usize = 72;
/// Horizontal resolution of the bottom window snowbank heightfield (smooth via quadratic Béziers).
const DRIFT_BINS: usize = 64;
/// Maximum height (logical px) of the bottom snowbank (edges bank taller than the middle).
const MAX_DRIFT_H: f32 = 22.0;
/// Duration of the gentle fade-in when Winter Wonderland / Snowfall turns on.
const FADE_IN_SECS: f32 = 0.6;
/// Idle snowfall cadence (~30 FPS) vs interactive shoveling/throwing cadence (~60 FPS).
const IDLE_FRAME_MS: u64 = 33;
const ACTIVE_FRAME_MS: u64 = 16;
/// Passive drift mesh rebuild throttle (ms); shoveling rebuilds immediately.
const PASSIVE_MESH_MS: u128 = 120;
/// Hitbox size around the planted shovel in the bottom snowbank.
const PLANTED_HIT_W: f32 = 46.0;
const PLANTED_HIT_H: f32 = 50.0;
const DEFAULT_PLANTED_X: f32 = 64.0;

#[derive(Clone, Copy)]
struct Flake {
    /// Horizontal position normalized in [0.0, 1.0].
    x: f32,
    /// Vertical position in logical px.
    y: f32,
    /// Depth layer in [0.35, 1.0] (controls speed, radius, opacity).
    z: f32,
    /// Sway oscillation phase (radians).
    phase: f32,
    /// Sway frequency multiplier.
    freq: f32,
    /// Sway amplitude in logical px.
    sway: f32,
    /// Slight individual speed multiplier.
    speed: f32,
}

#[derive(Clone, Copy)]
struct Chunk {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    life: f32,
    max_life: f32,
    color: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ShovelMode {
    /// Stuck vertically into the bottom snowbank at `x`.
    Planted { x: f32 },
    /// Held by the user: cursor holds the top D-grip handle; the metal blade leads below.
    Held,
    /// Thrown through the air with ballistic gravity until it stabs back into the snowbank.
    Thrown { x: f32, y: f32, vx: f32, vy: f32, facing_right: bool },
}

struct ShovelState {
    mode: ShovelMode,
    dock_hovered: bool,
    /// Smoothed handle coordinates (follows the user's cursor with a subtle physical weight).
    handle_x: f32,
    handle_y: f32,
    /// Target cursor position when held.
    cursor_x: f32,
    cursor_y: f32,
    /// Smoothed throw velocity computed from recent mouse movement.
    vel_x: f32,
    vel_y: f32,
    last_move: Option<(f32, f32, Instant)>,
    facing_right: bool,
    /// Snow currently piled on the shovel blade (0.0..=1.0).
    blade_load: f32,
    /// Brief scoop recoil/dip animation when the blade bites into snow.
    dig_kick: f32,
    viewport_w: f32,
    viewport_h: f32,
}

impl Default for ShovelState {
    fn default() -> Self {
        Self {
            mode: ShovelMode::Planted { x: DEFAULT_PLANTED_X },
            dock_hovered: false,
            handle_x: DEFAULT_PLANTED_X,
            handle_y: 0.0,
            cursor_x: DEFAULT_PLANTED_X,
            cursor_y: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            last_move: None,
            facing_right: false,
            blade_load: 0.0,
            dig_kick: 0.0,
            viewport_w: 1280.0,
            viewport_h: 720.0,
        }
    }
}

impl ShovelState {
    /// Physical coordinates of the shovel's bottom steel scoop edge when held.
    fn blade_pos(&self) -> (f32, f32) {
        // Handle sits near the cursor; the diagonal shaft puts the blade down and forward.
        let dx = if self.facing_right { 19.0 } else { -19.0 };
        let dy = 33.0 + self.dig_kick * 5.0;
        (self.handle_x + dx, self.handle_y + dy)
    }

    fn planted_x(&self) -> Option<f32> {
        match self.mode {
            ShovelMode::Planted { x } => Some(x.clamp(32.0, (self.viewport_w - 32.0).max(32.0))),
            _ => None,
        }
    }

    fn is_held(&self) -> bool {
        matches!(self.mode, ShovelMode::Held)
    }

    fn is_moving(&self) -> bool {
        matches!(self.mode, ShovelMode::Held | ShovelMode::Thrown { .. })
    }
}

struct Rng(u32);

impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn unit(&mut self) -> f32 {
        (self.next_u32() as f32) / (u32::MAX as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

struct DriftMeshCache {
    fill: Option<Path<Pixels>>,
    rim: Option<Path<Pixels>>,
    origin_x: f32,
    base_y: f32,
    width: f32,
    dirty: bool,
    urgent: bool,
    last_build: Option<Instant>,
}

impl Default for DriftMeshCache {
    fn default() -> Self {
        Self { fill: None, rim: None, origin_x: 0.0, base_y: 0.0, width: 0.0, dirty: true, urgent: true, last_build: None }
    }
}

pub struct SnowState {
    flakes: Vec<Flake>,
    chunks: Vec<Chunk>,
    drift: [f32; DRIFT_BINS],
    shovel: ShovelState,
    mesh: DriftMeshCache,
    /// Remaining seconds to gently relax snow slopes after a change (stops when settled).
    settle_timer: f32,
    last_tick: Option<Instant>,
    elapsed: f32,
    fade_in: f32,
    rng: Rng,
    seeded: bool,
}

impl SnowState {
    fn new() -> Self {
        Self {
            flakes: Vec::with_capacity(MAX_FLAKES),
            chunks: Vec::with_capacity(MAX_CHUNKS),
            drift: [0.0; DRIFT_BINS],
            shovel: ShovelState::default(),
            mesh: DriftMeshCache::default(),
            settle_timer: 0.0,
            last_tick: None,
            elapsed: 0.0,
            fade_in: 0.0,
            rng: Rng(0x2026_1218),
            seeded: false,
        }
    }

    fn reset(&mut self) {
        self.flakes.clear();
        self.chunks.clear();
        self.drift.fill(0.0);
        self.shovel = ShovelState::default();
        self.mesh = DriftMeshCache::default();
        self.settle_timer = 0.0;
        self.last_tick = None;
        self.elapsed = 0.0;
        self.fade_in = 0.0;
        self.seeded = false;
    }

    fn needs_fast_frames(&self) -> bool {
        self.shovel.is_moving() || !self.chunks.is_empty() || self.fade_in < 1.0
    }

    fn spawn_flake(&mut self, random_y: bool, h: f32) -> Flake {
        let z = self.rng.range(0.35, 1.0);
        let y = if random_y { self.rng.range(-20.0, h.max(200.0)) } else { self.rng.range(-18.0, -4.0) };
        Flake {
            x: self.rng.unit(),
            y,
            z,
            phase: self.rng.range(0.0, std::f32::consts::TAU),
            freq: self.rng.range(0.7, 1.5),
            sway: self.rng.range(10.0, 24.0) * z,
            speed: self.rng.range(0.85, 1.2),
        }
    }

    fn ensure_seeded(&mut self, h: f32) {
        if self.seeded {
            return;
        }
        self.flakes.clear();
        for _ in 0..MAX_FLAKES {
            let f = self.spawn_flake(true, h);
            self.flakes.push(f);
        }
        // Start with a concave snowbank: banked along the left/right edges and nearly bare in the middle.
        for i in 0..DRIFT_BINS {
            let t = i as f32 / (DRIFT_BINS - 1) as f32;
            let d = (t * 2.0 - 1.0).abs();
            let concave = d * d;
            let wave = (t * std::f32::consts::TAU * 2.5 + 0.4).sin() * 0.9 + (t * std::f32::consts::TAU * 6.0 + 1.1).cos() * 0.45 + (t * std::f32::consts::TAU * 11.0).sin() * 0.2;
            self.drift[i] = (0.4 + 5.2 * concave + wave * (0.35 + 0.65 * concave)).max(0.2);
        }
        self.mesh.dirty = true;
        self.mesh.urgent = true;
        self.seeded = true;
    }

    /// Pulls the planted shovel out of the snowbank into the user's hand.
    fn pull_shovel(&mut self, x: f32, y: f32) {
        let px = self.shovel.planted_x().unwrap_or(x);
        let h = self.shovel.viewport_h.max(100.0);
        self.shovel.mode = ShovelMode::Held;
        self.shovel.dock_hovered = false;
        self.shovel.cursor_x = x;
        self.shovel.cursor_y = y;
        self.shovel.handle_x = x;
        self.shovel.handle_y = y;
        self.shovel.vel_x = 0.0;
        self.shovel.vel_y = 0.0;
        self.shovel.last_move = Some((x, y, Instant::now()));
        self.shovel.dig_kick = -0.5;
        // Small puff of snow pixels as the blade pulls free from the drift.
        self.spawn_chunks(px, h - 8.0, 0.0, -130.0, 6);
    }

    /// Throws the held shovel freely so it arcs under gravity and stabs back into the snowbank.
    fn throw_shovel(&mut self, vx: f32, vy: f32) {
        if !self.shovel.is_held() {
            return;
        }
        let (bx, by) = self.shovel.blade_pos();
        // Release any snow left on the blade into the throw!
        if self.shovel.blade_load > 0.15 {
            self.fling_blade(vx, vy);
        }
        let launch_vx = vx.clamp(-620.0, 620.0);
        let launch_vy = vy.clamp(-420.0, 480.0);
        self.shovel.mode = ShovelMode::Thrown {
            x: bx,
            y: (by - 10.0).max(20.0),
            vx: launch_vx,
            vy: launch_vy,
            facing_right: self.shovel.facing_right,
        };
        self.shovel.blade_load = 0.0;
        self.shovel.last_move = None;
        self.shovel.vel_x = 0.0;
        self.shovel.vel_y = 0.0;
    }

    /// Advances particles, shovel physics, and snow accumulation by `dt` seconds.
    fn step(&mut self, dt: f32, w: f32, h: f32) {
        let w = w.max(100.0);
        let h = h.max(100.0);
        self.shovel.viewport_w = w;
        self.shovel.viewport_h = h;
        self.ensure_seeded(h);

        self.elapsed += dt;
        self.fade_in = (self.fade_in + dt / FADE_IN_SECS).min(1.0);

        // Gentle shifting breeze across the window.
        let breeze = (self.elapsed * 0.23).sin() * 14.0 + (self.elapsed * 0.09).cos() * 6.0;

        let mut deposited = false;
        let mut edge_fill = edge_fill_ratio(&self.drift, MAX_DRIFT_H, 0.2);
        for idx in 0..self.flakes.len() {
            let mut f = self.flakes[idx];
            let vy = (20.0 + 44.0 * f.z) * f.speed;
            let sway_vx = (self.elapsed * f.freq + f.phase).cos() * f.sway;
            let vx = (breeze * f.z + sway_vx) / w;

            f.x += vx * dt;
            if f.x < -0.02 {
                f.x += 1.04;
            } else if f.x > 1.02 {
                f.x -= 1.04;
            }
            f.y += vy * dt;

            // Land on the bottom snowbank heightfield (sweeping toward the edges first until they bank up).
            let x_clamped = f.x.clamp(0.0, 1.0);
            let bin = ((x_clamped * (DRIFT_BINS as f32 - 1.0)).round() as usize).min(DRIFT_BINS - 1);
            let surface_y = h - self.drift[bin];
            if f.y >= surface_y {
                let amount = 0.38 * (0.55 + 0.65 * f.z);
                if deposit(&mut self.drift, bin, amount, MAX_DRIFT_H, 0.2, edge_fill) {
                    deposited = true;
                }
                let t = bin as f32 / (DRIFT_BINS - 1).max(1) as f32;
                let d = (t * 2.0 - 1.0).abs();
                if d < 0.72 && edge_fill < 0.85 {
                    let edge_span = ((DRIFT_BINS as f32 * 0.18).round() as usize).max(1);
                    let offset = (self.rng.next_u32() as usize) % edge_span;
                    let edge_bin = if t < 0.5 { offset } else { DRIFT_BINS - 1 - offset };
                    if deposit(&mut self.drift, edge_bin, amount * 0.55 * (1.0 - edge_fill), MAX_DRIFT_H, 0.2, edge_fill) {
                        deposited = true;
                    }
                }
                if deposited {
                    edge_fill = edge_fill_ratio(&self.drift, MAX_DRIFT_H, 0.2);
                }
                self.flakes[idx] = self.spawn_flake(false, h);
            } else {
                self.flakes[idx] = f;
            }
        }

        if deposited {
            self.settle_timer = self.settle_timer.max(1.2);
            self.mesh.dirty = true;
        }

        // Only run slope diffusion while snow is actively settling.
        if self.settle_timer > 0.0 {
            self.settle_timer = (self.settle_timer - dt).max(0.0);
            diffuse(&mut self.drift, (dt * 4.0).min(0.2));
            self.mesh.dirty = true;
        }

        // Smooth handle weight & recoil decay when held.
        if self.shovel.is_held() {
            let follow = (dt * 26.0).min(1.0);
            self.shovel.handle_x += (self.shovel.cursor_x - self.shovel.handle_x) * follow;
            self.shovel.handle_y += (self.shovel.cursor_y - self.shovel.handle_y) * follow;
            // Decay throw velocity if cursor rests still.
            let decay = (1.0 - dt * 10.0).max(0.0);
            self.shovel.vel_x *= decay;
            self.shovel.vel_y *= decay;
        }
        self.shovel.dig_kick *= (1.0 - dt * 7.5).max(0.0);
        if self.shovel.dig_kick.abs() < 0.01 {
            self.shovel.dig_kick = 0.0;
        }

        // Step ballistic thrown shovel until it stabs back into the bottom snowbank.
        if let ShovelMode::Thrown { mut x, mut y, mut vx, mut vy, facing_right } = self.shovel.mode {
            vy += 1050.0 * dt;
            vx *= (1.0 - 0.6 * dt).max(0.0);
            x += vx * dt;
            y += vy * dt;

            // Keep inside the window horizontally with a soft wall bounce.
            if x < 32.0 {
                x = 32.0;
                vx = vx.abs() * 0.45;
            } else if x > w - 32.0 {
                x = w - 32.0;
                vx = -vx.abs() * 0.45;
            }
            if y < 18.0 {
                y = 18.0;
                vy = vy.abs() * 0.35;
            }

            let bin = ((x / w).clamp(0.0, 1.0) * (DRIFT_BINS - 1) as f32).round() as usize;
            let ground_y = h - self.drift[bin] - 10.0;
            if y >= ground_y && vy >= 0.0 {
                // Stab cleanly into the snowbank!
                self.shovel.mode = ShovelMode::Planted { x: x.clamp(32.0, (w - 32.0).max(32.0)) };
                // Ensure a small pillow of snow right around the planted blade and kick up an impact puff.
                deposit(&mut self.drift, bin, 0.8, MAX_DRIFT_H, 0.2, 1.0);
                self.settle_timer = self.settle_timer.max(1.0);
                self.mesh.dirty = true;
                self.mesh.urgent = true;
                self.spawn_chunks(x, h - 6.0, vx * 0.25, -155.0, 9);
            } else {
                self.shovel.mode = ShovelMode::Thrown { x, y, vx, vy, facing_right };
            }
        }

        // Step flying pixelated snow chunks.
        let mut i = 0;
        while i < self.chunks.len() {
            let c = &mut self.chunks[i];
            c.life += dt;
            c.vy += 640.0 * dt;
            c.vx *= (1.0 - 1.2 * dt).max(0.0);
            c.x += c.vx * dt;
            c.y += c.vy * dt;
            if c.life >= c.max_life || c.y > h + 24.0 || c.x < -32.0 || c.x > w + 32.0 {
                self.chunks.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Scoops snow strictly where the shovel's bottom steel blade sweeps through
    /// the snowbank, pushing a subtle bow-wave ahead of the blade and launching
    /// pixelated snow chunks off the blade edge.
    fn scoop_at_blade(&mut self, vx: f32, vy: f32, strength: f32) -> f32 {
        let w = self.shovel.viewport_w.max(100.0);
        let h = self.shovel.viewport_h.max(100.0);
        self.ensure_seeded(h);

        let (bx, by) = self.shovel.blade_pos();
        let center_bin = ((bx / w).clamp(0.0, 1.0) * (DRIFT_BINS - 1) as f32).round() as isize;
        let local_drift = self.drift[center_bin.clamp(0, DRIFT_BINS as isize - 1) as usize];

        // Blade must actually reach down into the snowbank (not just the cursor hovering!).
        if by < h - local_drift.max(4.0) - 10.0 {
            return 0.0;
        }

        // Blade width in heightfield bins (~36 px steel scoop).
        let radius_bins = ((18.0 / w) * DRIFT_BINS as f32).round().clamp(2.0, 5.0) as isize;
        let mut removed_total = 0.0f32;

        for offset in -radius_bins..=radius_bins {
            let idx = center_bin + offset;
            if idx < 0 || idx >= DRIFT_BINS as isize {
                continue;
            }
            let u = idx as usize;
            let falloff = 1.0 - (offset.abs() as f32 / (radius_bins as f32 + 0.5)).powi(2);
            let cut = (strength * 5.2 * falloff).max(0.0);
            let before = self.drift[u];
            let after = (before - cut).max(0.0);
            let removed = before - after;
            self.drift[u] = after;
            removed_total += removed;
        }

        if removed_total > 0.12 {
            // Subtle snow bow-wave pushed slightly ahead of the blade when sweeping horizontally.
            if vx.abs() > 30.0 {
                let push_dir: isize = if vx > 0.0 { 1 } else { -1 };
                let ahead = center_bin + push_dir * (radius_bins + 1);
                if ahead >= 0 && ahead < DRIFT_BINS as isize {
                    let slot = &mut self.drift[ahead as usize];
                    *slot = (*slot + removed_total * 0.12).min(MAX_DRIFT_H);
                }
            }
            self.shovel.blade_load = (self.shovel.blade_load + removed_total * 0.06).min(1.0);
            self.shovel.dig_kick = (self.shovel.dig_kick + 0.42 * strength).min(1.0);
            self.settle_timer = self.settle_timer.max(1.2);
            self.mesh.dirty = true;
            self.mesh.urgent = true;

            let count = ((removed_total * 0.85).ceil() as usize).clamp(2, 11);
            self.spawn_chunks(bx, (h - 4.0).min(by), vx, vy, count);
        }
        removed_total
    }

    /// Tosses any snow sitting on the shovel blade off into the air as crisp pixel chunks.
    fn fling_blade(&mut self, vx: f32, vy: f32) {
        if self.shovel.blade_load < 0.15 {
            return;
        }
        let (bx, by) = self.shovel.blade_pos();
        let count = ((self.shovel.blade_load * 13.0).round() as usize).clamp(4, 13);
        self.shovel.blade_load = 0.0;
        self.spawn_chunks(bx, by - 4.0, vx * 1.1, vy.min(-140.0), count);
    }

    fn spawn_chunks(&mut self, x: f32, y: f32, vx: f32, vy: f32, count: usize) {
        const SHADES: [u32; 3] = [0xf8fbff, 0xdceefa, 0xb8d6f0];
        let dir_x = if vx.abs() > 25.0 {
            vx.clamp(-360.0, 360.0)
        } else if self.shovel.facing_right {
            115.0
        } else {
            -115.0
        };
        for _ in 0..count {
            if self.chunks.len() >= MAX_CHUNKS {
                self.chunks.swap_remove(0);
            }
            let shade = SHADES[(self.rng.next_u32() as usize) % SHADES.len()];
            self.chunks.push(Chunk {
                x: x + self.rng.range(-10.0, 10.0),
                y: y + self.rng.range(-5.0, 3.0),
                vx: dir_x * self.rng.range(0.55, 1.3) + self.rng.range(-85.0, 85.0),
                vy: vy.clamp(-280.0, -40.0) * self.rng.range(0.6, 1.15) - self.rng.range(110.0, 225.0),
                size: self.rng.range(2.5, 5.0).round(),
                life: 0.0,
                max_life: self.rng.range(0.5, 0.95),
                color: shade,
            });
        }
    }

    fn tick(&mut self, w: f32, h: f32) {
        let now = Instant::now();
        let dt = self.last_tick.map(|t| now.duration_since(t).as_secs_f32().clamp(0.0, 0.05)).unwrap_or(0.016);
        self.last_tick = Some(now);
        self.step(dt, w, h);
    }

    /// Rebuilds the cached tessellated snowdrift `Path`s only when needed.
    fn ensure_drift_mesh(&mut self, origin_x: f32, base_y: f32, width: f32) {
        let resized = (self.mesh.origin_x - origin_x).abs() > 0.5 || (self.mesh.base_y - base_y).abs() > 0.5 || (self.mesh.width - width).abs() > 0.5;
        if resized {
            self.mesh.dirty = true;
            self.mesh.urgent = true;
        }
        if !self.mesh.dirty {
            return;
        }
        if !self.mesh.urgent {
            if let Some(last) = self.mesh.last_build {
                if last.elapsed().as_millis() < PASSIVE_MESH_MS {
                    return;
                }
            }
        }
        let (fill_path, rim_path) = build_drift_paths(&self.drift, origin_x, base_y, width, 0.0, 1.1);
        self.mesh.fill = fill_path;
        self.mesh.rim = rim_path;
        self.mesh.origin_x = origin_x;
        self.mesh.base_y = base_y;
        self.mesh.width = width;
        self.mesh.dirty = false;
        self.mesh.urgent = false;
        self.mesh.last_build = Some(Instant::now());
    }

    fn paint(&mut self, window: &mut Window, origin_x: f32, origin_y: f32, w: f32, h: f32) {
        let alpha_scale = self.fade_in * self.fade_in;
        let base_y = origin_y + h;
        self.ensure_drift_mesh(origin_x, base_y, w);

        // 1. Falling snowflakes (depth-layered circles; soft halo on largest foreground flakes only).
        for f in &self.flakes {
            let fx = origin_x + f.x * w;
            let fy = origin_y + f.y;
            if fy < origin_y - 12.0 || fy > base_y + 4.0 {
                continue;
            }
            let r = 1.1 + 2.1 * f.z;
            let shimmer = 0.87 + 0.13 * (self.elapsed * 2.0 + f.phase).sin();
            let top_fade = ((f.y + 4.0) / 18.0).clamp(0.0, 1.0);
            let a = (0.28 + 0.56 * f.z) * shimmer * top_fade * alpha_scale;

            if f.z > 0.82 {
                let halo_r = r * 1.8;
                let halo = with_alpha(0xbae6fd, a * 0.16);
                window.paint_quad(
                    fill(bounds(point(px(fx - halo_r), px(fy - halo_r)), size(px(halo_r * 2.0), px(halo_r * 2.0))), halo)
                        .corner_radii(Corners::all(px(halo_r))),
                );
            }

            let core = with_alpha(0xf4f9ff, a);
            window.paint_quad(
                fill(bounds(point(px(fx - r), px(fy - r)), size(px(r * 2.0), px(r * 2.0))), core).corner_radii(Corners::all(px(r))),
            );
        }

        // 2. If the shovel is stuck in the ground, paint it BEFORE the snowbank so
        //    the snow ridge visibly covers the buried lower edge of the blade!
        if let Some(planted_x) = self.shovel.planted_x() {
            let px_sz = 2.5;
            let sprite_w = 16.0 * px_sz;
            let lift = if self.shovel.dock_hovered { 3.5 } else { 0.0 };
            let sx = origin_x + planted_x - sprite_w * 0.5;
            // Tuck the bottom ~3.5 pixel rows behind the snowbank so it's genuinely stuck in the snow.
            let sy = base_y - sprite_w + 5.5 - lift;
            if self.shovel.dock_hovered {
                window.paint_quad(
                    fill(
                        bounds(point(px(sx - 4.0), px(sy - 4.0)), size(px(sprite_w + 8.0), px(sprite_w + 2.0))),
                        with_alpha(0x7dd3fc, 0.14 * alpha_scale),
                    )
                    .corner_radii(Corners::all(px(12.0))),
                );
            }
            paint_pixel_sprite(window, &SHOVEL_PLANTED, sx, sy, px_sz, false, alpha_scale);
        }

        // 3. Cached smooth continuous snowbank along the bottom edge.
        if alpha_scale > 0.01 {
            if let Some(path) = self.mesh.fill.clone() {
                let top_col = with_alpha(0xe2eef9, 0.96 * alpha_scale);
                let bot_col = with_alpha(0xb1cae2, 0.92 * alpha_scale);
                window.paint_path(path, linear_gradient(180.0, linear_color_stop(top_col, 0.0), linear_color_stop(bot_col, 1.0)));
            }
            if let Some(rim) = self.mesh.rim.clone() {
                window.paint_path(rim, with_alpha(0xf8fbff, 0.94 * alpha_scale));
            }
        }

        // 4. Flying pixelated snow chunks launched by the shovel (crisp square pixels).
        for c in &self.chunks {
            let fade = (1.0 - (c.life / c.max_life).powi(2)).clamp(0.0, 1.0);
            let a = fade * 0.95 * alpha_scale;
            if a <= 0.02 {
                continue;
            }
            let half = c.size * 0.5;
            window.paint_quad(fill(
                bounds(point(px(origin_x + c.x - half), px(origin_y + c.y - half)), size(px(c.size), px(c.size))),
                with_alpha(c.color, a),
            ));
        }

        // 5. Held or mid-air thrown pixelated snow shovel.
        match self.shovel.mode {
            ShovelMode::Held => {
                let px_sz = 2.75;
                let sprite_w = 16.0 * px_sz;
                // Anchor the red D-grip handle right at the user's cursor; the steel scoop blade
                // extends down and forward to `blade_pos()`, doing the real shoveling.
                let sx = if self.shovel.facing_right {
                    origin_x + self.shovel.handle_x - 3.0 * px_sz
                } else {
                    origin_x + self.shovel.handle_x - 13.0 * px_sz
                };
                let sy = origin_y + self.shovel.handle_y - 2.0 * px_sz + self.shovel.dig_kick * 5.0;
                paint_pixel_sprite(window, &SHOVEL_HELD, sx, sy, px_sz, self.shovel.facing_right, alpha_scale);
                if self.shovel.blade_load > 0.15 {
                    paint_blade_snow(window, sx, sy, px_sz, self.shovel.facing_right, alpha_scale);
                }
                let _ = sprite_w;
            }
            ShovelMode::Thrown { x, y, facing_right, .. } => {
                let px_sz = 2.6;
                let sprite_w = 16.0 * px_sz;
                paint_pixel_sprite(window, &SHOVEL_HELD, origin_x + x - sprite_w * 0.5, origin_y + y - sprite_w * 0.5, px_sz, facing_right, alpha_scale);
            }
            ShovelMode::Planted { .. } => {}
        }
    }
}

/// Crisp 16x16 upright pixel-art snow shovel, planted vertically into the snowbank.
const SHOVEL_PLANTED: [&[u8; 16]; 16] = [
    b".....OOOOOO.....",
    b"....ORRRRRRO....",
    b"....OR....rO....",
    b"....ORRRRRrO....",
    b"......OWwO......",
    b"......OWwO......",
    b"......OWwO......",
    b"......OWwO......",
    b"......OWwO......",
    b"....OOOWwOOO....",
    b"...OMMMMMMMdO...",
    b"...OMMmmmmmdO...",
    b"...OMmddddmdO...",
    b"...OMmddddmdO...",
    b"...OMmddddmdO...",
    b"....OOOOOOOO....",
];

/// Crisp 16x16 diagonal pixel-art winter snow shovel (red D-grip at top-right,
/// oak wood shaft, broad icy-steel scoop blade at bottom-left).
const SHOVEL_HELD: [&[u8; 16]; 16] = [
    b"...........OOOO.",
    b"..........ORrRRO",
    b"..........OR..rO",
    b"..........ORrRO.",
    b".........OWwOO..",
    b"........OWwO....",
    b".......OWwO.....",
    b"......OWwO......",
    b"....OOOwO.......",
    b"...OMMMdO.......",
    b"..OMMMmdO.......",
    b".OMMmdmdO.......",
    b"OMMmdmdO........",
    b"OMmdmdO.........",
    b".OmdmO..........",
    b"..OOO...........",
];

/// Extra snow pixels piled onto the held blade while scooping.
const BLADE_SNOW_PIXELS: [(usize, usize, u32); 11] = [
    (4, 9, 0xf8fbff),
    (5, 9, 0xf8fbff),
    (3, 10, 0xf8fbff),
    (4, 10, 0xf8fbff),
    (5, 10, 0xdceefa),
    (2, 11, 0xf8fbff),
    (3, 11, 0xf8fbff),
    (4, 11, 0xdceefa),
    (1, 12, 0xf8fbff),
    (2, 12, 0xdceefa),
    (3, 12, 0xb8d6f0),
];

fn shovel_pixel_color(code: u8) -> Option<u32> {
    Some(match code {
        b'O' => 0x131d29,
        b'R' => 0xe85151,
        b'r' => 0xa92d34,
        b'W' => 0xd09252,
        b'w' => 0x8f5928,
        b'M' => 0xe2f0fc,
        b'm' => 0x9ab8d8,
        b'd' => 0x5d7ea1,
        _ => return None,
    })
}

/// Paints a 16x16 pixel sprite using horizontal run-length merging (~3x fewer quads).
fn paint_pixel_sprite(window: &mut Window, sprite: &[&[u8; 16]; 16], x: f32, y: f32, px_sz: f32, flip_x: bool, alpha: f32) {
    if alpha <= 0.02 {
        return;
    }
    let rh = (px_sz + 0.35).ceil();
    for (row, line) in sprite.iter().enumerate() {
        let ry = (y + row as f32 * px_sz).floor();
        let mut col = 0usize;
        while col < 16 {
            let src_col = if flip_x { 15 - col } else { col };
            let ch = line[src_col];
            let Some(color) = shovel_pixel_color(ch) else {
                col += 1;
                continue;
            };
            let start = col;
            col += 1;
            while col < 16 {
                let next_src = if flip_x { 15 - col } else { col };
                if line[next_src] != ch {
                    break;
                }
                col += 1;
            }
            let rx = (x + start as f32 * px_sz).floor();
            let rw = ((col - start) as f32 * px_sz + 0.35).ceil();
            window.paint_quad(fill(bounds(point(px(rx), px(ry)), size(px(rw), px(rh))), with_alpha(color, alpha)));
        }
    }
}

fn paint_blade_snow(window: &mut Window, x: f32, y: f32, px_sz: f32, flip_x: bool, alpha: f32) {
    let rw = (px_sz + 0.35).ceil();
    for &(col, row, color) in &BLADE_SNOW_PIXELS {
        let cx = if flip_x { 15 - col } else { col };
        let rx = (x + cx as f32 * px_sz).floor();
        let ry = (y + (row as f32 - 0.35) * px_sz).floor();
        window.paint_quad(fill(bounds(point(px(rx), px(ry)), size(px(rw), px(rw))), with_alpha(color, alpha)));
    }
}

/// Builds the smooth quadratic-Bézier fill and top highlight paths for a drift heightfield.
fn build_drift_paths<const N: usize>(bins: &[f32; N], origin_x: f32, base_y: f32, width: f32, taper_frac: f32, rim_width: f32) -> (Option<Path<Pixels>>, Option<Path<Pixels>>) {
    if N < 2 || width <= 1.0 {
        return (None, None);
    }

    let step_x = width / (N - 1) as f32;
    let taper_w = if taper_frac <= 0.0 { 0.0 } else { (taper_frac * width).clamp(14.0, 48.0) };
    let mut peak_h = 0.0f32;

    let sample = |i: usize| -> (f32, f32) {
        let lx = i as f32 * step_x;
        let edge_dist = lx.min(width - lx);
        let env = if taper_w > 0.0 && edge_dist < taper_w { (edge_dist / taper_w).clamp(0.0, 1.0).powf(0.45) } else { 1.0 };
        let h = bins[i].max(0.0) * env;
        (origin_x + lx, base_y - h)
    };

    for i in 0..N {
        let (_, y) = sample(i);
        peak_h = peak_h.max(base_y - y);
    }
    if peak_h < 0.35 {
        return (None, None);
    }

    let (x0, y0) = sample(0);
    let mut fill_pb = PathBuilder::fill();
    let mut rim_pb = PathBuilder::stroke(px(rim_width));

    fill_pb.move_to(point(px(x0), px(base_y + 1.5)));
    fill_pb.line_to(point(px(x0), px(y0)));
    rim_pb.move_to(point(px(x0), px(y0)));

    let mut prev = sample(0);
    for i in 1..N {
        let curr = sample(i);
        let mid_x = (prev.0 + curr.0) * 0.5;
        let mid_y = (prev.1 + curr.1) * 0.5;
        fill_pb.curve_to(point(px(mid_x), px(mid_y)), point(px(prev.0), px(prev.1)));
        rim_pb.curve_to(point(px(mid_x), px(mid_y)), point(px(prev.0), px(prev.1)));
        prev = curr;
    }

    let (xn, yn) = sample(N - 1);
    fill_pb.line_to(point(px(xn), px(yn)));
    fill_pb.line_to(point(px(xn), px(base_y + 1.5)));
    fill_pb.close();
    rim_pb.line_to(point(px(xn), px(yn)));

    (fill_pb.build().ok(), rim_pb.build().ok())
}

/// Concave ceiling per column: taller banks along the left/right edges, dipping
/// lower in the middle, with subtle organic rolling hills.
fn ridge_cap<const N: usize>(bin: usize, max_h: f32, phase: f32) -> f32 {
    let t = bin as f32 / (N - 1).max(1) as f32;
    let d = (t * 2.0 - 1.0).abs();
    let concave = d * d;
    let base = 0.38 + 0.48 * concave;
    let hill = 0.5
        + 0.28 * (t * std::f32::consts::TAU * 3.0 + phase).sin()
        + 0.14 * (t * std::f32::consts::TAU * 7.0 + phase * 2.1).cos()
        + 0.08 * (t * std::f32::consts::TAU * 13.0 + phase * 0.7).sin();
    max_h * (base + 0.14 * hill.clamp(0.0, 1.0))
}

/// Fraction [0.0, 1.0] of how full the outer ~20% edge banks are relative to their concave cap.
fn edge_fill_ratio<const N: usize>(bins: &[f32; N], max_h: f32, phase: f32) -> f32 {
    let edge_bins = (N / 5).max(1);
    let mut sum = 0.0f32;
    let mut cap_sum = 0.0f32;
    for i in 0..N {
        if i < edge_bins || i >= N - edge_bins {
            sum += bins[i].max(0.0);
            cap_sum += ridge_cap::<N>(i, max_h, phase).max(0.001);
        }
    }
    if cap_sum <= 0.0 { 1.0 } else { (sum / cap_sum).clamp(0.0, 1.0) }
}

/// Deposits a broad, soft mound of snow centered at `bin`, capped organically at `max_h`.
/// Using `edge_fill`, snow builds up the outer edges first before filling in the middle.
/// Returns `true` if any bin actually increased.
fn deposit<const N: usize>(bins: &mut [f32; N], bin: usize, amount: f32, max_h: f32, phase: f32, edge_fill: f32) -> bool {
    const KERNEL: [(isize, f32); 5] = [(-2, 0.22), (-1, 0.62), (0, 1.0), (1, 0.62), (2, 0.22)];
    let mut changed = false;
    for (offset, weight) in KERNEL {
        let idx = bin as isize + offset;
        if idx >= 0 && idx < N as isize {
            let u = idx as usize;
            let t = u as f32 / (N - 1).max(1) as f32;
            let d = (t * 2.0 - 1.0).abs();
            let gain = if d >= 0.72 {
                1.35
            } else {
                let progress = ((edge_fill - (1.0 - d) * 0.65) / 0.30).clamp(0.0, 1.0);
                0.08 + 0.92 * progress
            };
            let cap = ridge_cap::<N>(u, max_h, phase);
            let slot = &mut bins[u];
            let next = (*slot + amount * weight * gain).min(cap.max(*slot));
            if next > *slot + 0.001 {
                *slot = next;
                changed = true;
            }
        }
    }
    changed
}

/// Relaxes sharp peaks into smooth, natural powder drifts.
fn diffuse<const N: usize>(bins: &mut [f32; N], rate: f32) {
    if rate <= 0.0 {
        return;
    }
    let prev = *bins;
    for i in 0..N {
        let left = prev[i.saturating_sub(1)];
        let right = prev[(i + 1).min(N - 1)];
        let avg = (left + prev[i] * 2.0 + right) * 0.25;
        bins[i] = prev[i] + (avg - prev[i]) * rate;
    }
}

fn with_alpha(rgb: u32, alpha: f32) -> gpui::Rgba {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((rgb << 8) | a)
}

/// Isolated GPUI view owning the snowfall & shovel state so animation frames
/// and mouse moves never trigger `AppView` re-renders.
pub struct SnowView {
    state: Rc<RefCell<SnowState>>,
    active: bool,
    focused: bool,
    controls_allowed: bool,
    header_visible: bool,
    timer_running: bool,
}

impl SnowView {
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(SnowState::new())),
            active: false,
            focused: false,
            controls_allowed: false,
            header_visible: true,
            timer_running: false,
        }
    }

    /// Updates visibility / focus flags from `AppView::render` and starts or
    /// stops the self-paced animation timer accordingly.
    pub fn sync(&mut self, active: bool, focused: bool, controls_allowed: bool, header_visible: bool, cx: &mut Context<Self>) {
        let changed = self.active != active || self.focused != focused || self.controls_allowed != controls_allowed || self.header_visible != header_visible;
        self.active = active;
        self.focused = focused;
        self.controls_allowed = controls_allowed;
        self.header_visible = header_visible;

        if !active {
            let mut st = self.state.borrow_mut();
            if st.seeded {
                st.reset();
            }
            return;
        }
        if !controls_allowed && self.is_shovel_held() {
            self.throw_back(cx);
        }
        if !focused {
            self.state.borrow_mut().last_tick = None;
            return;
        }
        if changed {
            cx.notify();
        }
        self.ensure_timer(cx);
    }

    pub fn is_shovel_held(&self) -> bool {
        self.state.borrow().shovel.is_held()
    }

    /// Tosses the held shovel gently back into the bottom snowbank (e.g. on Esc).
    pub fn throw_back(&mut self, cx: &mut Context<Self>) {
        let mut st = self.state.borrow_mut();
        if st.shovel.is_held() {
            let dir = if st.shovel.facing_right { 90.0 } else { -90.0 };
            st.throw_shovel(dir, 140.0);
            drop(st);
            self.ensure_timer(cx);
            cx.notify();
        }
    }

    fn ensure_timer(&mut self, cx: &mut Context<Self>) {
        if self.timer_running || !self.active || !self.focused {
            return;
        }
        self.timer_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                let wait_ms = match this.update(cx, |view, _| {
                    if !view.active || !view.focused {
                        view.timer_running = false;
                        return None;
                    }
                    let fast = view.state.borrow().needs_fast_frames();
                    Some(if fast { ACTIVE_FRAME_MS } else { IDLE_FRAME_MS })
                }) {
                    Ok(Some(ms)) => ms,
                    _ => break,
                };
                cx.background_executor().timer(Duration::from_millis(wait_ms)).await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if !view.active || !view.focused {
                            view.timer_running = false;
                            return false;
                        }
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

/// Tactile 3D keyboard keycap matching `shortcuts.rs`.
fn keycap(label: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(22.))
        .min_w(px(24.))
        .px(px(6.))
        .rounded(px(5.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_b_2()
        .border_color(rgb(BORDER_2))
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(label)
}

/// Tactile keycap showing an actual mouse icon with the right button highlighted.
fn right_click_cap() -> gpui::Div {
    let mouse = div()
        .w(px(12.))
        .h(px(16.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(BORDER_2))
        .bg(rgb(PANEL))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(7.))
                .w_full()
                .flex()
                .border_b_1()
                .border_color(rgb(BORDER_2))
                .child(div().flex_1().border_r_1().border_color(rgb(BORDER_2)))
                .child(div().flex_1().bg(rgb(ACCENT))),
        )
        .child(div().flex_1());
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(22.))
        .px(px(6.))
        .rounded(px(5.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_b_2()
        .border_color(rgb(BORDER_2))
        .child(mouse)
}

impl Render for SnowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.active {
            return div().into_any_element();
        }

        let top_offset = if self.header_visible { super::HEADER_H } else { 0.0 };
        let state_paint = self.state.clone();
        let focused = self.focused;
        let canvas_el = div().absolute().top_0().left_0().size_full().overflow_hidden().child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    let mut st = state_paint.borrow_mut();
                    if focused {
                        st.tick(w, h);
                    } else {
                        st.shovel.viewport_w = w;
                        st.shovel.viewport_h = h;
                        st.ensure_seeded(h);
                    }
                    st.paint(window, ox, oy, w, h);
                },
            )
            .size_full(),
        );

        let interaction = if !self.controls_allowed {
            None
        } else if let Some(planted_x) = self.state.borrow().shovel.planted_x() {
            // Only the small hitbox right over the planted shovel catches clicks; the rest stays click-through.
            let dock = div()
                .id("snow-shovel-planted")
                .absolute()
                .left(px((planted_x - PLANTED_HIT_W * 0.5).max(4.0)))
                .bottom(px(2.0))
                .w(px(PLANTED_HIT_W))
                .h(px(PLANTED_HIT_H))
                .rounded(px(12.))
                .occlude()
                .cursor(CursorStyle::OpenHand)
                .tooltip(|_, cx| cx.new(|_| Tip("Pull shovel out of the snow".into())).into())
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.state.borrow_mut().shovel.dock_hovered = *hovered;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y) - top_offset);
                    this.state.borrow_mut().pull_shovel(x, y);
                    this.ensure_timer(cx);
                    cx.notify();
                }));
            Some(dock.into_any_element())
        } else if self.is_shovel_held() {
            // Tactile keycap HUD showing the actual Esc + Right-Click buttons (and clickable to throw back).
            let hud = div()
                .id("snow-shovel-hud")
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .h(px(34.))
                .rounded(px(10.))
                .bg(theme::rgba((PANEL << 8) | 0xe8))
                .border_1()
                .border_color(rgb(BORDER_2))
                .shadow_md()
                .occlude()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.throw_back(cx);
                }))
                .child(div().text_size(px(12.)).text_color(rgb(SOFT)).child("Throw back"))
                .child(right_click_cap())
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child("or"))
                .child(keycap("Esc"));

            let layer = div()
                .id("snow-shovel-active")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .cursor(CursorStyle::ClosedHand)
                .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, _| {
                    let x = f32::from(e.position.x);
                    let y = f32::from(e.position.y) - top_offset;
                    let pressing = e.pressed_button == Some(MouseButton::Left);
                    let now = Instant::now();
                    let mut st = this.state.borrow_mut();
                    let (dx, dy, dt) = match st.shovel.last_move {
                        Some((lx, ly, lt)) => (x - lx, y - ly, now.duration_since(lt).as_secs_f32().clamp(0.004, 0.08)),
                        None => (0.0, 0.0, 0.016),
                    };
                    st.shovel.cursor_x = x;
                    st.shovel.cursor_y = y;
                    st.shovel.last_move = Some((x, y, now));

                    let inst_vx = (dx / dt).clamp(-700.0, 700.0);
                    let inst_vy = (dy / dt).clamp(-600.0, 600.0);
                    st.shovel.vel_x = st.shovel.vel_x * 0.55 + inst_vx * 0.45;
                    st.shovel.vel_y = st.shovel.vel_y * 0.55 + inst_vy * 0.45;

                    if dx > 2.5 {
                        st.shovel.facing_right = true;
                    } else if dx < -2.5 {
                        st.shovel.facing_right = false;
                    }

                    // Keep the handle responsive while letting the bottom blade scoop snow.
                    st.shovel.handle_x += (x - st.shovel.handle_x) * 0.48;
                    st.shovel.handle_y += (y - st.shovel.handle_y) * 0.48;

                    let svx = st.shovel.vel_x;
                    let svy = st.shovel.vel_y;
                    if pressing {
                        st.scoop_at_blade(svx, svy, 1.0);
                    } else if dx.abs() + dy.abs() > 2.5 {
                        st.scoop_at_blade(svx, svy, 0.55);
                    }
                    // Flicking upward tosses piled snow off the steel blade.
                    if dy < -9.0 && st.shovel.blade_load > 0.15 {
                        st.fling_blade(svx, svy);
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y) - top_offset);
                    let mut st = this.state.borrow_mut();
                    st.shovel.cursor_x = x;
                    st.shovel.cursor_y = y;
                    st.shovel.handle_x = x;
                    st.shovel.handle_y = y;
                    st.shovel.last_move = Some((x, y, Instant::now()));
                    let dir = if st.shovel.facing_right { 160.0 } else { -160.0 };
                    let scooped = st.scoop_at_blade(dir, -190.0, 1.25);
                    if scooped <= 0.12 {
                        st.fling_blade(dir, -200.0);
                        st.shovel.dig_kick = 0.65;
                    }
                    drop(st);
                    cx.notify();
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    let mut st = this.state.borrow_mut();
                    let dir = if st.shovel.facing_right { 140.0 } else { -140.0 };
                    let vx = if st.shovel.vel_x.abs() > 30.0 { st.shovel.vel_x } else { dir };
                    st.fling_blade(vx, -180.0);
                    drop(st);
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    let mut st = this.state.borrow_mut();
                    let vx = st.shovel.vel_x;
                    let vy = st.shovel.vel_y.min(260.0);
                    st.throw_shovel(vx, vy);
                    drop(st);
                    this.ensure_timer(cx);
                    cx.notify();
                }))
                .child(div().absolute().left(px(18.)).bottom(px(22.)).child(hud));
            Some(layer.into_any_element())
        } else {
            None
        };

        div().absolute().top(px(top_offset)).left_0().right_0().bottom_0().children(interaction).child(canvas_el).into_any_element()
    }
}

/// Applies the one-time Winter Wonderland seasonal override on a What's new
/// launch, snapshotting the user's current theme (presets, custom palette, or
/// hidden kits) BEFORE changing anything. Returns `true` if settings changed.
pub fn apply_whats_new_override(app: &mut crate::settings::App) -> bool {
    if app.winter_promo_applied {
        return false;
    }
    app.winter_promo_applied = true;
    if app.theme == theme::WINTER_KEY {
        return true;
    }
    app.winter_prev_theme = Some(crate::settings::SavedTheme {
        key: app.theme.clone(),
        custom_theme: app.custom_theme,
    });
    app.theme = theme::WINTER_KEY.to_string();
    app.winter_snow = true;
    true
}

/// Restores the theme saved before the v1.1 seasonal override (including
/// custom palettes and hidden kits) and clears the saved snapshot.
pub fn restore_previous_theme(app: &mut crate::settings::App) -> bool {
    let Some(prev) = app.winter_prev_theme.take() else { return false };
    if prev.key == theme::CUSTOM_KEY {
        app.custom_theme = prev.custom_theme;
    }
    app.theme = prev.key;
    true
}

/// True when the v1.1 featured theme override popup is currently visible.
pub fn is_promo_open(this: &AppView) -> bool {
    !this.whats_new.is_open()
        && this.welcome.is_none()
        && this.settings.app.winter_prev_theme.is_some()
        && matches!(this.settings.app.theme.as_str(), theme::WINTER_KEY | theme::ANIME_KEY)
}

/// Cycles between the two v1.1 featured themes (Winter Wonderland ↔ Anime · Tokyo City)
/// while keeping the user's saved previous theme snapshot intact.
pub fn cycle_promo_theme(this: &mut AppView, cx: &mut Context<AppView>) {
    let next = if this.settings.app.theme == theme::WINTER_KEY { theme::ANIME_KEY } else { theme::WINTER_KEY };
    this.settings.app.theme = next.to_string();
    theme::set_theme(next, this.settings.app.animate());
    crate::settings::save(&this.settings);
    cx.notify();
}

thread_local! {
    static POPUP_SHOWN_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static POPUP_POS: std::cell::Cell<Option<(f32, f32)>> = const { std::cell::Cell::new(None) };
    static POPUP_DRAG: std::cell::Cell<Option<(f32, f32, f32, f32)>> = const { std::cell::Cell::new(None) };
}

fn reset_popup_state() {
    POPUP_SHOWN_AT.set(None);
    POPUP_POS.set(None);
    POPUP_DRAG.set(None);
}

const POPUP_IN_SECS: f32 = 0.28;
const POPUP_W: f32 = 380.0;
const POPUP_EST_H: f32 = 340.0;

fn promo_toggle(
    id: &'static str,
    label: &'static str,
    on: bool,
    enabled: bool,
    cx: &mut Context<AppView>,
    toggle: impl Fn(&mut AppView) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let active = on && enabled;
    let track = div()
        .w(px(34.))
        .h(px(20.))
        .flex_none()
        .rounded(px(99.))
        .p(px(3.))
        .bg(rgb(if active { ACCENT } else { PANEL_2 }))
        .border_1()
        .border_color(rgb(if active { ACCENT } else { BORDER_2 }))
        .flex()
        .items_center()
        .when(active, |d| d.justify_end())
        .child(div().size(px(12.)).rounded(px(99.)).bg(rgb(if active { theme::ON_ACCENT } else { MUTED })));

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .h(px(32.))
        .px(px(10.))
        .rounded(px(8.))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(PANEL_2))))
        .when(!enabled, |d| d.opacity(0.5))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| {
            if enabled {
                toggle(this);
                crate::settings::save(&this.settings);
                cx.notify();
            }
        }))
        .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(label))
        .child(track)
}

/// Centered, moveable popup shown after closing What's new in v1.1, letting
/// users try both featured themes (Winter Wonderland ↔ Anime · Tokyo City),
/// toggle their snow/village or sakura/skyline effects live, or restore their
/// previous theme in one click.
pub fn promo_popup(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    if this.whats_new.is_open() || this.welcome.is_some() {
        return None;
    }
    let is_winter_theme = this.settings.app.theme == theme::WINTER_KEY;
    let is_anime_theme = this.settings.app.theme == theme::ANIME_KEY;
    if !is_winter_theme && !is_anime_theme {
        if this.settings.app.winter_prev_theme.take().is_some() {
            crate::settings::save(&this.settings);
            reset_popup_state();
        }
        return None;
    }
    let prev = this.settings.app.winter_prev_theme.as_ref()?;
    let preview = theme::preview_of(&prev.key, &prev.custom_theme);

    let t = if animating() {
        let start = POPUP_SHOWN_AT.get().unwrap_or_else(|| {
            let now = Instant::now();
            POPUP_SHOWN_AT.set(Some(now));
            now
        });
        let raw = (start.elapsed().as_secs_f32() / POPUP_IN_SECS).clamp(0.0, 1.0);
        if raw < 1.0 && window.is_window_active() {
            window.request_animation_frame();
        }
        1.0 - (1.0 - raw).powi(3)
    } else {
        1.0
    };

    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width).max(1000.0);
    let vp_h = f32::from(vp.height).max(620.0);
    let (pos_x, pos_y) = POPUP_POS.get().unwrap_or_else(|| {
        let cx_pos = ((vp_w - POPUP_W) * 0.5).max(12.0);
        let cy_pos = ((vp_h - POPUP_EST_H) * 0.5).max(super::HEADER_H + 12.0);
        (cx_pos, cy_pos)
    });
    let clamped_x = pos_x.clamp(12.0, (vp_w - POPUP_W - 12.0).max(12.0));
    let clamped_y = pos_y.clamp(super::HEADER_H + 12.0, (vp_h - 100.0).max(super::HEADER_H + 12.0));
    let dragging = POPUP_DRAG.get().is_some();
    let slide = if dragging { 0.0 } else { 10.0 * (1.0 - t) };

    let (title_text, keep_label, page_idx, featured_name) = if is_winter_theme {
        ("Winter Wonderland is on", "Keep Winter", "1 / 2", "Winter Wonderland")
    } else {
        ("Anime · Tokyo City is on", "Keep Tokyo City", "2 / 2", "Anime · Tokyo City")
    };

    let swatch = |color: u32, size_px: f32| {
        div()
            .size(px(size_px))
            .flex_none()
            .rounded(px(99.))
            .bg(gpui::rgb(color))
            .border_1()
            .border_color(gpui::rgba(0xffffff28))
    };

    // Theme switcher bar (< Winter Wonderland / Anime · Tokyo City >)
    let arrow_btn = |id: &'static str, ic: &'static str| {
        icon_button(id, ic, 28.)
            .tooltip(|_, cx| cx.new(|_| Tip("Switch theme (← / →)".into())).into())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| cycle_promo_theme(this, cx)))
    };

    let switcher_row = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .p(px(5.))
        .rounded(px(11.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .child(arrow_btn("promo-theme-prev", "chevron-left"))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).truncate().child(featured_name))
                .child(
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(99.))
                        .bg(theme::rgba((ACCENT << 8) | 0x22))
                        .text_size(px(10.5))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(rgb(ACCENT_HOVER))
                        .child(page_idx),
                ),
        )
        .child(arrow_btn("promo-theme-next", "chevron-right"));

    // Live ambient effect toggles for the currently previewed theme
    let can_animate = this.settings.app.animate();
    let effects_box = if is_winter_theme {
        div()
            .p(px(4.))
            .rounded(px(11.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(promo_toggle("promo-winter-snow", "Snowfall", this.settings.app.winter_snow, can_animate, cx, |t| {
                t.settings.app.winter_snow = !t.settings.app.winter_snow;
            }))
            .child(promo_toggle("promo-winter-village", "Winter village", this.settings.app.winter_village, true, cx, |t| {
                t.settings.app.winter_village = !t.settings.app.winter_village;
            }))
    } else {
        div()
            .p(px(4.))
            .rounded(px(11.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(promo_toggle("promo-anime-sakura", "Falling sakura", this.settings.app.anime_sakura, can_animate, cx, |t| {
                t.settings.app.anime_sakura = !t.settings.app.anime_sakura;
            }))
            .child(promo_toggle("promo-anime-skyline", "Tokyo skyline", this.settings.app.anime_skyline, true, cx, |t| {
                t.settings.app.anime_skyline = !t.settings.app.anime_skyline;
            }))
    };

    let old_card = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(11.))
        .bg(gpui::rgb(preview.panel))
        .border_1()
        .border_color(gpui::rgb(preview.border))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(swatch(preview.bg, 12.))
                .child(swatch(preview.accent, 14.))
                .child(swatch(preview.text, 10.)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(div().text_size(px(10.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(gpui::rgb(preview.text)).opacity(0.62).child("Previous theme"))
                .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::BOLD).text_color(gpui::rgb(preview.text)).truncate().child(preview.name)),
        )
        .child(
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(99.))
                .bg(gpui::rgba((preview.accent << 8) | 0x26))
                .text_size(px(10.5))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(gpui::rgb(preview.accent))
                .child("Saved"),
        );

    let restore_btn = button("winter-promo-restore", SharedString::from(format!("Back to {}", preview.name)))
        .flex_1()
        .h(px(34.))
        .text_size(px(13.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, _, cx| {
            if restore_previous_theme(&mut this.settings.app) {
                crate::settings::save(&this.settings);
                reset_popup_state();
                cx.notify();
            }
        }));

    let keep_btn = primary("winter-promo-keep", keep_label)
        .h(px(34.))
        .px(px(14.))
        .text_size(px(13.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, _, cx| {
            this.settings.app.winter_prev_theme = None;
            crate::settings::save(&this.settings);
            reset_popup_state();
            cx.notify();
        }));

    // Subtle top drag handle covering the header bar so the user can move the popup anywhere.
    let drag_header = div()
        .id("promo-drag-handle")
        .flex()
        .flex_col()
        .gap(px(10.))
        .cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let gx = f32::from(e.position.x);
                let gy = f32::from(e.position.y);
                POPUP_DRAG.set(Some((gx, gy, clamped_x, clamped_y)));
                cx.notify();
            }),
        )
        .child(div().flex().justify_center().child(div().w(px(36.)).h(px(4.)).rounded(px(99.)).bg(rgb(BORDER_2))))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(11.))
                .child(
                    div()
                        .size(px(34.))
                        .flex_none()
                        .rounded(px(10.))
                        .bg(theme::rgba((ACCENT << 8) | 0x22))
                        .border_1()
                        .border_color(theme::rgba((ACCENT << 8) | 0x45))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(if is_winter_theme { "snowflake" } else { "blossom" }, 19., rgb(ACCENT_HOVER))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(title_text))
                        .child(div().text_size(px(12.)).line_height(px(16.)).text_color(rgb(SOFT)).child("Use ← / → to switch featured themes, drag to move, or restore your old look.")),
                )
                .child(
                    icon_button("winter-promo-close", "x", 26.)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.app.winter_prev_theme = None;
                            crate::settings::save(&this.settings);
                            reset_popup_state();
                            cx.notify();
                        })),
                ),
        );

    let card = div()
        .id("winter-promo-popup")
        .absolute()
        .left(px(clamped_x))
        .top(px(clamped_y + slide))
        .w(px(POPUP_W))
        .p(px(16.))
        .pt(px(10.))
        .rounded(px(16.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .opacity(t)
        .occlude()
        .flex()
        .flex_col()
        .gap(px(11.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(drag_header)
        .child(switcher_row)
        .child(effects_box)
        .child(old_card)
        .child(div().flex().items_center().gap(px(8.)).child(restore_btn).child(keep_btn))
        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child("Change these anytime in Settings → App → Look."));

    if dragging {
        let overlay = div()
            .id("promo-drag-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .cursor(CursorStyle::ClosedHand)
            .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| {
                let drag = POPUP_DRAG.get();
                if let Some((gx, gy, sx, sy)) = drag {
                    let nx = (sx + (f32::from(e.position.x) - gx)).clamp(12.0, (vp_w - POPUP_W - 12.0).max(12.0));
                    let ny = (sy + (f32::from(e.position.y) - gy)).clamp(super::HEADER_H + 12.0, (vp_h - 100.0).max(super::HEADER_H + 12.0));
                    POPUP_POS.set(Some((nx, ny)));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    POPUP_DRAG.set(None);
                    cx.notify();
                }),
            )
            .child(card);
        Some(overlay.into_any_element())
    } else {
        Some(card.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snow_accumulates_smoothly_and_caps() {
        let mut st = SnowState::new();
        st.ensure_seeded(720.0);
        assert_eq!(st.flakes.len(), MAX_FLAKES);

        let before: f32 = st.drift.iter().sum();
        for _ in 0..400 {
            st.step(0.05, 1280.0, 720.0);
        }
        let after: f32 = st.drift.iter().sum();
        assert!(after > before, "snow drift should accumulate over time ({before} -> {after})");
        assert!(st.drift.iter().all(|&h| h <= MAX_DRIFT_H + 0.001), "drift exceeded max height");
    }

    #[test]
    fn ridge_cap_creates_natural_variation() {
        let min_c = (0..DRIFT_BINS).map(|i| ridge_cap::<DRIFT_BINS>(i, MAX_DRIFT_H, 0.2)).fold(f32::MAX, f32::min);
        let max_c = (0..DRIFT_BINS).map(|i| ridge_cap::<DRIFT_BINS>(i, MAX_DRIFT_H, 0.2)).fold(f32::MIN, f32::max);
        assert!(max_c <= MAX_DRIFT_H + 0.001);
        assert!(max_c - min_c > 1.0, "ridge cap should produce gentle rolling hills");
        let left_cap = ridge_cap::<DRIFT_BINS>(0, MAX_DRIFT_H, 0.2);
        let right_cap = ridge_cap::<DRIFT_BINS>(DRIFT_BINS - 1, MAX_DRIFT_H, 0.2);
        let mid_cap = ridge_cap::<DRIFT_BINS>(DRIFT_BINS / 2, MAX_DRIFT_H, 0.2);
        assert!(left_cap > mid_cap && right_cap > mid_cap, "concave cap should be taller at edges ({left_cap}, {right_cap}) than center ({mid_cap})");
    }

    #[test]
    fn concave_snow_fills_edges_before_middle() {
        let mut st = SnowState::new();
        st.ensure_seeded(720.0);
        st.drift.fill(0.0);

        for _ in 0..80 {
            st.step(0.05, 1280.0, 720.0);
        }
        let edge_avg = (st.drift[0..8].iter().sum::<f32>() + st.drift[DRIFT_BINS - 8..DRIFT_BINS].iter().sum::<f32>()) / 16.0;
        let mid_avg = st.drift[DRIFT_BINS / 2 - 4..DRIFT_BINS / 2 + 4].iter().sum::<f32>() / 8.0;
        assert!(edge_avg > mid_avg * 2.0, "edges should fill up well ahead of the middle (edge={edge_avg}, mid={mid_avg})");

        // Once the edges are banked, snow continues filling in the middle.
        for i in 0..DRIFT_BINS {
            let t = i as f32 / (DRIFT_BINS - 1) as f32;
            let d = (t * 2.0 - 1.0).abs();
            if d >= 0.6 {
                st.drift[i] = ridge_cap::<DRIFT_BINS>(i, MAX_DRIFT_H, 0.2);
            }
        }
        let mid_before = st.drift[DRIFT_BINS / 2 - 4..DRIFT_BINS / 2 + 4].iter().sum::<f32>() / 8.0;
        for _ in 0..500 {
            st.step(0.05, 1280.0, 720.0);
        }
        let mid_after = st.drift[DRIFT_BINS / 2 - 4..DRIFT_BINS / 2 + 4].iter().sum::<f32>() / 8.0;
        assert!(mid_after > mid_before + 1.0, "middle should fill in once edges are banked ({mid_before} -> {mid_after})");
    }

    #[test]
    fn diffusion_smooths_spikes() {
        let mut bins = [0.0f32; 16];
        bins[8] = 10.0;
        diffuse(&mut bins, 0.25);
        assert!(bins[8] < 10.0);
        assert!(bins[7] > 0.0 && bins[9] > 0.0);
    }

    #[test]
    fn reset_clears_state() {
        let mut st = SnowState::new();
        st.ensure_seeded(720.0);
        st.step(0.05, 1280.0, 720.0);
        st.reset();
        assert!(!st.seeded);
        assert!(st.flakes.is_empty());
        assert_eq!(st.drift.iter().sum::<f32>(), 0.0);
    }

    #[test]
    fn whats_new_override_preserves_custom_and_hidden_themes() {
        let mut app = crate::settings::App::default();
        let custom = [0x111111; 15];
        app.theme = theme::CUSTOM_KEY.into();
        app.custom_theme = custom;

        assert!(apply_whats_new_override(&mut app));
        assert_eq!(app.theme, theme::WINTER_KEY);
        assert!(app.winter_snow);
        assert!(app.winter_promo_applied);
        assert_eq!(app.winter_prev_theme.as_ref().map(|p| p.key.as_str()), Some("custom"));
        assert_eq!(app.winter_prev_theme.as_ref().map(|p| p.custom_theme), Some(custom));
        assert!(!apply_whats_new_override(&mut app));

        app.custom_theme = [0x222222; 15];
        assert!(restore_previous_theme(&mut app));
        assert_eq!(app.theme, theme::CUSTOM_KEY);
        assert_eq!(app.custom_theme, custom);
        assert!(app.winter_prev_theme.is_none());

        let mut kit_app = crate::settings::App::default();
        kit_app.theme = "kit-1".into();
        assert!(apply_whats_new_override(&mut kit_app));
        assert_eq!(kit_app.theme, theme::WINTER_KEY);
        let preview = theme::preview_of(&kit_app.winter_prev_theme.as_ref().unwrap().key, &kit_app.custom_theme);
        assert_eq!(preview.name, "Dragon Kit");
        assert!(restore_previous_theme(&mut kit_app));
        assert_eq!(kit_app.theme, "kit-1");

        let mut winter_app = crate::settings::App::default();
        winter_app.theme = theme::WINTER_KEY.into();
        assert!(apply_whats_new_override(&mut winter_app));
        assert!(winter_app.winter_prev_theme.is_none());
        assert!(winter_app.winter_promo_applied);
    }

    #[test]
    fn switching_between_featured_themes_keeps_saved_previous() {
        let mut app = crate::settings::App::default();
        app.theme = "dracula".into();
        assert!(apply_whats_new_override(&mut app));
        assert_eq!(app.theme, theme::WINTER_KEY);
        assert_eq!(app.winter_prev_theme.as_ref().map(|p| p.key.as_str()), Some("dracula"));

        // Switch from Winter Wonderland to Anime · Tokyo City while popup is open.
        app.theme = theme::ANIME_KEY.into();
        assert!(restore_previous_theme(&mut app));
        assert_eq!(app.theme, "dracula");
        assert!(app.winter_prev_theme.is_none());
    }

    #[test]
    fn shovel_pulls_scoops_at_blade_and_throws_back_into_snow() {
        let mut st = SnowState::new();
        st.shovel.viewport_w = 1280.0;
        st.shovel.viewport_h = 720.0;
        st.ensure_seeded(720.0);
        for bin in &mut st.drift {
            *bin = 10.0;
        }
        // Starts planted in the snow.
        assert!(st.shovel.planted_x().is_some());

        // Pull out of the snow -> switches to Held and kicks up a snow puff.
        st.pull_shovel(64.0, 690.0);
        assert!(st.shovel.is_held());
        assert!(!st.chunks.is_empty());

        // Move handle so the bottom blade (handle_y + 33) dips into the bottom snowbank.
        st.shovel.handle_x = 640.0;
        st.shovel.handle_y = 682.0; // blade_y = 715 -> inside the 10px snowbank!
        st.shovel.facing_right = true;
        let before: f32 = st.drift.iter().sum();
        let removed = st.scoop_at_blade(220.0, -120.0, 1.0);
        let after: f32 = st.drift.iter().sum();
        assert!(removed > 1.0, "blade should carve snow from the bottom bank");
        assert!(after < before);
        assert!(st.shovel.blade_load > 0.0);

        // Throw the shovel toward the right side of the window -> arcs and plants in the snow!
        st.shovel.handle_x = 640.0;
        st.shovel.handle_y = 400.0;
        st.throw_shovel(260.0, -120.0);
        assert!(matches!(st.shovel.mode, ShovelMode::Thrown { .. }));

        for _ in 0..100 {
            st.step(0.03, 1280.0, 720.0);
        }
        let landed_x = st.shovel.planted_x().expect("thrown shovel should land and plant in the bottom snow");
        assert!(landed_x > 640.0, "shovel thrown right should plant to the right ({landed_x})");
        assert!(st.chunks.is_empty(), "flying snow chunks should expire cleanly");
    }
}
