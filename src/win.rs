//! Small Win32 helpers: keys, windows, processes.

use windows_sys::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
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

/// The inside of a window (without its title bar and borders), on screen.
pub fn client_area(h: Hwnd) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut at = POINT { x: 0, y: 0 };
    let ok = unsafe { GetClientRect(h as HWND, &mut r) != 0 && ClientToScreen(h as HWND, &mut at) != 0 };
    (ok && r.right > 0 && r.bottom > 0).then_some((at.x, at.y, r.right, r.bottom))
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
        // `n` characters of what Windows found, which is somewhere in `data`.
        let read = |p: *const u16, n: usize| -> Option<Vec<u16>> {
            let from = (p as usize).checked_sub(data.as_ptr() as usize)?;
            let bytes = data.get(from..from.checked_add(n.checked_mul(2)?)?)?;
            Some(bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())
        };
        // The first language the file has strings for.
        let mut tr: *mut u16 = std::ptr::null_mut();
        let mut len = 0u32;
        let found = VerQueryValueW(data.as_ptr() as *const _, wide("\\VarFileInfo\\Translation").as_ptr(), &mut tr as *mut _ as *mut _, &mut len) != 0 && len >= 4;
        let lang = found.then(|| read(tr, 2)).flatten().map_or_else(|| "040904b0".to_string(), |t| format!("{:04x}{:04x}", t[0], t[1]));
        for key in ["FileDescription", "ProductName"] {
            let q = wide(&format!("\\StringFileInfo\\{lang}\\{key}"));
            let mut v: *mut u16 = std::ptr::null_mut();
            let mut n = 0u32;
            if VerQueryValueW(data.as_ptr() as *const _, q.as_ptr(), &mut v as *mut _ as *mut _, &mut n) != 0 && n > 1 {
                let s = String::from_utf16_lossy(&read(v, n as usize - 1).unwrap_or_default()).trim().to_string();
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

/// The biggest visible top-level window of each process in `pids` (single `EnumWindows` pass).
pub fn main_windows_of(pids: &[u32]) -> std::collections::HashMap<u32, Hwnd> {
    use std::collections::HashMap;
    if pids.is_empty() {
        return HashMap::new();
    }
    struct Search<'a> {
        pids: &'a [u32],
        best: HashMap<u32, (Hwnd, i64)>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: isize) -> i32 {
        let s = &mut *(lp as *mut Search);
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if s.pids.contains(&pid) && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(h, &mut r);
            if IsIconic(h) != 0 {
                let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                if GetWindowPlacement(h, &mut wp) != 0 {
                    r = wp.rcNormalPosition;
                }
            }
            let area = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
            if area > 200 * 200 && s.best.get(&pid).map(|(_, a)| area > *a).unwrap_or(true) {
                s.best.insert(pid, (h as Hwnd, area));
            }
        }
        1
    }
    let mut s = Search { pids, best: HashMap::new() };
    unsafe { EnumWindows(Some(cb), &mut s as *mut Search as isize) };
    s.best.into_iter().map(|(pid, (h, _))| (pid, h)).collect()
}

/// The biggest visible top-level window of a process (its main game window),
/// minimized ones counted at their normal size.
pub fn main_window_of(pid: u32) -> Option<Hwnd> {
    main_windows_of(&[pid]).remove(&pid)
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

/// `url` if it's an ordinary web page's: https, with a site's name (not an
/// address of this PC or its network) and nothing odd in it. For links and
/// videos that came from somewhere else (Medal's replies): anything else
/// (`file:`, another program's links, a network share) isn't to be opened.
pub fn https_url(url: &str) -> Option<String> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let u = reqwest::Url::parse(url).ok()?;
    let host = u.host_str()?.trim_end_matches('.');
    let named = host.contains('.') && !host.ends_with(".localhost") && !host.starts_with('[') && host.parse::<std::net::IpAddr>().is_err();
    (u.scheme() == "https" && named && u.username().is_empty() && u.password().is_none()).then(|| u.to_string())
}

/// Opens a web page (see `https_url`) in the browser.
pub fn open_web(url: &str) {
    match https_url(url) {
        Some(u) => shell_open(&u),
        None => crate::paths::log(format!("not opened, not a web page: {:.80}", url.split('?').next().unwrap_or(""))),
    }
}

/// Command-line arguments as one string, each quoted so that the program
/// started gets exactly these (the rules of `CommandLineToArgvW`).
pub fn join_args(args: &[String]) -> String {
    let mut out = String::new();
    for a in args {
        if !out.is_empty() {
            out.push(' ');
        }
        if !a.is_empty() && !a.contains([' ', '\t', '\n', '\x0b', '"']) {
            out.push_str(a);
            continue;
        }
        out.push('"');
        let mut slashes = 0;
        for c in a.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    // The backslashes before a quote are doubled, and it gets its own.
                    out.extend(std::iter::repeat_n('\\', slashes + 1));
                    slashes = 0;
                }
                _ => slashes = 0,
            }
            out.push(c);
        }
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push('"');
    }
    out
}

/// When a process started: with its id, which one it is (ids are used again).
pub fn started(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let none = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut made, mut b, mut c, mut d) = (none, none, none, none);
        let ok = GetProcessTimes(h, &mut made, &mut b, &mut c, &mut d) != 0;
        CloseHandle(h);
        ok.then_some((made.dwHighDateTime as u64) << 32 | made.dwLowDateTime as u64)
    }
}

/// Shows a file selected in Explorer.
pub fn reveal_in_explorer(path: &str) {
    let path = path.to_string();
    shell_execute_in_background(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let args = wide(&format!("/select,\"{path}\""));
        // Windows' own, by its full path.
        let exe = wide(&std::env::var("SystemRoot").map(|r| format!("{r}\\explorer.exe")).unwrap_or_else(|_| "explorer.exe".into()));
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
        if p.is_null() {
            windows_sys::Win32::Foundation::GlobalFree(h);
            return std::ptr::null_mut();
        }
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
        if p.is_null() {
            windows_sys::Win32::Foundation::GlobalFree(h);
            return false;
        }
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


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages() {
        for ok in ["https://medal.tv/clips/1?x=a%20b", "https://cdn.medal.tv/v.mp4"] {
            assert_eq!(https_url(ok).as_deref(), Some(ok));
        }
        for bad in ["http://medal.tv", "file:///C:/Windows/System32/calc.exe", "ms-msdt:/id", r"\\host\share\a.mp4", r"C:\a.exe", "https://127.0.0.1/a", "https://[::1]/a", "https://localhost/a", "https://192.168.0.1/", "https://a@medal.tv/", "https://medal.tv/a b", "https://", ""] {
            assert_eq!(https_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn arguments_come_back_the_same() {
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        let args: Vec<String> = ["--minimized", r"C:\My clips\", r#"a"b"#, "", r#"end\\""#, "tab\there"].iter().map(|s| s.to_string()).collect();
        let line = wide(&format!("luma.exe {}", join_args(&args)));
        let mut n = 0;
        let back: Vec<String> = unsafe {
            let p = CommandLineToArgvW(line.as_ptr(), &mut n);
            (1..n as usize)
                .map(|i| {
                    let s = *p.add(i);
                    let len = (0..).take_while(|k| *s.add(*k) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(s, len))
                })
                .collect()
        };
        assert_eq!(back, args);
    }
}
