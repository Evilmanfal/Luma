//! Small Win32 helpers: keys, windows, processes.

use windows_sys::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub type Hwnd = isize;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Whether a key (or mouse button) is held right now.
pub fn key_down(vk: i32) -> bool {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

pub fn foreground() -> Hwnd {
    unsafe { GetForegroundWindow() as Hwnd }
}

pub fn window_pid(h: Hwnd) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h as HWND, &mut pid) };
    pid
}

pub fn window_rect(h: Hwnd) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { GetWindowRect(h as HWND, &mut r) } != 0).then_some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// The window still exists and is shown (not closed, hidden or minimized away).
pub fn window_alive(h: Hwnd) -> bool {
    unsafe { IsWindow(h as HWND) != 0 && IsWindowVisible(h as HWND) != 0 }
}

/// The window fills its whole monitor (full screen or borderless full screen).
pub fn covers_monitor(h: Hwnd) -> bool {
    let Some((x, y, w, hh)) = window_rect(h) else { return false };
    let (mx, my, mw, mh) = monitor_rect_of(h);
    x <= mx && y <= my && x + w >= mx + mw && y + hh >= my + mh
}

/// A window's title text.
pub fn window_title(h: Hwnd) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
}

pub fn is_visible(h: Hwnd) -> bool {
    unsafe { IsWindowVisible(h as HWND) != 0 && IsIconic(h as HWND) == 0 }
}

/// A running process: id and exe file name.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub exe: String,
}

/// The name a program gives itself in its file details ("FileDescription",
/// else "ProductName"), like Explorer's Properties → Details; "" if none.
pub fn exe_description(path: &std::path::Path) -> String {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let p = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(p.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return String::new();
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(p.as_ptr(), 0, size, data.as_mut_ptr() as *mut _) == 0 {
            return String::new();
        }
        // The first language the file has strings for.
        let mut tr: *mut u16 = std::ptr::null_mut();
        let mut len = 0u32;
        let lang = if VerQueryValueW(data.as_ptr() as *const _, wide("\\VarFileInfo\\Translation").as_ptr(), &mut tr as *mut _ as *mut _, &mut len) != 0 && len >= 4 {
            format!("{:04x}{:04x}", *tr, *tr.add(1))
        } else {
            "040904b0".to_string()
        };
        for key in ["FileDescription", "ProductName"] {
            let q = wide(&format!("\\StringFileInfo\\{lang}\\{key}"));
            let mut v: *mut u16 = std::ptr::null_mut();
            let mut n = 0u32;
            if VerQueryValueW(data.as_ptr() as *const _, q.as_ptr(), &mut v as *mut _ as *mut _, &mut n) != 0 && n > 1 {
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(v, n as usize - 1)).trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        String::new()
    }
}

/// A process's full exe path (needs only "limited query" access, which games allow).
pub fn process_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Every running process (Toolhelp; no helper processes are spawned).
pub fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.push(Process { pid: e.th32ProcessID, exe: String::from_utf16_lossy(&e.szExeFile[..len]) });
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

/// The biggest visible top-level window of a process (its main game window),
/// minimized ones counted at their normal size.
pub fn main_window_of(pid: u32) -> Option<Hwnd> {
    struct Search {
        pid: u32,
        best: Option<(Hwnd, i64)>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: isize) -> i32 {
        let s = &mut *(lp as *mut Search);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == s.pid && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(h, &mut r);
            // Minimized (alt-tabbed out of a game): its size is a tiny title
            // bar, so measure the size it has when it's back on screen.
            if IsIconic(h) != 0 {
                let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                if GetWindowPlacement(h, &mut wp) != 0 {
                    r = wp.rcNormalPosition;
                }
            }
            let area = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
            if area > 200 * 200 && s.best.map(|(_, a)| area > a).unwrap_or(true) {
                s.best = Some((h as Hwnd, area));
            }
        }
        1
    }
    let mut s = Search { pid, best: None };
    unsafe { EnumWindows(Some(cb), &mut s as *mut Search as isize) };
    s.best.map(|(h, _)| h)
}

/// The monitor rectangle a window is on: (x, y, w, h).
/// The monitor (HMONITOR) a window is on.
pub fn monitor_of(h: Hwnd) -> isize {
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTOPRIMARY};
    unsafe { MonitorFromWindow(h as HWND, MONITOR_DEFAULTTOPRIMARY) as isize }
}

pub fn monitor_rect_of(h: Hwnd) -> (i32, i32, i32, i32) {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    unsafe {
        let m = MonitorFromWindow(h as HWND, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(m, &mut info);
        let r = info.rcMonitor;
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}

/// Opens a file or folder with its default app (Explorer for folders).
pub fn shell_open(path: &str) {
    let path = path.to_string();
    shell_execute_in_background(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let p = wide(&path);
        let verb = wide("open");
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), p.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    });
}

/// Shows a file selected in Explorer.
pub fn reveal_in_explorer(path: &str) {
    let path = path.to_string();
    shell_execute_in_background(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let args = wide(&format!("/select,\"{path}\""));
        let exe = wide("explorer.exe");
        let verb = wide("open");
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), exe.as_ptr(), args.as_ptr(), std::ptr::null(), SW_SHOWNORMAL);
        }
    });
}

/// Runs a ShellExecute call on its own thread. On the window's thread it
/// would run Windows' message loop while it works, feeding Luma's window its
/// own events in the middle of a click, which crashed Luma ("RefCell already
/// borrowed"). Windows wants COM set up on the thread that calls it.
fn shell_execute_in_background(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
        f();
        if com {
            unsafe { CoUninitialize() };
        }
    });
}

const CF_HDROP: u32 = 15;

/// A file list as Windows passes it around (CF_HDROP): a DROPFILES header,
/// then each path, each ending in a nul, and one more nul at the end. Null
/// if it couldn't be made.
fn drop_files(paths: &[&str]) -> *mut core::ffi::c_void {
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    #[repr(C)]
    struct DropFiles {
        p_files: u32,
        pt: (i32, i32),
        f_nc: i32,
        f_wide: i32,
    }
    let w: Vec<u16> = paths.iter().flat_map(|p| p.encode_utf16().chain([0])).chain([0]).collect();
    let size = std::mem::size_of::<DropFiles>() + w.len() * 2;
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, size);
        if h.is_null() {
            return h;
        }
        let p = GlobalLock(h) as *mut u8;
        let df = DropFiles { p_files: std::mem::size_of::<DropFiles>() as u32, pt: (0, 0), f_nc: 0, f_wide: 1 };
        std::ptr::write_unaligned(p as *mut DropFiles, df);
        std::ptr::copy_nonoverlapping(w.as_ptr() as *const u8, p.add(std::mem::size_of::<DropFiles>()), w.len() * 2);
        GlobalUnlock(h);
        h
    }
}

/// Puts a file on the clipboard (CF_HDROP) so it can be pasted into Discord etc.
pub fn copy_file_to_clipboard(path: &str) -> bool {
    let h = drop_files(&[path]);
    !h.is_null() && unsafe { set_clipboard(CF_HDROP, h) }
}

/// Drags files out of Luma, as Explorer does: into Discord, a browser's
/// upload box, Explorer (which copies them) or any app that takes files.
/// Windows draws the picture under the mouse. Returns when they're dropped
/// (true) or the drag is called off.
///
/// It runs Windows' own drag loop, which handles the window's messages
/// meanwhile, so it must not be called while GPUI is handling an event:
/// spawn it.
pub fn drag_files(paths: &[std::path::PathBuf]) -> bool {
    use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::DROPEFFECT_COPY;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ILFree, SHCreateDataObject, SHDoDragDrop, SHParseDisplayName};
    let mut ids: Vec<*mut ITEMIDLIST> = Vec::new();
    for p in paths {
        let w = wide(&p.to_string_lossy());
        let mut id = std::ptr::null_mut();
        if unsafe { SHParseDisplayName(windows::core::PCWSTR(w.as_ptr()), None, &mut id, 0, None) }.is_ok() && !id.is_null() {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return false;
    }
    let dropped = (|| unsafe {
        // Full paths from the desktop, so the files can be in different folders.
        let list: Vec<*const ITEMIDLIST> = ids.iter().map(|i| *i as *const _).collect();
        let data: IDataObject = SHCreateDataObject(None, Some(&list), None).ok()?;
        // Apps that only read a plain file list (CF_HDROP) get one too.
        let format = FORMATETC { cfFormat: CF_HDROP as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        if data.QueryGetData(&format).is_err() {
            let names: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            let h = drop_files(&names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
            if !h.is_null() {
                let medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: windows::Win32::Foundation::HGLOBAL(h) }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
                // Taken over by the data object (freed with it).
                let _ = data.SetData(&format, &medium, true);
            }
        }
        // Copy only: Luma's clips stay where they are.
        Some(SHDoDragDrop(None, &data, None, DROPEFFECT_COPY).is_ok_and(|e| e != Default::default()))
    })()
    .unwrap_or(false);
    for id in ids {
        unsafe { ILFree(Some(id)) };
    }
    dropped
}

/// Puts text on the clipboard. Returns false when Windows refused it.
pub fn copy_text_to_clipboard(text: &str) -> bool {
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let w = wide(text);
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        if h.is_null() {
            return false;
        }
        let p = GlobalLock(h) as *mut u16;
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        GlobalUnlock(h);
        set_clipboard(CF_UNICODETEXT, h)
    }
}

/// Puts `h` (moveable global memory) on the clipboard as `format`. Another
/// app (a clipboard manager, Discord...) can hold the clipboard for a
/// moment, so opening it is tried a few times. On failure `h` is freed.
unsafe fn set_clipboard(format: u32, h: *mut core::ffi::c_void) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    // With no owner window, Windows may refuse the data after EmptyClipboard.
    let owner = GetActiveWindow();
    let mut open = false;
    for _ in 0..20 {
        if OpenClipboard(owner) != 0 {
            open = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !open {
        GlobalFree(h);
        return false;
    }
    let ok = EmptyClipboard() != 0 && !SetClipboardData(format, h as _).is_null();
    CloseClipboard();
    if !ok {
        // The clipboard only takes ownership of `h` when SetClipboardData works.
        GlobalFree(h);
    }
    ok
}

/// Short system sound when a clip is saved.
pub fn beep_saved() {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    // Off the window's thread: a slow sound device can take seconds to open.
    std::thread::spawn(|| {
        let alias = wide("SystemAsterisk");
        unsafe {
            PlaySoundW(alias.as_ptr(), std::ptr::null_mut(), SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
        }
    });
}
