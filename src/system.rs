//! Windows-level options from Medal's "Windows settings": start with
//! Windows, Game Mode, run as administrator, and free disk space checks.

use crate::win::wide;
use windows_sys::Win32::System::Registry::*;

/// HKCU\...\Run entry so Luma starts with Windows (`--minimized` if asked).
pub fn set_autostart(on: bool, minimized: bool) {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = wide("Luma");
    unsafe {
        let mut h = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_SET_VALUE, &mut h) != 0 {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let v = wide(&format!("\"{}\"{}", exe.display(), if minimized { " --minimized" } else { "" }));
                RegSetValueExW(h, name.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
            }
        } else {
            RegDeleteValueW(h, name.as_ptr());
        }
        // Luma used to be called Reel: don't also start the old exe.
        RegDeleteValueW(h, wide("Reel").as_ptr());
        RegCloseKey(h);
    }
}

/// Windows Game Mode on/off (HKCU\Software\Microsoft\GameBar\AutoGameModeEnabled).
pub fn set_game_mode(enabled: bool) {
    let key = wide("Software\\Microsoft\\GameBar");
    let name = wide("AutoGameModeEnabled");
    unsafe {
        let mut h = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut()) != 0 {
            return;
        }
        let v: u32 = enabled as u32;
        RegSetValueExW(h, name.as_ptr(), 0, REG_DWORD, &v as *const u32 as *const u8, 4);
        RegCloseKey(h);
    }
}

pub fn is_elevated() -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, &mut e as *mut _ as *mut _, std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len) != 0;
        windows_sys::Win32::Foundation::CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

/// Starts Luma again as administrator (Windows asks the user). True if that started.
pub fn relaunch_as_admin(args: &[String]) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let a = wide(&crate::win::join_args(args));
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), exe.as_ptr(), a.as_ptr(), std::ptr::null(), windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL) };
    r as isize > 32
}

/// Free bytes on the drive holding `dir`.
pub fn free_space(dir: &str) -> Option<u64> {
    // Testing: what's in this file, in MB.
    if let Some(mb) = std::env::var_os("LUMA_TEST_FREE").and_then(|f| std::fs::read_to_string(f).ok()).and_then(|s| s.trim().parse::<u64>().ok()) {
        return Some(mb * 1_000_000);
    }
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut p = std::path::PathBuf::from(dir);
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let w = wide(&p.to_string_lossy());
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0;
    ok.then_some(free)
}

/// Hands memory Luma isn't using back to Windows (after its window closed to
/// the tray), so Task Manager shows what the background part really needs.
/// Pages still in use come back on their own when they're touched.
pub fn trim_memory() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // Free heap pages first, so they leave "private" memory too, not just RAM.
    crate::capture::heap::compact();
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// This process's memory in bytes: (private, in RAM). Private is what Task
/// Manager's "Memory" column shows; in RAM is the working set.
pub fn process_memory() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) == 0 {
            return None;
        }
        Some((c.PrivateUsage, c.WorkingSetSize))
    }
}

/// The PC's memory, in whole GB.
pub fn memory_gb() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some((m.ullTotalPhys as f64 / (1u64 << 30) as f64).round() as u64)
}
