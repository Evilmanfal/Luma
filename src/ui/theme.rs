//! Colours and shared widgets — design direction "A · Theatre":
//! near-black background, warm off-white text, one orange-red accent,
//! soft 10 px corners and pill-shaped filters.

use gpui::{div, prelude::*, px, Div, Rgba, SharedString, Stateful};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

// --- Themes ---
//
// The constants below are Luma's own colours, and the whole UI is written in
// them (plus a few see-through versions, like 0xf4f1ec18). `rgb` and `rgba`
// swap each of Luma's colours for the picked theme's before drawing, so
// every screen follows the theme without naming it.

/// A theme's colours, in the roles of Luma's constants below.
pub struct Theme {
    /// Saved in settings.json.
    pub key: &'static str,
    pub name: &'static str,
    pub bg: u32,
    pub surface: u32,
    pub panel: u32,
    pub panel_2: u32,
    pub line: u32,
    pub border: u32,
    pub border_2: u32,
    pub text: u32,
    pub soft: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub red: u32,
    pub gold: u32,
    pub blue: u32,
}

/// Luma's own look first (the default), then the most installed VS Code
/// themes, then Luma's packs (which bring their own glyph, see `glyph`).
pub const THEMES: [Theme; 14] = [
    Theme { key: "luma", name: "Luma (default)", bg: BG, surface: SURFACE, panel: PANEL, panel_2: PANEL_2, line: LINE, border: BORDER, border_2: BORDER_2, text: TEXT, soft: SOFT, muted: MUTED, accent: ACCENT, accent_hover: ACCENT_HOVER, red: RED, gold: GOLD, blue: BLUE },
    Theme { key: "one-dark-pro", name: "One Dark Pro", bg: 0x21252b, surface: 0x2c313a, panel: 0x282c34, panel_2: 0x323842, line: 0x2c313a, border: 0x3a3f4b, border_2: 0x4b5263, text: 0xd7dae0, soft: 0xabb2bf, muted: 0x7f848e, accent: 0x61afef, accent_hover: 0x7dbdf2, red: 0xe06c75, gold: 0xe5c07b, blue: 0x56b6c2 },
    Theme { key: "dracula", name: "Dracula", bg: 0x21222c, surface: 0x2b2d3a, panel: 0x282a36, panel_2: 0x343746, line: 0x2d2f3d, border: 0x3c3f52, border_2: 0x44475a, text: 0xf8f8f2, soft: 0xdcdcd5, muted: 0x7c87b8, accent: 0xbd93f9, accent_hover: 0xcba9fa, red: 0xff5555, gold: 0xf1fa8c, blue: 0x8be9fd },
    Theme { key: "github-dark", name: "GitHub Dark", bg: 0x0d1117, surface: 0x161b22, panel: 0x161b22, panel_2: 0x21262d, line: 0x21262d, border: 0x30363d, border_2: 0x3d444d, text: 0xe6edf3, soft: 0xc9d1d9, muted: 0x7d8590, accent: 0x2f81f7, accent_hover: 0x4493f8, red: 0xf85149, gold: 0xd29922, blue: 0x58a6ff },
    Theme { key: "material", name: "Material Theme", bg: 0x263238, surface: 0x2c3b41, panel: 0x2a373e, panel_2: 0x34444c, line: 0x2e3c43, border: 0x3b4d55, border_2: 0x455a64, text: 0xeeffff, soft: 0xb0bec5, muted: 0x78909c, accent: 0x80cbc4, accent_hover: 0x9ad8d2, red: 0xf07178, gold: 0xffcb6b, blue: 0x82aaff },
    Theme { key: "night-owl", name: "Night Owl", bg: 0x011627, surface: 0x0b253a, panel: 0x0b2942, panel_2: 0x13344f, line: 0x122d42, border: 0x1d3b53, border_2: 0x234d6b, text: 0xd6deeb, soft: 0xb2c2d4, muted: 0x6e8aa3, accent: 0x82aaff, accent_hover: 0xa3c0ff, red: 0xef5350, gold: 0xecc48d, blue: 0x7fdbca },
    Theme { key: "monokai-pro", name: "Monokai Pro", bg: 0x221f22, surface: 0x2d2a2e, panel: 0x2d2a2e, panel_2: 0x403e41, line: 0x363437, border: 0x4c4a4d, border_2: 0x5b595c, text: 0xfcfcfa, soft: 0xc1c0c0, muted: 0x939293, accent: 0xffd866, accent_hover: 0xffe28c, red: 0xff6188, gold: 0xfc9867, blue: 0x78dce8 },
    Theme { key: "tokyo-night", name: "Tokyo Night", bg: 0x16161e, surface: 0x1e2030, panel: 0x1a1b26, panel_2: 0x292e42, line: 0x1f2335, border: 0x333950, border_2: 0x3b4261, text: 0xc0caf5, soft: 0xa9b1d6, muted: 0x737aa2, accent: 0x7aa2f7, accent_hover: 0x8db0ff, red: 0xf7768e, gold: 0xe0af68, blue: 0x7dcfff },
    Theme { key: "catppuccin-mocha", name: "Catppuccin Mocha", bg: 0x181825, surface: 0x1e1e2e, panel: 0x1e1e2e, panel_2: 0x313244, line: 0x262637, border: 0x3c3d50, border_2: 0x45475a, text: 0xcdd6f4, soft: 0xbac2de, muted: 0x7f849c, accent: 0xcba6f7, accent_hover: 0xd7bafa, red: 0xf38ba8, gold: 0xf9e2af, blue: 0x89b4fa },
    Theme { key: "cyberpunk", name: "Cyberpunk", bg: 0x0a0a10, surface: 0x14141e, panel: 0x11111a, panel_2: 0x1e1d2c, line: 0x1a1926, border: 0x2a2840, border_2: 0x3a3656, text: 0xf2f0e6, soft: 0xc8c5d8, muted: 0x8682a3, accent: 0xf5e60f, accent_hover: 0xfff04d, red: 0xff3355, gold: 0xff2a8a, blue: 0x19e3f0 },
    Theme { key: "samurai", name: "Samurai", bg: 0x0f0c0b, surface: 0x1a1513, panel: 0x161210, panel_2: 0x261d19, line: 0x211a17, border: 0x332823, border_2: 0x44352e, text: 0xf3ece0, soft: 0xd6cbb9, muted: 0x9a8c7c, accent: 0xe8443a, accent_hover: 0xf2675e, red: 0xff5a4f, gold: 0xe0b04a, blue: 0x8fb6c9 },
    Theme { key: "anime", name: "Anime · Tokyo City", bg: 0x150f19, surface: 0x201826, panel: 0x1c1521, panel_2: 0x2c2134, line: 0x251c2c, border: 0x372a40, border_2: 0x483752, text: 0xfbf1f6, soft: 0xdcc8d6, muted: 0x9c879c, accent: 0xff8fbd, accent_hover: 0xffa9cd, red: 0xff6b7f, gold: 0xffd27a, blue: 0x8fd0ff },
    Theme { key: "noir", name: "Noir", bg: 0x0a0a0a, surface: 0x151515, panel: 0x121212, panel_2: 0x1f1f1f, line: 0x1b1b1b, border: 0x2a2a2a, border_2: 0x383838, text: 0xf2f2f2, soft: 0xc4c4c4, muted: 0x858585, accent: 0xe63946, accent_hover: 0xee5d68, red: 0xff5a5f, gold: 0xd9d9d9, blue: 0xa8a8a8 },
    Theme { key: "winter-wonderland", name: "Winter Wonderland", bg: 0x0a121c, surface: 0x111d2b, panel: 0x0f1926, panel_2: 0x18283a, line: 0x243a50, border: 0x2d4863, border_2: 0x3b5c7d, text: 0xf2f7fc, soft: 0xd8e6f4, muted: 0xa8c0d8, accent: 0x7dd3fc, accent_hover: 0xa8e3ff, red: 0xff6b7a, gold: 0xf7d98b, blue: 0x93c5fd },
];

/// Kits: themes that aren't in the list. Each opens with a code typed as the
/// custom theme's background colour, and some bring their own decoration.
pub const KITS: [Theme; 2] = [
    Theme { key: "kit-1", name: "Dragon Kit", bg: 0x0e1230, surface: 0x161b40, panel: 0x141938, panel_2: 0x1f2652, line: 0x1c2248, border: 0x283063, border_2: 0x323b75, text: 0xf3f1fb, soft: 0xc9c8e6, muted: 0x8a8cb8, accent: 0xff4f9a, accent_hover: 0xff74b0, red: 0xff5a6e, gold: 0xf6b24a, blue: 0x9aa6ff },
    Theme { key: "kit-2", name: "Red Kit", bg: 0x12080a, surface: 0x1c0e11, panel: 0x190c0f, panel_2: 0x2a1216, line: 0x261014, border: 0x341a1e, border_2: 0x432126, text: 0xfaf6ef, soft: 0xe2d6cc, muted: 0x9e8a86, accent: 0xe31b3b, accent_hover: 0xf0405a, red: 0xff6b6b, gold: 0xf6eb61, blue: 0x00b2a9 },
];

/// A kit's code, hashed (FNV-1a of the code in capitals), so the codes
/// themselves aren't written down anywhere.
const KIT_CODES: [u64; 2] = [0xf701341f2497b44f, 0x08f9305640e7560e];

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// The kit a code typed in the background colour's box opens, if it's one.
pub fn kit_for(code: &str) -> Option<&'static Theme> {
    let code: String = code.trim().trim_start_matches('#').to_uppercase();
    KIT_CODES.iter().position(|h| *h == fnv(&code)).map(|i| &KITS[i])
}

/// A preset or a kit, by its saved key.
pub fn find(key: &str) -> Option<&'static Theme> {
    THEMES.iter().chain(KITS.iter()).find(|t| t.key == key)
}

/// The glyph each pack puts where the mark's star is (others keep the star).
const GLYPHS: [(&str, super::mark::Glyph); 5] = [
    ("cyberpunk", super::mark::Glyph::Chip),
    ("samurai", super::mark::Glyph::Maple),
    ("anime", super::mark::Glyph::Blossom),
    ("noir", super::mark::Glyph::Reel),
    ("winter-wonderland", super::mark::Glyph::Snowflake),
];

/// The picked theme's glyph (once it has faded in).
pub fn glyph() -> super::mark::Glyph {
    let i = CURRENT.load(Ordering::Relaxed);
    let key = if i < CUSTOM { THEMES[i].key } else { "" };
    GLYPHS.iter().find(|(k, _)| *k == key).map_or(super::mark::Glyph::Star, |(_, g)| *g)
}

/// What's drawn behind the page for the picked theme.
#[derive(Clone, Copy, PartialEq)]
pub enum Decor {
    None,
    Dragons,
}

pub fn decor() -> Decor {
    if CURRENT.load(Ordering::Relaxed) == KIT_FIRST { Decor::Dragons } else { Decor::None }
}

/// Saved key for the Winter Wonderland theme (with optional falling snow).
pub const WINTER_KEY: &str = "winter-wonderland";

/// True when Winter Wonderland is the picked theme.
pub fn is_winter() -> bool {
    let i = CURRENT.load(Ordering::Relaxed);
    i < CUSTOM && THEMES[i].key == WINTER_KEY
}

/// Saved key for the Anime · Tokyo City theme (with optional skyline & sakura).
pub const ANIME_KEY: &str = "anime";

/// True when Anime · Tokyo City is the picked theme.
pub fn is_anime() -> bool {
    let i = CURRENT.load(Ordering::Relaxed);
    i < CUSTOM && THEMES[i].key == ANIME_KEY
}

/// True when a theme with a full scenic background (aurora/village or Tokyo
/// twilight/skyline) is picked, so quiet controls keep frosted legibility.
pub fn has_scenic_bg() -> bool {
    is_winter() || is_anime()
}

/// Display name and key colours of any saved theme (preset, custom, or hidden kit).
pub struct ThemePreview {
    pub name: &'static str,
    pub bg: u32,
    pub panel: u32,
    pub border: u32,
    pub text: u32,
    pub accent: u32,
}

/// Resolves a saved theme key + custom colour snapshot for previewing/restoring.
pub fn preview_of(key: &str, custom: &[u32; 15]) -> ThemePreview {
    if key == CUSTOM_KEY {
        return ThemePreview {
            name: "Custom",
            bg: custom[0],
            panel: custom[2],
            border: custom[5],
            text: custom[7],
            accent: custom[10],
        };
    }
    let t = find(key).unwrap_or(&THEMES[0]);
    let name = t.name.trim_end_matches(" (default)");
    ThemePreview { name, bg: t.bg, panel: t.panel, border: t.border, text: t.text, accent: t.accent }
}

/// The picked theme (its place in THEMES, CUSTOM, or a kit after it).
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The saved key of the theme the user makes in Settings.
pub const CUSTOM_KEY: &str = "custom";
/// Its place, after the presets.
const CUSTOM: usize = THEMES.len();
/// The first kit's place, after the custom theme.
const KIT_FIRST: usize = CUSTOM + 1;

/// Each colour role a theme sets: its label and hint in Settings, and Luma's
/// own colour for it. The order is the order of a theme's colours everywhere.
pub const ROLES: [(&str, &str, u32); 15] = [
    ("Background", "Behind everything", BG),
    ("Inputs", "Text boxes and quiet surfaces", SURFACE),
    ("Cards", "Panels, menus and the popout", PANEL),
    ("Hover and selected", "Rows under the mouse, the active tab", PANEL_2),
    ("Dividers", "Lines between areas", LINE),
    ("Borders", "Around inputs and cards", BORDER),
    ("Strong borders", "Pills and menu edges", BORDER_2),
    ("Text", "Titles and main text; also the picked option", TEXT),
    ("Secondary text", "Details and inactive pills", SOFT),
    ("Muted text", "Hints, counts and icons", MUTED),
    ("Accent", "Buttons, switches, the clip ring and highlights", ACCENT),
    ("Accent hover", "The accent under the mouse", ACCENT_HOVER),
    ("Danger", "Delete and errors", RED),
    ("Gold", "Favourites and bookmarks", GOLD),
    ("Info", "Links and notes", BLUE),
];

/// The custom theme's colours (set from settings; read on any thread, the overlay's too).
static CUSTOM_COLORS: [AtomicU32; 15] = [
    AtomicU32::new(BG), AtomicU32::new(SURFACE), AtomicU32::new(PANEL), AtomicU32::new(PANEL_2), AtomicU32::new(LINE),
    AtomicU32::new(BORDER), AtomicU32::new(BORDER_2), AtomicU32::new(TEXT), AtomicU32::new(SOFT), AtomicU32::new(MUTED),
    AtomicU32::new(ACCENT), AtomicU32::new(ACCENT_HOVER), AtomicU32::new(RED), AtomicU32::new(GOLD), AtomicU32::new(BLUE),
];

/// Sets the custom theme's colours (in ROLES order).
pub fn set_custom(colors: &[u32; 15]) {
    for (slot, c) in CUSTOM_COLORS.iter().zip(colors) {
        slot.store(*c, Ordering::Relaxed);
    }
}

impl Theme {
    /// Its colours, in ROLES order.
    pub fn colors(&self) -> [u32; 15] {
        [self.bg, self.surface, self.panel, self.panel_2, self.line, self.border, self.border_2, self.text, self.soft, self.muted, self.accent, self.accent_hover, self.red, self.gold, self.blue]
    }
}

/// Luma's own look is picked (nothing is swapped).
pub fn is_default() -> bool {
    CURRENT.load(Ordering::Relaxed) == 0
}

/// How long the colours take to fade from one theme to the next.
const FADE_TIME: f32 = 0.35;

thread_local! {
    /// A theme was set before (so the first one, at start, doesn't fade in).
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Fading from this theme since then, after picking another.
    static FADE: std::cell::Cell<Option<(usize, std::time::Instant)>> = const { std::cell::Cell::new(None) };
    /// This frame's place in the fade (0 the old theme, 1 the new one).
    static FADE_T: std::cell::Cell<f32> = const { std::cell::Cell::new(1.) };
}

/// Uses the theme saved as `key` (Luma's own if it isn't one of THEMES);
/// with `animate`, the colours fade over from the theme before.
pub fn set_theme(key: &str, animate: bool) {
    let i = if key == CUSTOM_KEY {
        CUSTOM
    } else if let Some(k) = KITS.iter().position(|t| t.key == key) {
        KIT_FIRST + k
    } else {
        THEMES.iter().position(|t| t.key == key).unwrap_or(0)
    };
    let old = CURRENT.swap(i, Ordering::Relaxed);
    if old != i && animate && STARTED.get() {
        // Picked again mid-fade: start from the theme being left.
        FADE.set(Some((old, std::time::Instant::now())));
    } else if !animate {
        FADE.set(None);
    }
    STARTED.set(true);
}

/// Works out where the fade is for this frame; true while it's still fading
/// (keep drawing).
pub fn begin_frame() -> bool {
    let t = FADE.get().map(|(_, at)| (at.elapsed().as_secs_f32() / FADE_TIME).min(1.)).unwrap_or(1.);
    if t >= 1. {
        FADE.set(None);
    }
    FADE_T.set(1. - (1. - t).powi(3));
    t < 1.
}

/// One of Luma's colours as the picked theme has it (any other colour as it
/// is); while the theme is changing, between the old theme's and the new one's.
pub fn resolve(c: u32) -> u32 {
    let now = resolve_in(CURRENT.load(Ordering::Relaxed), c);
    match FADE.try_with(|f| f.get()).ok().flatten() {
        Some((from, _)) => blend(resolve_in(from, c), now, FADE_T.get()),
        None => now,
    }
}

/// One of Luma's colours as the picked theme has it, once it has faded in.
pub fn picked(c: u32) -> u32 {
    resolve_in(CURRENT.load(Ordering::Relaxed), c)
}

/// How far apart two colours are, over red, green and blue.
fn apart(a: u32, b: u32) -> u32 {
    (0..3).map(|i| ((a >> (8 * i)) & 0xff).abs_diff((b >> (8 * i)) & 0xff)).sum()
}

/// Closer than this, a marked row can't be told from what's under it.
const SHOWS: u32 = 15;

/// A custom theme's `border`, which also marks a menu's row. Too close to the
/// menu's own colour (a copy of a theme from before 1.0.3 can be), it's one
/// that shows.
fn menu_mark(menu: u32, border: u32, text: u32) -> u32 {
    if apart(menu, border) >= SHOWS { border } else { blend(menu, text, 0.08) }
}

/// A custom theme's colours as they'd be drawn (see `menu_mark`).
pub fn shown_custom(mut colors: [u32; 15]) -> [u32; 15] {
    colors[5] = menu_mark(colors[3], colors[5], colors[7]);
    colors
}

/// Colour role `k` (see ROLES) of theme `i`.
fn color_of(i: usize, k: usize) -> u32 {
    if i == CUSTOM {
        let c = |k: usize| CUSTOM_COLORS[k].load(Ordering::Relaxed);
        if k == 5 { menu_mark(c(3), c(5), c(7)) } else { c(k) }
    } else if i >= KIT_FIRST {
        KITS[i - KIT_FIRST].colors()[k]
    } else {
        THEMES[i].colors()[k]
    }
}

/// Which role one of Luma's colours plays (None: not one of them).
fn role_of(c: u32) -> Option<usize> {
    Some(match c {
        BG => 0,
        SURFACE => 1,
        PANEL => 2,
        PANEL_2 => 3,
        LINE => 4,
        BORDER => 5,
        BORDER_2 => 6,
        TEXT => 7,
        SOFT => 8,
        MUTED => 9,
        ACCENT => 10,
        ACCENT_HOVER => 11,
        RED => 12,
        GOLD => 13,
        BLUE => 14,
        // Hover fills over pictures, a lighter border.
        0x26262a => 5,
        0x3a3a40 => 6,
        _ => return None,
    })
}

/// One of Luma's colours as theme `i` has it.
fn resolve_in(i: usize, c: u32) -> u32 {
    if i == 0 {
        return c;
    }
    // The picked quality card: the card colour tinted with the accent.
    if c == 0x1a1412 {
        return blend(color_of(i, 2), color_of(i, 10), 0.1);
    }
    match role_of(c) {
        Some(k) => color_of(i, k),
        None => c,
    }
}

/// A colour between `a` and `b`.
pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = ((a >> s) & 0xff, (b >> s) & 0xff);
        ((x as f32 + (y as f32 - x as f32) * t).round() as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// A colour (0xRRGGBB), in the picked theme.
pub fn rgb(c: u32) -> Rgba {
    gpui::rgb(resolve(c))
}

/// A see-through colour (0xRRGGBBAA), in the picked theme.
pub fn rgba(c: u32) -> Rgba {
    gpui::rgba(resolve(c >> 8) << 8 | (c & 0xff))
}

/// The design's font, bundled in the exe (assets/fonts, SIL Open Font License).
pub const FONT: &str = "Inter Tight";
/// The big clip's name and the recorder's counter: Windows' own DIN, on
/// every Windows Luma runs on.
pub const DISPLAY: &str = "Bahnschrift";

pub const BG: u32 = 0x0a0a0b;
/// Inputs and quiet surfaces.
pub const SURFACE: u32 = 0x141416;
/// Cards.
pub const PANEL: u32 = 0x121214;
/// Selected / hovered rows, the active tab, pills.
pub const PANEL_2: u32 = 0x1a1a1d;
/// Lines between areas.
pub const LINE: u32 = 0x1d1d20;
/// Input and card borders.
pub const BORDER: u32 = 0x242428;
/// Pill borders.
pub const BORDER_2: u32 = 0x2a2a2e;
pub const TEXT: u32 = 0xf4f1ec;
/// Secondary text (meta lines over pictures, inactive pills).
pub const SOFT: u32 = 0xcfcac3;
pub const MUTED: u32 = 0x8d8a86;
pub const ACCENT: u32 = 0xff5a3c;
pub const ACCENT_HOVER: u32 = 0xff7a60;
/// Text on the accent colour.
pub const ON_ACCENT: u32 = 0x0a0a0b;
pub const RED: u32 = 0xff5a5a;
pub const GOLD: u32 = 0xf2c14e;
pub const BLUE: u32 = 0x7cc4ff;

/// Semantic spacing scale (in pixels).
#[allow(dead_code)]
pub mod space {
    pub const XS: f32 = 4.;
    pub const SM: f32 = 8.;
    pub const MD: f32 = 12.;
    pub const LG: f32 = 16.;
    pub const XL: f32 = 24.;
    pub const XXL: f32 = 28.;
}

/// Semantic corner radius scale (in pixels).
#[allow(dead_code)]
pub mod radius {
    pub const SM: f32 = 6.;
    pub const MD: f32 = 10.;
    pub const LG: f32 = 14.;
    pub const XL: f32 = 18.;
    pub const PILL: f32 = 999.;
}

/// Semantic font-size scale (in pixels).
#[allow(dead_code)]
pub mod type_scale {
    pub const CAPTION: f32 = 11.;
    pub const SM: f32 = 12.;
    pub const BODY: f32 = 14.;
    pub const SUBHEAD: f32 = 15.;
    pub const TITLE: f32 = 26.;
    pub const HERO: f32 = 30.;
}

/// Resolved semantic colour tokens for the currently active (and possibly
/// cross-fading) theme, including computed high-contrast foregrounds.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub bg: u32,
    pub surface: u32,
    pub panel: u32,
    pub panel_2: u32,
    pub line: u32,
    pub border: u32,
    pub border_2: u32,
    pub text: u32,
    pub soft: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub on_accent: u32,
    pub red: u32,
    pub gold: u32,
    pub blue: u32,
}

/// Returns the active theme's resolved semantic tokens.
#[allow(dead_code)]
pub fn tokens() -> ThemeTokens {
    let accent = resolve(ACCENT);
    ThemeTokens {
        bg: resolve(BG),
        surface: resolve(SURFACE),
        panel: resolve(PANEL),
        panel_2: resolve(PANEL_2),
        line: resolve(LINE),
        border: resolve(BORDER),
        border_2: resolve(BORDER_2),
        text: resolve(TEXT),
        soft: resolve(SOFT),
        muted: resolve(MUTED),
        accent,
        accent_hover: resolve(ACCENT_HOVER),
        on_accent: on_color(accent),
        red: resolve(RED),
        gold: resolve(GOLD),
        blue: resolve(BLUE),
    }
}

/// WCAG 2.1 relative luminance for a 0xRRGGBB colour.
pub fn relative_luminance(c: u32) -> f32 {
    let chan = |shift: u32| -> f32 {
        let s = ((c >> shift) & 0xff) as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * chan(16) + 0.7152 * chan(8) + 0.0722 * chan(0)
}

/// WCAG 2.1 contrast ratio between two 0xRRGGBB colours (1.0 ..= 21.0).
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Picks near-black (`0x0a0a0b`) or pure white (`0xffffff`) for maximum
/// contrast on top of `bg`, so bright and mid-tone accents stay legible.
pub fn on_color(bg: u32) -> u32 {
    const DARK: u32 = 0x0a0a0b;
    const LIGHT: u32 = 0xffffff;
    if contrast_ratio(bg, DARK) >= contrast_ratio(bg, LIGHT) { DARK } else { LIGHT }
}

pub fn card() -> Div {
    div().bg(rgb(PANEL)).rounded(px(radius::LG)).border_1().border_color(rgb(LINE)).p(px(20.))
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().text_size(px(type_scale::TITLE)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(text.into())
}

pub fn section(text: impl Into<SharedString>) -> Div {
    div().text_size(px(type_scale::SUBHEAD)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(text.into())
}

/// Small grey caps label ("RECORDING", "AUDIO TRACKS").
pub fn caps(text: impl Into<SharedString>) -> Div {
    div().text_size(px(type_scale::CAPTION)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(MUTED)).child(text.into())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).text_color(rgb(MUTED)).child(text.into())
}

/// Quiet button: soft fill, subtle border for clear visual separation.
pub fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(space::SM))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(radius::MD))
        .bg(rgba(0xf4f1ec18))
        .border_1()
        .border_color(rgba(0xf4f1ec14))
        .text_size(px(type_scale::BODY))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xf4f1ec28)).border_color(rgba(0xf4f1ec26)))
        .child(label.into())
}

/// Accent button (the main action on a screen) with automatic contrast text.
pub fn primary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let fg = on_color(resolve(ACCENT));
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(space::SM))
        .h(px(36.))
        .px(px(space::LG))
        .rounded(px(radius::MD))
        .bg(rgb(ACCENT))
        .text_color(gpui::rgb(fg))
        .text_size(px(type_scale::BODY))
        .font_weight(gpui::FontWeight::BOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(ACCENT_HOVER)))
        .child(label.into())
}

pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label).text_color(rgb(RED))
}

/// Square icon button on a translucent fill (over pictures or the page).
pub fn icon_button(id: impl Into<gpui::ElementId>, name: &'static str, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius::MD))
        .bg(rgba(0xf4f1ec24))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xf4f1ec3a)))
        .child(super::icons::icon(name, (size * 0.41).round(), rgb(TEXT)))
}

/// [`button`] with an icon before its words, as tall as the icon buttons beside it.
pub fn labelled(id: impl Into<gpui::ElementId>, name: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    // The empty label comes first and brings a gap: the left padding is that much less.
    button(id, "").flex_none().h(px(38.)).pl(px(14. - space::SM)).child(super::icons::icon(name, 16., rgb(TEXT))).child(label.into())
}

/// A filter pill; the selected one is solid theme text with auto-contrast label.
pub fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .flex()
        .items_center()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(radius::PILL))
        .border_1()
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label.into());
    if on {
        let fg = on_color(resolve(TEXT));
        d.bg(rgb(TEXT)).border_color(rgb(TEXT)).text_color(gpui::rgb(fg))
    } else {
        d.border_color(rgb(BORDER_2)).text_color(rgb(SOFT)).hover(|s| s.border_color(rgb(MUTED)).text_color(rgb(TEXT)))
    }
}

/// A text input box.
pub fn field(input: impl IntoElement) -> Div {
    div().flex().items_center().h(px(38.)).px(px(space::MD)).rounded(px(radius::MD)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER)).child(input)
}

/// A unix time as a local calendar date (year, month 1-12, day), daylight
/// saving included (Windows does the conversion).
pub fn local_date(unix: i64) -> (i32, u32, u32) {
    thread_local! {
        /// Dates worked out already, by quarter of an hour (no time zone
        /// changes its date or clock inside one), and since when: forgotten
        /// after a minute, as the PC's time zone can change. The Clips page
        /// asks for every clip's on each frame.
        static KNOWN: std::cell::RefCell<(Option<std::time::Instant>, std::collections::HashMap<i64, (i32, u32, u32)>)> = Default::default();
    }
    KNOWN.with(|k| {
        let (since, known) = &mut *k.borrow_mut();
        if since.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            *since = Some(std::time::Instant::now());
            known.clear();
        }
        *known.entry(unix.div_euclid(900)).or_insert_with(|| date_from_windows(unix))
    })
}

fn date_from_windows(unix: i64) -> (i32, u32, u32) {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ((unix.clamp(0, 253_402_300_799) + 11_644_473_600) as u64) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return (1970, 1, 1);
        }
    }
    (local.wYear as i32, local.wMonth as u32, local.wDay as u32)
}

/// "Wednesday, December 10, 2026 at 9:41 PM", in local time.
pub fn full_date_time(unix: i64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let ticks = ((unix.clamp(0, 253_402_300_799) + 11_644_473_600) as u64) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut t) == 0 {
            return String::new();
        }
    }
    let (h, am) = (t.wHour as u32, t.wHour < 12);
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!(
        "{}, {} {}, {} at {h12}:{:02} {}",
        DAYS[(t.wDayOfWeek as usize).min(6)],
        MONTHS[(t.wMonth.clamp(1, 12) - 1) as usize],
        t.wDay,
        t.wYear,
        t.wMinute,
        if am { "AM" } else { "PM" }
    )
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "November 2026".
pub fn month_label(year: i32, month: u32) -> String {
    format!("{} {year}", MONTHS[(month.clamp(1, 12) - 1) as usize])
}

/// "Nov 13", or "Nov 13, 2025" when it isn't this year.
pub fn short_date(unix: i64) -> String {
    let (y, m, d) = local_date(unix);
    let this_year = local_date(crate::paths::unix_now()).0;
    let mon = &MONTHS[(m.clamp(1, 12) - 1) as usize][..3];
    if y == this_year { format!("{mon} {d}") } else { format!("{mon} {d}, {y}") }
}

pub fn time_ago(unix: i64) -> String {
    let s = crate::paths::unix_now().saturating_sub(unix).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => match s / 86400 {
            1 => "yesterday".into(),
            d if d < 30 => format!("{d} days ago"),
            d if d < 60 => "1 month ago".into(),
            d if d < 365 => format!("{} months ago", d / 30),
            d if d < 730 => "1 year ago".into(),
            d => format!("{} years ago", d / 365),
        },
    }
}

pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A spot in a clip as minutes:seconds (the player's "0:07 / 0:30"). Whole
/// seconds, rounded down, so the time ticks over like a clock.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A time in a recording: "4:05", or "1:12:08" past an hour.
pub fn hms(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

pub fn count(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A menu (PANEL_2) marks its row with BORDER, a card (SURFACE, PANEL)
    /// with PANEL_2: the same colour twice, and the mark can't be seen.
    #[test]
    fn marked_rows_show() {
        for t in THEMES.iter().chain(&KITS) {
            for (what, a, b) in [("menu", t.panel_2, t.border), ("menu's edge", t.border, t.border_2), ("surface", t.surface, t.panel_2), ("panel", t.panel, t.panel_2)] {
                assert!(apart(a, b) >= SHOWS, "{}: {what} {a:06x} and {b:06x} look the same", t.name);
            }
        }
    }

    /// Copies of the themes whose menus had no mark, as custom themes.
    #[test]
    fn custom_menus_show_their_mark() {
        for (menu, text) in [(0x403e41, 0xfcfcfa), (0x292e42, 0xc0caf5), (0x313244, 0xcdd6f4)] {
            assert!(apart(menu, menu_mark(menu, menu, text)) >= SHOWS);
        }
        assert_eq!(menu_mark(0x1a1a1d, 0x242428, 0xf4f1ec), 0x242428);
    }

    /// Each pack's glyph names a theme in the list.
    #[test]
    fn glyphs_name_themes() {
        for (key, _) in GLYPHS {
            assert!(THEMES.iter().any(|t| t.key == key), "{key} isn't a theme");
        }
    }

    /// Every built-in theme and hidden kit keeps readable text on its canvas
    /// and on primary accent buttons (WCAG AA 4.5:1 on accents, 7:1 on canvas).
    #[test]
    fn themes_meet_wcag_contrast() {
        for t in THEMES.iter().chain(&KITS) {
            assert!(
                contrast_ratio(t.bg, t.text) >= 7.0,
                "{}: text {:06x} on bg {:06x} contrast {:.2} < 7.0",
                t.name,
                t.text,
                t.bg,
                contrast_ratio(t.bg, t.text)
            );
            let fg = on_color(t.accent);
            assert!(
                contrast_ratio(t.accent, fg) >= 4.5,
                "{}: on_color({:06x}) -> {:06x} contrast {:.2} < 4.5",
                t.name,
                t.accent,
                fg,
                contrast_ratio(t.accent, fg)
            );
        }
    }
}
