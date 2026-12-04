//! Knows which running program is a game, so recording can follow it.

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
    /// Reading the screen with examples the player teaches (killfeed / banners).
    Screen,
    /// Valorant's kill banner, found on screen with nothing to teach.
    ValorantBanner,
}

impl EventSource {
    /// Reads frames Luma captures (follows the "Read kills from the screen" switch).
    pub fn reads_screen(self) -> bool {
        matches!(self, EventSource::Screen | EventSource::ValorantBanner)
    }
}

pub const GAMES: &[KnownGame] = &[
    KnownGame { name: "VALORANT", exes: &["valorant-win64-shipping.exe"], anti_cheat: true, events: EventSource::ValorantBanner },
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

/// User-added games (exe → display name), kept in settings.
/// The game being played: a known one, one you added, or (with `unknown`)
/// any full-screen program that isn't a browser, player or the like.
pub fn detect(custom: &[(String, String)], unknown: bool) -> Option<RunningGame> {
    let procs = win::processes();
    let fg = win::foreground();
    let fg_pid = win::window_pid(fg);
    let mut found: Vec<RunningGame> = Vec::new();
    // Games found through their launcher's install folder (after the known ones).
    let mut installed: Vec<RunningGame> = Vec::new();
    for p in &procs {
        let exe = p.exe.to_ascii_lowercase();
        let known = GAMES.iter().find(|g| g.exes.contains(&exe.as_str()));
        let custom_name = custom.iter().find(|(e, _)| e.eq_ignore_ascii_case(&exe)).map(|(_, n)| n.clone());
        let (name, anti_cheat, events) = match (known, custom_name) {
            (Some(g), _) => (g.name.to_string(), g.anti_cheat, g.events),
            (None, Some(n)) => (n, false, EventSource::None),
            _ => {
                // Like Medal: a program from an installed Steam/Epic/Xbox game's
                // folder, with a real window, is that game (named by its launcher).
                if NOT_GAMES.contains(&exe.as_str()) || crate::launchers::helper_exe(&exe) {
                    continue;
                }
                let Some(name) = crate::launchers::process_path(p.pid).and_then(|path| crate::launchers::game_for(&path)) else { continue };
                let Some(window) = win::main_window_of(p.pid) else { continue };
                // Anti-cheat isn't known for these: the in-game overlay is never used with them.
                installed.push(RunningGame { name, exe, pid: p.pid, window: Some(window), anti_cheat: true, events: EventSource::None });
                continue;
            }
        };
        // Minecraft Java runs as javaw.exe; only count it when it has a big window.
        let window = win::main_window_of(p.pid);
        if exe == "javaw.exe" && window.is_none() {
            continue;
        }
        found.push(RunningGame { name, exe, pid: p.pid, window, anti_cheat, events });
    }
    // Prefer the game in front; known games before launcher-found ones.
    found.sort_by_key(|g| if g.pid == fg_pid { 0 } else { 1 });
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
        return detect_unknown(&procs);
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
