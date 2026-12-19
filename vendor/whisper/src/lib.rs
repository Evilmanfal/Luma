//! Speech to words on this PC, with whisper.cpp (see build.rs).

use std::ffi::{c_char, c_int, c_void, CStr, CString};

extern "C" {
    fn lw_open(bytes: *const c_void, len: usize) -> *mut c_void;
    fn lw_close(ctx: *mut c_void);
    fn lw_run(ctx: *mut c_void, pcm: *const f32, n: c_int, lang: *const c_char, threads: c_int, window: c_int, most: c_int) -> c_int;
    fn lw_count(ctx: *mut c_void) -> c_int;
    fn lw_text(ctx: *mut c_void, i: c_int) -> *const c_char;
    fn lw_start(ctx: *mut c_void, i: c_int) -> i64;
    fn lw_end(ctx: *mut c_void, i: c_int) -> i64;
    fn lw_sure(ctx: *mut c_void, i: c_int) -> f32;
    fn lw_lang(ctx: *mut c_void) -> *const c_char;
}

/// A word heard: its text (a leading space where one belongs), when, and how
/// sure the model is of it (0 to 1).
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub sure: f32,
}

/// Whether this PC's processor can run it.
pub fn supported() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") && is_x86_feature_detected!("f16c")
}

pub struct Model(*mut c_void);

// Used from one thread at a time (`hear` takes it mutably).
unsafe impl Send for Model {}

impl Model {
    pub fn open(bytes: &[u8]) -> Option<Model> {
        if !supported() {
            return None;
        }
        let ctx = unsafe { lw_open(bytes.as_ptr() as *const c_void, bytes.len()) };
        (!ctx.is_null()).then_some(Model(ctx))
    }

    /// The words in 16 kHz mono sound, and the language. `lang`: "en", …, or
    /// "auto". `window`: how much of the model's 30 s to use (of 1500; 0 is
    /// all of it). None when it failed.
    pub fn hear(&mut self, pcm: &[f32], lang: &str, threads: usize, window: i32) -> Option<(Vec<Word>, String)> {
        let lang = CString::new(lang).ok()?;
        unsafe {
            if lw_run(self.0, pcm.as_ptr(), pcm.len() as c_int, lang.as_ptr(), threads as c_int, window, (pcm.len() / 16_000 * 9 + 16) as c_int) != 0 {
                return None;
            }
            // (A letter's bytes can be split over two pieces.)
            let text = |p: *const c_char| if p.is_null() { String::new() } else { String::from_utf8_lossy(CStr::from_ptr(p).to_bytes()).into_owned() };
            let words = (0..lw_count(self.0))
                .map(|i| Word { start: lw_start(self.0, i) as f64 / 100., end: lw_end(self.0, i) as f64 / 100., text: text(lw_text(self.0, i)), sure: lw_sure(self.0, i) })
                .collect();
            Some((words, text(lw_lang(self.0))))
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        unsafe { lw_close(self.0) };
    }
}
