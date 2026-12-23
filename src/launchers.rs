//! Games installed through launchers (Steam, Epic, the Xbox app), the way
//! Medal finds games that aren't on any list: a program running from inside
//! an installed game's folder is that game, named the way its launcher names it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// An installed game: its folder (lower case, ending in `\`) and its name.
#[derive(Clone, Debug)]
pub struct Installed {
    pub dir: String,
    pub name: String,
}

/// Steam/Epic entries that are tools, not games.
const NOT_GAMES: &[&str] = &[
    "steamworks common redistributables", "wallpaper engine", "steamvr", "steam linux runtime", "lossless scaling",
    "soundpad", "obs studio", "blender", "aseprite", "spacewar", "fpsvr", "ovr toolkit", "ovr advanced settings",
    "virtual desktop", "voicemod", "unreal engine", "rpg maker", "game maker", "gamemaker", "godot engine", "3dmark",
];

fn not_a_game(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    NOT_GAMES.iter().any(|x| n.starts_with(x))
        || ["redistributable", "dedicated server", " sdk", "proton ", "benchmark", "soundtrack", "editor"].iter().any(|x| n.contains(x))
}

/// Programs inside a game's folder that aren't the game (crash reporters,
/// launchers, anti-cheat bootstrappers, installers…).
pub fn helper_exe(exe: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    ["crash", "launcher", "setup", "unins", "redist", "easyanticheat", "battleye", "beservice", "updater", "report", "cefprocess", "webhelper", "dxsetup", "vc_"]
        .iter()
        .any(|x| e.contains(x))
}

/// What's installed, re-read every couple of minutes (new installs show up without a restart).
pub fn installed() -> Arc<Vec<Installed>> {
    static CACHE: Mutex<Option<(Instant, Arc<Vec<Installed>>)>> = Mutex::new(None);
    let mut c = CACHE.lock();
    if let Some((at, list)) = c.as_ref() {
        if at.elapsed() < Duration::from_secs(120) {
            return list.clone();
        }
    }
    let mut list = steam();
    list.extend(epic());
    // Longest folders first, so a game inside another's folder wins.
    list.sort_by(|a, b| b.dir.len().cmp(&a.dir.len()).then_with(|| a.dir.cmp(&b.dir)));
    // (Steam's own folder can be listed twice, spelled differently.)
    list.dedup_by(|a, b| a.dir == b.dir);
    let list = Arc::new(list);
    *c = Some((Instant::now(), list.clone()));
    list
}

/// The installed game an executable at `path` belongs to, checking a pre-fetched `list`.
pub fn game_for_in(path: &str, list: &[Installed]) -> Option<String> {
    let p = path.to_ascii_lowercase();
    if let Some(g) = list.iter().find(|g| p.starts_with(&g.dir)) {
        return Some(g.name.clone());
    }
    // Xbox app / Game Pass: <drive>:\XboxGames\<Game>\Content\…
    let i = p.find("\\xboxgames\\")?;
    let rest = &path[i + "\\xboxgames\\".len()..];
    let name = rest.split('\\').next().filter(|n| !n.is_empty() && rest.contains('\\'))?;
    (!not_a_game(name)).then(|| name.to_string())
}

/// The installed game an executable at `path` belongs to.
pub fn game_for(path: &str) -> Option<String> {
    let list = installed();
    game_for_in(path, &list)
}

/// The value of `"key"  "value"` lines in Steam's text files.
fn vdf_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let quoted = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix(&quoted)?.trim();
            rest.strip_prefix('"')?.strip_suffix('"')
        })
        .collect()
}

fn steam() -> Vec<Installed> {
    let mut out = Vec::new();
    for lib in crate::events::gsi::steam_libraries() {
        let apps = lib.join("steamapps");
        let Ok(rd) = std::fs::read_dir(&apps) else { continue };
        for e in rd.flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            if !f.starts_with("appmanifest_") || !f.ends_with(".acf") {
                continue;
            }
            let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
            let (Some(name), Some(dir)) = (vdf_values(&t, "name").first().copied(), vdf_values(&t, "installdir").first().copied()) else { continue };
            if not_a_game(name) {
                continue;
            }
            out.push(Installed { dir: folder(&apps.join("common").join(dir)), name: name.to_string() });
        }
    }
    out
}

fn epic() -> Vec<Installed> {
    let dir = Path::new(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        if e.path().extension().map(|x| x != "item").unwrap_or(true) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { continue };
        let games = v["AppCategories"].as_array().map(|a| a.iter().any(|c| c.as_str() == Some("games"))).unwrap_or(true);
        let (Some(name), Some(loc)) = (v["DisplayName"].as_str(), v["InstallLocation"].as_str()) else { continue };
        if !games || not_a_game(name) || loc.is_empty() {
            continue;
        }
        out.push(Installed { dir: folder(Path::new(loc)), name: name.to_string() });
    }
    out
}

fn folder(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

/// What's known about running programs, by process id. Windows gives an id to
/// another program once its own has ended: `forget_ended` keeps up with that.
static PATHS: Mutex<Option<HashMap<u32, Option<String>>>> = Mutex::new(None);

/// The game (if any) each process is, with the list of installed games that was
/// found with. (Holding on to the list, not just its address: that could be
/// used again for the next one.)
#[allow(clippy::type_complexity)]
static GAME_OF: Mutex<Option<(Arc<Vec<Installed>>, HashMap<u32, Option<String>>)>> = Mutex::new(None);

/// Each process's full path, looked up once per process.
pub fn process_path(pid: u32) -> Option<String> {
    PATHS.lock().get_or_insert_with(HashMap::new).entry(pid).or_insert_with(|| crate::win::process_path(pid)).clone()
}

/// Lets go of what's known about programs that aren't among `running` any more,
/// or whose id belongs to another one now.
pub fn forget_ended(running: &[crate::win::Process]) {
    let exes: HashMap<u32, &str> = running.iter().map(|p| (p.pid, p.exe.as_str())).collect();
    let mut changed: Vec<u32> = Vec::new();
    if let Some(paths) = PATHS.lock().as_mut() {
        paths.retain(|pid, path| {
            let same = exes.get(pid).is_some_and(|exe| path.as_ref().is_none_or(|p| p.rsplit('\\').next().is_some_and(|n| n.eq_ignore_ascii_case(exe))));
            if !same {
                changed.push(*pid);
            }
            same
        });
    }
    if let Some((_, games)) = GAME_OF.lock().as_mut() {
        games.retain(|pid, _| exes.contains_key(pid) && !changed.contains(pid));
    }
}

/// The installed game (from `list`) a process is, looked up once per process.
pub fn game_for_pid(pid: u32, list: &Arc<Vec<Installed>>) -> Option<String> {
    if let Some((of, games)) = GAME_OF.lock().as_ref() {
        if Arc::ptr_eq(of, list) {
            if let Some(known) = games.get(&pid) {
                return known.clone();
            }
        }
    }
    let found = process_path(pid).and_then(|path| game_for_in(&path, list));
    let mut g = GAME_OF.lock();
    if g.as_ref().is_none_or(|(of, _)| !Arc::ptr_eq(of, list)) {
        *g = Some((list.clone(), HashMap::new()));
    }
    if let Some((_, games)) = g.as_mut() {
        games.insert(pid, found.clone());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_values() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"3065800\"\n\t\"name\"\t\t\"Marathon\"\n\t\"installdir\"\t\t\"Marathon\"\n}";
        assert_eq!(vdf_values(t, "name"), vec!["Marathon"]);
        assert_eq!(vdf_values(t, "installdir"), vec!["Marathon"]);
    }

    #[test]
    fn finds_the_game_itself() {
        let all = |l: &[(usize, &str)]| l.iter().map(|(d, p)| (*d, p.to_string())).collect::<Vec<_>>();
        let unreal = all(&[(0, r"c:\g\Game.exe"), (4, r"c:\g\Game\Binaries\Win64\Game-Win64-Shipping.exe"), (0, r"c:\g\CrashReporter.exe")]);
        assert_eq!(game_exes("Game", unreal), [r"c:\g\Game\Binaries\Win64\Game-Win64-Shipping.exe"]);
        let unity = all(&[(0, r"c:\g\Cottage.exe"), (0, r"c:\g\UnityCrashHandler64.exe"), (2, r"c:\g\Cottage_Data\Plugins\tool.exe")]);
        assert_eq!(game_exes("Cottage", unity), [r"c:\g\Cottage.exe"]);
        let known = all(&[(0, r"c:\g\MarathonLauncher.exe"), (0, r"c:\g\Marathon.exe")]);
        assert_eq!(game_exes("Marathon", known), [r"c:\g\Marathon.exe"]);
    }

    #[test]
    fn tools_and_helpers() {
        assert!(not_a_game("Wallpaper Engine"));
        assert!(not_a_game("Steamworks Common Redistributables"));
        assert!(!not_a_game("Marathon"));
        assert!(helper_exe("UnityCrashHandler64.exe"));
        assert!(helper_exe("MarathonLauncher.exe"));
        assert!(!helper_exe("Marathon.exe"));
    }
}

// --- The games on this PC (Settings → Games) ---
//
// Wider than `installed`: games Luma knows by exe also come from launchers
// that keep no list it reads (Riot, Battle.net, EA, Rockstar…), so Windows'
// installed programs are looked through for them too.

/// The last scan of this PC's games, and when it was made.
static ON_THIS_PC: Mutex<Option<(Instant, Arc<Vec<String>>)>> = Mutex::new(None);

/// The names of the games found by the last `scan_this_pc`, and whether
/// that's old enough to look again. Never scans itself (it reads folders).
pub fn on_this_pc() -> (Option<Arc<Vec<String>>>, bool) {
    match ON_THIS_PC.lock().as_ref() {
        Some((at, list)) => (Some(list.clone()), at.elapsed() > Duration::from_secs(60)),
        None => (None, true),
    }
}

/// Looks for the games installed on this PC, named as detection names them
/// when they run. Reads folders and the registry: not for the UI thread.
pub fn scan_this_pc() -> Arc<Vec<String>> {
    let mut names: Vec<String> = places().into_iter().map(|(name, _)| name).collect();
    if minecraft() {
        names.push("Minecraft".into());
    }
    if roblox() {
        names.push("Roblox".into());
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let list = Arc::new(names);
    *ON_THIS_PC.lock() = Some((Instant::now(), list.clone()));
    list
}

/// The installed games, named as detection names them, and their folders.
fn places() -> Vec<(String, std::path::PathBuf)> {
    let mut out: Vec<(String, std::path::PathBuf)> = Vec::new();
    for (name, dir) in steam().into_iter().chain(epic()).map(|g| (g.name, g.dir)).chain(xbox()) {
        let dir = std::path::PathBuf::from(dir);
        if !dir.is_dir() {
            continue; // a launcher entry left behind by a removed game
        }
        // Detection goes by exe first, so "Grand Theft Auto V Legacy" is "Grand Theft Auto V".
        let known = known_by_name(&name).or_else(|| known_by_exe(&dir));
        out.push((known.map(String::from).unwrap_or(name), dir));
    }
    // Any other program on Windows' list could be anything: only games Luma knows.
    for (name, dir) in windows_programs() {
        if let Some(known) = known_by_name(&name) {
            let dir = std::path::PathBuf::from(dir);
            if dir.is_dir() {
                out.push((known.to_string(), dir));
            }
        }
    }
    out
}

/// The installed games' own .exe files, by game. Reads folders: not for the UI thread.
pub fn exes_on_this_pc() -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut add = |name: String, exes: Vec<String>| {
        let list = out.entry(name).or_default();
        for e in exes {
            if !list.iter().any(|l| l.eq_ignore_ascii_case(&e)) {
                list.push(e);
            }
        }
    };
    for (name, dir) in places() {
        let exes = game_exes(&name, exes_in(&dir));
        add(name, exes);
    }
    if roblox() {
        let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_default();
        let versions = ["Roblox", "Bloxstrap", "Fishstrap"].iter().filter_map(|l| std::fs::read_dir(local.join(l).join("Versions")).ok());
        let exes = versions.flat_map(|d| d.flatten()).map(|v| v.path().join("RobloxPlayerBeta.exe")).filter(|p| p.exists());
        add("Roblox".into(), exes.map(|p| p.to_string_lossy().into_owned()).collect());
    }
    if minecraft() {
        add("Minecraft".into(), Vec::new());
    }
    out
}

/// Which of a game's programs (with how deep they are) are the game itself.
fn game_exes(name: &str, all: Vec<(usize, String)>) -> Vec<String> {
    let file = |p: &str| p.rsplit('\\').next().unwrap_or(p).to_ascii_lowercase();
    if let Some(known) = crate::games::GAMES.iter().find(|g| g.name == name) {
        return all.into_iter().map(|(_, p)| p).filter(|p| file(p) != "javaw.exe" && known.exes.contains(&file(p).as_str())).collect();
    }
    let all: Vec<(usize, String)> = all.into_iter().filter(|(_, p)| !helper_exe(&file(p))).collect();
    // Unreal games: the real one is far down, the one on top only starts it.
    let shipping: Vec<String> = all.iter().filter(|(_, p)| file(p).ends_with("-shipping.exe")).map(|(_, p)| p.clone()).collect();
    if !shipping.is_empty() {
        return shipping;
    }
    let top = all.iter().map(|(depth, _)| *depth).min();
    all.into_iter().filter(|(depth, _)| Some(*depth) == top).map(|(_, p)| p).collect()
}

/// The .exe files in a game's folder, and how many folders down each is.
fn exes_in(dir: &Path) -> Vec<(usize, String)> {
    const SKIP: &[&str] = &["_commonredist", "redist", "engine", "easyanticheat", "battleye", "directx", "support", "installer", "__installer"];
    let mut out = Vec::new();
    let mut left = 20_000;
    let mut level = vec![dir.to_path_buf()];
    for depth in 0..6 {
        let mut next = Vec::new();
        for d in level {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                left -= 1;
                if left == 0 {
                    return out;
                }
                let f = e.file_name().to_string_lossy().to_ascii_lowercase();
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    if !SKIP.contains(&f.as_str()) {
                        next.push(e.path());
                    }
                } else if f.ends_with(".exe") {
                    // (Riot lists its folders with "/", Windows' own settings go by "\\".)
                    out.push((depth, e.path().to_string_lossy().replace('/', "\\")));
                }
            }
        }
        level = next;
    }
    out
}

/// "Tom Clancy's Rainbow Six® Siege" → "tom clancys rainbow six siege".
fn plain(name: &str) -> String {
    let s: String = name.to_lowercase().chars().filter(|c| !matches!(c, '\'' | '’' | '®' | '™' | '©')).map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The game of `games::GAMES` a launcher or Windows calls `name`.
fn known_by_name(name: &str) -> Option<&'static str> {
    /// Other names the same games are installed under.
    const ALSO: &[(&str, &str)] = &[
        ("overwatch", "Overwatch 2"),
        ("grand theft auto v enhanced", "Grand Theft Auto V"),
        ("grand theft auto v legacy", "Grand Theft Auto V"),
        ("tom clancys rainbow six siege", "Rainbow Six Siege"),
        ("tom clancys rainbow six siege x", "Rainbow Six Siege"),
        ("pubg battlegrounds", "PUBG"),
        ("minecraft launcher", "Minecraft"),
        ("minecraft for windows", "Minecraft"),
        ("minecraft java edition", "Minecraft"),
        ("roblox player", "Roblox"),
    ];
    let n = plain(name);
    // Windows lists Roblox as "Roblox Player for <account>".
    let n = if n.starts_with("roblox player for ") { "roblox player" } else { n.as_str() };
    let name = ALSO.iter().find(|(also, _)| *also == n).map(|(_, g)| *g);
    crate::games::GAMES.iter().map(|g| g.name).find(|g| name == Some(*g) || plain(g) == n)
}

/// The known game whose exe is somewhere in `dir`.
fn known_by_exe(dir: &Path) -> Option<&'static str> {
    // Game exes sit a few folders down at most; the cap keeps huge games quick.
    let mut left = 3000;
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..5 {
        let mut next = Vec::new();
        for d in level {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                left -= 1;
                if left == 0 {
                    return None;
                }
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    next.push(e.path());
                    continue;
                }
                let f = e.file_name().to_string_lossy().to_ascii_lowercase();
                // (javaw.exe is only Minecraft when Minecraft runs it.)
                if f.ends_with(".exe") && f != "javaw.exe" {
                    if let Some(g) = crate::games::GAMES.iter().find(|g| g.exes.contains(&f.as_str())) {
                        return Some(g.name);
                    }
                }
            }
        }
        level = next;
    }
    None
}

/// Xbox app / Game Pass games: (name, folder), from every drive.
fn xbox() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for drive in b'A'..=b'Z' {
        let Ok(rd) = std::fs::read_dir(format!("{}:\\XboxGames", drive as char)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            // A game's files are in "Content"; "GameSave" is the Xbox app's own.
            if name != "GameSave" && !not_a_game(&name) && e.path().join("Content").is_dir() {
                out.push((name, e.path().to_string_lossy().to_string()));
            }
        }
    }
    out
}

fn minecraft() -> bool {
    let roaming = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_default();
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_default();
    // Java (any launcher that uses the usual folder), or the Store's Bedrock.
    std::fs::read_dir(roaming.join(".minecraft").join("versions")).map(|mut d| d.next().is_some()).unwrap_or(false)
        || local.join("Packages").join("Microsoft.MinecraftUWP_8wekyb3d8bbwe").is_dir()
}

fn roblox() -> bool {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_default();
    // Its own installer, and the launchers that keep their own copy.
    ["Roblox", "Bloxstrap", "Fishstrap"].iter().any(|l| {
        std::fs::read_dir(local.join(l).join("Versions")).map(|d| d.flatten().any(|v| v.path().join("RobloxPlayerBeta.exe").exists())).unwrap_or(false)
    })
}

/// Windows' installed programs that say where they are: (name, folder).
fn windows_programs() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::*;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let read = |key: HKEY, sub: &[u16], value: &str| -> Option<String> {
        let value = wide(value);
        let mut buf = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buf) as u32;
        let r = unsafe { RegGetValueW(key, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut size) };
        if r != 0 {
            return None;
        }
        let s = String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]);
        let s = s.trim_matches('\0').trim().trim_matches('"').to_string();
        (!s.is_empty()).then_some(s)
    };
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut out = Vec::new();
    for (root, path) in [(HKEY_LOCAL_MACHINE, UNINSTALL), (HKEY_LOCAL_MACHINE, UNINSTALL_32), (HKEY_CURRENT_USER, UNINSTALL)] {
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        if unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
            continue;
        }
        for i in 0.. {
            let mut sub = [0u16; 256];
            let mut len = sub.len() as u32;
            let r = unsafe { RegEnumKeyExW(key, i, sub.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if r != 0 {
                break;
            }
            if let (Some(name), Some(dir)) = (read(key, &sub, "DisplayName"), read(key, &sub, "InstallLocation")) {
                out.push((name, dir));
            }
        }
        unsafe { RegCloseKey(key) };
    }
    out
}

#[cfg(test)]
mod this_pc_tests {
    use super::known_by_name;

    #[test]
    fn installed_names() {
        assert_eq!(known_by_name("VALORANT"), Some("VALORANT"));
        assert_eq!(known_by_name("Overwatch"), Some("Overwatch 2"));
        assert_eq!(known_by_name("Grand Theft Auto V Enhanced"), Some("Grand Theft Auto V"));
        assert_eq!(known_by_name("Tom Clancy's Rainbow Six® Siege"), Some("Rainbow Six Siege"));
        assert_eq!(known_by_name("Battlefield™ 6"), Some("Battlefield 6"));
        assert_eq!(known_by_name("Minecraft- Java Edition"), Some("Minecraft"));
        assert_eq!(known_by_name("Roblox Player for Someone"), Some("Roblox"));
        // Programs named after games, and other games, aren't them.
        for other in ["Valorant Tracker", "Deadlock Mod Manager", "Roblox Studio for Someone", "Elden Ring Nightreign", "Rust Desk"] {
            assert_eq!(known_by_name(other), None, "{other}");
        }
    }
}
