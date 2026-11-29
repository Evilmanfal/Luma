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

/// The installed game an executable at `path` belongs to.
pub fn game_for(path: &str) -> Option<String> {
    let p = path.to_ascii_lowercase();
    if let Some(g) = installed().iter().find(|g| p.starts_with(&g.dir)) {
        return Some(g.name.clone());
    }
    // Xbox app / Game Pass: <drive>:\XboxGames\<Game>\Content\…
    let i = p.find("\\xboxgames\\")?;
    let rest = &path[i + "\\xboxgames\\".len()..];
    let name = rest.split('\\').next().filter(|n| !n.is_empty() && rest.contains('\\'))?;
    (!not_a_game(name)).then(|| name.to_string())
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

/// Each process's full path, looked up once per process.
pub fn process_path(pid: u32) -> Option<String> {
    static PATHS: Mutex<Option<HashMap<u32, Option<String>>>> = Mutex::new(None);
    let mut m = PATHS.lock();
    let m = m.get_or_insert_with(HashMap::new);
    if m.len() > 2000 {
        m.clear();
    }
    m.entry(pid).or_insert_with(|| crate::win::process_path(pid)).clone()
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
    fn tools_and_helpers() {
        assert!(not_a_game("Wallpaper Engine"));
        assert!(not_a_game("Steamworks Common Redistributables"));
        assert!(!not_a_game("Marathon"));
        assert!(helper_exe("UnityCrashHandler64.exe"));
        assert!(helper_exe("MarathonLauncher.exe"));
        assert!(!helper_exe("Marathon.exe"));
    }
}
