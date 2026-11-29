//! In-game notices ("Clip saved", recording dot), shown two ways:
//!
//! 1. A click-through, never-focused, topmost layered window drawn with GDI
//!    (works over borderless games, safe with every anti-cheat).
//! 2. Optionally, inside the game itself through `luma_hook.dll` (a DirectX 11
//!    Present hook). Luma only injects it into games on the user's allow list
//!    that have no anti-cheat, and never while an anti-cheat process runs.
//!    Both read the same picture, which Luma writes to shared memory.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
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

pub enum Command {
    Toast { title: String, detail: String, ms: u64 },
    Recording(bool),
    Corner(u32),
    WindowEnabled(bool),
    Quit,
}

#[derive(Clone)]
pub struct Overlay {
    tx: std::sync::mpsc::Sender<Command>,
}

pub fn corner_index(name: &str) -> u32 {
    match name {
        "top-left" => 0,
        "bottom-left" => 2,
        "bottom-right" => 3,
        _ => 1,
    }
}

impl Overlay {
    pub fn start(window_enabled: bool, corner: u32) -> Overlay {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("luma-overlay".into()).spawn(move || run(rx, window_enabled, corner)).expect("overlay thread");
        Overlay { tx }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    pub fn toast(&self, title: impl Into<String>, detail: impl Into<String>) {
        self.send(Command::Toast { title: title.into(), detail: detail.into(), ms: 2600 });
    }
}

/// A premultiplied BGRA picture.
struct Picture {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

/// Draws a notice: dark rounded card, accent bar, title + detail.
fn render(title: &str, detail: &str, recording: bool) -> Picture {
    let (w, h) = (340u32, if detail.is_empty() { 46u32 } else { 64u32 });
    let mut px = vec![0u8; (w * h * 4) as usize];
    // Card background with rounded corners (radius 10), ~85% opaque.
    let r = 10i32;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let cx = x.clamp(r, w as i32 - 1 - r);
            let cy = y.clamp(r, h as i32 - 1 - r);
            let d = (((x - cx).pow(2) + (y - cy).pow(2)) as f32).sqrt();
            let cover = (r as f32 + 0.5 - d).clamp(0.0, 1.0);
            let a = 0.86 * cover;
            // Accent bar in Luma's orange (theme ACCENT 0xff5a3c).
            let (cr, cg, cb) = if x < 4 { (0xffu8, 0x5au8, 0x3cu8) } else { (0x1cu8, 0x1cu8, 0x22u8) };
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            px[i] = (cb as f32 * a) as u8;
            px[i + 1] = (cg as f32 * a) as u8;
            px[i + 2] = (cr as f32 * a) as u8;
            px[i + 3] = (255.0 * a) as u8;
        }
    }
    // Text: rendered white-on-black with GDI, then used as coverage.
    let mask = text_mask(w, h, title, detail, recording);
    for i in 0..(w * h) as usize {
        let cov = mask[i] as f32 / 255.0;
        if cov <= 0.0 {
            continue;
        }
        let j = i * 4;
        let (tr, tg, tb) = (0xe9 as f32, 0xea as f32, 0xee as f32);
        let a_bg = px[j + 3] as f32 / 255.0;
        let a = cov + a_bg * (1.0 - cov);
        px[j] = (tb * cov + px[j] as f32 * (1.0 - cov)) as u8;
        px[j + 1] = (tg * cov + px[j + 1] as f32 * (1.0 - cov)) as u8;
        px[j + 2] = (tr * cov + px[j + 2] as f32 * (1.0 - cov)) as u8;
        px[j + 3] = (a * 255.0) as u8;
    }
    if recording {
        // Red dot at the right.
        let (dx, dy, rad) = (w as f32 - 20.0, 23.0f32, 5.0f32);
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f32 - dx).powi(2) + (y as f32 - dy).powi(2)).sqrt();
                let c = (rad + 0.5 - d).clamp(0.0, 1.0);
                if c > 0.0 {
                    let j = ((y * w + x) * 4) as usize;
                    px[j] = (0x5e as f32 * c + px[j] as f32 * (1.0 - c)) as u8;
                    px[j + 1] = (0x60 as f32 * c + px[j + 1] as f32 * (1.0 - c)) as u8;
                    px[j + 2] = (0xe8 as f32 * c + px[j + 2] as f32 * (1.0 - c)) as u8;
                    px[j + 3] = (255.0 * c + px[j + 3] as f32 * (1.0 - c)) as u8;
                }
            }
        }
    }
    Picture { w, h, px }
}

fn text_mask(w: u32, h: u32, title: &str, detail: &str, _recording: bool) -> Vec<u8> {
    let mut out = vec![0u8; (w * h) as usize];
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
        let face = wide("Segoe UI");
        let big = CreateFontW(-15, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let small = CreateFontW(-12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let mut t: Vec<u16> = title.encode_utf16().collect();
        let mut rc = RECT { left: 16, top: if detail.is_empty() { 13 } else { 11 }, right: w as i32 - 34, bottom: 34 };
        SelectObject(dc, big as _);
        DrawTextW(dc, t.as_mut_ptr(), t.len() as i32, &mut rc, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        if !detail.is_empty() {
            let mut d: Vec<u16> = detail.encode_utf16().collect();
            let mut rc2 = RECT { left: 16, top: 34, right: w as i32 - 12, bottom: h as i32 - 6 };
            SelectObject(dc, small as _);
            DrawTextW(dc, d.as_mut_ptr(), d.len() as i32, &mut rc2, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
        GdiFlush();
        let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
        for i in 0..(w * h) as usize {
            let j = i * 4;
            out[i] = src[j].max(src[j + 1]).max(src[j + 2]);
        }
        SelectObject(dc, old);
        DeleteObject(big as _);
        DeleteObject(small as _);
        DeleteObject(bmp as _);
        DeleteDC(dc);
    }
    out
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
            let hdr = &mut *(self.view as *mut SharedHeader);
            hdr.magic = MAGIC;
            hdr.corner = corner;
            match pic {
                Some(p) if p.w <= MAX_W && p.h <= MAX_H => {
                    let dst = self.view.add(std::mem::size_of::<SharedHeader>());
                    std::ptr::copy_nonoverlapping(p.px.as_ptr(), dst, p.px.len());
                    hdr.width = p.w;
                    hdr.height = p.h;
                    hdr.visible = 1;
                }
                _ => hdr.visible = 0,
            }
            hdr.seq = hdr.seq.wrapping_add(1);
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

/// Puts the picture on screen in the corner of the monitor the foreground window is on.
fn show_layered(hwnd: HWND, pic: &Picture, corner: u32) {
    unsafe {
        let fg = GetForegroundWindow();
        let (mx, my, mw, mh) = crate::win::monitor_rect_of(fg as isize);
        let margin = 24;
        let x = if corner % 2 == 1 { mx + mw - pic.w as i32 - margin } else { mx + margin };
        let y = if corner >= 2 { my + mh - pic.h as i32 - margin - 40 } else { my + margin };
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
        std::ptr::copy_nonoverlapping(pic.px.as_ptr(), bits as *mut u8, pic.px.len());
        let old = SelectObject(dc, bmp as _);
        let pos = POINT { x, y };
        let size = SIZE { cx: pic.w as i32, cy: pic.h as i32 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, screen, &pos, &size, dc, &src, 0, &blend, ULW_ALPHA);
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        SelectObject(dc, old);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

fn run(rx: std::sync::mpsc::Receiver<Command>, mut window_enabled: bool, mut corner: u32) {
    let hwnd = create_window();
    let shared = Shared::open();
    let mut hide_at: Option<Instant> = None;
    let mut recording = false;
    let mut current: Option<(String, String)> = None;
    loop {
        // Pump this thread's window messages.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let cmd = rx.recv_timeout(Duration::from_millis(50));
        let mut redraw = false;
        match cmd {
            Ok(Command::Toast { title, detail, ms }) => {
                current = Some((title, detail));
                hide_at = Some(Instant::now() + Duration::from_millis(ms));
                redraw = true;
            }
            Ok(Command::Recording(r)) => {
                recording = r;
                redraw = current.is_some();
            }
            Ok(Command::Corner(c)) => corner = c,
            Ok(Command::WindowEnabled(e)) => {
                window_enabled = e;
                if !e {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
            }
            Ok(Command::Quit) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(t) = hide_at {
            if Instant::now() >= t {
                hide_at = None;
                current = None;
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                if let Some(s) = &shared {
                    s.write(None, corner);
                }
            }
        }
        if redraw {
            if let Some((t, d)) = &current {
                let pic = render(t, d, recording);
                if window_enabled && !hwnd.is_null() {
                    show_layered(hwnd, &pic, corner);
                }
                if let Some(s) = &shared {
                    s.write(Some(&pic), corner);
                }
            }
        }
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
            // In use by a game that's still running it: that copy is fine to keep using.
            if !path.exists() {
                return Err(e.into());
            }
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
    let dll = hook_dll_path()?;
    let path = wide(&dll.to_string_lossy());
    unsafe {
        let proc_ = OpenProcess(PROCESS_CREATE_THREAD | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_QUERY_INFORMATION, 0, pid);
        if proc_.is_null() {
            anyhow::bail!("can't open the game process");
        }
        let bytes = path.len() * 2;
        let mem = VirtualAllocEx(proc_, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if mem.is_null() {
            CloseHandle(proc_);
            anyhow::bail!("VirtualAllocEx failed");
        }
        WriteProcessMemory(proc_, mem, path.as_ptr() as *const _, bytes, std::ptr::null_mut());
        let k32 = GetModuleHandleW(wide("kernel32.dll").as_ptr());
        let load = GetProcAddress(k32, c"LoadLibraryW".as_ptr() as *const u8);
        let Some(load) = load else {
            CloseHandle(proc_);
            anyhow::bail!("LoadLibraryW not found");
        };
        let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute(load));
        let th = CreateRemoteThread(proc_, std::ptr::null(), 0, start, mem, 0, std::ptr::null_mut());
        if th.is_null() {
            CloseHandle(proc_);
            anyhow::bail!("CreateRemoteThread failed");
        }
        WaitForSingleObject(th, 5000);
        CloseHandle(th);
        VirtualFreeEx(proc_, mem, 0, MEM_RELEASE);
        CloseHandle(proc_);
    }
    INJECTED.lock().push(pid);
    Ok(())
}
