//! Lightweight animated falling sakura petals, accumulating bottom petal drift,
//! and an interactive pixel-art Sakura Folding Fan (*Sensu*) for the Anime ·
//! Tokyo City theme.
//!
//! Architecture for low CPU usage:
//! - Runs inside its own isolated `Entity<SakuraView>` so animation ticks and
//!   fan mouse moves never re-layout or re-render `AppView`.
//! - Self-paced adaptive timer: ~30 FPS for gentle falling petals, ~60 FPS only
//!   while actively waving the fan or while gust petals/wisps are in flight,
//!   and 0% CPU when unfocused, disabled, or in Performance mode.
//! - When docked, only the small fan hitbox catches clicks; the rest of the
//!   window stays completely click-through.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui::{
    bounds, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, rgba, size, Context, Corners, CursorStyle, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Path,
    PathBuilder, Pixels, RenderImage, Window,
};

use super::theme::{self, rgb, ACCENT, BORDER_2, MUTED, PANEL, PANEL_2, SOFT, TEXT};
use super::Tip;

/// Number of live falling notched sakura petals (airy across 3 depth layers).
const MAX_PETALS: usize = 38;
/// Maximum number of swirling petals launched off the bottom drift / fan bursts.
const MAX_GUST_PETALS: usize = 96;
/// Maximum number of translucent curving breeze wisps trailing fast fan waves.
const MAX_WISPS: usize = 18;
/// Horizontal resolution of the bottom petal drift heightfield.
const DRIFT_BINS: usize = 64;
/// Maximum height (logical px) of the bottom petal drift so it never hides controls.
const MAX_DRIFT_H: f32 = 14.0;
/// Gentle fade-in duration when entering the Anime · Tokyo City theme.
const FADE_IN_SECS: f32 = 0.6;
/// Idle cadence (~30 FPS) vs interactive waving/gust cadence (~60 FPS).
const IDLE_FRAME_MS: u64 = 33;
const ACTIVE_FRAME_MS: u64 = 16;
/// Passive drift mesh rebuild throttle (ms); gust lifts rebuild immediately.
const PASSIVE_MESH_MS: u128 = 120;
/// Hitbox size around the docked folding fan in the bottom petal rim.
const DOCK_HIT_W: f32 = 46.0;
const DOCK_HIT_H: f32 = 46.0;
const DEFAULT_DOCKED_X: f32 = 64.0;

const PETAL_SHADES: [u32; 4] = [0xff8fbd, 0xffb7d5, 0xffd2e6, 0xffe2ef];

#[derive(Clone, Copy)]
struct Petal {
    /// Horizontal position normalized in [0.0, 1.0].
    x: f32,
    /// Vertical position in logical px.
    y: f32,
    /// Depth layer in [0.35, 1.0] (controls speed, size, opacity).
    z: f32,
    /// Sway oscillation phase (radians).
    phase: f32,
    /// Sway frequency multiplier.
    freq: f32,
    /// Sway amplitude in logical px.
    sway: f32,
    /// Slight individual fall speed multiplier.
    speed: f32,
    /// Current 2D rotation (radians).
    angle: f32,
    /// Rotation velocity (radians/s).
    spin: f32,
    /// 3D flutter phase controlling width foreshortening.
    tumble: f32,
    /// 3D flutter speed (radians/s).
    tumble_speed: f32,
    /// Damped gust velocity impulse imparted by waving the folding fan.
    vx_imp: f32,
    vy_imp: f32,
    /// RGB hex shade.
    shade: u32,
}

#[derive(Clone, Copy)]
struct GustPetal {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    angle: f32,
    spin: f32,
    tumble: f32,
    tumble_speed: f32,
    life: f32,
    max_life: f32,
    shade: u32,
}

#[derive(Clone, Copy)]
struct WindWisp {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    bend: f32,
    life: f32,
    max_life: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FanMode {
    /// Resting tucked inside the bottom petal drift at `x`.
    Docked { x: f32 },
    /// Held by the user: waving sweeps petals into a hanafubuki swirl.
    Held,
    /// Tossed gently back down under gravity until it lands in the bottom drift.
    Tossed { x: f32, y: f32, vx: f32, vy: f32, facing_right: bool },
}

struct FanState {
    mode: FanMode,
    dock_hovered: bool,
    handle_x: f32,
    handle_y: f32,
    cursor_x: f32,
    cursor_y: f32,
    vel_x: f32,
    vel_y: f32,
    last_move: Option<(f32, f32, Instant)>,
    facing_right: bool,
    /// Brief wave flick recoil when pushing a gust.
    wave_kick: f32,
    viewport_w: f32,
    viewport_h: f32,
}

impl Default for FanState {
    fn default() -> Self {
        Self {
            mode: FanMode::Docked { x: DEFAULT_DOCKED_X },
            dock_hovered: false,
            handle_x: DEFAULT_DOCKED_X,
            handle_y: 0.0,
            cursor_x: DEFAULT_DOCKED_X,
            cursor_y: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            last_move: None,
            facing_right: true,
            wave_kick: 0.0,
            viewport_w: 1280.0,
            viewport_h: 720.0,
        }
    }
}

impl FanState {
    fn fan_tip(&self) -> (f32, f32) {
        let dx = if self.facing_right { 20.0 } else { -20.0 };
        let dy = -6.0 + self.wave_kick * 5.0;
        (self.handle_x + dx, self.handle_y + dy)
    }

    fn docked_x(&self) -> Option<f32> {
        match self.mode {
            FanMode::Docked { x } => Some(x.clamp(32.0, (self.viewport_w - 32.0).max(32.0))),
            _ => None,
        }
    }

    fn is_held(&self) -> bool {
        matches!(self.mode, FanMode::Held)
    }

    fn is_moving(&self) -> bool {
        matches!(self.mode, FanMode::Held | FanMode::Tossed { .. })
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

struct SakuraState {
    petals: Vec<Petal>,
    gust_petals: Vec<GustPetal>,
    wisps: Vec<WindWisp>,
    drift: [f32; DRIFT_BINS],
    fan: FanState,
    mesh: DriftMeshCache,
    settle_timer: f32,
    last_tick: Option<Instant>,
    elapsed: f32,
    fade_in: f32,
    rng: Rng,
    seeded: bool,
}

impl SakuraState {
    fn new() -> Self {
        Self {
            petals: Vec::with_capacity(MAX_PETALS),
            gust_petals: Vec::with_capacity(MAX_GUST_PETALS),
            wisps: Vec::with_capacity(MAX_WISPS),
            drift: [0.0; DRIFT_BINS],
            fan: FanState::default(),
            mesh: DriftMeshCache::default(),
            settle_timer: 0.0,
            last_tick: None,
            elapsed: 0.0,
            fade_in: 0.0,
            rng: Rng(0x2026_1219),
            seeded: false,
        }
    }

    fn reset(&mut self) {
        self.petals.clear();
        self.gust_petals.clear();
        self.wisps.clear();
        self.drift.fill(0.0);
        self.fan = FanState::default();
        self.mesh = DriftMeshCache::default();
        self.settle_timer = 0.0;
        self.last_tick = None;
        self.elapsed = 0.0;
        self.fade_in = 0.0;
        self.seeded = false;
    }

    fn needs_fast_frames(&self) -> bool {
        self.fan.is_moving() || !self.gust_petals.is_empty() || !self.wisps.is_empty() || self.fade_in < 1.0
    }

    fn spawn_petal(&mut self, random_y: bool, h: f32) -> Petal {
        let z = self.rng.range(0.35, 1.0);
        let y = if random_y { self.rng.range(-20.0, h.max(200.0)) } else { self.rng.range(-22.0, -6.0) };
        let shade = PETAL_SHADES[(self.rng.next_u32() as usize) % PETAL_SHADES.len()];
        let spin_dir = if self.rng.unit() < 0.5 { -1.0 } else { 1.0 };
        Petal {
            x: self.rng.unit(),
            y,
            z,
            phase: self.rng.range(0.0, std::f32::consts::TAU),
            freq: self.rng.range(0.65, 1.35),
            sway: self.rng.range(16.0, 34.0) * z,
            speed: self.rng.range(0.82, 1.24),
            angle: self.rng.range(0.0, std::f32::consts::TAU),
            spin: spin_dir * self.rng.range(0.45, 1.35),
            tumble: self.rng.range(0.0, std::f32::consts::TAU),
            tumble_speed: self.rng.range(0.9, 2.2),
            vx_imp: 0.0,
            vy_imp: 0.0,
            shade,
        }
    }

    fn ensure_seeded(&mut self, h: f32) {
        if self.seeded {
            return;
        }
        self.petals.clear();
        for _ in 0..MAX_PETALS {
            let p = self.spawn_petal(true, h);
            self.petals.push(p);
        }
        // Start with a sleek, gently undulating sakura petal rim along the bottom edge.
        for i in 0..DRIFT_BINS {
            let t = i as f32 / (DRIFT_BINS - 1) as f32;
            let wave = (t * std::f32::consts::TAU * 2.5 + 0.5).sin() * 1.1
                + (t * std::f32::consts::TAU * 5.5 + 1.2).cos() * 0.55
                + (t * std::f32::consts::TAU * 10.0).sin() * 0.25;
            self.drift[i] = (4.8 + wave).max(2.0);
        }
        self.mesh.dirty = true;
        self.mesh.urgent = true;
        self.seeded = true;
    }

    fn pick_up_fan(&mut self, x: f32, y: f32) {
        let dx = self.fan.docked_x().unwrap_or(x);
        let h = self.fan.viewport_h.max(100.0);
        self.fan.mode = FanMode::Held;
        self.fan.dock_hovered = false;
        self.fan.cursor_x = x;
        self.fan.cursor_y = y;
        self.fan.handle_x = x;
        self.fan.handle_y = y;
        self.fan.vel_x = 0.0;
        self.fan.vel_y = 0.0;
        self.fan.last_move = Some((x, y, Instant::now()));
        self.fan.wave_kick = 0.7;
        // Delicate opening puff of blossoms as the fan lifts off the petal rim.
        self.spawn_gust_petals(dx, h - 10.0, 40.0, -170.0, 8);
        self.spawn_wisp(dx, h - 18.0, 56.0, -28.0);
    }

    fn toss_fan(&mut self, vx: f32, vy: f32) {
        if !self.fan.is_held() {
            return;
        }
        let (tx, ty) = self.fan.fan_tip();
        // Flourish gust as the fan is released.
        self.spawn_gust_petals(tx, ty, vx * 0.6, vy.min(-110.0), 10);
        self.fan.mode = FanMode::Tossed {
            x: tx,
            y: ty.max(20.0),
            vx: vx.clamp(-520.0, 520.0),
            vy: vy.clamp(-360.0, 420.0),
            facing_right: self.fan.facing_right,
        };
        self.fan.last_move = None;
        self.fan.vel_x = 0.0;
        self.fan.vel_y = 0.0;
    }

    /// Generates a *hanafubuki* breeze wake around the fan tip:
    /// - Swirls all nearby falling petals with tangential + directional wind impulses
    /// - Lifts settled petals from the bottom drift when waving low (or on click burst)
    /// - Spawns translucent breeze wisps trailing the fan motion
    fn wave_gust(&mut self, vx: f32, vy: f32, strength: f32, burst: bool) -> f32 {
        let w = self.fan.viewport_w.max(100.0);
        let h = self.fan.viewport_h.max(100.0);
        self.ensure_seeded(h);

        let (tx, ty) = self.fan.fan_tip();
        let radius = if burst { 260.0 } else { 210.0 };
        let radius_sq = radius * radius;
        let wind_x = if vx.abs() > 24.0 {
            vx.clamp(-540.0, 540.0)
        } else if self.fan.facing_right {
            165.0
        } else {
            -165.0
        };
        let wind_y = if burst { vy.clamp(-320.0, -90.0) } else { vy.clamp(-240.0, 140.0) };

        // 1. Swirl nearby falling petals (tangential vortex + directional push).
        for p in &mut self.petals {
            let px_x = p.x * w;
            let dx = px_x - tx;
            let dy = p.y - ty;
            let dist_sq = dx * dx + dy * dy;
            if dist_sq < radius_sq {
                let dist = dist_sq.sqrt().max(12.0);
                let falloff = (1.0 - dist / radius) * strength;
                let nx = dx / dist;
                let ny = dy / dist;
                // Tangential swirl vector around the fan tip.
                let swirl_sign = if wind_x >= 0.0 { 1.0 } else { -1.0 };
                let sx = -ny * swirl_sign * 135.0;
                let sy = nx * swirl_sign * 95.0;
                p.vx_imp = (p.vx_imp + (wind_x * 0.42 + sx) * falloff).clamp(-360.0, 360.0);
                p.vy_imp = (p.vy_imp + (wind_y * 0.34 + sy - 55.0) * falloff).clamp(-260.0, 200.0);
                p.spin += swirl_sign * 2.4 * falloff;
            }
        }

        // 2. Emit delicate curving breeze streak.
        if burst || strength > 0.42 {
            let len_x = (wind_x * 0.22).clamp(-88.0, 88.0);
            let len_y = (wind_y * 0.16 - 16.0).clamp(-56.0, 24.0);
            self.spawn_wisp(tx, ty, len_x, len_y);
        }

        // 3. Lift settled petals off the bottom drift when sweeping low or clicking.
        let mut lifted_total = 0.0f32;
        if burst || ty >= h - 140.0 {
            let center_bin = ((tx / w).clamp(0.0, 1.0) * (DRIFT_BINS - 1) as f32).round() as isize;
            let radius_bins = if burst { 7 } else { 4 };
            let lift_scale = if burst { 2.8 } else { 2.0 * strength };

            for offset in -radius_bins..=radius_bins {
                let idx = center_bin + offset;
                if idx < 0 || idx >= DRIFT_BINS as isize {
                    continue;
                }
                let u = idx as usize;
                let falloff = 1.0 - (offset.abs() as f32 / (radius_bins as f32 + 0.5)).powi(2);
                let cut = (lift_scale * falloff).max(0.0);
                let before = self.drift[u];
                let after = (before - cut).max(0.8);
                let removed = before - after;
                self.drift[u] = after;
                lifted_total += removed;
            }

            if lifted_total > 0.12 {
                self.settle_timer = self.settle_timer.max(1.2);
                self.mesh.dirty = true;
                self.mesh.urgent = true;
            }

            let count = if burst {
                ((10.0 + lifted_total * 0.8).round() as usize).clamp(8, 16)
            } else {
                ((lifted_total * 0.9 + 2.0).round() as usize).clamp(3, 12)
            };
            let spawn_y = if burst { ty.min(h - 14.0) } else { h - 6.0 };
            self.spawn_gust_petals(tx, spawn_y, wind_x * 0.75, wind_y.min(-120.0), count);
        } else if strength > 0.55 {
            self.spawn_gust_petals(tx, ty, wind_x * 0.7, wind_y - 45.0, 2);
        }

        self.fan.wave_kick = (self.fan.wave_kick + 0.5 * strength).min(1.0);
        lifted_total
    }

    fn spawn_gust_petals(&mut self, x: f32, y: f32, vx: f32, vy: f32, count: usize) {
        for _ in 0..count {
            if self.gust_petals.len() >= MAX_GUST_PETALS {
                self.gust_petals.swap_remove(0);
            }
            let shade = PETAL_SHADES[(self.rng.next_u32() as usize) % PETAL_SHADES.len()];
            let spin_dir = if self.rng.unit() < 0.5 { -1.0 } else { 1.0 };
            self.gust_petals.push(GustPetal {
                x: x + self.rng.range(-22.0, 22.0),
                y: y + self.rng.range(-10.0, 6.0),
                vx: vx * self.rng.range(0.45, 1.25) + self.rng.range(-110.0, 110.0),
                vy: vy * self.rng.range(0.65, 1.25) - self.rng.range(90.0, 210.0),
                size: self.rng.range(4.4, 8.6),
                angle: self.rng.range(0.0, std::f32::consts::TAU),
                spin: spin_dir * self.rng.range(2.2, 6.0),
                tumble: self.rng.range(0.0, std::f32::consts::TAU),
                tumble_speed: self.rng.range(2.2, 5.2),
                life: 0.0,
                max_life: self.rng.range(1.3, 2.5),
                shade,
            });
        }
    }

    fn spawn_wisp(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        if self.wisps.len() >= MAX_WISPS {
            self.wisps.swap_remove(0);
        }
        let bend = self.rng.range(-22.0, 22.0);
        self.wisps.push(WindWisp { x, y, dx, dy, bend, life: 0.0, max_life: self.rng.range(0.24, 0.38) });
    }

    fn step(&mut self, dt: f32, w: f32, h: f32) {
        let w = w.max(100.0);
        let h = h.max(100.0);
        self.fan.viewport_w = w;
        self.fan.viewport_h = h;
        self.ensure_seeded(h);

        self.elapsed += dt;
        self.fade_in = (self.fade_in + dt / FADE_IN_SECS).min(1.0);

        // Gentle diagonal Tokyo evening breeze (drifting right-to-left).
        let breeze = -16.0 + (self.elapsed * 0.25).sin() * 9.0 + (self.elapsed * 0.11).cos() * 5.0;
        let imp_decay = (1.0 - dt * 2.4).max(0.0);

        let mut deposited = false;
        for idx in 0..self.petals.len() {
            let mut p = self.petals[idx];
            let vy = (24.0 + 38.0 * p.z) * p.speed + p.vy_imp;
            let sway_vx = (self.elapsed * p.freq + p.phase).cos() * p.sway;
            let vx = (breeze * p.z + sway_vx + p.vx_imp) / w;

            p.x += vx * dt;
            if p.x < -0.04 {
                p.x += 1.08;
            } else if p.x > 1.04 {
                p.x -= 1.08;
            }
            p.y += vy * dt;
            p.angle += p.spin * dt;
            p.tumble += p.tumble_speed * dt;
            p.vx_imp *= imp_decay;
            p.vy_imp *= imp_decay;
            // Relax excess spin boosted by a fan gust back to gentle flutter.
            p.spin *= (1.0 - dt * 0.35).max(0.85);

            // Deposit onto the bottom petal drift heightfield.
            let x_clamped = p.x.clamp(0.0, 1.0);
            let bin = ((x_clamped * (DRIFT_BINS as f32 - 1.0)).round() as usize).min(DRIFT_BINS - 1);
            let surface_y = h - self.drift[bin];
            if p.y >= surface_y {
                if deposit(&mut self.drift, bin, 0.32 * (0.55 + 0.65 * p.z), MAX_DRIFT_H) {
                    deposited = true;
                }
                self.petals[idx] = self.spawn_petal(false, h);
            } else {
                self.petals[idx] = p;
            }
        }

        if deposited {
            self.settle_timer = self.settle_timer.max(1.2);
            self.mesh.dirty = true;
        }

        if self.settle_timer > 0.0 {
            self.settle_timer = (self.settle_timer - dt).max(0.0);
            diffuse(&mut self.drift, (dt * 6.0).min(0.28));
            self.mesh.dirty = true;
        }

        // Smooth handle weight & wave recoil decay.
        if self.fan.is_held() {
            let follow = (dt * 24.0).min(1.0);
            self.fan.handle_x += (self.fan.cursor_x - self.fan.handle_x) * follow;
            self.fan.handle_y += (self.fan.cursor_y - self.fan.handle_y) * follow;
            let decay = (1.0 - dt * 10.0).max(0.0);
            self.fan.vel_x *= decay;
            self.fan.vel_y *= decay;
        }
        self.fan.wave_kick *= (1.0 - dt * 7.5).max(0.0);
        if self.fan.wave_kick.abs() < 0.01 {
            self.fan.wave_kick = 0.0;
        }

        // Step tossed fan until it settles cleanly back into the bottom petal rim.
        if let FanMode::Tossed { mut x, mut y, mut vx, mut vy, facing_right } = self.fan.mode {
            vy += 900.0 * dt;
            vx *= (1.0 - 0.7 * dt).max(0.0);
            x += vx * dt;
            y += vy * dt;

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
                self.fan.mode = FanMode::Docked { x: x.clamp(32.0, (w - 32.0).max(32.0)) };
                self.spawn_gust_petals(x, h - 8.0, vx * 0.25, -130.0, 7);
                self.mesh.dirty = true;
                self.mesh.urgent = true;
            } else {
                self.fan.mode = FanMode::Tossed { x, y, vx, vy, facing_right };
            }
        }

        // Step buoyant swirling gust petals.
        let mut i = 0;
        while i < self.gust_petals.len() {
            let g = &mut self.gust_petals[i];
            g.life += dt;
            // Light airy gravity + evening breeze + drag so blossoms float gracefully.
            g.vy += 110.0 * dt;
            g.vx += (breeze * 0.35 + (self.elapsed * 3.2 + g.tumble).sin() * 28.0) * dt;
            let drag = (1.0 - 1.45 * dt).max(0.0);
            g.vx *= drag;
            g.vy *= (1.0 - 0.55 * dt).max(0.0);
            g.x += g.vx * dt;
            g.y += g.vy * dt;
            g.angle += g.spin * dt;
            g.tumble += g.tumble_speed * dt;
            if g.life >= g.max_life || g.y > h + 24.0 || g.x < -36.0 || g.x > w + 36.0 {
                self.gust_petals.swap_remove(i);
            } else {
                i += 1;
            }
        }

        // Step translucent breeze wisps.
        let mut j = 0;
        while j < self.wisps.len() {
            let wi = &mut self.wisps[j];
            wi.life += dt;
            wi.x += wi.dx * 0.25 * dt;
            wi.y += wi.dy * 0.25 * dt;
            if wi.life >= wi.max_life {
                self.wisps.swap_remove(j);
            } else {
                j += 1;
            }
        }
    }

    fn tick(&mut self, w: f32, h: f32) {
        let now = Instant::now();
        let dt = self.last_tick.map(|t| now.duration_since(t).as_secs_f32().clamp(0.0, 0.05)).unwrap_or(0.016);
        self.last_tick = Some(now);
        self.step(dt, w, h);
    }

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
        let (fill_path, rim_path) = build_drift_paths(&self.drift, origin_x, base_y, width);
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
        if alpha_scale <= 0.01 {
            return;
        }
        self.ensure_drift_mesh(origin_x, base_y, w);

        // 1. Falling notched sakura petals (depth-layered from pre-rasterized sprite atlas).
        let atlas = petal_atlas();
        for p in &self.petals {
            let cx = origin_x + p.x * w;
            let cy = origin_y + p.y;
            if cy < origin_y - 24.0 || cy > base_y + 8.0 {
                continue;
            }
            let sz = 4.2 + 4.4 * p.z;
            let a = (0.34 + 0.56 * p.z) * alpha_scale;
            if a <= 0.02 {
                continue;
            }
            let scale_x = 0.42 + 0.58 * p.tumble.cos().abs();
            paint_petal_sprite(window, atlas, cx, cy, sz, scale_x, p.angle, p.shade, a);
        }

        // 2. If docked, paint the folding fan behind the front petal drift rim.
        if let Some(docked_x) = self.fan.docked_x() {
            let px_sz = 2.4;
            let sprite_w = 16.0 * px_sz;
            let lift = if self.fan.dock_hovered { 4.0 } else { 0.0 };
            let sx = origin_x + docked_x - sprite_w * 0.5;
            let sy = base_y - sprite_w + 6.5 - lift;
            if self.fan.dock_hovered {
                window.paint_quad(
                    fill(
                        bounds(point(px(sx - 5.0), px(sy - 4.0)), size(px(sprite_w + 10.0), px(sprite_w + 2.0))),
                        with_alpha(0xff8fbd, 0.18 * alpha_scale),
                    )
                    .corner_radii(Corners::all(px(12.0))),
                );
            }
            paint_pixel_sprite(window, &FAN_DOCKED, sx, sy, px_sz, false, alpha_scale);
        }

        // 3. Accumulated rose-sakura petal drift along the bottom edge.
        if let Some(path) = self.mesh.fill.clone() {
            let top_col = with_alpha(0xffb7d5, 0.30 * alpha_scale);
            let bot_col = with_alpha(0xff8fbd, 0.46 * alpha_scale);
            window.paint_path(path, linear_gradient(180.0, linear_color_stop(top_col, 0.0), linear_color_stop(bot_col, 1.0)));
        }
        if let Some(rim) = self.mesh.rim.clone() {
            window.paint_path(rim, with_alpha(0xffd9eb, 0.44 * alpha_scale));
        }

        // Resting petal accents riding along the bottom drift surface.
        const RESTING: [(f32, f32, u32); 12] = [
            (0.05, 5.5, 0xffc2dd),
            (0.13, 4.5, 0xff8fbd),
            (0.21, 6.0, 0xffd8eb),
            (0.30, 5.0, 0xff8fbd),
            (0.39, 5.8, 0xffc2dd),
            (0.49, 4.8, 0xffe4f0),
            (0.60, 6.0, 0xff8fbd),
            (0.70, 5.2, 0xffc2dd),
            (0.80, 5.6, 0xffd8eb),
            (0.89, 6.2, 0xff8fbd),
            (0.95, 5.0, 0xffe4f0),
            (0.16, 4.2, 0xffe4f0),
        ];
        for &(frac, rx, col) in &RESTING {
            let bin = ((frac * (DRIFT_BINS - 1) as f32).round() as usize).min(DRIFT_BINS - 1);
            let surface_h = self.drift[bin];
            if surface_h < 2.2 {
                continue;
            }
            let px_x = origin_x + frac * w;
            let px_y = base_y - surface_h + 1.5;
            let ry = rx * 0.42;
            window.paint_quad(
                fill(bounds(point(px(px_x - rx), px(px_y - ry)), size(px(rx * 2.0), px(ry * 2.0))), with_alpha(col, 0.80 * alpha_scale))
                    .corner_radii(Corners::all(px(ry))),
            );
        }

        // 4. Translucent sakura breeze wisps trailing rapid fan waves.
        for wi in &self.wisps {
            let t = (wi.life / wi.max_life).clamp(0.0, 1.0);
            let a = (1.0 - t) * (1.0 - t) * 0.48 * alpha_scale;
            if a <= 0.02 {
                continue;
            }
            let sx = origin_x + wi.x;
            let sy = origin_y + wi.y;
            let ex = sx + wi.dx * (0.65 + 0.55 * t);
            let ey = sy + wi.dy * (0.65 + 0.55 * t);
            let cx = (sx + ex) * 0.5 - wi.dy * 0.25;
            let cy = (sy + ey) * 0.5 + wi.bend;
            let mut pb = PathBuilder::stroke(px(1.6));
            pb.move_to(point(px(sx), px(sy)));
            pb.curve_to(point(px(ex), px(ey)), point(px(cx), px(cy)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, with_alpha(0xffe2ef, a));
            }
        }

        // 5. Buoyant swirling gust petals lifted off the bottom drift (from pre-rasterized sprite atlas).
        for g in &self.gust_petals {
            let fade = (1.0 - (g.life / g.max_life).powi(2)).clamp(0.0, 1.0);
            let a = fade * 0.92 * alpha_scale;
            if a <= 0.02 {
                continue;
            }
            let scale_x = 0.38 + 0.62 * g.tumble.cos().abs();
            paint_petal_sprite(window, atlas, origin_x + g.x, origin_y + g.y, g.size, scale_x, g.angle, g.shade, a);
        }

        // 6. Held or tossed pixel-art Sakura Folding Fan (Sensu).
        match self.fan.mode {
            FanMode::Held => {
                let px_sz = 2.7;
                let kick_y = self.fan.wave_kick * 4.0;
                let sx = if self.fan.facing_right {
                    origin_x + self.fan.handle_x - 3.0 * px_sz
                } else {
                    origin_x + self.fan.handle_x - 13.0 * px_sz
                };
                let sy = origin_y + self.fan.handle_y - 12.0 * px_sz + kick_y;
                paint_pixel_sprite(window, &FAN_HELD, sx, sy, px_sz, !self.fan.facing_right, alpha_scale);
            }
            FanMode::Tossed { x, y, facing_right, .. } => {
                let px_sz = 2.5;
                let sprite_w = 16.0 * px_sz;
                paint_pixel_sprite(window, &FAN_HELD, origin_x + x - sprite_w * 0.5, origin_y + y - sprite_w * 0.5, px_sz, !facing_right, alpha_scale);
            }
            FanMode::Docked { .. } => {}
        }
    }
}

/// Crisp 16×16 upright open Sakura Folding Fan (*Sensu*), docked in the petal drift.
const FAN_DOCKED: [&[u8; 16]; 16] = [
    b"................",
    b"................",
    b".....OOOOOO.....",
    b"...OOHhhhhHOO...",
    b"..OHhPBBBBPhHO..",
    b".OHpPBPBPPBPpHO.",
    b".OPpPPpPPpPPpPO.",
    b"OPpPBpPBpPBpPpPO",
    b"OBppPpPpPpPpPpBO",
    b".OBBpBBpBBpBBBO.",
    b"..OOBBbGGbBBBOO.",
    b"...OOOBGGGBOOO..",
    b".....OBBGBO.....",
    b"......OGGO......",
    b"......OOOO......",
    b"................",
];

/// Crisp 16×16 tilted open Sakura Folding Fan held while waving a *hanafubuki* gust.
const FAN_HELD: [&[u8; 16]; 16] = [
    b"......OOOOOO....",
    b"....OOHhhhhHOO..",
    b"...OHhPPPPPPpHO.",
    b"..OHpPBBPPBBPpHO",
    b"..OPpPPpPPpPPpPO",
    b"..OPpPBBpPBBPpPO",
    b"...OBppPpPpPpBO.",
    b"...OOBBppBpBBOO.",
    b"....OOBBBpBBOO..",
    b".....OBBbBBOO...",
    b".....OBBGGOO....",
    b"....OBBGGGO.....",
    b"...OBBGOO.......",
    b"..OBBGO.........",
    b"..OOOO..........",
    b"................",
];

fn fan_pixel_color(code: u8) -> Option<u32> {
    Some(match code {
        b'O' => 0x2a1822, // dark espresso outline
        b'B' => 0x5c3442, // dark bamboo ribs
        b'b' => 0x8d5264, // warm bamboo highlight
        b'G' => 0xffd27a, // gold pivot rivet
        b'H' => 0xffe8f3, // pale sakura rim
        b'h' => 0xffd2e6, // soft blush paper
        b'P' => 0xffb7d5, // sakura pink paper
        b'p' => 0xff8fbd, // deep sakura fold
        _ => return None,
    })
}

/// Paints a 16×16 pixel sprite using horizontal run-length merging.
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
            let Some(color) = fan_pixel_color(ch) else {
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

/// Pre-rasterized notched sakura petal sprite atlas: eliminates per-frame `lyon`
/// Bézier tessellation (~1,140–8,000 path builds/sec).
const ATLAS_ANGLES: usize = 12;
const ATLAS_TUMBLES: [f32; 2] = [0.55, 1.0];
const ATLAS_ALPHAS: [f32; 3] = [0.42, 0.68, 0.92];
const ATLAS_PX: u32 = 24;

fn petal_atlas() -> Option<&'static Arc<RenderImage>> {
    static ATLAS: OnceLock<Option<Arc<RenderImage>>> = OnceLock::new();
    ATLAS.get_or_init(|| {
        // Sample the exact notched sakura petal polyline (in local units matching `build_petal_path`).
        let poly = petal_polyline();
        let n = ATLAS_PX as usize;
        let half = n as f32 * 0.5;
        let unit_px = n as f32 * 0.43; // fits ±1.0 with AA margin
        let mut frames = Vec::with_capacity(PETAL_SHADES.len() * ATLAS_ALPHAS.len() * ATLAS_TUMBLES.len() * ATLAS_ANGLES);
        for &shade in &PETAL_SHADES {
            let r = ((shade >> 16) & 0xff) as u8;
            let g = ((shade >> 8) & 0xff) as u8;
            let b = (shade & 0xff) as u8;
            for &alpha in &ATLAS_ALPHAS {
                for &sx in &ATLAS_TUMBLES {
                    for ai in 0..ATLAS_ANGLES {
                        let angle = ai as f32 * std::f32::consts::TAU / ATLAS_ANGLES as f32;
                        let (sa, ca) = angle.sin_cos();
                        let mut buf = image::RgbaImage::new(ATLAS_PX, ATLAS_PX);
                        for py in 0..n {
                            for px_i in 0..n {
                                // 2x2 supersampling for crisp anti-aliased edges.
                                let mut hits = 0u32;
                                for sy_o in [0.25f32, 0.75] {
                                    for sx_o in [0.25f32, 0.75] {
                                        let dx = (px_i as f32 + sx_o - half) / unit_px;
                                        let dy = (py as f32 + sy_o - half) / unit_px;
                                        // Inverse rotate, then un-foreshorten X.
                                        let lx = (dx * ca + dy * sa) / sx;
                                        let ly = -dx * sa + dy * ca;
                                        if point_in_poly(lx, ly, &poly) {
                                            hits += 1;
                                        }
                                    }
                                }
                                if hits > 0 {
                                    let a = (alpha * hits as f32 / 4.0 * 255.0).round().clamp(0.0, 255.0) as u8;
                                    // GPUI RenderImage expects straight BGRA.
                                    buf.put_pixel(px_i as u32, py as u32, image::Rgba([b, g, r, a]));
                                }
                            }
                        }
                        frames.push(image::Frame::new(buf));
                    }
                }
            }
        }
        Some(Arc::new(RenderImage::new(frames)))
    }).as_ref()
}

fn petal_polyline() -> Vec<(f32, f32)> {
    let quad = |p0: (f32, f32), c: (f32, f32), p1: (f32, f32), out: &mut Vec<(f32, f32)>| {
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            let u = 1.0 - t;
            out.push((u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1));
        }
    };
    let mut pts = vec![(0.0, 0.92)];
    quad((0.0, 0.92), (-0.98, 0.16), (-0.56, -0.58), &mut pts);
    pts.push((0.0, -0.26));
    pts.push((0.56, -0.58));
    quad((0.56, -0.58), (0.98, 0.16), (0.0, 0.92), &mut pts);
    pts
}

fn point_in_poly(x: f32, y: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn paint_petal_sprite(window: &mut Window, atlas: Option<&'static Arc<RenderImage>>, cx: f32, cy: f32, sz: f32, scale_x: f32, angle: f32, shade: u32, alpha: f32) {
    let Some(atlas) = atlas else {
        if let Some(path) = build_petal_path(cx, cy, sz, scale_x, angle) {
            window.paint_path(path, with_alpha(shade, alpha));
        }
        return;
    };
    let si = PETAL_SHADES.iter().position(|&s| s == shade).unwrap_or(0);
    let ai = if alpha < 0.55 { 0 } else if alpha < 0.80 { 1 } else { 2 };
    let ti = if scale_x < 0.77 { 0 } else { 1 };
    let ang_norm = angle.rem_euclid(std::f32::consts::TAU);
    let ri = ((ang_norm / std::f32::consts::TAU * ATLAS_ANGLES as f32).round() as usize) % ATLAS_ANGLES;
    let frame_idx = ((si * ATLAS_ALPHAS.len() + ai) * ATLAS_TUMBLES.len() + ti) * ATLAS_ANGLES + ri;
    let draw_sz = sz * 2.35;
    let b = bounds(point(px(cx - draw_sz * 0.5), px(cy - draw_sz * 0.5)), size(px(draw_sz), px(draw_sz)));
    let _ = window.paint_image(b, Corners::all(px(0.)), atlas.clone(), frame_idx, false);
}

/// Builds a rotated, flutter-foreshortened notched sakura petal path.
fn build_petal_path(cx: f32, cy: f32, size: f32, scale_x: f32, angle: f32) -> Option<Path<Pixels>> {
    let (sa, ca) = angle.sin_cos();
    let xf = |lx: f32, ly: f32| {
        let sx = lx * size * scale_x;
        let sy = ly * size;
        point(px(cx + sx * ca - sy * sa), px(cy + sx * sa + sy * ca))
    };

    let mut pb = PathBuilder::fill();
    pb.move_to(xf(0.0, 0.92));
    pb.curve_to(xf(-0.56, -0.58), xf(-0.98, 0.16));
    pb.line_to(xf(0.0, -0.26));
    pb.line_to(xf(0.56, -0.58));
    pb.curve_to(xf(0.0, 0.92), xf(0.98, 0.16));
    pb.close();
    pb.build().ok()
}

/// Builds smooth quadratic-Bézier fill and top highlight paths for the petal drift.
fn build_drift_paths<const N: usize>(bins: &[f32; N], origin_x: f32, base_y: f32, width: f32) -> (Option<Path<Pixels>>, Option<Path<Pixels>>) {
    if N < 2 || width <= 1.0 {
        return (None, None);
    }
    let step_x = width / (N - 1) as f32;
    let sample = |i: usize| (origin_x + i as f32 * step_x, base_y - bins[i].max(0.0));

    let (x0, y0) = sample(0);
    let mut fill_pb = PathBuilder::fill();
    let mut rim_pb = PathBuilder::stroke(px(1.0));
    fill_pb.move_to(point(px(x0), px(base_y + 1.5)));
    fill_pb.line_to(point(px(x0), px(y0)));
    rim_pb.move_to(point(px(x0), px(y0)));

    let mut prev = (x0, y0);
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

fn deposit<const N: usize>(bins: &mut [f32; N], bin: usize, amount: f32, max_h: f32) -> bool {
    const KERNEL: [(isize, f32); 5] = [(-2, 0.22), (-1, 0.62), (0, 1.0), (1, 0.62), (2, 0.22)];
    let mut changed = false;
    for (offset, weight) in KERNEL {
        let idx = bin as isize + offset;
        if idx >= 0 && idx < N as isize {
            let u = idx as usize;
            let slot = &mut bins[u];
            let next = (*slot + amount * weight).min(max_h);
            if next > *slot + 0.001 {
                *slot = next;
                changed = true;
            }
        }
    }
    changed
}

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

/// Tactile 3D keyboard keycap matching `snow.rs` / `shortcuts.rs`.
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

/// Tactile keycap showing a mouse icon with the right button highlighted.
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

/// Isolated GPUI view owning the falling sakura petals & interactive folding fan.
pub struct SakuraView {
    state: Rc<RefCell<SakuraState>>,
    active: bool,
    focused: bool,
    controls_allowed: bool,
    header_visible: bool,
    timer_running: bool,
}

impl SakuraView {
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(SakuraState::new())),
            active: false,
            focused: false,
            controls_allowed: false,
            header_visible: true,
            timer_running: false,
        }
    }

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
        if !controls_allowed && self.is_fan_held() {
            self.put_back(cx);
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

    pub fn is_fan_held(&self) -> bool {
        self.state.borrow().fan.is_held()
    }

    /// Tosses the held sakura fan gently back into the bottom petal drift (e.g. on Esc).
    pub fn put_back(&mut self, cx: &mut Context<Self>) {
        let mut st = self.state.borrow_mut();
        if st.fan.is_held() {
            let dir = if st.fan.facing_right { 90.0 } else { -90.0 };
            st.toss_fan(dir, 120.0);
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

impl Render for SakuraView {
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
                    let ox = f32::from(b.origin.x);
                    let oy = f32::from(b.origin.y);
                    let w = f32::from(b.size.width);
                    let h = f32::from(b.size.height);
                    let mut st = state_paint.borrow_mut();
                    if focused {
                        st.tick(w, h);
                    } else {
                        st.fan.viewport_w = w;
                        st.fan.viewport_h = h;
                        st.ensure_seeded(h);
                    }
                    st.paint(window, ox, oy, w, h);
                },
            )
            .size_full(),
        );

        let interaction = if !self.controls_allowed {
            None
        } else if let Some(docked_x) = self.state.borrow().fan.docked_x() {
            // Only the small hitbox over the docked fan catches clicks; the rest stays click-through.
            let dock = div()
                .id("sakura-fan-docked")
                .absolute()
                .left(px((docked_x - DOCK_HIT_W * 0.5).max(4.0)))
                .bottom(px(2.0))
                .w(px(DOCK_HIT_W))
                .h(px(DOCK_HIT_H))
                .rounded(px(12.))
                .occlude()
                .cursor(CursorStyle::OpenHand)
                .tooltip(|_, cx| cx.new(|_| Tip("Wave sakura fan for a hanafubuki gust".into())).into())
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.state.borrow_mut().fan.dock_hovered = *hovered;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y) - top_offset);
                    this.state.borrow_mut().pick_up_fan(x, y);
                    this.ensure_timer(cx);
                    cx.notify();
                }));
            Some(dock.into_any_element())
        } else if self.is_fan_held() {
            let hud = div()
                .id("sakura-fan-hud")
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
                    this.put_back(cx);
                }))
                .child(div().text_size(px(12.)).text_color(rgb(SOFT)).child("Put back"))
                .child(right_click_cap())
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child("or"))
                .child(keycap("Esc"));

            let layer = div()
                .id("sakura-fan-active")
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
                    let (dx, dy, dt) = match st.fan.last_move {
                        Some((lx, ly, lt)) => (x - lx, y - ly, now.duration_since(lt).as_secs_f32().clamp(0.004, 0.08)),
                        None => (0.0, 0.0, 0.016),
                    };
                    st.fan.cursor_x = x;
                    st.fan.cursor_y = y;
                    st.fan.last_move = Some((x, y, now));

                    let inst_vx = (dx / dt).clamp(-700.0, 700.0);
                    let inst_vy = (dy / dt).clamp(-600.0, 600.0);
                    st.fan.vel_x = st.fan.vel_x * 0.55 + inst_vx * 0.45;
                    st.fan.vel_y = st.fan.vel_y * 0.55 + inst_vy * 0.45;

                    if dx > 2.5 {
                        st.fan.facing_right = true;
                    } else if dx < -2.5 {
                        st.fan.facing_right = false;
                    }

                    st.fan.handle_x += (x - st.fan.handle_x) * 0.5;
                    st.fan.handle_y += (y - st.fan.handle_y) * 0.5;

                    let speed = (dx * dx + dy * dy).sqrt();
                    let (svx, svy) = (st.fan.vel_x, st.fan.vel_y);
                    if pressing && speed > 1.5 {
                        st.wave_gust(svx, svy, 0.92, false);
                    } else if speed > 10.0 {
                        st.wave_gust(svx, svy, (speed / 28.0).clamp(0.28, 0.78), false);
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y) - top_offset);
                    let mut st = this.state.borrow_mut();
                    st.fan.cursor_x = x;
                    st.fan.cursor_y = y;
                    st.fan.handle_x = x;
                    st.fan.handle_y = y;
                    let dir = if st.fan.facing_right { 220.0 } else { -220.0 };
                    st.wave_gust(dir, -210.0, 1.0, true);
                    drop(st);
                    this.ensure_timer(cx);
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    let mut st = this.state.borrow_mut();
                    let (vx, vy) = (st.fan.vel_x, st.fan.vel_y);
                    st.toss_fan(vx, vy);
                    drop(st);
                    this.ensure_timer(cx);
                    cx.notify();
                }))
                .child(div().absolute().bottom(px(20.)).right(px(20.)).child(hud));

            Some(layer.into_any_element())
        } else {
            None
        };

        div()
            .absolute()
            .top(px(top_offset))
            .left_0()
            .right_0()
            .bottom_0()
            .child(canvas_el)
            .children(interaction)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sakura_petals_advance_and_wrap() {
        let mut st = SakuraState::new();
        st.step(0.033, 1280.0, 720.0);
        assert_eq!(st.petals.len(), MAX_PETALS);
        assert!(st.fade_in > 0.0);

        let before_y: Vec<f32> = st.petals.iter().map(|p| p.y).collect();
        for _ in 0..10 {
            st.step(0.05, 1280.0, 720.0);
        }
        let moved = st.petals.iter().zip(before_y.iter()).filter(|(p, y)| (p.y - **y).abs() > 1.0).count();
        assert_eq!(moved, MAX_PETALS, "all petals should drift over time");
        for p in &st.petals {
            assert!((-0.05..=1.05).contains(&p.x), "petal x out of bounds: {}", p.x);
            assert!(p.y <= 740.0, "petal y should wrap cleanly: {}", p.y);
        }
    }

    #[test]
    fn fan_gust_lifts_bottom_drift_and_swirls_petals() {
        let mut st = SakuraState::new();
        st.step(0.033, 1280.0, 720.0);
        // Place one falling petal right beside the fan tip.
        st.petals[0].x = 0.50;
        st.petals[0].y = 690.0;

        let initial_drift: f32 = st.drift.iter().sum();
        st.pick_up_fan(640.0, 700.0);
        assert!(st.fan.is_held());

        let lifted = st.wave_gust(280.0, -180.0, 1.0, true);
        assert!(lifted > 0.0, "burst wave near bottom should lift petals from drift");
        assert!(st.drift.iter().sum::<f32>() < initial_drift, "drift heightfield should decrease");
        assert!(!st.gust_petals.is_empty(), "gust should spawn swirling petals");
        assert!(!st.wisps.is_empty(), "gust should emit wind wisps");
        assert!(st.petals[0].vx_imp.abs() > 1.0 || st.petals[0].vy_imp.abs() > 1.0, "nearby falling petal should receive swirl impulse");

        st.toss_fan(90.0, 120.0);
        assert!(matches!(st.fan.mode, FanMode::Tossed { .. }));
        for _ in 0..80 {
            st.step(0.02, 1280.0, 720.0);
        }
        assert!(matches!(st.fan.mode, FanMode::Docked { .. }), "tossed fan should settle back into the bottom petal rim");
    }
}
