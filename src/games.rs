//! Knows which running program is a game, so recording can follow it.

use std::time::Instant;

use crate::win;

/// A game Luma recognises by its exe.
pub struct KnownGame {
    pub name: &'static str,
    pub exes: &'static [&'static str],
    /// Uses kernel/anti-cheat that must never see an injected DLL.
    pub anti_cheat: bool,
    /// Where auto-clip events come from.
    pub events: EventSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventSource {
    None,
    /// League of Legends Live Client Data API.
    LolLive,
    /// Counter-Strike 2 Game State Integration.
    Cs2Gsi,
    /// Dota 2 Game State Integration.
    DotaGsi,
    /// Reading the screen (killfeed / banners).
    Screen,
}

pub const GAMES: &[KnownGame] = &[
    KnownGame { name: "VALORANT", exes: &["valorant-win64-shipping.exe"], anti_cheat: true, events: EventSource::Screen },
    KnownGame { name: "League of Legends", exes: &["league of legends.exe"], anti_cheat: true, events: EventSource::LolLive },
    KnownGame { name: "Counter-Strike 2", exes: &["cs2.exe"], anti_cheat: true, events: EventSource::Cs2Gsi },
    KnownGame { name: "Dota 2", exes: &["dota2.exe"], anti_cheat: false, events: EventSource::DotaGsi },
    KnownGame { name: "Fortnite", exes: &["fortniteclient-win64-shipping.exe"], anti_cheat: true, events: EventSource::Screen },
    KnownGame { name: "Apex Legends", exes: &["r5apex.exe", "r5apex_dx12.exe"], anti_cheat: true, events: EventSource::Screen },
    // Bungie's Marathon (2026). Steam starts MarathonLauncher.exe, which then starts the game: only the game counts.
    KnownGame { name: "Marathon", exes: &["marathon.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Overwatch 2", exes: &["overwatch.exe"], anti_cheat: true, events: EventSource::Screen },
    KnownGame { name: "Rocket League", exes: &["rocketleague.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Minecraft", exes: &["javaw.exe", "minecraft.windows.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Roblox", exes: &["robloxplayerbeta.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Rust", exes: &["rustclient.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Call of Duty", exes: &["cod.exe", "cod24-cod.exe", "blackops6.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Battlefield 6", exes: &["bf6.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Marvel Rivals", exes: &["marvel-win64-shipping.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Rainbow Six Siege", exes: &["rainbowsix.exe", "rainbowsix_vulkan.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "PUBG", exes: &["tslgame.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Grand Theft Auto V", exes: &["gta5.exe", "gta5_enhanced.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Deadlock", exes: &["deadlock.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "The Finals", exes: &["discovery.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Elden Ring", exes: &["eldenring.exe"], anti_cheat: true, events: EventSource::None },
    KnownGame { name: "Dying Light", exes: &["dyinglightgame.exe", "dyinglightgame_x64_rwdi.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Ghost of Tsushima", exes: &["ghostoftsushima.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Marvel's Spider-Man 2", exes: &["spider-man2.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Assassin's Creed Shadows", exes: &["acshadows.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Need for Speed Heat", exes: &["needforspeedheat.exe"], anti_cheat: false, events: EventSource::None },
    KnownGame { name: "Need for Speed Payback", exes: &["nfs20.exe"], anti_cheat: false, events: EventSource::None },
];

/// Processes and drivers of anti-cheat systems. If any is running, the
/// injected overlay stays off no matter what.
pub const ANTI_CHEAT_PROCESSES: &[&str] = &[
    "vgc.exe",
    "vgtray.exe",
    "easyanticheat.exe",
    "easyanticheat_eos.exe",
    "beservice.exe",
    "beservice_x64.exe",
    "faceit.exe",
    "faceitservice.exe",
    "esportal.exe",
    "ricochet.exe",
    "xigncode.exe",
    "nprotect.exe",
    "gameguard.exe",
    "mhyprot.exe",
];

#[derive(Clone, Debug, PartialEq)]
pub struct RunningGame {
    pub name: String,
    pub exe: String,
    pub pid: u32,
    pub window: Option<win::Hwnd>,
    pub anti_cheat: bool,
    pub events: EventSource,
}

/// What one look at the running programs found (see `GameHold`).
#[derive(Clone, Default)]
pub struct Seen {
    /// The game to record, if any: the one in front, else another.
    pub game: Option<RunningGame>,
    /// It's the program in front.
    pub front: bool,
    /// The game being recorded when the look was made: its process, and
    /// whether that has a window.
    pub current: Option<(u32, bool)>,
    /// The game being recorded isn't running any more.
    pub closed: bool,
    /// The game in front has the screen to itself, with Windows' fullscreen
    /// optimizations turned off: its .exe (see fso.rs).
    pub exclusive_off: Option<String>,
}

/// Looks for a game, and at how the one being recorded (`current`) is doing.
pub fn look(custom: &[(String, String)], unknown: bool, current: Option<u32>) -> Seen {
    let procs = win::processes();
    crate::launchers::forget_ended(&procs);
    let fg = win::foreground();
    let fg_pid = win::window_pid(fg);
    let game = detect_with(&procs, fg_pid, custom, unknown, current);
    let front = game.as_ref().is_some_and(|g| fg_pid == g.pid);
    let current = current.map(|pid| {
        let has_win = match game.as_ref() {
            Some(g) if g.pid == pid => g.window.is_some(),
            _ => win::main_window_of(pid).is_some(),
        };
        (pid, has_win)
    });
    let closed = current.is_some_and(|(pid, window)| !window && !procs.iter().any(|p| p.pid == pid));
    let exclusive_off = game.as_ref().filter(|_| front && crate::fso::exclusive()).and_then(|g| win::process_path(g.pid)).filter(|p| crate::fso::is_off(p));
    Seen { game, front, current, closed, exclusive_off }
}

/// How long the replay buffer is kept, on hold, once its game has closed (or
/// has no window left: Roblox can leave a process behind for hours): time to
/// save a last clip, or to open the game again and carry on. Then it's
/// emptied, and its file deleted. A game that's only minimized is waited for
/// without limit. (The memory is freed sooner, see `capture::FREE_AFTER`.)
pub const HOLD: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// The same while something else waits on it: a full recording (which would
/// go on that long after its game closed), or recording the desktop.
pub const HOLD_SHORT: std::time::Duration = std::time::Duration::from_secs(45);
/// How long another open game must be in front before it's recorded instead.
pub const SWITCH: std::time::Duration = std::time::Duration::from_secs(15);

/// Decides when the game being recorded really changed. Going by each look
/// alone, every alt-tab between two open games, and every moment a game had
/// no window, emptied the replay buffer.
#[derive(Default)]
pub struct GameHold {
    /// Since when the recorded game has been without a window, or closed.
    gone: Option<Instant>,
    /// Another game in front: its process, and since when.
    rival: Option<(u32, Instant)>,
}

impl GameHold {
    /// The game to record now, given the one recorded until now.
    /// `hold`: how long one that's gone is waited for.
    pub fn settle(&mut self, recorded: Option<&RunningGame>, seen: &Seen, hold: std::time::Duration, now: Instant) -> Option<RunningGame> {
        let next = self.next(recorded, seen, hold, now);
        if next.as_ref().map(|g| g.pid) != recorded.map(|g| g.pid) {
            *self = GameHold::default();
        }
        next
    }

    fn next(&mut self, recorded: Option<&RunningGame>, seen: &Seen, hold: std::time::Duration, now: Instant) -> Option<RunningGame> {
        let Some(old) = recorded else { return seen.game.clone() };
        if seen.game.as_ref().is_some_and(|g| g.pid == old.pid) {
            *self = GameHold::default();
            return seen.game.clone();
        }
        // (A look made before the game changed says nothing about this one.)
        let here = seen.current.map(|(pid, window)| pid != old.pid || window).unwrap_or(true);
        if here {
            // Still open: only another game that stays in front takes over.
            self.gone = None;
            let Some(new) = seen.game.as_ref().filter(|_| seen.front) else {
                self.rival = None;
                return Some(old.clone());
            };
            let since = self.rival.filter(|(pid, _)| *pid == new.pid).map(|(_, at)| at).unwrap_or(now);
            self.rival = Some((new.pid, since));
            return Some(if now.duration_since(since) >= SWITCH { new.clone() } else { old.clone() });
        }
        self.rival = None;
        let since = *self.gone.get_or_insert(now);
        // The same game back in a new process, or another one being played.
        if let Some(new) = seen.game.as_ref().filter(|g| g.window.is_some() && (g.name == old.name || seen.front)) {
            return Some(new.clone());
        }
        if now.duration_since(since) < hold {
            return Some(old.clone());
        }
        seen.game.clone()
    }
}

/// User-added games (exe → display name), kept in settings.
/// The game being played: a known one, one you added, or (with `unknown`)
/// any full-screen program that isn't a browser, player or the like.
#[cfg(test)]
#[allow(dead_code)]
pub fn detect(custom: &[(String, String)], unknown: bool) -> Option<RunningGame> {
    let procs = win::processes();
    let fg_pid = win::window_pid(win::foreground());
    detect_with(&procs, fg_pid, custom, unknown, None)
}

fn detect_with(procs: &[win::Process], fg_pid: u32, custom: &[(String, String)], unknown: bool, _current: Option<u32>) -> Option<RunningGame> {
    let launcher_games = crate::launchers::installed();
    // Collect candidate games first so we resolve all their main windows in a single `EnumWindows` pass.
    let mut known_cands: Vec<(String, String, u32, bool, EventSource)> = Vec::new();
    let mut inst_cands: Vec<(String, String, u32)> = Vec::new();
    for p in procs {
        let exe = p.exe.to_ascii_lowercase();
        let known = GAMES.iter().find(|g| g.exes.contains(&exe.as_str()));
        let custom_name = custom.iter().find(|(e, _)| e.eq_ignore_ascii_case(&exe)).map(|(_, n)| n.clone());
        match (known, custom_name) {
            (Some(g), _) => known_cands.push((g.name.to_string(), exe, p.pid, g.anti_cheat, g.events)),
            (None, Some(n)) => known_cands.push((n, exe, p.pid, false, EventSource::None)),
            _ => {
                // Like Medal: a program from an installed Steam/Epic/Xbox game's
                // folder, with a real window, is that game (named by its launcher).
                if NOT_GAMES.contains(&exe.as_str()) || crate::launchers::helper_exe(&exe) {
                    continue;
                }
                let Some(name) = crate::launchers::game_for_pid(p.pid, &launcher_games) else { continue };
                inst_cands.push((name, exe, p.pid));
            }
        }
    }
    let mut pids: Vec<u32> = Vec::with_capacity(known_cands.len() + inst_cands.len());
    for c in &known_cands {
        pids.push(c.2);
    }
    for c in &inst_cands {
        pids.push(c.2);
    }
    let windows = win::main_windows_of(&pids);
    let mut found: Vec<RunningGame> = known_cands
        .into_iter()
        .filter_map(|(name, exe, pid, anti_cheat, events)| {
            let window = windows.get(&pid).copied();
            // Minecraft Java runs as javaw.exe; only count it when it has a big window.
            if exe == "javaw.exe" && window.is_none() {
                return None;
            }
            Some(RunningGame { name, exe, pid, window, anti_cheat, events })
        })
        .collect();
    // Anti-cheat isn't known for launcher-found games: the in-game overlay is never used with them.
    let mut installed: Vec<RunningGame> = inst_cands
        .into_iter()
        .filter_map(|(name, exe, pid)| {
            let window = windows.get(&pid).copied()?;
            Some(RunningGame { name, exe, pid, window: Some(window), anti_cheat: true, events: EventSource::None })
        })
        .collect();
    // Prefer the game in front; known games before launcher-found ones.
    // (Then ones with a window: Roblox can leave an old process behind without one.)
    found.sort_by_key(|g| (g.pid != fg_pid, g.window.is_none()));
    installed.sort_by_key(|g| if g.pid == fg_pid { 0 } else { 1 });
    if found.is_empty() {
        if let Some(g) = installed.first() {
            log_installed(g);
        }
    }
    found.extend(installed);
    if let Some(g) = found.into_iter().next() {
        *UNKNOWN.lock() = None;
        return Some(g);
    }
    if unknown {
        return detect_unknown(procs);
    }
    None
}

/// A name for a game picked by its .exe: its launcher's name for it (Steam,
/// Epic, Xbox), else the name in the file's details, else the file name.
pub fn name_for_exe(path: &std::path::Path) -> String {
    if let Some(n) = crate::launchers::game_for(&path.to_string_lossy()) {
        return n;
    }
    let desc = win::exe_description(path);
    // Engine and placeholder names some games leave in their details.
    let d = desc.to_ascii_lowercase();
    let generic = ["unrealgame", "unreal engine", "epic games", "unity", "bootstrap"].iter().any(|g| d.starts_with(g)) || ["game", "launcher", "application"].contains(&d.as_str());
    if !desc.is_empty() && desc.len() <= 60 && !generic {
        return desc;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let lower = stem.to_ascii_lowercase();
    // "MyGame-Win64-Shipping" → "MyGame".
    for tail in ["-win64-shipping", "-wingdk-shipping", "_x64", "64"] {
        if let Some(cut) = lower.strip_suffix(tail) {
            return stem[..cut.len()].to_string();
        }
    }
    stem
}

/// Logs a launcher-found game once per run of it.
fn log_installed(g: &RunningGame) {
    static LAST: parking_lot::Mutex<u32> = parking_lot::Mutex::new(0);
    let mut last = LAST.lock();
    if *last != g.pid {
        *last = g.pid;
        crate::paths::log(format!("found {} ({}) through its launcher's install folder", g.name, g.exe));
    }
}

/// A game Luma doesn't know, spotted full screen; remembered while it runs
/// (so alt-tabbing out doesn't stop the recording): (pid, exe, name).
static UNKNOWN: parking_lot::Mutex<Option<(u32, String, String)>> = parking_lot::Mutex::new(None);

/// Programs that go full screen but aren't games.
const NOT_GAMES: &[&str] = &[
    "explorer.exe", "luma.exe", "medal.exe", "medalencoder.exe", "discord.exe", "discordptb.exe", "discordcanary.exe",
    "chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "opera_gx.exe", "brave.exe", "vivaldi.exe", "arc.exe", "iexplore.exe",
    "vlc.exe", "mpc-hc.exe", "mpc-hc64.exe", "mpc-be64.exe", "potplayermini64.exe", "wmplayer.exe", "video.ui.exe", "microsoft.media.player.exe", "mpv.exe", "kodi.exe",
    "spotify.exe", "obs64.exe", "obs32.exe", "streamlabs obs.exe", "steamwebhelper.exe", "steam.exe", "epicgameslauncher.exe", "battle.net.exe", "riotclientux.exe", "riotclientservices.exe",
    "powerpnt.exe", "winword.exe", "excel.exe", "acrord32.exe", "acrobat.exe", "zoom.exe", "teams.exe", "ms-teams.exe", "slack.exe",
    "applicationframehost.exe", "lockapp.exe", "searchhost.exe", "searchapp.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "textinputhost.exe",
    "screenclippinghost.exe", "snippingtool.exe", "taskmgr.exe", "mstsc.exe", "code.exe", "devenv.exe", "photos.exe", "microsoft.photos.exe", "nvidia app.exe", "nvcplui.exe",
    "claude.exe", "windowsterminal.exe", "powershell.exe", "cmd.exe",
];

fn detect_unknown(procs: &[win::Process]) -> Option<RunningGame> {
    let mut seen = UNKNOWN.lock();
    // Still running: keep recording it, in front or not.
    if let Some((pid, exe, name)) = seen.clone() {
        if procs.iter().any(|p| p.pid == pid) {
            return Some(RunningGame { name, exe, pid, window: win::main_window_of(pid), anti_cheat: true, events: EventSource::None });
        }
        *seen = None;
    }
    let (pid, hwnd) = fullscreen_foreground()?;
    let exe = procs.iter().find(|p| p.pid == pid)?.exe.to_ascii_lowercase();
    if NOT_GAMES.contains(&exe.as_str()) {
        return None;
    }
    // Named after its window ("Hollow Knight"), else its exe.
    let title = win::window_title(hwnd);
    let name = if title.is_empty() || title.len() > 60 { exe.trim_end_matches(".exe").to_string() } else { title };
    crate::paths::log(format!("recording an unknown game: {name} ({exe})"));
    *seen = Some((pid, exe.clone(), name.clone()));
    // Anti-cheat isn't known for these: the in-game overlay is never used with them.
    Some(RunningGame { name, exe, pid, window: Some(hwnd), anti_cheat: true, events: EventSource::None })
}

pub fn anti_cheat_running() -> Option<String> {
    win::processes()
        .into_iter()
        .map(|p| p.exe.to_ascii_lowercase())
        .find(|e| ANTI_CHEAT_PROCESSES.contains(&e.as_str()))
}

/// Whether a full-screen-sized window of another program is in front
/// (used by "record unknown games" to catch games Luma doesn't know).
pub fn fullscreen_foreground() -> Option<(u32, win::Hwnd)> {
    let fg = win::foreground();
    if fg == 0 {
        return None;
    }
    let (x, y, w, h) = win::window_rect(fg)?;
    let (mx, my, mw, mh) = win::monitor_rect_of(fg);
    let pid = win::window_pid(fg);
    (x <= mx && y <= my && w >= mw && h >= mh && pid != std::process::id()).then_some((pid, fg))
}

#[cfg(test)]
mod hold_tests {
    use super::*;
    use std::time::Duration;

    fn game(name: &str, pid: u32) -> RunningGame {
        RunningGame { name: name.into(), exe: String::new(), pid, window: Some(1), anti_cheat: true, events: EventSource::None }
    }

    fn seen(game: Option<RunningGame>, front: bool, current: u32, window: bool) -> Seen {
        Seen { game, front, current: Some((current, window)), closed: false, exclusive_off: None }
    }

    fn pid(g: &Option<RunningGame>) -> Option<u32> {
        g.as_ref().map(|g| g.pid)
    }

    #[test]
    fn alt_tab_between_two_games() {
        let (a, b, t) = (game("A", 1), game("B", 2), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        let mut h = GameHold::default();
        // Over to B for ten seconds and back, again and again: still A.
        for round in 0..5 {
            for s in 0..10 {
                assert_eq!(pid(&h.settle(Some(&a), &seen(Some(b.clone()), true, 1, true), HOLD, at(round * 20 + s))), Some(1));
            }
            assert_eq!(pid(&h.settle(Some(&a), &seen(Some(a.clone()), true, 1, true), HOLD, at(round * 20 + 10))), Some(1));
        }
        // To the desktop, with B only open behind: still A, however long.
        assert_eq!(pid(&h.settle(Some(&a), &seen(Some(b.clone()), false, 1, true), HOLD, at(900))), Some(1));
        // B played for real.
        assert_eq!(pid(&h.settle(Some(&a), &seen(Some(b.clone()), true, 1, true), HOLD, at(1000))), Some(1));
        assert_eq!(pid(&h.settle(Some(&a), &seen(Some(b.clone()), true, 1, true), HOLD, at(1015))), Some(2));
    }

    #[test]
    fn window_or_game_gone_for_a_moment() {
        let (a, t) = (game("A", 1), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        let gone = seen(None, false, 1, false);
        let mut h = GameHold::default();
        assert_eq!(pid(&h.settle(Some(&a), &gone, HOLD, at(0))), Some(1));
        assert_eq!(pid(&h.settle(Some(&a), &gone, HOLD, at(29))), Some(1));
        // Back as a new process (Roblox joining another place): at once.
        assert_eq!(pid(&h.settle(Some(&a), &seen(Some(game("A", 7)), false, 1, false), HOLD, at(29))), Some(7));
        // Another game opened after closing it: at once too, when it's in front.
        h.settle(Some(&a), &gone, HOLD, at(100));
        assert_eq!(pid(&h.settle(Some(&a), &seen(Some(game("B", 2)), true, 1, false), HOLD, at(101))), Some(2));
        // Closed for good.
        h.settle(Some(&a), &gone, HOLD, at(200));
        assert_eq!(pid(&h.settle(Some(&a), &gone, HOLD, at(200 + 30 * 60 - 1))), Some(1));
        assert_eq!(pid(&h.settle(Some(&a), &gone, HOLD, at(200 + 30 * 60))), None);
        // Minimized, its window is still there: no limit.
        assert_eq!(pid(&h.settle(Some(&a), &seen(None, false, 1, true), HOLD, at(300))), Some(1));
        assert_eq!(pid(&h.settle(Some(&a), &seen(None, false, 1, true), HOLD, at(300 + 9 * 3600))), Some(1));
        h.settle(Some(&a), &gone, HOLD, at(40_000));
        assert_eq!(pid(&h.settle(Some(&a), &gone, HOLD_SHORT, at(40_000 + 45))), None);
        // With nothing recorded, a game is picked up straight away.
        assert_eq!(pid(&h.settle(None, &seen(Some(a.clone()), false, 0, false), HOLD, at(300))), Some(1));
    }
}
