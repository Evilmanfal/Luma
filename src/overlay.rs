//! In-game notices ("Clip saved", "Bookmarked"), shown two ways:
//!
//! 1. A click-through, never-focused, topmost layered window drawn with GDI
//!    (over windowed and borderless games, and full-screen ones Windows
//!    composes, which is most; safe with every anti-cheat).
//! 2. Optionally, inside the game itself through `luma_hook.dll` (a DirectX 11
//!    Present hook). Luma only injects it into games on the user's allow list
//!    that have no anti-cheat, and never while an anti-cheat process runs.
//!    Both read the same picture, which Luma writes to shared memory.
//!
//! A notice is one of three styles: a clip card (thumbnail, length, title,
//! detail), a plain card (title and detail), or a small pill ("Bookmarked").
//! Cards have a bar inside them, under the text, that empties until the notice goes away.
//! Notices slide in from the side of the screen (or of the game's window)
//! they're on, and out again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::wide;

pub const SHARED_NAME: &str = "Local\\LumaOverlay";
pub const MAX_W: u32 = 640;
pub const MAX_H: u32 = 160;
pub const MAGIC: u32 = 0x5245_454C; // "REEL" (kept from the old name)

/// Layout of the shared picture (read by luma_hook.dll too; keep in sync with hook/src/lib.rs).
#[repr(C)]
pub struct SharedHeader {
    pub magic: u32,
    pub seq: u32,
    pub width: u32,
    pub height: u32,
    pub visible: u32,
    /// 0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right.
    pub corner: u32,
}

#[derive(Clone, PartialEq)]
pub enum Style {
    /// Title and detail.
    Plain,
    /// A saved clip: thumbnail with its length, then title and detail.
    Clip { length: String },
    /// One short line with a bookmark mark.
    Pill,
}

#[derive(Clone)]
pub struct Notice {
    pub id: u64,
    pub title: String,
    pub detail: String,
    pub style: Style,
    pub ms: u64,
}

pub enum Command {
    Show(Notice),
    /// The thumbnail for the clip notice with this id is ready.
    Thumb(u64, PathBuf),
    Corner(u32),
    WindowEnabled(bool),
}

struct WakeEvent(HANDLE);
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    fn new() -> Option<WakeEvent> {
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        (!h.is_null()).then_some(WakeEvent(h))
    }

    fn signal(&self) {
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct WakeHandle(Arc<WakeEvent>);

impl Drop for WakeHandle {
    fn drop(&mut self) {
        self.0.signal();
    }
}

#[derive(Clone)]
pub struct Overlay {
    tx: std::sync::mpsc::Sender<Command>,
    wake: Arc<WakeHandle>,
}

pub fn corner_index(name: &str) -> u32 {
    match name {
        "top-left" => 0,
        "bottom-left" => 2,
        "bottom-right" => 3,
        _ => 1,
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The game being played (its process id, 0 for none): notices go in the
/// corner of its window, also while another monitor is being used.
pub static GAME_PID: AtomicU32 = AtomicU32::new(0);

/// How long a notice stays.
const STAYS_MS: u64 = 3000;

/// Notices slide in and out (off with Luma's animations: they only fade).
pub static SLIDE: AtomicBool = AtomicBool::new(true);

impl Overlay {
    pub fn start(window_enabled: bool, corner: u32) -> Overlay {
        let (tx, rx) = std::sync::mpsc::channel();
        let event = Arc::new(WakeEvent::new().expect("overlay wake event"));
        let thread_event = event.clone();
        std::thread::Builder::new().name("luma-overlay".into()).spawn(move || run(rx, thread_event, window_enabled, corner)).expect("overlay thread");
        Overlay { tx, wake: Arc::new(WakeHandle(event)) }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
        self.wake.0.signal();
    }

    fn show(&self, title: String, detail: String, style: Style, ms: u64) -> u64 {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.send(Command::Show(Notice { id, title, detail, style, ms }));
        id
    }

    pub fn toast(&self, title: impl Into<String>, detail: impl Into<String>) {
        self.show(title.into(), detail.into(), Style::Plain, STAYS_MS);
    }

    /// Something to do something about: up for longer.
    pub fn warn(&self, title: impl Into<String>, detail: impl Into<String>) {
        self.show(title.into(), detail.into(), Style::Plain, 8000);
    }

    /// A saved clip. Returns the notice's id, for `thumb`.
    pub fn clip(&self, title: impl Into<String>, detail: impl Into<String>, length: impl Into<String>) -> u64 {
        self.show(title.into(), detail.into(), Style::Clip { length: length.into() }, STAYS_MS)
    }

    pub fn thumb(&self, id: u64, path: PathBuf) {
        self.send(Command::Thumb(id, path));
    }

    pub fn pill(&self, text: impl Into<String>) {
        self.show(text.into(), String::new(), Style::Pill, 2000);
    }
}

// ---------------- drawing ----------------

const TEXT: u32 = 0xf4f1ec;
const SOFT: u32 = 0xcfcac3;
const ACCENT: u32 = 0xff5a3c;
const GOLD: u32 = 0xf2c14e;
const INK: u32 = 0x0a0a0b;
const THUMB_BG: u32 = 0x16222f;

/// One of the colours above in the theme picked in Settings (the overlay
/// follows Luma's theme; the colours are Luma's own, so they map across).
fn themed(rgb: u32) -> u32 {
    crate::ui::theme::resolve(rgb)
}

/// The empty box where a clip's picture goes until it's loaded.
fn thumb_bg() -> u32 {
    if crate::ui::theme::is_default() { THUMB_BG } else { themed(0x1a1a1d) }
}

/// A premultiplied BGRA picture.
#[derive(Clone)]
struct Picture {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

/// Coverage (0..1) of pixel (px, py) by a rounded rectangle.
fn rrect_cov(px: u32, py: u32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (sx, sy) = (px as f32 + 0.5, py as f32 + 0.5);
    let r = r.min(w / 2.0).min(h / 2.0);
    let cx = sx.clamp(x + r, x + w - r);
    let cy = sy.clamp(y + r, y + h - r);
    let d = ((sx - cx).powi(2) + (sy - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

/// Even-odd point-in-polygon test.
fn inside(pts: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut c = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

impl Picture {
    fn new(w: u32, h: u32) -> Picture {
        Picture { w, h, px: vec![0; (w * h * 4) as usize] }
    }

    /// Paints `rgb` at opacity `a` over one pixel.
    fn blend(&mut self, x: u32, y: u32, rgb: u32, a: f32) {
        if a <= 0.0 || x >= self.w || y >= self.h {
            return;
        }
        let a = a.min(1.0);
        let j = ((y * self.w + x) * 4) as usize;
        let c = [(rgb & 0xff) as f32, ((rgb >> 8) & 0xff) as f32, ((rgb >> 16) & 0xff) as f32, 255.0];
        for k in 0..4 {
            self.px[j + k] = (c[k] * a + self.px[j + k] as f32 * (1.0 - a)).round() as u8;
        }
    }

    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: u32, a: f32) {
        let rgb = themed(rgb);
        let (x0, y0) = (x.floor().max(0.0) as u32, y.floor().max(0.0) as u32);
        let (x1, y1) = (((x + w).ceil() as u32).min(self.w), ((y + h).ceil() as u32).min(self.h));
        for py in y0..y1 {
            for px in x0..x1 {
                let c = rrect_cov(px, py, x, y, w, h, r);
                self.blend(px, py, rgb, a * c);
            }
        }
    }

    /// A rounded rectangle's outline, `t` thick, inside its edge.
    fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, t: f32, rgb: u32, a: f32) {
        let rgb = themed(rgb);
        for py in 0..self.h {
            for px in 0..self.w {
                let c = rrect_cov(px, py, x, y, w, h, r) - rrect_cov(px, py, x + t, y + t, w - 2.0 * t, h - 2.0 * t, (r - t).max(0.0));
                self.blend(px, py, rgb, a * c.max(0.0));
            }
        }
    }

    /// A filled polygon (in a 24-unit icon box at `x`, `y`, `size` wide), 4×4 samples per pixel.
    fn icon(&mut self, pts: &[(f32, f32)], x: f32, y: f32, size: f32, rgb: u32) {
        let rgb = themed(rgb);
        let k = size / 24.0;
        let pts: Vec<(f32, f32)> = pts.iter().map(|(px, py)| (x + px * k, y + py * k)).collect();
        for py in y.floor() as u32..(y + size).ceil() as u32 {
            for px in x.floor() as u32..(x + size).ceil() as u32 {
                let mut n = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        if inside(&pts, px as f32 + (sx as f32 + 0.5) / 4.0, py as f32 + (sy as f32 + 0.5) / 4.0) {
                            n += 1;
                        }
                    }
                }
                self.blend(px, py, rgb, n as f32 / 16.0);
            }
        }
    }

    /// Luma's mark (the replay ring) in the theme's colours, `size` px square.
    fn mark(&mut self, x: f32, y: f32, size: f32) {
        let Some(img) = crate::ui::mark::rgba(size.round() as u32, &crate::ui::mark::Colors::picked(), false) else { return };
        let (x, y) = (x.round().max(0.0) as u32, y.round().max(0.0) as u32);
        for (ix, iy, p) in img.enumerate_pixels() {
            let rgb = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32;
            self.blend(x + ix, y + iy, rgb, p[3] as f32 / 255.0);
        }
    }

    /// Draws an RGB picture (already `w`×`h`) clipped to a rounded rectangle.
    fn image(&mut self, img: &image::RgbImage, x: f32, y: f32, r: f32) {
        let (w, h) = (img.width() as f32, img.height() as f32);
        for (ix, iy, p) in img.enumerate_pixels() {
            let (px, py) = (x as u32 + ix, y as u32 + iy);
            let c = rrect_cov(px, py, x, y, w, h, r);
            let rgb = ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32;
            self.blend(px, py, rgb, c);
        }
    }
}

/// Inter Tight (built into the exe) for GDI; Segoe UI if it couldn't be loaded.
static INTER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub(crate) fn load_fonts() -> bool {
    *INTER.get_or_init(|| {
        let fonts: [&[u8]; 3] = [
            include_bytes!("../assets/fonts/InterTight-Regular.ttf"),
            include_bytes!("../assets/fonts/InterTight-Bold.ttf"),
            include_bytes!("../assets/fonts/InterTight-ExtraBold.ttf"),
        ];
        fonts.iter().all(|f| {
            let mut n = 0u32;
            unsafe { !AddFontMemResourceEx(f.as_ptr() as *const _, f.len() as u32, std::ptr::null(), &mut n).is_null() }
        })
    })
}

#[derive(Clone, Copy)]
enum Face {
    Regular,
    Bold,
    ExtraBold,
    Mono,
}

/// GDI text drawn white on black, then painted onto a picture in a colour.
struct Text {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: u32,
    h: u32,
}

impl Text {
    fn new(w: u32, h: u32) -> Text {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w as i32;
            bi.bmiHeader.biHeight = -(h as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(dc, bmp as _);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00ffffff);
            Text { dc, bmp, old, bits: bits as *mut u8, w, h }
        }
    }

    fn font(size: f32, face: Face) -> HFONT {
        let inter = load_fonts();
        let (name, weight) = match face {
            Face::Mono => ("Consolas", 400),
            _ if !inter => ("Segoe UI", if matches!(face, Face::Regular) { 400 } else { 700 }),
            Face::Regular => ("Inter Tight", 400),
            Face::Bold => ("Inter Tight", 700),
            // A family of its own in GDI (its name table says so).
            Face::ExtraBold => ("Inter Tight ExtraBold", 400),
        };
        let n = wide(name);
        unsafe { CreateFontW(-(size.round() as i32), 0, 0, 0, weight, 0, 0, 0, 0, 0, 0, CLEARTYPE_QUALITY as u32, 0, n.as_ptr()) }
    }

    /// How wide `s` is in `size`/`face`.
    fn measure(&self, s: &str, size: f32, face: Face) -> f32 {
        unsafe {
            let f = Text::font(size, face);
            let old = SelectObject(self.dc, f as _);
            let t: Vec<u16> = s.encode_utf16().collect();
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32, &mut sz);
            SelectObject(self.dc, old);
            DeleteObject(f as _);
            sz.cx as f32
        }
    }

    /// One line, centred vertically in the box, cut with "…" if too long.
    fn draw(&self, pic: &mut Picture, s: &str, x: f32, y: f32, w: f32, h: f32, size: f32, face: Face, rgb: u32) {
        if s.is_empty() {
            return;
        }
        let rgb = themed(rgb);
        // (Windows had no memory for it: a notice without words.)
        if self.bits.is_null() {
            return;
        }
        unsafe {
            std::ptr::write_bytes(self.bits, 0, (self.w * self.h * 4) as usize);
            let f = Text::font(size, face);
            let old = SelectObject(self.dc, f as _);
            let mut t: Vec<u16> = s.encode_utf16().collect();
            let mut rc = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
            DrawTextW(self.dc, t.as_mut_ptr(), t.len() as i32, &mut rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            GdiFlush();
            SelectObject(self.dc, old);
            DeleteObject(f as _);
            let src = std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize);
            for py in (y.max(0.0) as u32)..((y + h) as u32).min(self.h) {
                for px in (x.max(0.0) as u32)..((x + w) as u32).min(self.w) {
                    let j = ((py * self.w + px) * 4) as usize;
                    let cov = src[j].max(src[j + 1]).max(src[j + 2]);
                    if cov > 0 {
                        pic.blend(px, py, rgb, cov as f32 / 255.0);
                    }
                }
            }
        }
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp as _);
            DeleteDC(self.dc);
        }
    }
}

/// A bookmark ribbon, in a 24-unit box.
const BOOKMARK: [(f32, f32); 5] = [(6.0, 3.0), (18.0, 3.0), (18.0, 21.0), (12.0, 17.0), (6.0, 21.0)];

/// A notice drawn without its timer bar or fade; `bar` is where the bar goes.
struct Drawn {
    pic: Picture,
    bar: Option<(f32, f32, f32, f32)>,
}

/// How big to draw: the screen's scale, kept small enough for the shared picture.
fn scale() -> f32 {
    let dpi = unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let d = GetDeviceCaps(dc, LOGPIXELSX as i32);
        ReleaseDC(std::ptr::null_mut(), dc);
        d
    };
    (dpi as f32 / 96.0).clamp(1.0, 1.8)
}

/// The thumbnail cut to 16:9 and sized to `w`×`h`.
fn load_thumb(path: &std::path::Path, w: u32, h: u32) -> Option<image::RgbImage> {
    let img = image::open(path).ok()?.to_rgb8();
    let (iw, ih) = img.dimensions();
    let (cw, ch) = if iw * 9 > ih * 16 { (ih * 16 / 9, ih) } else { (iw, iw * 9 / 16) };
    let cropped = image::imageops::crop_imm(&img, (iw - cw) / 2, (ih - ch) / 2, cw, ch).to_image();
    Some(image::imageops::resize(&cropped, w, h, image::imageops::FilterType::Triangle))
}

fn draw(n: &Notice, thumb: Option<&image::RgbImage>, s: f32) -> Drawn {
    let u = |v: f32| v * s;
    if n.style == Style::Pill {
        let probe = Text::new(1, 1);
        let tw = probe.measure(&n.title, u(12.0), Face::Bold);
        let (w, h) = ((u(12.0 + 12.0 + 8.0 + 14.0) + tw).ceil().min((MAX_W - MARGIN) as f32) as u32, u(32.0).ceil() as u32);
        let mut pic = Picture::new(w, h);
        pic.rrect(0.0, 0.0, w as f32, h as f32, h as f32 / 2.0, INK, 0.8);
        pic.icon(&BOOKMARK, u(12.0), (h as f32 - u(12.0)) / 2.0, u(12.0), GOLD);
        let text = Text::new(w, h);
        text.draw(&mut pic, &n.title, u(32.0), 0.0, w as f32 - u(32.0), h as f32, u(12.0), Face::Bold, TEXT);
        return Drawn { pic, bar: None };
    }
    let clip = matches!(n.style, Style::Clip { .. });
    let w = u(320.0);
    let card_h = if clip { u(78.0) } else if n.detail.is_empty() { u(50.0) } else { u(70.0) };
    let (pw, ph) = (w.ceil() as u32, card_h.ceil() as u32);
    let mut pic = Picture::new(pw, ph);
    pic.rrect(0.0, 0.0, w, card_h, u(14.0), INK, 0.88);
    pic.ring(0.0, 0.0, w, card_h, u(14.0), s.max(1.0), TEXT, 0.08);
    let text = Text::new(pw, ph);
    let mut x = u(12.0);
    if let Style::Clip { length } = &n.style {
        let (tx, ty, tw, th) = (u(12.0), u(12.0), u(96.0), u(54.0));
        match thumb {
            Some(img) => pic.image(img, tx, ty, u(8.0)),
            None => pic.rrect(tx, ty, tw, th, u(8.0), thumb_bg(), 1.0),
        }
        if !length.is_empty() {
            let lw = text.measure(length, u(10.0), Face::Mono) + u(8.0);
            let (bx, by, bh) = (tx + tw - u(4.0) - lw, ty + th - u(4.0) - u(14.0), u(14.0));
            pic.rrect(bx, by, lw, bh, u(4.0), INK, 0.75);
            text.draw(&mut pic, length, bx + u(4.0), by, lw, bh, u(10.0), Face::Mono, TEXT);
        }
        x = tx + tw + u(12.0);
        // The ring sits inside its box: the box starts left of the text's edge.
        pic.mark(x - u(1.5), u(13.0), u(18.0));
        text.draw(&mut pic, &n.title, x + u(20.0), u(12.0), w - x - u(32.0), u(20.0), u(14.0), Face::ExtraBold, TEXT);
    } else {
        text.draw(&mut pic, &n.title, x, u(12.0), w - x - u(12.0), u(20.0), u(14.0), Face::ExtraBold, TEXT);
    }
    text.draw(&mut pic, &n.detail, x, u(36.0), w - x - u(12.0), u(18.0), u(12.0), Face::Regular, SOFT);
    // The timer bar sits inside the card, under the title and detail.
    let bar_y = if clip { u(62.0) } else if n.detail.is_empty() { u(38.0) } else { u(60.0) };
    Drawn { pic, bar: Some((x, bar_y, w - x - u(12.0), u(3.0))) }
}

/// One frame: the drawn notice, its bar `left` (1 = full) and faded to `alpha`.
fn frame(d: &Drawn, left: f32, alpha: f32) -> Picture {
    let mut pic = d.pic.clone();
    if let Some((x, y, w, h)) = d.bar {
        pic.rrect(x, y, w, h, h / 2.0, TEXT, 0.12);
        if left > 0.0 {
            pic.rrect(x, y, (w * left).max(h), h, h / 2.0, ACCENT, 1.0);
        }
    }
    if alpha < 1.0 {
        for b in pic.px.iter_mut() {
            *b = (*b as f32 * alpha) as u8;
        }
    }
    pic
}

/// The shared-memory picture for the in-game hook.
struct Shared {
    map: HANDLE,
    view: *mut u8,
}

impl Shared {
    fn open() -> Option<Shared> {
        let size = std::mem::size_of::<SharedHeader>() + (MAX_W * MAX_H * 4) as usize;
        let name = wide(SHARED_NAME);
        unsafe {
            let map = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, size as u32, name.as_ptr());
            if map.is_null() {
                return None;
            }
            let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                CloseHandle(map);
                return None;
            }
            Some(Shared { map, view: view.Value as *mut u8 })
        }
    }

    fn write(&self, pic: Option<&Picture>, corner: u32) {
        unsafe {
            let hdr = self.view as *mut SharedHeader;
            // Seqlock: odd while writing, even once complete, so the game's
            // Present hook never uploads a half-written notice.
            let seq = std::sync::atomic::AtomicU32::from_ptr(std::ptr::addr_of_mut!((*hdr).seq));
            let next = seq.load(Ordering::Relaxed).wrapping_add(1) | 1;
            seq.store(next, Ordering::Relaxed);
            std::sync::atomic::fence(Ordering::SeqCst);
            std::ptr::addr_of_mut!((*hdr).magic).write_volatile(MAGIC);
            std::ptr::addr_of_mut!((*hdr).corner).write_volatile(corner);
            match pic {
                Some(p) if p.w <= MAX_W && p.h <= MAX_H => {
                    let dst = self.view.add(std::mem::size_of::<SharedHeader>());
                    std::ptr::copy_nonoverlapping(p.px.as_ptr(), dst, p.px.len());
                    std::ptr::addr_of_mut!((*hdr).width).write_volatile(p.w);
                    std::ptr::addr_of_mut!((*hdr).height).write_volatile(p.h);
                    std::ptr::addr_of_mut!((*hdr).visible).write_volatile(1);
                }
                _ => std::ptr::addr_of_mut!((*hdr).visible).write_volatile(0),
            }
            seq.store(next.wrapping_add(1), Ordering::Release);
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as _ });
            CloseHandle(self.map);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    DefWindowProcW(h, m, w, l)
}

fn create_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("LumaOverlayWindow");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    }
}

/// The space between a notice and the side of the screen. It's part of the
/// picture that's shown, so a notice sliding in is cut off at the edge
/// (and never crosses the monitor beside it).
const MARGIN: u32 = 24;

/// An area of the screen: (x, y, w, h).
type Area = (i32, i32, i32, i32);

/// Where notices go: the game's window, whether or not it's in front (its
/// monitor while it's minimized), else the monitor in use. `last` is the
/// monitor a game was last seen on, for when it has no window for a moment.
fn area(need: (i32, i32), last: &mut Option<(u32, Area)>) -> Area {
    let fg = crate::win::foreground();
    let pid = GAME_PID.load(Ordering::Relaxed);
    if pid == 0 {
        return crate::win::monitor_rect_of(fg);
    }
    let window = if crate::win::window_pid(fg) == pid { Some(fg) } else { crate::win::main_window_of(pid) };
    if let Some(h) = window {
        let monitor = crate::win::monitor_rect_of(h);
        *last = Some((pid, monitor));
        // (Too small to hold it, or minimized: the monitor's corner.)
        return crate::win::client_area(h).filter(|a| a.2 >= need.0 && a.3 >= need.1).unwrap_or(monitor);
    }
    match *last {
        // It has closed.
        _ if crate::win::started(pid).is_none() => crate::win::monitor_rect_of(fg),
        Some((p, monitor)) if p == pid => monitor,
        // Still starting: the main monitor, where games open.
        _ => crate::win::monitor_rect_of(0),
    }
}

/// Where a notice's picture (`w`×`h`, see `slid`) goes: the corner of `area`.
fn place(w: u32, h: u32, corner: u32, last: &mut Option<(u32, Area)>) -> POINT {
    let (w, h, margin) = (w as i32, h as i32, MARGIN as i32);
    let (ax, ay, aw, ah) = area((w + margin, h + 2 * margin + 40), last);
    let x = if corner % 2 == 1 { ax + aw - w } else { ax };
    let y = if corner >= 2 { ay + ah - h - margin - 40 } else { ay + margin };
    POINT { x, y }
}

/// The notice `shown` of the way in from its side (0 out of sight, 1 in
/// place), in a picture that reaches to that side.
fn slid(pic: &Picture, corner: u32, shown: f32) -> Picture {
    let mut out = Picture::new(pic.w + MARGIN, pic.h);
    let away = ((1.0 - shown) * out.w as f32).round() as i32;
    let x = if corner % 2 == 1 { away } else { MARGIN as i32 - away };
    // The part of each row that's in the picture.
    let from = (-x).clamp(0, pic.w as i32) as usize;
    let to = (out.w as i32 - x).clamp(0, pic.w as i32) as usize;
    if from >= to {
        return out;
    }
    let at = (x + from as i32) as usize;
    for y in 0..pic.h as usize {
        let (src, dst) = (y * pic.w as usize, y * out.w as usize);
        out.px[(dst + at) * 4..(dst + at + to - from) * 4].copy_from_slice(&pic.px[(src + from) * 4..(src + to) * 4]);
    }
    out
}

/// Puts the picture on screen at `pos`. `raise`: also bring the window to the
/// top (never to the front: the game keeps the keyboard and mouse).
fn show_layered(hwnd: HWND, pic: &Picture, pos: POINT, raise: bool) {
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = pic.w as i32;
        bi.bmiHeader.biHeight = -(pic.h as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
            return;
        }
        std::ptr::copy_nonoverlapping(pic.px.as_ptr(), bits as *mut u8, pic.px.len());
        let old = SelectObject(dc, bmp as _);
        let size = SIZE { cx: pic.w as i32, cy: pic.h as i32 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, screen, &pos, &size, dc, &src, 0, &blend, ULW_ALPHA);
        if raise {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        SelectObject(dc, old);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

/// The notice on screen now.
struct Live {
    notice: Notice,
    drawn: Drawn,
    scale: f32,
    pos: POINT,
    shown: Instant,
    until: Instant,
    /// When its window was last brought to the top.
    raised: Option<Instant>,
}

/// How long a notice takes to slide in and out, and to fade when it doesn't slide.
const SLIDE_IN: f32 = 0.32;
const SLIDE_OUT: f32 = 0.26;
const FADE_IN: f32 = 0.15;
const FADE_OUT: f32 = 0.3;

/// How often a notice is brought to the top again, and put back in its
/// corner: a game can put itself on top too, or be moved.
const RAISE_EVERY: Duration = Duration::from_millis(250);

/// How far in a notice is (0 to 1) `gone` seconds after it came, with `rest` left.
fn slide_at(gone: f32, rest: f32) -> f32 {
    let into = 1.0 - (1.0 - (gone / SLIDE_IN).clamp(0.0, 1.0)).powi(3);
    let out = 1.0 - (1.0 - (rest / SLIDE_OUT).clamp(0.0, 1.0)).powi(3);
    into.min(out)
}

fn run(rx: std::sync::mpsc::Receiver<Command>, wake: Arc<WakeEvent>, mut window_enabled: bool, mut corner: u32) {
    let hwnd = create_window();
    // Opened lazily only after the in-game hook is injected (saves 409 KB when unused).
    let mut shared: Option<Shared> = None;
    let mut live: Option<Live> = None;
    let mut last = None;
    loop {
        // Pump this thread's window messages.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(Command::Show(n)) => {
                    let s = scale();
                    let drawn = draw(&n, None, s);
                    let pos = place(drawn.pic.w + MARGIN, drawn.pic.h, corner, &mut last);
                    let now = Instant::now();
                    live = Some(Live { until: now + Duration::from_millis(n.ms), notice: n, drawn, scale: s, pos, shown: now, raised: None });
                }
                Ok(Command::Thumb(id, path)) => {
                    if let Some(l) = live.as_mut().filter(|l| l.notice.id == id) {
                        let (w, h) = ((96.0 * l.scale).round() as u32, (54.0 * l.scale).round() as u32);
                        if let Some(img) = load_thumb(&path, w, h) {
                            l.drawn = draw(&l.notice, Some(&img), l.scale);
                        }
                    }
                }
                Ok(Command::Corner(c)) => corner = c,
                Ok(Command::WindowEnabled(e)) => {
                    window_enabled = e;
                    if !e {
                        unsafe { ShowWindow(hwnd, SW_HIDE) };
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            break;
        }
        if shared.is_none() && SHARED_WANTED.load(std::sync::atomic::Ordering::Relaxed) {
            shared = Shared::open();
        }
        let mut moving = false;
        if let Some(l) = live.as_mut() {
            let now = Instant::now();
            if now >= l.until {
                live = None;
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                if let Some(s) = &shared {
                    s.write(None, corner);
                }
            } else {
                let total = (l.until - l.shown).as_secs_f32();
                let gone = (now - l.shown).as_secs_f32();
                let rest = total - gone;
                let slide = SLIDE.load(Ordering::Relaxed);
                let (shown, alpha) = if slide {
                    let shown = slide_at(gone, rest);
                    (shown, (shown * 2.0).min(1.0))
                } else {
                    (1.0, (gone / FADE_IN).min(rest / FADE_OUT).clamp(0.0, 1.0))
                };
                moving = slide && (gone < SLIDE_IN || rest < SLIDE_OUT);
                let pic = slid(&frame(&l.drawn, rest / total, alpha), corner, shown);
                if window_enabled && !hwnd.is_null() {
                    let raise = l.raised.is_none_or(|t| t.elapsed() >= RAISE_EVERY);
                    if raise {
                        l.pos = place(pic.w, pic.h, corner, &mut last);
                        l.raised = Some(now);
                    }
                    show_layered(hwnd, &pic, l.pos, raise);
                }
                if let Some(s) = &shared {
                    s.write(Some(&pic), corner);
                }
            }
        }
        // Sleep until a command, window message, or next animation frame (0 wakeups/sec idle).
        let wait = if moving { 8 } else if live.is_some() { 33 } else { INFINITE };
        unsafe { MsgWaitForMultipleObjects(1, &wake.0, 0, wait, QS_ALLINPUT) };
    }
    unsafe { DestroyWindow(hwnd) };
}

// ---------------- injection ----------------

/// Why Luma won't inject into a game, or None if it's allowed.
pub fn inject_blocked(game: &crate::games::RunningGame, allow: &[String]) -> Option<String> {
    if game.anti_cheat {
        return Some(format!("{} uses anti-cheat; using the overlay window instead", game.name));
    }
    if !allow.iter().any(|a| a.eq_ignore_ascii_case(&game.exe)) {
        return Some(format!("{} isn't on the in-game overlay list", game.exe));
    }
    if let Some(ac) = crate::games::anti_cheat_running() {
        return Some(format!("anti-cheat ({ac}) is running; using the overlay window instead"));
    }
    None
}

static SHARED_WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static INJECTED: parking_lot::Mutex<Vec<u32>> = parking_lot::Mutex::new(Vec::new());

/// The in-game overlay DLL, built into luma.exe (see build.rs).
static HOOK_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/luma_hook.dll"));

/// Writes the built-in overlay DLL to Luma's data folder (once per version:
/// the name has the version in it, so a game still holding an older one
/// never gets in the way) and returns where it is.
pub fn hook_dll_path() -> anyhow::Result<std::path::PathBuf> {
    if HOOK_DLL.is_empty() {
        anyhow::bail!("this build of Luma has no in-game overlay");
    }
    let path = crate::paths::data_dir().join(format!("luma_hook-{}.dll", env!("CARGO_PKG_VERSION")));
    let current = std::fs::metadata(&path).map(|m| m.len() == HOOK_DLL.len() as u64).unwrap_or(false) && std::fs::read(&path).map(|b| b == HOOK_DLL).unwrap_or(false);
    if !current {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, HOOK_DLL)?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            // In the way, and not Luma's (or another build's, that a game has open).
            return Err(anyhow::Error::from(e).context("couldn't replace the overlay's file"));
        }
    }
    // Older versions' copies, no longer used (skipped if a game still has one open).
    if let Ok(list) = std::fs::read_dir(crate::paths::data_dir()) {
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("luma_hook-") && name.ends_with(".dll") && e.path() != path {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(path)
}

/// Loads the overlay DLL into the game with LoadLibraryW.
pub fn inject(pid: u32) -> anyhow::Result<()> {
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    use windows_sys::Win32::System::Threading::*;
    if INJECTED.lock().contains(&pid) {
        return Ok(());
    }
    SHARED_WANTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let dll = hook_dll_path()?;
    let path = wide(&dll.to_string_lossy());
    unsafe {
        let proc_ = OpenProcess(PROCESS_CREATE_THREAD | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_QUERY_INFORMATION, 0, pid);
        if proc_.is_null() {
            anyhow::bail!("can't open the game process");
        }
        // A 32-bit game can't load it (and Windows' own code is elsewhere in
        // it: starting LoadLibraryW there would crash the game).
        let mut wow = 0;
        if IsWow64Process(proc_, &mut wow) == 0 || wow != 0 {
            CloseHandle(proc_);
            anyhow::bail!("it's a 32-bit game, which the in-game overlay doesn't work in");
        }
        let bytes = path.len() * 2;
        let mem = VirtualAllocEx(proc_, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if mem.is_null() {
            CloseHandle(proc_);
            anyhow::bail!("VirtualAllocEx failed");
        }
        let mut written = 0usize;
        if WriteProcessMemory(proc_, mem, path.as_ptr() as *const _, bytes, &mut written) == 0 || written != bytes {
            VirtualFreeEx(proc_, mem, 0, MEM_RELEASE);
            CloseHandle(proc_);
            anyhow::bail!("WriteProcessMemory failed");
        }
        let k32 = GetModuleHandleW(wide("kernel32.dll").as_ptr());
        let load = GetProcAddress(k32, c"LoadLibraryW".as_ptr() as *const u8);
        let Some(load) = load else {
            VirtualFreeEx(proc_, mem, 0, MEM_RELEASE);
            CloseHandle(proc_);
            anyhow::bail!("LoadLibraryW not found");
        };
        let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute(load));
        let th = CreateRemoteThread(proc_, std::ptr::null(), 0, start, mem, 0, std::ptr::null_mut());
        if th.is_null() {
            VirtualFreeEx(proc_, mem, 0, MEM_RELEASE);
            CloseHandle(proc_);
            anyhow::bail!("CreateRemoteThread failed");
        }
        let wait = WaitForSingleObject(th, 5000);
        CloseHandle(th);
        // Only free the path buffer once LoadLibraryW has actually returned.
        // If the game didn't respond in time, freeing it while the remote
        // thread may still read it could crash the game.
        if wait == WAIT_OBJECT_0 {
            VirtualFreeEx(proc_, mem, 0, MEM_RELEASE);
        } else {
            crate::paths::log(format!("in-game overlay: waited over 5 s for pid {pid} (wait={wait:#x}); leaving the path buffer in place so the game can't crash"));
        }
        CloseHandle(proc_);
    }
    let mut injected = INJECTED.lock();
    // Games launched over a long session: only the recent ones matter (an
    // old process id is a game that's long closed).
    if injected.len() >= 64 {
        injected.drain(..32);
    }
    injected.push(pid);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 10×1 picture of one colour.
    fn strip() -> Picture {
        Picture { w: 10, h: 1, px: vec![255; 40] }
    }

    /// Where its pixels are: (first, how many).
    fn lit(p: &Picture) -> (usize, usize) {
        let on: Vec<usize> = (0..p.w as usize).filter(|x| p.px[x * 4] > 0).collect();
        (on.first().copied().unwrap_or(0), on.len())
    }

    #[test]
    fn slides_in_from_its_side() {
        let m = MARGIN as usize;
        // In place: the margin between it and the side.
        assert_eq!(lit(&slid(&strip(), 1, 1.0)), (0, 10));
        assert_eq!(lit(&slid(&strip(), 0, 1.0)), (m, 10));
        // Out of sight.
        assert_eq!(lit(&slid(&strip(), 1, 0.0)).1, 0);
        assert_eq!(lit(&slid(&strip(), 0, 0.0)).1, 0);
        // Part of the way: against the side it comes from.
        let part = 4.0 / (m as f32 + 10.0);
        assert_eq!(lit(&slid(&strip(), 3, part)), (m + 6, 4));
        assert_eq!(lit(&slid(&strip(), 2, part)), (0, 4));
    }

    #[test]
    fn slide_starts_out_and_ends_out() {
        assert_eq!(slide_at(0.0, 4.0), 0.0);
        assert_eq!(slide_at(SLIDE_IN, 3.0), 1.0);
        assert_eq!(slide_at(4.0, 0.0), 0.0);
        assert!(slide_at(0.05, 4.0) > 0.3);
    }
}
