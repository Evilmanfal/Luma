//! Windows' "fullscreen optimizations", per game. With them a game set to
//! full screen is really shown by Windows, so notices can go over it; with
//! them turned off ("Disable fullscreen optimizations" in the .exe's
//! Properties, Compatibility) it has the screen to itself and nothing can.
//!
//! The choice is Windows' own, in the registry, per .exe. The game itself is
//! never touched.

use windows_sys::Win32::System::Registry::*;

use crate::win::wide;

const LAYERS: &str = "Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Layers";
/// What Windows writes there for "Disable fullscreen optimizations".
const OFF: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";

/// Whether the program in front has the screen to itself (Direct3D exclusive
/// full screen; only one can at a time). False for borderless games.
pub fn exclusive() -> bool {
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    let mut state = 0;
    unsafe { SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
}

/// Whether they're turned off for the game at `exe` (for this user or for everyone).
pub fn is_off(exe: &str) -> bool {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].iter().any(|r| entries(*r).iter().any(|(name, value)| has_off(value) && is_of(name, exe)))
}

/// Turns them on for the game at `exe`, keeping its other compatibility settings.
pub fn turn_on(exe: &str) -> Result<(), String> {
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for (name, value) in entries(root).into_iter().filter(|(name, value)| has_off(value) && is_of(name, exe)) {
            crate::paths::log(format!("fullscreen optimizations: on for {name} (was \"{value}\")"));
            if !write(root, &name, without_off(&value)) {
                return Err(if root == HKEY_LOCAL_MACHINE {
                    "They're turned off for everyone on this PC. Untick \"Disable fullscreen optimizations\" in the game's .exe Properties, Compatibility.".into()
                } else {
                    "Windows didn't let Luma change it.".to_string()
                });
            }
        }
    }
    Ok(())
}

/// Turns them off for the game at `exe`, for this user.
pub fn turn_off(exe: &str) -> Result<(), String> {
    let found = entries(HKEY_CURRENT_USER).into_iter().find(|(name, _)| name.eq_ignore_ascii_case(exe));
    let (name, value) = found.unwrap_or((exe.to_string(), String::new()));
    if has_off(&value) {
        return Ok(());
    }
    crate::paths::log(format!("fullscreen optimizations: off for {name} (was \"{value}\")"));
    if write(HKEY_CURRENT_USER, &name, Some(with_off(&value))) {
        Ok(())
    } else {
        Err("Windows didn't let Luma change it.".into())
    }
}

/// The setting with it added.
fn with_off(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() { format!("~ {OFF}") } else { format!("{value} {OFF}") }
}

fn has_off(value: &str) -> bool {
    value.split_whitespace().any(|t| t.eq_ignore_ascii_case(OFF))
}

/// The setting without it, or `None` when nothing else was set.
fn without_off(value: &str) -> Option<String> {
    let rest: Vec<&str> = value.split_whitespace().filter(|t| !t.eq_ignore_ascii_case(OFF)).collect();
    // ("~" and "$" only say who set them.)
    rest.iter().any(|t| !t.chars().all(|c| c == '~' || c == '$')).then(|| rest.join(" "))
}

/// Whether `entry` is the game at `exe`: that file, or the small one that
/// starts it from a folder above it (Unreal games: "Game\Game.exe" starts
/// "Game\...\Binaries\Win64\Game-Win64-Shipping.exe").
fn is_of(entry: &str, exe: &str) -> bool {
    let (entry, exe) = (entry.to_lowercase(), exe.to_lowercase());
    if entry == exe {
        return true;
    }
    let (Some((entry_dir, entry_file)), Some((dir, file))) = (entry.rsplit_once('\\'), exe.rsplit_once('\\')) else { return false };
    let Some(stem) = entry_file.strip_suffix(".exe").filter(|s| s.len() >= 3) else { return false };
    dir.strip_prefix(entry_dir).is_some_and(|d| d.starts_with('\\')) && file.strip_prefix(stem).is_some_and(|f| f.starts_with('-'))
}

/// Every program's compatibility settings: (its path, the settings).
fn entries(root: HKEY) -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut key = std::ptr::null_mut();
        if RegOpenKeyExW(root, wide(LAYERS).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) != 0 {
            return out;
        }
        let (mut name, mut data) = (vec![0u16; 16_384], vec![0u16; 4096]);
        for i in 0.. {
            let (mut n, mut d, mut kind) = (name.len() as u32, (data.len() * 2) as u32, 0);
            match RegEnumValueW(key, i, name.as_mut_ptr(), &mut n, std::ptr::null(), &mut kind, data.as_mut_ptr() as *mut u8, &mut d) {
                0 if kind == REG_SZ => {
                    let value = String::from_utf16_lossy(&data[..d as usize / 2]);
                    out.push((String::from_utf16_lossy(&name[..n as usize]), value.trim_end_matches('\0').to_string()));
                }
                // Not text, or far too long to be one of these.
                0 | windows_sys::Win32::Foundation::ERROR_MORE_DATA => {}
                _ => break,
            }
        }
        RegCloseKey(key);
    }
    out
}

/// Sets one program's compatibility settings, or removes them.
fn write(root: HKEY, name: &str, value: Option<String>) -> bool {
    unsafe {
        let mut key = std::ptr::null_mut();
        // (Made when it isn't there: no program has any of these settings yet.)
        if RegCreateKeyExW(root, wide(LAYERS).as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, std::ptr::null(), &mut key, std::ptr::null_mut()) != 0 {
            return false;
        }
        let name = wide(name);
        let r = match value {
            Some(v) => {
                let v = wide(&v);
                RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32)
            }
            None => RegDeleteValueW(key, name.as_ptr()),
        };
        RegCloseKey(key);
        r == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_out_only_that_setting() {
        assert_eq!(without_off("~ DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE"), Some("~ HIGHDPIAWARE".into()));
        assert_eq!(without_off("~ DISABLEDXMAXIMIZEDWINDOWEDMODE RUNASADMIN HIGHDPIAWARE WIN8RTM"), Some("~ RUNASADMIN HIGHDPIAWARE WIN8RTM".into()));
        assert_eq!(without_off("$~ IgnoreFreeLibrary<A.dll> DISABLEDXMAXIMIZEDWINDOWEDMODE"), Some("$~ IgnoreFreeLibrary<A.dll>".into()));
        assert_eq!(without_off("~ DISABLEDXMAXIMIZEDWINDOWEDMODE "), None);
        assert_eq!(with_off(""), "~ DISABLEDXMAXIMIZEDWINDOWEDMODE");
        assert_eq!(without_off(&with_off("~ RUNASADMIN ")), Some("~ RUNASADMIN".into()));
        assert!(has_off("~ disabledxmaximizedwindowedmode"));
        assert!(!has_off("~ HIGHDPIAWARE"));
    }

    #[test]
    fn finds_the_games_own_files() {
        let game = r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe";
        assert!(is_of(&game.to_uppercase(), game));
        assert!(is_of(r"C:\Riot Games\VALORANT\live\VALORANT.exe", game));
        assert!(!is_of(r"C:\Riot Games\Riot Client\RiotClientServices.exe", game));
        assert!(!is_of(r"C:\Riot Games\VALORANT\liv\VALORANT.exe", game));
        // A launcher above the game's folder isn't the game.
        assert!(!is_of(r"C:\Steam\steam.exe", r"C:\Steam\steamapps\common\Game\Game.exe"));
        // Nor is another game beside it.
        assert!(!is_of(r"C:\Games\Other.exe", r"C:\Games\Game.exe"));
    }
}
