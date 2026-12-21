//! Global hotkeys. A small thread watches the keyboard with
//! GetAsyncKeyState, which works while a full-screen game has focus and
//! needs no hook or injection (safe with anti-cheat). It also catches mouse
//! side buttons, which RegisterHotKey can't.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

use crate::settings::{Hotkey, Hotkeys};
use crate::win::key_down;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    SaveClip,
    Bookmark,
    Screenshot,
    ToggleRecording,
    ToggleSession,
    Teach,
}

pub struct HotkeyWatcher {
    keys: Arc<Mutex<Hotkeys>>,
    version: Arc<AtomicU64>,
    /// While set, the next key combo pressed is reported instead of acted on (Settings "press a key").
    pub capture: Arc<Mutex<Option<async_channel::Sender<Hotkey>>>>,
    stop: Arc<AtomicBool>,
}

const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_MENU: i32 = 0x12;
const VK_LWIN: i32 = 0x5B;
const VK_RWIN: i32 = 0x5C;

fn mods_now() -> u32 {
    let mut m = 0;
    if key_down(VK_MENU) {
        m |= 1;
    }
    if key_down(VK_CONTROL) {
        m |= 2;
    }
    if key_down(VK_SHIFT) {
        m |= 4;
    }
    if key_down(VK_LWIN) || key_down(VK_RWIN) {
        m |= 8;
    }
    m
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn bindings(k: &Hotkeys) -> [(Hotkey, Action); 6] {
    [
        (k.save_clip, Action::SaveClip),
        (k.bookmark, Action::Bookmark),
        (k.screenshot, Action::Screenshot),
        (k.toggle_recording, Action::ToggleRecording),
        (k.toggle_session, Action::ToggleSession),
        (k.teach, Action::Teach),
    ]
}

fn watched_vks(k: &Hotkeys) -> Vec<usize> {
    let mut vks = Vec::with_capacity(6);
    for (h, _) in bindings(k) {
        let vk = h.vk as usize;
        // Skip unbound, mouse left/right/middle, modifiers, and out-of-range codes.
        if vk == 0 || vk >= 256 || matches!(vk, 1 | 2 | 4) || is_modifier(h.vk) {
            continue;
        }
        if !vks.contains(&vk) {
            vks.push(vk);
        }
    }
    vks
}

impl HotkeyWatcher {
    pub fn start(keys: Hotkeys) -> (HotkeyWatcher, async_channel::Receiver<Action>) {
        let (tx, rx) = async_channel::unbounded();
        let keys = Arc::new(Mutex::new(keys));
        let version = Arc::new(AtomicU64::new(1));
        let capture: Arc<Mutex<Option<async_channel::Sender<Hotkey>>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (keys, version, capture, stop) = (keys.clone(), version.clone(), capture.clone(), stop.clone());
            std::thread::Builder::new()
                .name("luma-hotkeys".into())
                .spawn(move || {
                    let mut was_down = [false; 256];
                    let mut cached_ver = 0u64;
                    let mut cached_keys = [(Hotkey { mods: 0, vk: 0 }, Action::SaveClip); 6];
                    let mut watch_vks: Vec<usize> = Vec::new();
                    let mut was_capturing = false;
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(15));
                        let capturing = capture.lock().is_some();
                        if capturing {
                            if !was_capturing {
                                for vk in 1..256usize {
                                    if matches!(vk, 1 | 2 | 4) {
                                        continue;
                                    }
                                    was_down[vk] = key_down(vk as i32);
                                }
                                was_capturing = true;
                                continue;
                            }
                            let mut down = [false; 256];
                            for vk in 1..256usize {
                                // Skip mouse left/right/middle; side buttons (5, 6) are allowed.
                                if matches!(vk, 1 | 2 | 4) {
                                    continue;
                                }
                                down[vk] = key_down(vk as i32);
                            }
                            let mods = mods_now();
                            for vk in 1..256usize {
                                if !down[vk] || was_down[vk] || is_modifier(vk as u32) {
                                    continue;
                                }
                                let pressed = Hotkey { mods, vk: vk as u32 };
                                if let Some(tx) = capture.lock().take() {
                                    let _ = tx.try_send(pressed);
                                }
                                break;
                            }
                            was_down = down;
                            continue;
                        }
                        if was_capturing {
                            for &vk in &watch_vks {
                                was_down[vk] = key_down(vk as i32);
                            }
                            was_capturing = false;
                        }
                        let ver = version.load(Ordering::Relaxed);
                        if ver != cached_ver {
                            let k = keys.lock().clone();
                            cached_keys = bindings(&k);
                            watch_vks = watched_vks(&k);
                            for &vk in &watch_vks {
                                was_down[vk] = key_down(vk as i32);
                            }
                            cached_ver = ver;
                        }
                        let mut mods: Option<u32> = None;
                        for &vk in &watch_vks {
                            let d = key_down(vk as i32);
                            if d && !was_down[vk] {
                                let m = *mods.get_or_insert_with(mods_now);
                                if let Some((_, a)) = cached_keys.iter().find(|(h, _)| h.vk == vk as u32 && h.mods == m) {
                                    let _ = tx.try_send(*a);
                                }
                            }
                            was_down[vk] = d;
                        }
                    }
                })
                .expect("spawn hotkey thread");
        }
        (HotkeyWatcher { keys, version, capture, stop }, rx)
    }

    pub fn set(&self, keys: Hotkeys) {
        *self.keys.lock() = keys;
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// Reports the next key combo pressed (for "click and press a key" in Settings).
    pub fn capture_next(&self) -> async_channel::Receiver<Hotkey> {
        let (tx, rx) = async_channel::bounded(1);
        *self.capture.lock() = Some(tx);
        rx
    }

    /// Disarms an in-progress key capture without binding a key.
    pub fn cancel_capture(&self) {
        *self.capture.lock() = None;
    }
}

impl Drop for HotkeyWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_vks_filters_and_dedups() {
        let hk = |mods, vk| Hotkey { mods, vk };
        let keys = Hotkeys {
            save_clip: hk(0, 0x77),        // F8
            bookmark: hk(1, 0x77),         // Alt+F8 (duplicate VK)
            screenshot: hk(0, 0),          // unbound
            toggle_recording: hk(0, 1),    // mouse left (filtered)
            toggle_session: hk(0, 0x10),   // Shift modifier (filtered)
            teach: hk(0, 0x05),            // mouse side button (kept)
        };
        assert_eq!(watched_vks(&keys), vec![0x77, 0x05]);
    }
}
