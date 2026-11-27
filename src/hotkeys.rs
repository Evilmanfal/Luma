//! Global hotkeys. A small thread watches the keyboard with
//! GetAsyncKeyState, which works while a full-screen game has focus and
//! needs no hook or injection (safe with anti-cheat). It also catches mouse
//! side buttons, which RegisterHotKey can't.

use std::sync::atomic::{AtomicBool, Ordering};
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

impl HotkeyWatcher {
    pub fn start(keys: Hotkeys) -> (HotkeyWatcher, async_channel::Receiver<Action>) {
        let (tx, rx) = async_channel::unbounded();
        let keys = Arc::new(Mutex::new(keys));
        let capture: Arc<Mutex<Option<async_channel::Sender<Hotkey>>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (keys, capture, stop) = (keys.clone(), capture.clone(), stop.clone());
            std::thread::Builder::new()
                .name("reel-hotkeys".into())
                .spawn(move || {
                    let mut was_down = [false; 256];
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(15));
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
                                continue;
                            }
                            let k = keys.lock().clone();
                            let action = [
                                (k.save_clip, Action::SaveClip),
                                (k.bookmark, Action::Bookmark),
                                (k.screenshot, Action::Screenshot),
                                (k.toggle_recording, Action::ToggleRecording),
                                (k.toggle_session, Action::ToggleSession),
                                (k.teach, Action::Teach),
                            ]
                            .into_iter()
                            .find(|(h, _)| h.vk != 0 && h.vk == pressed.vk && h.mods == pressed.mods)
                            .map(|(_, a)| a);
                            if let Some(a) = action {
                                let _ = tx.try_send(a);
                            }
                        }
                        was_down = down;
                    }
                })
                .expect("spawn hotkey thread");
        }
        (HotkeyWatcher { keys, capture, stop }, rx)
    }

    pub fn set(&self, keys: Hotkeys) {
        *self.keys.lock() = keys;
    }

    /// Reports the next key combo pressed (for "click and press a key" in Settings).
    pub fn capture_next(&self) -> async_channel::Receiver<Hotkey> {
        let (tx, rx) = async_channel::bounded(1);
        *self.capture.lock() = Some(tx);
        rx
    }
}

impl Drop for HotkeyWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
