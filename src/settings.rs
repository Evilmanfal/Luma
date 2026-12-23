//! Luma's settings, saved as JSON in %LOCALAPPDATA%\Luma\settings.json.
//!
//! They follow Medal's own settings pages (recorder, quality, screen
//! recording, hotkeys, audio, sound alerts, auto-clipping, custom game
//! settings, overlay, PC storage, uploads & privacy, notifications, Windows,
//! voice clipping, advanced), without the premium, quest, cloud, ad and
//! café-mode ones.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub recording: Recording,
    pub audio: Audio,
    pub hotkeys: Hotkeys,
    pub sounds: SoundAlerts,
    pub autoclip: AutoClip,
    pub overlay: Overlay,
    pub storage: Storage,
    pub upload: Upload,
    pub app: App,
    pub voice: Voice,
    /// How the Clips page looks and plays.
    pub clips: ClipsView,
    /// Extra games to record: (exe name, display name).
    pub custom_games: Vec<(String, String)>,
    /// Per-game overrides, keyed by game name.
    pub game_settings: BTreeMap<String, GameSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            recording: Recording::default(),
            audio: Audio::default(),
            hotkeys: Hotkeys::default(),
            sounds: SoundAlerts::default(),
            autoclip: AutoClip::default(),
            overlay: Overlay::default(),
            storage: Storage::default(),
            upload: Upload::default(),
            app: App::default(),
            voice: Voice::default(),
            clips: ClipsView::default(),
            custom_games: Vec::new(),
            game_settings: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn game(&self, name: &str) -> GameSettings {
        self.game_settings.get(name).cloned().unwrap_or_default()
    }

    pub fn clips_dir(&self) -> &str {
        &self.storage.clips_dir
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureMode {
    /// The game's window when a game is detected, otherwise the monitor.
    GameWindow,
    /// The whole monitor the game is on.
    Monitor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC (H.265)",
            Codec::Av1 => "AV1",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recording {
    /// Medal: "Recording enabled" (the replay buffer runs while a game is open).
    pub enabled: bool,
    /// Medal: "Screen recording" — also record the desktop when no game is open.
    pub record_desktop: bool,
    pub capture: CaptureMode,
    /// Monitor to record when no game is open ("" = main monitor).
    pub monitor: String,
    /// Seconds saved by the clip hotkey.
    pub clip_seconds: u32,
    /// Quality preset: "low", "medium", "high", "ultra" or "custom".
    pub preset: String,
    /// Output height: 720, 1080, 1440, 2160 or 0 for the source size.
    pub height: u32,
    pub fps: u32,
    /// Video bitrate in Mbit/s.
    pub bitrate_mbps: u32,
    /// "original", "16:9", "4:3" or "21:9" (black bars to fit).
    pub aspect: String,
    pub codec: Codec,
    /// Graphics card used to encode ("" = automatic).
    pub gpu: String,
    /// Variable frame rate: don't store frames where nothing changed.
    pub vfr: bool,
    pub record_cursor: bool,
    /// Also record games Luma doesn't know: any full-screen program that
    /// isn't a browser, video player and the like.
    pub record_unknown_games: bool,
}

impl Default for Recording {
    fn default() -> Self {
        Recording {
            enabled: true,
            record_desktop: false,
            // Just the game's window, like Medal (never the rest of the screen).
            capture: CaptureMode::GameWindow,
            monitor: String::new(),
            clip_seconds: 30,
            preset: "high".into(),
            height: 1080,
            fps: 60,
            bitrate_mbps: 20,
            aspect: "original".into(),
            codec: Codec::H264,
            gpu: String::new(),
            vfr: false,
            record_cursor: false,
            record_unknown_games: true,
        }
    }
}

/// Medal's quality presets: (name, height, fps, Mbit/s).
pub const PRESETS: &[(&str, u32, u32, u32)] = &[("low", 720, 30, 8), ("medium", 1080, 60, 15), ("high", 1080, 60, 25), ("ultra", 1440, 60, 50)];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub system_audio: bool,
    /// Output device id to record ("" = Windows default).
    pub output_device: String,
    /// Only the game's own sound (no Discord, music...). Uses process loopback.
    pub game_audio_only: bool,
    /// Also record Discord and other voice chats that play on another output
    /// than the one recorded (a headset's own "Chat" output).
    pub chat_elsewhere: bool,
    /// Separate tracks for game/system sound and the mic (off = mixed into one).
    pub separate_tracks: bool,
    pub system_volume: f32,
    pub microphone: bool,
    /// Microphone device id ("" = Windows default).
    pub mic_device: String,
    pub mono_mic: bool,
    /// Mic gain (1.0 = unchanged).
    pub mic_volume: f32,
    pub push_to_talk: bool,
    pub push_to_talk_vk: u32,
    pub noise_gate: bool,
    /// Gate threshold in dBFS (e.g. -45).
    pub noise_gate_db: f32,
    pub noise_suppression: bool,
}

impl Default for Audio {
    fn default() -> Self {
        Audio {
            system_audio: true,
            output_device: String::new(),
            game_audio_only: false,
            chat_elsewhere: true,
            separate_tracks: true,
            system_volume: 1.0,
            microphone: true,
            mic_device: String::new(),
            mono_mic: true,
            mic_volume: 1.0,
            push_to_talk: false,
            push_to_talk_vk: 0,
            noise_gate: false,
            noise_gate_db: -45.0,
            noise_suppression: false,
        }
    }
}

/// A hotkey: Win32 modifier flags (MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4, MOD_WIN=8) and a virtual key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

impl Hotkey {
    pub const NONE: Hotkey = Hotkey { mods: 0, vk: 0 };

    pub fn parts(&self) -> Vec<String> {
        if self.vk == 0 {
            return Vec::new();
        }
        let mut parts = Vec::new();
        if self.mods & 2 != 0 {
            parts.push("Ctrl".to_string());
        }
        if self.mods & 1 != 0 {
            parts.push("Alt".to_string());
        }
        if self.mods & 4 != 0 {
            parts.push("Shift".to_string());
        }
        if self.mods & 8 != 0 {
            parts.push("Win".to_string());
        }
        parts.push(vk_name(self.vk));
        parts
    }

    pub fn label(&self) -> String {
        if self.vk == 0 {
            return "Not set".into();
        }
        self.parts().join(" + ")
    }
}

/// What's printed on a punctuation key: as the keyboard's layout has it, else
/// as a US one does.
fn printed(vk: u32) -> Option<char> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_CHAR};
    // (The top bit marks a dead key, like ^ on a German keyboard.)
    let here = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0xffff;
    char::from_u32(here).filter(|c| !c.is_control() && !c.is_whitespace()).or(match vk {
        0xBA => Some(';'),
        0xBB => Some('='),
        0xBC => Some(','),
        0xBD => Some('-'),
        0xBE => Some('.'),
        0xBF => Some('/'),
        0xC0 => Some('`'),
        0xDB => Some('['),
        0xDC | 0xE2 => Some('\\'),
        0xDD => Some(']'),
        0xDE => Some('\''),
        _ => None,
    })
}

pub fn vk_name(vk: u32) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()).unwrap_or_default(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x20 => "Space".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x13 => "Pause".into(),
        0x91 => "Scroll Lock".into(),
        0x04 => "Middle mouse".into(),
        0x05 => "Mouse 4".into(),
        0x06 => "Mouse 5".into(),
        0x14 => "Caps Lock".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x0C => "Clear".into(),
        0x0D => "Enter".into(),
        0x1B => "Esc".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "Print Screen".into(),
        0x5D => "Menu".into(),
        0x6A => "Num *".into(),
        0x6B => "Num +".into(),
        0x6C => "Num ,".into(),
        0x6D => "Num -".into(),
        0x6E => "Num .".into(),
        0x6F => "Num /".into(),
        0x90 => "Num Lock".into(),
        0x01 => "Left mouse".into(),
        0x02 => "Right mouse".into(),
        0x10 => "Shift".into(),
        0x11 => "Ctrl".into(),
        0x12 => "Alt".into(),
        0x5B | 0x5C => "Win".into(),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0xA6 => "Browser Back".into(),
        0xA7 => "Browser Forward".into(),
        0xA8 => "Browser Refresh".into(),
        0xA9 => "Browser Stop".into(),
        0xAA => "Browser Search".into(),
        0xAB => "Browser Favorites".into(),
        0xAC => "Browser Home".into(),
        0xAD => "Mute".into(),
        0xAE => "Volume Down".into(),
        0xAF => "Volume Up".into(),
        0xB0 => "Next Track".into(),
        0xB1 => "Previous Track".into(),
        0xB2 => "Stop".into(),
        0xB3 => "Play / Pause".into(),
        0xB4 => "Mail".into(),
        0xB5 => "Media".into(),
        0xB6 => "App 1".into(),
        0xB7 => "App 2".into(),
        0xBA..=0xC0 | 0xDB..=0xDF | 0xE2 => printed(vk).map(String::from).unwrap_or_else(|| format!("Key {vk}")),
        _ => format!("Key {vk}"),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub save_clip: Hotkey,
    /// Medal's "bookmark": marks the moment; the clip is saved once the
    /// bookmark's after-time has passed (so it includes what came next).
    pub bookmark: Hotkey,
    pub screenshot: Hotkey,
    /// Start / stop a full-length recording (Medal's "segment toggle").
    pub toggle_session: Hotkey,
    /// Turn the replay buffer on / off.
    pub toggle_recording: Hotkey,
    /// Screen auto-clip: press while a kill notice is on screen to teach it.
    pub teach: Hotkey,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            save_clip: Hotkey { mods: 0, vk: 0x77 },        // F8
            bookmark: Hotkey { mods: 1, vk: 0x76 },         // Alt+F7
            screenshot: Hotkey { mods: 0, vk: 0x79 },       // F10
            toggle_session: Hotkey { mods: 0, vk: 0x76 },   // F7
            toggle_recording: Hotkey { mods: 2 | 4, vk: 0x52 }, // Ctrl+Shift+R
            teach: Hotkey { mods: 2 | 4, vk: 0x4B },        // Ctrl+Shift+K
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundAlerts {
    /// Master switch.
    pub enabled: bool,
    pub clip_saved: bool,
    pub bookmark: bool,
    pub session_toggle: bool,
    pub auto_clip: bool,
    pub screenshot: bool,
    pub disk_full: bool,
    pub notifications: bool,
    /// 0..=100
    pub volume: u32,
    /// A .wav file to play instead of the built-in clip sound ("" = built-in).
    pub custom_sound: String,
}

impl Default for SoundAlerts {
    fn default() -> Self {
        SoundAlerts {
            enabled: true,
            clip_saved: true,
            bookmark: true,
            session_toggle: true,
            auto_clip: true,
            screenshot: true,
            disk_full: true,
            notifications: false,
            volume: 60,
            custom_sound: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoClip {
    pub enabled: bool,
    /// Seconds kept before the event and after it.
    pub before_secs: u32,
    pub after_secs: u32,
    pub kills: bool,
    pub multi_kills_only: bool,
    pub deaths: bool,
    pub assists: bool,
    pub round_wins: bool,
    pub objectives: bool,
    /// Screen-reading detection for games without an API (Valorant, Fortnite, Apex...).
    pub screen_detection: bool,
    /// Medal: "Title clips from events" — name auto-clips after what happened.
    pub title_from_events: bool,
}

impl Default for AutoClip {
    fn default() -> Self {
        AutoClip {
            enabled: true,
            before_secs: 15,
            after_secs: 5,
            kills: true,
            multi_kills_only: false,
            deaths: false,
            assists: false,
            round_wins: false,
            objectives: true,
            screen_detection: true,
            title_from_events: true,
        }
    }
}

/// Medal's "Custom game settings": per-game overrides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    pub record: bool,
    pub autoclip: bool,
    /// Override clip length (0 = use the normal one).
    pub clip_seconds: u32,
}

impl Default for GameSettings {
    fn default() -> Self {
        GameSettings { record: true, autoclip: true, clip_seconds: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    /// Medal "Show overlay": notices like "Clip saved" over the game.
    pub window_overlay: bool,
    /// In-game overlay drawn inside the game (DirectX 11). Never used with anti-cheat games.
    pub injected_overlay: bool,
    /// Exe names the in-game overlay may be used with (lowercase).
    pub inject_allow: Vec<String>,
    /// Games (their .exe names) Luma has asked about fullscreen optimizations: never again (see `ui::fso_ask`).
    pub fso_asked: Vec<String>,
    /// Where the games played so far are: name to .exe (some can't be found without running).
    pub game_exes: BTreeMap<String, String>,
    /// "top-left", "top-right", "bottom-left", "bottom-right".
    pub corner: String,
    /// Show a "Recording" notice when the buffer starts.
    pub show_recording_start: bool,
    /// Say so when your mic isn't being recorded (see `mic_watch`).
    pub mic_warning: bool,
    /// Medal's keyboard & mouse overlay: the keys and mouse buttons you press, drawn into your clips.
    pub input_overlay: bool,
    /// Where it goes: "top-left", "top-right", "bottom-left", "bottom-right".
    pub input_corner: String,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay {
            window_overlay: true,
            injected_overlay: false,
            inject_allow: Vec::new(),
            fso_asked: Vec::new(),
            game_exes: BTreeMap::new(),
            corner: "top-right".into(),
            show_recording_start: true,
            mic_warning: true,
            input_overlay: true,
            input_corner: "bottom-left".into(),
        }
    }
}

impl Overlay {
    /// The value the video thread reads: 0 = off, else 1 + corner index.
    pub fn input_overlay_code(&self) -> u8 {
        if self.input_overlay {
            1 + crate::overlay::corner_index(&self.input_corner) as u8
        } else {
            0
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Storage {
    pub clips_dir: String,
    /// Space clips may use, in GB (0 = no limit).
    pub limit_gb: u32,
    /// Delete the oldest clips when over the limit (favorites are never deleted).
    pub auto_delete: bool,
    /// Only delete full-length recordings, never clips.
    pub only_delete_long: bool,
    /// File name pattern: {game} {date} {time} {event}.
    pub file_name: String,
    /// Other folders whose videos and screenshots show on the Clips page.
    pub folders: Vec<String>,
    /// Show the Medal app's clips (from this PC) in Luma's library.
    pub show_medal_clips: bool,
    /// Add Luma's clips to the Medal app's library on this PC.
    pub add_to_medal: bool,
}

impl Default for Storage {
    fn default() -> Self {
        Storage {
            clips_dir: crate::paths::default_clips_dir().to_string_lossy().into_owned(),
            limit_gb: 0,
            auto_delete: false,
            only_delete_long: false,
            file_name: "{game} {date} {time}".into(),
            folders: Vec::new(),
            show_medal_clips: true,
            add_to_medal: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoUpload {
    Off,
    All,
    AutoClipsOnly,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Upload {
    pub auto_upload: AutoUpload,
    /// "public", "unlisted" or "private".
    pub privacy: String,
    /// Medal's values: "open", "followers-only", "following-only" or "closed".
    pub comments: String,
    /// Copy the share link after an upload.
    pub auto_copy_links: bool,
}

impl Default for Upload {
    fn default() -> Self {
        Upload { auto_upload: AutoUpload::Off, privacy: "unlisted".into(), comments: "open".into(), auto_copy_links: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct App {
    /// Medal "Launch automatically" (with Windows).
    pub launch_automatically: bool,
    /// Medal "Start minimized" (to the tray).
    pub start_minimized: bool,
    /// Medal "Quit on close" (off = keep running in the tray).
    pub quit_on_close: bool,
    /// Medal "Auto focus": bring Luma to the front when the game closes.
    pub auto_focus: bool,
    /// Turn off Windows Game Mode.
    pub disable_game_mode: bool,
    /// Always run as administrator (needed to record some admin games).
    pub run_as_admin: bool,
    /// Hide your account details on screen.
    pub streamer_mode: bool,
    /// Windows notifications for new Medal notifications.
    pub notification_popups: bool,
    /// Download new versions of Luma from GitHub and install them on restart.
    pub auto_update: bool,
    /// Mouse wheel scrolling glides instead of jumping a notch at a time.
    pub smooth_scrolling: bool,
    /// Lighter UI: no smooth scrolling, animations, clip autoplay or live
    /// sound meters.
    pub performance_mode: bool,
    /// Buttons, switches and menus move when they're used.
    pub animations: bool,
    /// Falling snow that accumulates along the bottom edge (Winter Wonderland theme).
    #[serde(default = "default_true")]
    pub winter_snow: bool,
    /// Illustrated alpine village along the bottom edge (Winter Wonderland theme).
    #[serde(default = "default_true")]
    pub winter_village: bool,
    /// Falling sakura petals that drift across the window (Anime · Tokyo City theme).
    #[serde(default = "default_true")]
    pub anime_sakura: bool,
    /// Illustrated Tokyo skyline, Mt. Fuji, and sakura branches (Anime · Tokyo City theme).
    #[serde(default = "default_true")]
    pub anime_skyline: bool,
    /// Discord Rich Presence: your Discord status shows the game being clipped.
    pub discord_presence: bool,
    /// The colour theme (a key from ui::theme::THEMES; "luma" is Luma's own,
    /// "custom" the one below).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// The colours of the theme made in Settings (in ui::theme::ROLES order, 0xRRGGBB).
    #[serde(default = "default_custom_theme")]
    pub custom_theme: [u32; 15],
    /// Previous theme saved before the one-time Winter Wonderland seasonal
    /// override on a What's new launch, so the user can restore it in one click
    /// (including custom palettes and hidden kits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winter_prev_theme: Option<SavedTheme>,
    /// Whether the one-time Winter Wonderland seasonal override has already run.
    #[serde(default)]
    pub winter_promo_applied: bool,
    /// Seen (or skipped) the "Get started" steps. Only a first start sets it
    /// to false (see ui::welcome).
    pub welcomed: bool,
    /// The newest version whose What's new sheet was shown (empty: none yet).
    pub seen_version: String,
    /// Luma has heard a mic on this PC.
    pub has_mic: bool,
}

/// Snapshot of a user's theme before a seasonal override (supports presets,
/// custom themes with their full 15-colour palette, and hidden kits).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTheme {
    pub key: String,
    #[serde(default = "default_custom_theme")]
    pub custom_theme: [u32; 15],
}

/// Luma's own colours, the custom theme's starting point.
pub fn default_custom_theme() -> [u32; 15] {
    [0x0a0a0b, 0x141416, 0x121214, 0x1a1a1d, 0x1d1d20, 0x242428, 0x2a2a2e, 0xf4f1ec, 0xcfcac3, 0x8d8a86, 0xff5a3c, 0xff7a60, 0xff5a5a, 0xf2c14e, 0x7cc4ff]
}

fn default_theme() -> String {
    "luma".into()
}

fn default_true() -> bool {
    true
}

impl App {
    /// Whether to animate anything: Animations is on and Performance mode is off.
    pub fn animate(&self) -> bool {
        self.animations && !self.performance_mode
    }
}

impl Default for App {
    fn default() -> Self {
        App {
            launch_automatically: false,
            start_minimized: true,
            quit_on_close: false,
            auto_focus: false,
            disable_game_mode: false,
            run_as_admin: false,
            streamer_mode: false,
            notification_popups: true,
            auto_update: true,
            smooth_scrolling: true,
            performance_mode: false,
            animations: true,
            winter_snow: true,
            winter_village: true,
            anime_sakura: true,
            anime_skyline: true,
            discord_presence: true,
            theme: default_theme(),
            custom_theme: default_custom_theme(),
            winter_prev_theme: None,
            winter_promo_applied: false,
            welcomed: true,
            seen_version: String::new(),
            has_mic: false,
        }
    }
}

/// The Clips page: autoplay, sort order, grid size and the "Recent" list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipsView {
    /// The big clip at the top plays by itself (muted).
    pub autoplay_big: bool,
    /// A grid tile plays (muted) while the mouse rests on it.
    pub autoplay_hover: bool,
    /// "newest", "oldest" or "largest".
    pub sort: String,
    /// Bigger grid tiles (fewer to a row).
    pub large_grid: bool,
    /// The "Recent" list beside the big clip is hidden.
    pub hide_recent: bool,
    /// The big clip and "Recent" are both hidden: the page starts with the grid.
    pub hide_top: bool,
    /// Clips start again when they reach their end (the loop button in the
    /// popout and the editor).
    pub loop_play: bool,
    /// The editor can make captions. Off: no Captions button, except on clips
    /// that have some.
    pub captions: bool,
    /// Captions: the language listened for ("en", "auto"…) and how new ones look.
    pub captions_language: String,
    pub captions_style: crate::captions::Style,
}

impl Default for ClipsView {
    fn default() -> Self {
        ClipsView { autoplay_big: true, autoplay_hover: true, sort: "newest".into(), large_grid: false, hide_recent: false, hide_top: false, loop_play: false, captions: true, captions_language: "en".into(), captions_style: Default::default() }
    }
}

/// Medal AI's voice clipping: say the phrase to save a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Voice {
    pub enabled: bool,
    /// What to say (Medal uses "Medal, clip that").
    pub phrase: String,
}

impl Default for Voice {
    fn default() -> Self {
        Voice { enabled: false, phrase: "Luma clip that".into() }
    }
}

fn path() -> std::path::PathBuf {
    crate::paths::data_dir().join("settings.json")
}

pub fn load() -> Settings {
    let mut s: Settings = crate::paths::read_json(&path());
    // The old default voice phrase, from when Luma was called Reel.
    if s.voice.phrase.eq_ignore_ascii_case("Reel clip that") {
        s.voice.phrase = "Luma clip that".into();
    }
    s
}

pub fn save(s: &Settings) {
    let p = path();
    if let Ok(json) = serde_json::to_vec_pretty(s) {
        // A failed save (the file locked, the disk full) is logged, not silent.
        if let Err(e) = crate::paths::write_whole(&p, &json) {
            crate::paths::log(format!("settings: couldn't save {}: {e}", p.display()));
        }
    }
}

pub fn reset() {
    let _ = std::fs::remove_file(path());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key on a full keyboard has a name, not a number.
    #[test]
    fn keys_have_names() {
        let keys = (0x01..=0x02).chain(0x04..=0x06).chain([0x08, 0x09, 0x0C, 0x0D, 0x13, 0x14, 0x1B]).chain(0x20..=0x28).chain(0x2C..=0x2E).chain(0x30..=0x39).chain(0x41..=0x5A).chain(0x60..=0x87).chain(0x90..=0x91).chain(0xA0..=0xB7).chain(0xBA..=0xC0).chain(0xDB..=0xDE).chain([0xE2]);
        for vk in keys {
            let name = vk_name(vk);
            assert!(!name.is_empty() && !name.starts_with("Key "), "{vk:#x} is {name:?}");
        }
        assert_eq!(vk_name(0x70), "F1");
        assert_eq!(Hotkey { mods: 2, vk: 0x6F }.label(), "Ctrl + Num /");
    }
}
