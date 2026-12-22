//! Which keys and mouse buttons are held, for the keyboard & mouse overlay.
//!
//! Like the hotkeys, this only asks Windows for the state of a few keys
//! (GetAsyncKeyState): no hooks, nothing injected, fine with anti-cheat.
//! A small thread polls them every few milliseconds while a recording draws
//! the overlay, so even quick taps show for a moment.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

/// The keys the overlay shows, and the mouse buttons.
pub const KEYS: &[u32] = &[
    0x1B, 0x31, 0x32, 0x33, 0x34, 0x35, // Esc 1-5
    0x09, 0x51, 0x57, 0x45, 0x52, 0x54, // Tab Q W E R T
    0x14, 0x41, 0x53, 0x44, 0x46, 0x47, // Caps A S D F G
    0x10, 0x5A, 0x58, 0x43, 0x56, 0x42, // Shift Z X C V B
    0x11, 0x12, 0x20, // Ctrl Alt Space
    0x01, 0x02, 0x04, 0x05, 0x06, // mouse left, right, middle, back, forward
];

/// A press stays lit at least this long, so taps are visible.
const HOLD_MS: u64 = 80;

struct State {
    start: Instant,
    /// Per virtual key: when it was last seen down (ms since `start`, +1; 0 = never).
    last_down: [AtomicU64; 256],
    /// When the overlay last asked (ms since `start`): polling stops when nobody asks.
    wanted_at: AtomicU64,
    running: AtomicBool,
}

fn state() -> &'static State {
    static S: OnceLock<State> = OnceLock::new();
    S.get_or_init(|| State { start: Instant::now(), last_down: std::array::from_fn(|_| AtomicU64::new(0)), wanted_at: AtomicU64::new(0), running: AtomicBool::new(false) })
}

fn now_ms(s: &State) -> u64 {
    s.start.elapsed().as_millis() as u64
}

/// What's held right now (or was pressed in the last moment), by virtual key.
/// Starts the polling thread the first time and keeps it going while asked.
pub fn snapshot() -> [bool; 256] {
    let s = state();
    let now = now_ms(s);
    s.wanted_at.store(now, Ordering::Relaxed);
    if !s.running.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("luma-inputs".into()).spawn(poll);
    }
    let mut out = [false; 256];
    for &vk in KEYS {
        let t = s.last_down[vk as usize].load(Ordering::Relaxed);
        out[vk as usize] = t > 0 && (now + 1).saturating_sub(t) < HOLD_MS;
    }
    out
}

fn poll() {
    let s = state();
    loop {
        let now = now_ms(s);
        // Nobody has drawn the overlay for a second (recording stopped or overlay off): rest.
        if now.saturating_sub(s.wanted_at.load(Ordering::Relaxed)) > 1000 {
            s.running.store(false, Ordering::Relaxed);
            return;
        }
        for &vk in KEYS {
            if unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0 {
                s.last_down[vk as usize].store(now + 1, Ordering::Relaxed);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}
