//! Folders of clips from elsewhere (Settings → Clips → Folders): other
//! recorders' clips, downloads, an old drive. Their videos and screenshots
//! show on the Clips page from where they are. Nothing is copied or moved,
//! and the files are never Luma's to tidy up: they don't count towards the
//! storage limit, aren't deleted to free space, and aren't added to Medal's
//! library (see `Clip::own`).

use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::library::{Clip, IMAGE_EXT, VIDEO_EXT};

/// `Clip::source` of a clip found in an added folder.
pub const SOURCE: &str = "folder";

/// How deep an added folder is looked through, and the most files taken from it.
const DEPTH: usize = 6;
const MOST_FILES: usize = 20_000;

/// One look through an added folder.
pub struct Scan {
    pub dir: String,
    /// False when it can't be read (an unplugged drive): its clips are kept
    /// for when it's back.
    pub online: bool,
    pub clips: Vec<Clip>,
}

/// A path as Windows compares them: no case, one kind of slash.
pub fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Whether `p` is `dir` or inside it.
pub fn inside(p: &Path, dir: &Path) -> bool {
    let (p, dir) = (key(p), key(dir));
    !dir.is_empty() && p.strip_prefix(&dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// Looks through the added folders. Luma's own clips folder inside one is
/// left out (its clips are already there). Reads the disk: not for the UI thread.
pub fn scan(dirs: &[String], clips_dir: &Path) -> Vec<Scan> {
    dirs.iter()
        .map(|dir| {
            let root = Path::new(dir);
            let online = std::fs::read_dir(root).is_ok();
            let mut clips = Vec::new();
            if online {
                walk(root, root, clips_dir, 0, &mut clips);
            }
            Scan { dir: dir.clone(), online, clips }
        })
        .collect()
}

/// Folders of other programs' leftovers, not clips.
fn skip_folder(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.') || n.starts_with('$') || n.contains("thumb") || n.contains("cache") || n == "temp" || n == "tmp" || n == "node_modules"
}

fn walk(dir: &Path, root: &Path, clips_dir: &Path, depth: usize, out: &mut Vec<Clip>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut folders = Vec::new();
    let mut files: Vec<(PathBuf, String, std::fs::Metadata)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(meta) = e.metadata() else { continue };
        // Hidden or system; and links, which could lead round in circles.
        if meta.file_attributes() & (2 | 4) != 0 || meta.file_type().is_symlink() {
            continue;
        }
        let p = e.path();
        if meta.is_dir() {
            if depth < DEPTH && !skip_folder(&name) && !inside(&p, clips_dir) {
                folders.push(p);
            }
            continue;
        }
        let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if (VIDEO_EXT.contains(&ext.as_str()) || IMAGE_EXT.contains(&ext.as_str())) && meta.len() > 0 && !name.to_lowercase().ends_with(".part.mp4") {
            files.push((p, ext, meta));
        }
    }
    let video = |x: &str| VIDEO_EXT.contains(&x);
    // "clip.jpg" or "clip.mp4.jpg" beside "clip.mp4" is its thumbnail, not a screenshot.
    let videos: HashSet<String> = files.iter().filter(|f| video(&f.1)).flat_map(|f| [key(&f.0), key(&f.0.with_extension(""))]).collect();
    for (p, ext, meta) in files {
        if out.len() >= MOST_FILES {
            return;
        }
        let screenshot = !video(&ext);
        if screenshot && videos.contains(&key(&p.with_extension(""))) {
            continue;
        }
        let secs = |t: std::io::Result<std::time::SystemTime>| t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        // The earlier of the two: copying a file makes its creation date today.
        let on_disk = [secs(meta.created()), secs(meta.modified())].into_iter().flatten().min().unwrap_or(0);
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        out.push(Clip {
            game: game_of(&p, root, &stem),
            created: date_in_name(&stem, on_disk),
            size_bytes: meta.len(),
            screenshot,
            trigger: "file".into(),
            source: SOURCE.into(),
            path: p,
            ..Default::default()
        });
    }
    for f in folders {
        walk(&f, root, clips_dir, depth + 1, out);
    }
}

/// Letters and digits only, lower case ("Marvel Rivals" is "MarvelRivals").
fn compact(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn known_game(name: &str) -> Option<String> {
    static COMPACT_GAMES: std::sync::OnceLock<Vec<(String, &'static str)>> = std::sync::OnceLock::new();
    let table = COMPACT_GAMES.get_or_init(|| crate::games::GAMES.iter().map(|g| (compact(g.name), g.name)).collect());
    let n = compact(name);
    table
        .iter()
        .find(|(c, g)| *c == n || (*g == "Overwatch 2" && n == "overwatch"))
        .map(|(_, g)| (*g).to_string())
}

/// The game a file is of: a folder it's in, or its own name, when those say
/// so; else the folder it's in.
fn game_of(path: &Path, root: &Path, stem: &str) -> String {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // Nearest folder first, up to the added one.
    let folders: Vec<String> = path.ancestors().skip(1).take_while(|p| inside(p, root)).map(name).filter(|n| !n.is_empty()).collect();
    if let Some(g) = folders.iter().find_map(|f| known_game(f)) {
        return g;
    }
    if let Some(g) = crate::medal_local::game_from_file(stem) {
        return known_game(&g).unwrap_or(g);
    }
    // "VALORANT 2026-12-15 00-00-35" (Luma's, NVIDIA's and others' naming).
    let before_date: String = stem.chars().take_while(|c| !c.is_ascii_digit()).collect();
    if let Some(g) = known_game(&before_date) {
        return g;
    }
    // Folders named for what's in them, not for a game.
    const PLAIN: &[&str] = &["clips", "clip", "videos", "video", "screenshots", "captures", "highlights", "edits", "recordings", "render", "exports", "imports", "unknown", "replays"];
    folders.iter().find(|f| !PLAIN.contains(&f.to_lowercase().as_str())).or(folders.last()).cloned().unwrap_or_else(|| "Other".into())
}

/// The date and time in a file's name ("…__2025-03-02__21-30-23",
/// "MedalTV…20250327205312"), which outlives copying; else `on_disk`.
fn date_in_name(stem: &str, on_disk: i64) -> i64 {
    let groups: Vec<&str> = stem.split(|c: char| !c.is_ascii_digit()).filter(|g| !g.is_empty()).collect();
    let n = |s: &str| s.parse::<u32>().unwrap_or(u32::MAX);
    let mut parts: Option<[u32; 6]> = None;
    for (i, g) in groups.iter().enumerate() {
        if !g.starts_with("20") {
            continue;
        }
        let at = |k: usize| groups.get(i + k).filter(|g| g.len() == 2).map(|g| n(g));
        let found = match g.len() {
            14 => Some([n(&g[..4]), n(&g[4..6]), n(&g[6..8]), n(&g[8..10]), n(&g[10..12]), n(&g[12..])]),
            8 => {
                // "20250327_205312"
                let t = groups.get(i + 1).filter(|t| t.len() == 6);
                Some(match t {
                    Some(t) => [n(&g[..4]), n(&g[4..6]), n(&g[6..]), n(&t[..2]), n(&t[2..4]), n(&t[4..])],
                    None => [n(&g[..4]), n(&g[4..6]), n(&g[6..]), 12, 0, 0],
                })
            }
            4 => at(1).zip(at(2)).map(|(m, d)| match at(3).zip(at(4)) {
                Some((h, min)) => [n(g), m, d, h, min, at(5).unwrap_or(0)],
                None => [n(g), m, d, 12, 0, 0],
            }),
            _ => None,
        };
        let ok = |p: &[u32; 6]| (1..=12).contains(&p[1]) && (1..=31).contains(&p[2]) && p[3] < 24 && p[4] < 60 && p[5] < 60;
        if let Some(p) = found.filter(ok) {
            parts = Some(p);
            break;
        }
    }
    // (A date after the file was written isn't when it was recorded.)
    parts.and_then(local_to_unix).filter(|t| on_disk == 0 || *t <= on_disk + 86_400).unwrap_or(on_disk)
}

/// A local date and time as Unix seconds.
fn local_to_unix(p: [u32; 6]) -> Option<i64> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
    let local = SYSTEMTIME { wYear: p[0] as u16, wMonth: p[1] as u16, wDayOfWeek: 0, wDay: p[2] as u16, wHour: p[3] as u16, wMinute: p[4] as u16, wSecond: p[5] as u16, wMilliseconds: 0 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let ok = unsafe { TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0 && SystemTimeToFileTime(&utc, &mut ft) != 0 };
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    ok.then(|| (ticks / 10_000_000) as i64 - 11_644_473_600)
}

/// Why `dir` can't be added, if it can't.
pub fn refuse(dir: &str, added: &[String], clips_dir: &Path) -> Option<String> {
    let p = Path::new(dir);
    if !p.is_absolute() || !p.is_dir() {
        return Some("That folder doesn't exist".into());
    }
    if inside(p, clips_dir) {
        return Some("That's in Luma's own clips folder: its clips already show".into());
    }
    if let Some(a) = added.iter().find(|a| inside(p, Path::new(a))) {
        return Some(if key(p) == key(Path::new(a)) { "That folder is already added".into() } else { "That folder is inside one you've already added".into() });
    }
    // Whole-PC folders: thousands of programs' pictures, not clips.
    let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let windows = var("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let whole = [windows.parent().map(Path::to_path_buf), var("USERPROFILE"), var("USERPROFILE").and_then(|h| h.parent().map(Path::to_path_buf))];
    let system = [Some(windows), var("ProgramFiles"), var("ProgramFiles(x86)"), var("ProgramData"), var("APPDATA").and_then(|a| a.parent().map(Path::to_path_buf))];
    if whole.iter().flatten().any(|w| key(w) == key(p)) || system.iter().flatten().any(|s| inside(p, s)) {
        return Some("Pick the folder your clips are in, not a whole drive or a Windows folder".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_inside() {
        let dir = Path::new(r"C:\Clips\");
        assert!(inside(Path::new(r"c:\clips\a.mp4"), dir));
        assert!(inside(Path::new(r"C:\Clips"), dir));
        assert!(!inside(Path::new(r"C:\Clips old\a.mp4"), dir));
    }

    #[test]
    fn games_from_names() {
        let root = Path::new(r"C:\V\SteelSeries Moments");
        let g = |p: &str| {
            let p = root.join(p);
            game_of(&p, root, &p.file_stem().unwrap().to_string_lossy())
        };
        assert_eq!(g("Apex-Legends__2025-03-02__21-30-23.mp4"), "Apex Legends");
        assert_eq!(g(r"Valorant\a.mp4"), "VALORANT");
        assert_eq!(g(r"MarvelRivals\Highlights\DEADPOOL_2026-01-26.mp4"), "Marvel Rivals");
        assert_eq!(g("Deadlock 2026-12-15 00-00-35.mp4"), "Deadlock");
        assert_eq!(g(r"Hollow Knight\Clips\a.mp4"), "Hollow Knight");
        assert_eq!(g("a.mp4"), "SteelSeries Moments");
    }

    #[test]
    fn dates_from_names() {
        let late = 1_900_000_000;
        let full = date_in_name("VALORANT__2025-03-02__21-30-23", late);
        assert_eq!(full, date_in_name("MedalTVValorant20250302213023", late));
        assert_eq!(full, date_in_name("clip_20250302_213023", late));
        assert_eq!(crate::ui::local_day(full), (2025, 3, 2));
        assert_eq!(crate::ui::local_day(date_in_name("2025.03.02", late)), (2025, 3, 2));
        // No date, not a date, or one after the file was written.
        for s in ["my clip", "2025-99-02", "take 2 of 20"] {
            assert_eq!(date_in_name(s, 1_700_000_000), 1_700_000_000, "{s}");
        }
        assert_eq!(date_in_name("2025-03-02 10-00-00", 1_700_000_000), 1_700_000_000);
    }

    /// A made-up folder of another recorder's clips, scanned and merged.
    #[test]
    fn scan_and_merge() {
        let root = std::env::temp_dir().join(format!("luma-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |p: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        for f in ["Valorant/a.mp4", "Valorant/a.jpg", "Valorant/b.mp4.jpg", "Valorant/b.mp4", "shot.png", "thumbs/a.jpg", ".hidden/c.mp4", "notes.txt", "mine/own.mp4", "x.part.mp4"] {
            put(f);
        }
        let dirs = vec![root.to_string_lossy().to_string()];
        let look = || scan(&dirs, &root.join("mine"));
        let mut lib = crate::library::Library::default();
        assert!(lib.sync_folders(&dirs, look()));
        let names = |l: &crate::library::Library| {
            let mut n: Vec<String> = l.clips.iter().map(|c| c.path.file_name().unwrap().to_string_lossy().to_string()).collect();
            n.sort();
            n
        };
        assert_eq!(names(&lib), ["a.mp4", "b.mp4", "shot.png"]);
        assert_eq!(lib.total_bytes(), 0, "not counted towards the limit");
        assert!(!lib.sync_folders(&dirs, look()), "nothing new the second time");
        // A title given in Luma survives the folder going away and coming back.
        lib.clips.iter_mut().find(|c| c.path.ends_with("a.mp4")).unwrap().title = "Ace".into();
        assert!(lib.sync_folders(&dirs, vec![Scan { dir: dirs[0].clone(), online: false, clips: vec![] }]));
        assert!(lib.clips.is_empty());
        assert!(lib.sync_folders(&dirs, look()));
        assert!(lib.clips.iter().any(|c| c.title == "Ace"));
        // A deleted file goes; removing the folder takes the rest off the page only.
        std::fs::remove_file(root.join("shot.png")).unwrap();
        assert!(lib.sync_folders(&dirs, look()));
        assert_eq!(names(&lib), ["a.mp4", "b.mp4"]);
        assert!(lib.sync_folders(&[], vec![]));
        assert!(lib.clips.is_empty() && root.join("Valorant/a.mp4").exists());
        lib.show_folders(&dirs);
        assert_eq!(names(&lib), ["a.mp4", "b.mp4"]);
        // A copy of a clip that already shows isn't shown as well, until that one goes.
        std::fs::write(root.join("Valorant/copied.mp4"), vec![0u8; 1_200_000]).unwrap();
        lib.clips.push(Clip { path: r"C:\Medal\copied.mp4".into(), size_bytes: 1_200_000, source: "medal".into(), ..Default::default() });
        assert!(!lib.sync_folders(&dirs, look()));
        assert_eq!(names(&lib), ["a.mp4", "b.mp4", "copied.mp4"]);
        // All three are external, the one shown from Medal too; a clip of Luma's isn't.
        lib.clips.push(Clip { path: r"C:\Luma\mine.mp4".into(), size_bytes: 5_000_000, ..Default::default() });
        lib.sync_folders(&dirs, look());
        assert_eq!(lib.clips.iter().filter(|c| lib.is_external(c)).count(), 3);
        lib.clips.retain(|c| !c.path.ends_with("mine.mp4"));
        lib.drop_medal();
        assert!(lib.sync_folders(&dirs, look()));
        assert!(lib.clips.iter().any(|c| c.path == root.join(r"Valorant\copied.mp4")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
