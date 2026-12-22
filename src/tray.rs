//! Notification-area (tray) icon, plus balloon notifications, written directly against Win32 (copied from Neo). It runs on GPUI's own
//! message loop (same thread), so there's no extra event loop or thread.
//! Windows 10/11 shows the balloons as regular toasts titled "Luma" (from the
//! exe's version info), with no installer or app registration needed.
//! Clicking the icon opens Luma's tray popover (`ui::tray_menu`).

use std::sync::{Mutex, OnceLock};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_USER,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT,
    NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, GetCursorPos, GetSystemMetrics,
    IsIconic, LoadImageW, RegisterClassW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow, SetWindowPos, ShowWindow,
    HICON, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, SM_CYICON,
    SM_CYSMICON, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW, WM_APP, WM_CONTEXTMENU, WM_SETICON, WNDCLASSW,
};

use crate::ui::mark;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayEvent {
    /// A notification clicked.
    Open,
    /// The icon clicked (either button, or chosen with the keyboard): the popover.
    Popover,
    /// Explorer restarted; the icon must be added again.
    Readd,
}

/// Where tray clicks go; replaced each time the icon is created (the
/// "Exit into tray" setting can be turned off and on again).
static EVENTS: Mutex<Option<async_channel::Sender<TrayEvent>>> = Mutex::new(None);
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// Windows is about to sleep, has woken up, or is shutting down.
#[derive(Clone, Copy, Debug)]
pub enum PowerEvent {
    Suspend,
    Resume,
    EndSession,
}

static POWER: OnceLock<Box<dyn Fn(PowerEvent) + Send + Sync>> = OnceLock::new();

/// Runs `f` for sleep, wake-up and shutdown. The tray's hidden window hears
/// these, open window or not. `f` runs right away, on the UI thread, because
/// Windows waits only a moment before it sleeps or shuts down.
pub fn on_power(f: impl Fn(PowerEvent) + Send + Sync + 'static) {
    let _ = POWER.set(Box::new(f));
}

fn power(e: PowerEvent) {
    if let Some(f) = POWER.get() {
        f(e);
    }
}

const WM_TRAY: u32 = WM_APP + 1;
/// Keyboard "select" on the icon (NIN_SELECT | NINF_KEY).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

fn send(event: TrayEvent) {
    if let Some(tx) = EVENTS.lock().ok().and_then(|g| g.clone()) {
        let _ = tx.try_send(event);
    }
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    big_icon: HICON,
    /// The icons are the exe's, loaded here (until a `ThemedIcon` replaces them).
    loaded: bool,
}

impl Tray {
    /// Creates the icon. Must be called on the GPUI (main) thread.
    pub fn new() -> Option<(Tray, async_channel::Receiver<TrayEvent>)> {
        let (tx, rx) = async_channel::unbounded();
        *EVENTS.lock().ok()? = Some(tx);
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let class = wide("LumaTrayWindow");
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = hinst;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            // A hidden top-level window (not message-only) so it also hears
            // the "TaskbarCreated" broadcast when Explorer restarts.
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
            let load = |cx, cy| {
                LoadImageW(hinst, 1usize as *const u16, IMAGE_ICON, GetSystemMetrics(cx), GetSystemMetrics(cy), LR_DEFAULTCOLOR)
                    as HICON
            };
            let tray = Tray { hwnd, icon: load(SM_CXSMICON, SM_CYSMICON), big_icon: load(SM_CXICON, SM_CYICON), loaded: true };
            tray.add();
            Some((tray, rx))
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = 1;
        d
    }

    /// Adds the icon (again, after Explorer restarts).
    pub fn add(&self) {
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        copy_wide(&mut d.szTip, "Luma");
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &d);
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    /// Shows `icon` in the tray, and `big` in its notifications. They stay
    /// the caller's: it destroys them, after giving the tray others.
    fn set_icon(&mut self, icon: HICON, big: HICON) {
        let old = (self.loaded, self.icon, self.big_icon);
        (self.icon, self.big_icon, self.loaded) = (icon, big, false);
        let mut d = self.data();
        d.uFlags = NIF_ICON;
        d.hIcon = icon;
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &d);
            if old.0 {
                DestroyIcon(old.1);
                DestroyIcon(old.2);
            }
        }
    }

    /// Shows a notification. Clicking it sends `TrayEvent::Open`.
    pub fn notify(&self, title: &str, body: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, body);
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        d.hBalloonIcon = self.big_icon;
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let d = self.data();
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &d);
            DestroyWindow(self.hwnd);
        }
    }
}

/// Luma's icon in the picked theme's colours, on the window (its title,
/// the taskbar and Alt+Tab), in the tray and, installed, on its shortcuts.
/// The exe's own icon, which Explorer shows, stays in Luma's colours.
pub struct ThemedIcon {
    /// What the icons below were drawn in.
    colors: Option<mark::Colors>,
    small: HICON,
    big: HICON,
    /// The window that has them.
    window: Option<isize>,
    /// Counts the times a window was given one.
    given: u32,
}

impl ThemedIcon {
    pub fn new() -> ThemedIcon {
        ThemedIcon { colors: None, small: std::ptr::null_mut(), big: std::ptr::null_mut(), window: None, given: 0 }
    }

    /// Gives `window` and `tray` the picked theme's icon, drawing it first
    /// when the theme changed. Costs nothing when nothing did. When a
    /// window was given one, returns what to call `again` with a little later.
    pub fn show(&mut self, window: Option<isize>, tray: Option<&mut Tray>) -> Option<u32> {
        let mut given = None;
        let colors = mark::Colors::picked();
        let mut old = None;
        if self.colors != Some(colors) {
            // Not drawn again if it fails: the icon before stays.
            self.colors = Some(colors);
            crate::installer::theme_shortcuts(colors);
            let (small, big) = unsafe { (draw_icon(&colors, GetSystemMetrics(SM_CXSMICON)), draw_icon(&colors, GetSystemMetrics(SM_CXICON))) };
            if small.is_null() || big.is_null() {
                unsafe {
                    DestroyIcon(small);
                    DestroyIcon(big);
                }
            } else {
                old = Some((self.small, self.big));
                (self.small, self.big, self.window) = (small, big, None);
            }
        }
        if !self.small.is_null() {
            if window != self.window {
                if let Some(h) = window {
                    unsafe {
                        SendMessageW(h as HWND, WM_SETICON, ICON_SMALL as WPARAM, self.small as LPARAM);
                        SendMessageW(h as HWND, WM_SETICON, ICON_BIG as WPARAM, self.big as LPARAM);
                    }
                    self.given = self.given.wrapping_add(1);
                    given = Some(self.given);
                }
                self.window = window;
            }
            if let Some(t) = tray.filter(|t| t.icon != self.small) {
                t.set_icon(self.small, self.big);
            }
        }
        // The window and the tray have the new ones now.
        if let Some((small, big)) = old {
            unsafe {
                DestroyIcon(small);
                DestroyIcon(big);
            }
        }
        given
    }

    /// Gives them the icon again, newly made. The taskbar asks a window for
    /// its icon once, and when the window is too busy to answer (a theme with
    /// a lot to draw first), it shows the exe's until the icon changes. The
    /// same icon sent again doesn't count as a change. Nothing if a window was
    /// given another since `given` (a colour being dragged in the theme editor).
    pub fn again(&mut self, given: u32, window: Option<isize>, tray: Option<&mut Tray>) {
        if self.given == given {
            self.colors = None;
            self.show(window, tray);
            self.given = given;
        }
    }
}

impl Drop for ThemedIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.small);
            DestroyIcon(self.big);
        }
    }
}

/// The app icon in `colors`, `side` pixels square (null if it couldn't be made).
fn draw_icon(colors: &mark::Colors, side: i32) -> HICON {
    let Some(png) = mark::png(side.max(16) as u32, colors) else { return std::ptr::null_mut() };
    // Windows reads a PNG as an icon's picture (0x30000: the icon format's version).
    unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, side, side, LR_DEFAULTCOLOR) }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        match (lparam as u32) & 0xffff {
            NIN_BALLOONUSERCLICK => send(TrayEvent::Open),
            NIN_SELECT | NIN_KEYSELECT | WM_CONTEXTMENU => send(TrayEvent::Popover),
            _ => {}
        }
        return 0;
    }
    if TASKBAR_CREATED.get() == Some(&msg) {
        send(TrayEvent::Readd);
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::{PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, WM_ENDSESSION, WM_POWERBROADCAST};
    if msg == WM_POWERBROADCAST {
        match wparam as u32 {
            PBT_APMSUSPEND => power(PowerEvent::Suspend),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => power(PowerEvent::Resume),
            _ => {}
        }
        return 1;
    }
    // wparam is 0 when the shutdown or sign-out was cancelled.
    if msg == WM_ENDSESSION && wparam != 0 {
        power(PowerEvent::EndSession);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// The native handle of a GPUI window, as an integer (so it's `Send`).
pub fn hwnd_of(window: &gpui::Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

pub fn show_window(hwnd: isize) {
    unsafe {
        let h = hwnd as HWND;
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(h);
    }
}

/// Puts a popover window next to the tray: above the mouse when the taskbar
/// is at the bottom (below it when at the top, beside it when at a side),
/// kept inside the work area of the monitor the mouse is on. Then shows it
/// and gives it the keyboard. `w`, `ht`: its size in physical pixels.
pub fn place_popover(hwnd: isize, w: i32, ht: i32) {
    unsafe {
        let h = hwnd as HWND;
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut info);
        let work = info.rcWork;
        let gap = 12 * w / 300;
        let x = if pt.x >= work.right {
            work.right - w - gap
        } else if pt.x < work.left {
            work.left + gap
        } else {
            pt.x - w / 2
        };
        let y = if pt.y >= work.bottom {
            work.bottom - ht - gap
        } else if pt.y < work.top {
            work.top + gap
        } else {
            pt.y - ht / 2
        };
        // GPUI's transparent window background doesn't reach the corners here,
        // so Windows rounds the window itself and draws its border.
        let round: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &round as *const _ as _, 4);
        let border = crate::ui::theme::BORDER;
        // COLORREF is 0x00BBGGRR.
        let border: u32 = ((border & 0xff) << 16) | (border & 0xff00) | ((border >> 16) & 0xff);
        DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR as u32, &border as *const _ as _, 4);
        let x = x.clamp(work.left + gap, (work.right - w - gap).max(work.left + gap));
        let y = y.clamp(work.top + gap, (work.bottom - ht - gap).max(work.top + gap));
        SetWindowPos(h, HWND_TOPMOST, x, y, w, ht, SWP_SHOWWINDOW);
        SetForegroundWindow(h);
    }
}
