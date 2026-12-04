//! The installer. `Luma-Setup.exe` is Luma itself under another name: run
//! as that (or with `--install`) it installs Luma for this Windows user, no
//! administrator needed. It copies itself to %LOCALAPPDATA%\Programs\Luma,
//! adds Start menu and desktop shortcuts, and lists Luma in Windows' installed
//! apps, where Uninstall runs `luma.exe --uninstall`.
//!
//! Updates need nothing extra: the updater replaces whichever luma.exe is
//! running, the installed one included.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::win::wide;

const NO_WINDOW: u32 = 0x0800_0000;
const DETACHED: u32 = 0x0000_0008;
const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Luma";

/// This run is the installer: the exe is named like one, or `--install` was passed.
pub fn wanted(args: &[String]) -> bool {
    if args.iter().any(|a| a == "--install") {
        return true;
    }
    let stem = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
    stem.contains("setup") || stem.contains("install")
}

/// Where Luma gets installed.
pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("Programs").join("Luma")
}

/// `--quiet`: no questions (as if every answer were yes) and no messages.
fn quiet() -> bool {
    std::env::args().any(|a| a == "--quiet")
}

fn ask(text: &str, flags: u32) -> i32 {
    if quiet() {
        return IDYES;
    }
    let (t, c) = (wide(text), wide("Luma Setup"));
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), flags | MB_SETFOREGROUND) }
}

/// Runs a short PowerShell script with no window (for the shortcuts).
fn powershell(script: &str) -> bool {
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// A path as a PowerShell single-quoted string.
fn ps_str(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

/// Closes every running Luma (they'd keep the old exe locked, and only one can run).
fn close_running_luma() {
    let _ = Command::new("taskkill.exe").args(["/IM", "luma.exe", "/F"]).creation_flags(NO_WINDOW).status();
}

pub fn install() {
    let version = env!("CARGO_PKG_VERSION");
    let dir = install_dir();
    let target = dir.join("luma.exe");
    let msg = format!(
        "Install Luma v{version}?\n\nIt goes in {}\nwith shortcuts in the Start menu and on the desktop. It's installed just for you; no administrator needed.\n\nIf Luma is running, it will be closed first.",
        dir.display()
    );
    if ask(&msg, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    match do_install(&dir, &target) {
        Ok(()) => {
            let _ = Command::new(&target).current_dir(&dir).spawn();
        }
        Err(e) => {
            ask(&format!("Luma couldn't be installed:\n\n{e}"), MB_OK | MB_ICONERROR);
        }
    }
}

fn do_install(dir: &Path, target: &Path) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    let same = std::fs::canonicalize(&me).ok() == std::fs::canonicalize(target).ok();
    if !same {
        close_running_luma();
        // The old exe can stay locked for a moment after Luma closes.
        let mut last = String::new();
        let mut copied = false;
        for _ in 0..40 {
            match std::fs::copy(&me, target) {
                Ok(_) => {
                    copied = true;
                    break;
                }
                Err(e) => {
                    last = e.to_string();
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        if !copied {
            return Err(format!("Couldn't copy Luma to {}: {last}", target.display()));
        }
    }
    // Shortcuts: the Start menu and the desktop (wherever Windows keeps them, OneDrive included).
    let t = ps_str(target);
    let d = ps_str(dir);
    let script = format!(
        "$w = New-Object -ComObject WScript.Shell; \
         foreach ($f in @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop'))) {{ \
           if (-not $f) {{ continue }}; \
           $s = $w.CreateShortcut((Join-Path $f 'Luma.lnk')); $s.TargetPath = {t}; $s.WorkingDirectory = {d}; \
           $s.IconLocation = {t} + ',0'; $s.Description = 'Luma: record and clip your games'; $s.Save() }}"
    );
    if !powershell(&script) {
        crate::paths::log("installer: couldn't make the shortcuts");
    }
    register(dir, target);
    Ok(())
}

fn set_str(h: HKEY, name: &str, value: &str) {
    let (n, v) = (wide(name), wide(value));
    unsafe {
        RegSetValueExW(h, n.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
    }
}

fn set_dword(h: HKEY, name: &str, value: u32) {
    let n = wide(name);
    unsafe {
        RegSetValueExW(h, n.as_ptr(), 0, REG_DWORD, &value as *const u32 as *const u8, 4);
    }
}

/// Lists Luma in Settings → Apps → Installed apps (with Uninstall).
fn register(dir: &Path, target: &Path) {
    let key = wide(UNINSTALL_KEY);
    unsafe {
        let mut h = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut()) != 0 {
            return;
        }
        let exe = target.display().to_string();
        set_str(h, "DisplayName", "Luma");
        set_str(h, "DisplayVersion", env!("CARGO_PKG_VERSION"));
        set_str(h, "Publisher", "Evilmanfal");
        set_str(h, "DisplayIcon", &format!("{exe},0"));
        set_str(h, "InstallLocation", &dir.display().to_string());
        set_str(h, "UninstallString", &format!("\"{exe}\" --uninstall"));
        set_str(h, "URLInfoAbout", "https://github.com/Evilmanfal/Luma");
        set_dword(h, "NoModify", 1);
        set_dword(h, "NoRepair", 1);
        let kb = std::fs::metadata(target).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        set_dword(h, "EstimatedSize", kb);
        RegCloseKey(h);
    }
}

/// Keeps the installed-apps entry's version current (after an update).
pub fn refresh_version() {
    let Ok(me) = std::env::current_exe() else { return };
    let target = install_dir().join("luma.exe");
    if std::fs::canonicalize(&me).ok() != std::fs::canonicalize(&target).ok() {
        return;
    }
    let key = wide(UNINSTALL_KEY);
    unsafe {
        let mut h = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_SET_VALUE, &mut h) != 0 {
            return;
        }
        set_str(h, "DisplayVersion", env!("CARGO_PKG_VERSION"));
        RegCloseKey(h);
    }
}

pub fn uninstall() {
    let dir = install_dir();
    let msg = "Uninstall Luma?\n\nYour clips and settings stay where they are. Luma will be closed if it's running.";
    if ask(msg, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    // Other Lumas (this one isn't called luma.exe only when it's a setup copy).
    let me = std::process::id();
    let _ = Command::new("taskkill.exe").args(["/IM", "luma.exe", "/F", "/FI", &format!("PID ne {me}")]).creation_flags(NO_WINDOW).status();
    let script = "foreach ($f in @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop'))) { if ($f) { Remove-Item -LiteralPath (Join-Path $f 'Luma.lnk') -Force -ErrorAction SilentlyContinue } }";
    powershell(script);
    crate::system::set_autostart(false, false);
    let key = wide(UNINSTALL_KEY);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr());
    }
    ask("Luma is uninstalled.", MB_OK | MB_ICONINFORMATION);
    // This exe is in the folder: remove it once this process has ended.
    let cmd = format!("ping 127.0.0.1 -n 3 > nul & rmdir /s /q \"{}\"", dir.display());
    let _ = Command::new("cmd.exe").raw_arg(format!("/C {cmd}")).creation_flags(NO_WINDOW | DETACHED).spawn();
}
