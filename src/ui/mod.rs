//! The app window and everything that runs behind it: recording follows the
//! game, hotkeys and auto-clip save clips, uploads go to Medal, and the tray
//! icon keeps Luma around when the window is closed.

pub mod app_icon;
mod clips;
mod discord_copy;
pub use discord_copy::self_test as discord_copy_self_test;
mod coin;
mod coin_gpu;
mod editor;
mod groups;
mod images;
pub mod mark;
mod fso_ask;
pub mod icons;
pub mod kit;
mod medal_page;
mod report_page;
mod scroller;
mod settings_page;
mod sakura;
mod shortcuts;
mod snow;
mod tokyo_bg;
mod winter_bg;
mod whats_new;
pub mod theme;
mod tray_menu;
mod welcome;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{WindowControlArea, div, prelude::*, px, Context, Div, Entity, FocusHandle, Focusable, MouseButton, Window};

use crate::capture::d3d::Source;
use crate::win;
use crate::capture::{ClipRequest, Recorder, RecorderEvent, StartConfig};
use crate::events::{AutoClipper, GameEvent};
use crate::games::{self, RunningGame};
use crate::hotkeys::{Action, HotkeyWatcher};
use crate::library::{Clip, Library};
use crate::medal;
use crate::overlay::{self, Overlay};
use crate::settings::{self, AutoUpload, CaptureMode, Settings};
use crate::sounds::{self, Alert};
use crate::text_input::TextInput;
use crate::tray::{Tray, TrayEvent};
use theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Clips,
    Editor,
    Medal,
    Settings,
}

/// An upload to Medal in progress (or finished).
/// Where Luma's own update stands.
#[derive(Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Downloading((u32, u32, u32), Arc<AtomicU32>),
    /// Downloaded and checked; installs on restart.
    Ready((u32, u32, u32)),
    Failed(String),
}

pub struct Upload {
    pub path: PathBuf,
    pub progress: Arc<AtomicU32>,
    pub error: Option<String>,
    pub done: bool,
    /// Still making the trimmed file (before the upload starts).
    pub trimming: bool,
}

pub struct AppView {
    focus: FocusHandle,
    pub settings: Settings,
    pub library: Library,
    pub recorder: Arc<Recorder>,
    hotkeys: HotkeyWatcher,
    pub overlay: Overlay,
    tray: Option<Tray>,
    /// Luma's icon in the theme's colours, on the window and in the tray.
    themed_icon: crate::tray::ThemedIcon,
    mic_watch: crate::capture::mic_watch::MicWatch,
    /// The full recording was ended for want of disk space: said when it's saved.
    ended_for_space: bool,
    /// The full recording being saved was stopped by hand (it sounded then).
    session_sounded: bool,
    /// Games to ask about fullscreen optimizations.
    fso_asks: fso_ask::Asks,
    /// Settings' list of games to turn them on or off for, while it's open.
    fso_list: Option<fso_ask::List>,
    hwnd: Option<isize>,
    pub page: Page,
    pub game: Option<RunningGame>,
    /// When the game started (unix time) and the clips saved since, for Discord.
    game_since: i64,
    game_clips: u32,
    /// Recording turned on by hand (Manual mode or the toggle hotkey).
    manual: bool,
    /// `manual` only for a full recording: once that ends, so does this, and
    /// `paused` is put back to what's kept here.
    for_session: Option<bool>,
    /// `manual` with no game open: the desktop was asked for, until a game opens.
    desktop_by_hand: bool,
    /// The user stopped recording; don't restart it until they turn it on again.
    paused: bool,
    toast: Option<(String, bool, Instant)>,
    /// The notice offers Undo for clips just deleted (`Library::staged`).
    undo_toast: bool,
    autoclip: AutoClipper,
    event_stop: Option<Arc<AtomicBool>>,
    event_tx: async_channel::Sender<GameEvent>,
    pub inject_note: Option<String>,

    // Clips page
    /// The games the Clips page shows (empty: all of them).
    pub filter_games: Vec<String>,
    pub favorites_only: bool,
    /// The keyboard shortcut sheet (press ?).
    pub shortcuts: shortcuts::Sheet,
    /// Captions being made (one clip at a time).
    pub captions_job: Option<editor::captions::CaptionsJob>,
    /// The What's new sheet, shown once after an update.
    pub whats_new: whats_new::Sheet,
    /// Isolated Winter Wonderland snow + interactive shovel overlay.
    pub snow_view: Entity<snow::SnowView>,
    /// Isolated Winter Wonderland background (Aurora Borealis + randomized village).
    pub winter_bg: Entity<winter_bg::WinterBgView>,
    /// Isolated Anime · Tokyo City falling sakura petals overlay.
    pub sakura_view: Entity<sakura::SakuraView>,
    /// Isolated Anime · Tokyo City background (twilight dusk + Tokyo skyline).
    pub tokyo_bg: Entity<tokyo_bg::TokyoBgView>,
    /// The release open in Settings → App → What's new.
    pub whats_new_history: Option<&'static str>,
    /// The group the Clips page shows (None: every clip).
    pub filter_group: Option<String>,
    /// The Groups row: its name box, menus and animations.
    pub groups_ui: groups::GroupsUi,
    /// The name box for a new or renamed group.
    pub group_name: Entity<TextInput>,
    /// Only clips in folders added in Settings → Clips.
    pub external_only: bool,
    pub search: Entity<TextInput>,
    /// The Clips page's Games filter dropdown: open or not, and its search box.
    pub games_open: bool,
    /// The status pill's dropdown (pause clipping, quality, sound): open or not,
    /// and where the pill is.
    pub rec_menu: bool,
    /// When a dropdown last closed from a click outside it. A click on its
    /// own button closes it that way first; the button then doesn't reopen it.
    menu_closed_at: Option<(&'static str, Instant)>,
    /// A redraw for the sound level meters is on its way.
    level_tick: bool,
    rec_pill: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    pub games_search: Entity<TextInput>,
    /// The editor's quick clip picker (beside Close): open or not, and its list's scroll.
    pub quick_open: bool,
    pub quick_scroll: gpui::UniformListScrollHandle,
    /// The picker's scroll bar: where its track is, and where the thumb was grabbed while dragging.
    pub quick_track: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    pub quick_drag: Option<f32>,
    /// Where the Games button is on screen (to open its dropdown above it when there's no room below).
    pub games_btn: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// The Clips page's sort and grid size dropdown: open or not, and where its button is.
    pub view_open: bool,
    pub view_btn: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// The filters row's top in page coordinates (to tell when it's scrolled out of sight).
    pub filters_top: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    /// The header tabs' places on screen ((x, width) by tab_index; [4] is the tab row's x),
    /// and the highlight sliding between them.
    tab_bounds: std::rc::Rc<std::cell::RefCell<[Option<(f32, f32)>; 5]>>,
    tab_slide: std::cell::RefCell<TabSlide>,
    /// The Clips grid's drag-to-select box, hovered month, and where a rename box is.
    pub clips_ui: clips::ClipsUi,
    pub rename: Option<(PathBuf, Entity<TextInput>)>,
    /// The clip whose tag picker is open, and the picker's search box.
    pub tag_open: Option<PathBuf>,
    pub tag_search: Entity<TextInput>,
    /// The tag picker's search of everyone on Medal: what was searched, and
    /// the answer (None while it runs).
    pub tag_found: Option<(String, Option<Result<Vec<crate::medal::User>, String>>)>,
    /// Clips whose tags were fetched from Medal since Luma started.
    tags_fetched: std::collections::HashSet<PathBuf>,
    /// A settings "Custom" value being typed: (which setting, the box).
    pub custom_edit: Option<(String, Entity<TextInput>)>,
    /// The colour being picked for the custom theme (Settings → App → Look).
    pub color_pick: Option<settings_page::ColorPick>,
    /// The custom theme's colours are shown to edit (else folded into one row).
    pub custom_theme_open: bool,
    /// Audio settings volume sliders (0 = game & system, 1 = mic): which is
    /// being dragged, and where each is on screen.
    pub vol_drag: Option<usize>,
    pub vol_bounds: [std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>; 2],
    /// The Clips page's scroll position, slider and middle-mouse autoscroll.
    pub scroll: scroller::Scroller,
    /// Luma's own updates (from GitHub releases).
    pub update: UpdateState,
    /// The game (pid) whose window couldn't be captured; its screen is used if it's full screen.
    window_capture_failed: Option<u32>,
    /// The game (pid) already told that its capture gets no frames.
    no_frames_told: Option<u32>,
    /// "Whole monitor": the monitor the game was last seen on (kept while the
    /// game has no window for a moment, so recording doesn't restart).
    game_monitor: Option<(u32, isize)>,
    /// An older clip shown in the popout over the Clips page.
    pub popout: Option<PathBuf>,
    /// The big clip's height on the Clips page (it shrinks in small windows).
    pub hero_h: f32,
    /// The clip last hovered in "Recent", shown big instead of the newest.
    pub hero_pick: Option<PathBuf>,
    /// The clip shown big right now (set each time the Clips page draws).
    pub hero_path: Option<PathBuf>,
    /// The "…" menu under the big clip is open.
    pub more_open: bool,
    /// A right-click menu: which clip, and where the mouse was.
    pub context_menu: Option<(PathBuf, gpui::Point<gpui::Pixels>)>,
    /// "Remove from Medal" was clicked once; a second click does it.
    pub confirm_unupload: Option<PathBuf>,
    /// Picking several clips on the Clips page (Select), and the ones picked.
    pub select_mode: bool,
    pub picked: std::collections::HashSet<PathBuf>,
    /// The clip tile being hovered, playing a muted preview.
    pub hover_preview: Option<clips::HoverPreview>,
    /// The redraw loop for upload progress is running (see `watch_uploads`).
    upload_ticker: bool,
    /// The big clip on the Clips page, playing muted while the window is focused.
    pub hero_preview: Option<clips::HoverPreview>,
    /// The clip whose under-20 MB copy for Discord is being made, and how far along.
    pub discord_copy: Option<discord_copy::CopyJob>,
    /// The copy button asking whether to cancel the copy being made.
    pub copy_ask: Option<PathBuf>,
    /// The clip whose copy menu (without Nitro, with Nitro, original) is open.
    pub copy_menu: Option<PathBuf>,
    /// A background check of the clips folder is running.
    folder_check_running: bool,
    /// The added folders (Settings → Clips): when they were last looked
    /// through, whether that's going on, and for each, whether it could be
    /// read and how many files it has.
    folders_at: Option<Instant>,
    folders_running: bool,
    pub folders_seen: std::collections::HashMap<String, (bool, usize)>,
    /// Clips whose length is being read, or couldn't be.
    info_running: bool,
    info_tried: std::collections::HashSet<PathBuf>,
    /// When Medal's library was last read (its file's time).
    medal_db_seen: Option<std::time::SystemTime>,

    pub editor: Option<editor::Editor>,
    /// The clip in `editor` was opened just to play in the Clips popout: it's
    /// closed (freeing its decoder and pictures) once the popout has closed.
    pub popout_player: Option<PathBuf>,
    pub medal: medal_page::MedalState,
    pub uploads: Vec<Upload>,
    /// Sharing a trimmed clip to Medal: asking whether to upload the trim
    /// or the full clip.
    pub trim_choice: Option<PathBuf>,

    // Settings page
    pub rebinding: Option<settings_page::HotkeyField>,
    /// The "Get started" step showing.
    welcome: Option<usize>,
    /// Settings → Bug Reports & Logs.
    report: report_page::ReportForm,
    pub clips_dir_input: Entity<TextInput>,
    pub custom_game_input: Entity<TextInput>,
    pub file_name_input: Entity<TextInput>,
    pub phrase_input: Entity<TextInput>,
    pub sound_input: Entity<TextInput>,
    pub settings_section: settings_page::Section,
    /// The settings dropdown that's open (its id).
    pub settings_menu: Option<&'static str>,
    /// The search box above the settings sections.
    pub settings_search: Entity<TextInput>,
    voice: Option<crate::voice::VoiceClipper>,
    pub voice_error: Option<String>,
    voice_tx: async_channel::Sender<()>,
    last_disk_warning: Option<Instant>,
    last_logged_mem_mb: Option<usize>,
    last_unread: usize,
    ticks: u64,
    /// The game the last background check found (see `detect_game`).
    detected: games::Seen,
    /// Keeps the recorded game through alt-tabs and moments without a window.
    game_hold: games::GameHold,
    /// Since when the recorded game has had no window, or been closed.
    away_since: Option<Instant>,
    /// Luma was brought up for the recorded game closing (auto focus).
    closed_shown: bool,
    /// A background game check is running.
    detecting: bool,
    /// Closed to the tray: the window is gone (and with it everything only
    /// the window needs); recording, hotkeys and the tray keep going.
    pub in_tray: bool,
    /// A new window is being opened (shown from the tray).
    reopening: bool,
    /// Where the window was when it closed to the tray (it reopens there).
    last_bounds: Option<gpui::WindowBounds>,
    /// The clip open in the editor when Luma went to the tray, and its edits
    /// (it opens again with them when the window comes back).
    editor_resume: Option<EditorResume>,
    /// Clips being exported.
    pub exports: Vec<editor::Export>,
    /// The editor's clip and its edits, closed because another page has been
    /// showing for a while (see `park_editor`). Its tab stays, and opens it again.
    editor_parked: Option<EditorResume>,
    /// Since when the editor's clip has been open with nobody looking at it.
    editor_left: Option<Instant>,
    /// When Luma started (unix seconds): the tray popover lists clips saved since.
    pub session_start: i64,
    /// The tray popover, while it's open, and when it last closed.
    tray_menu: Option<gpui::WindowHandle<tray_menu::TrayMenu>>,
    tray_menu_closed: Option<Instant>,
}

/// An editor closed to free its player (in the tray, or with another page showing).
struct EditorResume {
    path: PathBuf,
    start: f64,
    end: f64,
    cuts: Vec<(f64, f64)>,
    volumes: Vec<f32>,
    position: f64,
    undo: Vec<(f64, f64, Vec<(f64, f64)>)>,
    speed: f64,
    export_height: u32,
    /// The captions panel was open, and what Undo in it brings back.
    captions_open: bool,
    captions_before: Option<crate::captions::Captions>,
    page: Page,
    popout: bool,
}

/// How long the editor keeps its clip after you've left it: going straight
/// back doesn't have to load it again.
const EDITOR_KEPT: Duration = Duration::from_secs(90);

/// The app's one view. It lives on while its window is closed (Luma in the
/// tray), and a new window shows it again.
struct MainView(Entity<AppView>);

impl gpui::Global for MainView {}

/// Whether Luma is closed to the tray (its window closed on purpose).
pub fn in_tray(cx: &gpui::App) -> bool {
    cx.try_global::<MainView>().map(|m| m.0.read(cx).in_tray).unwrap_or(false)
}

/// Thin window root that keeps `AppView` cached (`AnyView::cached`) while
/// theme backgrounds (`WinterBgView`, `TokyoBgView`) and overlays (`SnowView`,
/// `SakuraView`) animate as siblings, so animation ticks never re-render or
/// re-layout `AppView`.
struct RootView {
    app: Entity<AppView>,
    winter_bg: Entity<winter_bg::WinterBgView>,
    tokyo_bg: Entity<tokyo_bg::TokyoBgView>,
    snow_view: Entity<snow::SnowView>,
    sakura_view: Entity<sakura::SakuraView>,
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let style = gpui::StyleRefinement::default().size_full();
        div()
            .size_full()
            .relative()
            .bg(rgb(BG))
            .child(div().absolute().top_0().left_0().size_full().child(self.winter_bg.clone()))
            .child(div().absolute().top_0().left_0().size_full().child(self.tokyo_bg.clone()))
            .child(gpui::AnyView::from(self.app.clone()).cached(style))
            .child(div().absolute().top_0().left_0().size_full().child(self.snow_view.clone()))
            .child(div().absolute().top_0().left_0().size_full().child(self.sakura_view.clone()))
    }
}

/// Opens Luma's window: the first time with a new view, after that (shown
/// from the tray) with the view that kept running.
pub fn open_main_window(cx: &mut gpui::App, start_hidden: bool) {
    use gpui::{size, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
    let existing = cx.try_global::<MainView>().map(|m| m.0.clone());
    let bounds = existing
        .as_ref()
        .and_then(|v| v.read(cx).last_bounds)
        .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1320.), px(880.)), cx)));
    let r = cx.open_window(
        WindowOptions {
            window_bounds: Some(bounds),
            // No Windows title bar: the top bar with the tabs is the title bar.
            titlebar: Some(TitlebarOptions { title: Some("Luma".into()), appears_transparent: true, ..Default::default() }),
            window_min_size: Some(size(px(1000.), px(620.))),
            show: !start_hidden,
            focus: !start_hidden,
            ..Default::default()
        },
        move |window, cx| {
            let view = match existing {
                Some(v) => {
                    v.update(cx, |this, cx| this.attach(window, cx));
                    v
                }
                None => {
                    let v = cx.new(|cx| AppView::new(window, cx, start_hidden));
                    cx.set_global(MainView(v.clone()));
                    v
                }
            };
            let v = view.clone();
            window.on_window_should_close(cx, move |window, cx| v.update(cx, |this, cx| this.on_close(window, cx)));
            // Keys work straight away (Space, Esc, a test build's Ctrl+R),
            // without clicking into the window first.
            let (focus, winter_bg, tokyo_bg, snow_view, sakura_view) = {
                let r = view.read(cx);
                (r.focus.clone(), r.winter_bg.clone(), r.tokyo_bg.clone(), r.snow_view.clone(), r.sakura_view.clone())
            };
            focus.focus(window);
            cx.new(|_| RootView { app: view, winter_bg, tokyo_bg, snow_view, sakura_view })
        },
    );
    match r {
        Ok(_) => {
            if !start_hidden {
                cx.activate(true);
            }
        }
        Err(e) => {
            crate::paths::log(format!("couldn't open the window: {e:#}"));
            if let Some(m) = cx.try_global::<MainView>().map(|m| m.0.clone()) {
                m.update(cx, |this, _| this.reopening = false);
            }
        }
    }
}

/// Runs `job` on a background thread, then `done` on the UI thread.
pub fn spawn_job<T: Send + 'static>(
    cx: &mut Context<AppView>,
    job: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    done: impl FnOnce(&mut AppView, anyhow::Result<T>, &mut Context<AppView>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        let r = cx.background_executor().spawn(async move { job() }).await;
        let _ = this.update(cx, |this, cx| {
            done(this, r, cx);
            cx.notify();
        });
    })
    .detach();
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, start_hidden: bool) -> Self {
        let mut settings = settings::load();
        // A first start on this PC shows Get started; a start on a newer
        // version than this PC last ran shows What's new, once. (Looked at
        // before this run saves anything.)
        let first = welcome::first_start();
        if first {
            // (Saved, so it comes back if Luma is closed before it's through.)
            settings.app.welcomed = false;
        }
        let welcome = (!settings.app.welcomed).then_some(0);
        // Not over Get started (a first start, or one left unfinished).
        let show_whats_new = welcome.is_none() && whats_new::should_show(&settings.app.seen_version, whats_new::VERSION, !first);
        let mut settings_dirty = false;
        if show_whats_new && snow::apply_whats_new_override(&mut settings.app) {
            settings_dirty = true;
        }
        if first || settings.app.seen_version != whats_new::VERSION {
            settings.app.seen_version = whats_new::VERSION.to_string();
            settings_dirty = true;
        }
        if settings_dirty {
            settings::save(&settings);
        }
        // The overlay can show before the window first draws (Luma starting in the tray).
        theme::set_custom(&settings.app.custom_theme);
        theme::set_theme(&settings.app.theme, false);
        let mut library = Library::load();
        library.show_folders(&settings.storage.folders);
        // Rescan asynchronously so startup doesn't block the UI thread on disk I/O.
        // A buffer on hold when Luma last ended (its file would go unused).
        let _ = std::fs::remove_dir_all(crate::capture::hold_dir());

        // Open the speakers now, so the first Play has sound at once.
        editor::warm_output();
        let (recorder, rec_rx) = Recorder::new(&settings.audio);
        let (hotkeys, key_rx) = HotkeyWatcher::start(settings.hotkeys.clone());
        overlay::SLIDE.store(settings.app.animate(), Ordering::Relaxed);
        let overlay = Overlay::start(settings.overlay.window_overlay, overlay::corner_index(&settings.overlay.corner));
        let (event_tx, event_rx) = async_channel::unbounded();

        // The Games filter's search box (filters the game list as you type).
        let games_search = cx.new(|cx| TextInput::new(cx, "Search games", ""));
        cx.observe(&games_search, |_: &mut AppView, _, cx| cx.notify()).detach();
        let tag_search = cx.new(|cx| TextInput::new(cx, "Search friends or anyone on Medal", ""));
        cx.observe(&tag_search, |_: &mut AppView, _, cx| cx.notify()).detach();
        let settings_search = cx.new(|cx| TextInput::new(cx, "Search settings", ""));
        cx.observe(&settings_search, |_: &mut AppView, _, cx| cx.notify()).detach();
        cx.subscribe(&settings_search, |_: &mut AppView, _, _: &crate::text_input::Submitted, cx| {
            settings_page::search_submitted();
            cx.notify();
        })
        .detach();
        let group_name = cx.new(|cx| TextInput::new(cx, "Group name", ""));
        cx.subscribe_in(&group_name, window, |this: &mut AppView, _, _: &crate::text_input::Submitted, window, cx| groups::submit_name(this, window, cx)).detach();
        let search = cx.new(|cx| TextInput::new(cx, "Search", ""));
        cx.observe(&search, |this: &mut AppView, input, cx| {
            // Typing in the search box shows the matching clips.
            if this.page != Page::Clips && !input.read(cx).text().is_empty() {
                this.page = Page::Clips;
            }
            cx.notify();
        })
        .detach();
        let clips_dir_input = cx.new(|cx| TextInput::new(cx, "Clips folder", &settings.storage.clips_dir));
        // `--settings Clips` opens a test build on that part of Settings.
        let args: Vec<String> = std::env::args().collect();
        let opened_at = args.iter().position(|a| a == "--settings").filter(|_| is_test_build()).and_then(|i| settings_page::section_called(args.get(i + 1)?));
        let custom_game_input = cx.new(|cx| TextInput::new(cx, "game.exe", ""));
        let file_name_input = cx.new(|cx| TextInput::new(cx, "{game} {date} {time}", &settings.storage.file_name));
        let phrase_input = cx.new(|cx| TextInput::new(cx, "Luma clip that", &settings.voice.phrase));
        let sound_input = cx.new(|cx| TextInput::new(cx, "C:\\path\\to\\sound.wav", &settings.sounds.custom_sound));
        let (voice_tx, voice_rx) = async_channel::unbounded();

        let hwnd = crate::tray::hwnd_of(window);
        let mut this = AppView {
            welcome,
            focus: cx.focus_handle(),
            settings,
            library,
            recorder,
            hotkeys,
            overlay,
            tray: None,
            themed_icon: crate::tray::ThemedIcon::new(),
            mic_watch: Default::default(),
            ended_for_space: false,
            session_sounded: false,
            fso_asks: Default::default(),
            fso_list: None,
            hwnd,
            page: if opened_at.is_some() { Page::Settings } else if crate::SIGN_IN_PAGE.load(Ordering::Relaxed) { Page::Medal } else { Page::Clips },
            game: None,
            game_since: 0,
            game_clips: 0,
            manual: false,
            for_session: None,
            desktop_by_hand: false,
            paused: false,
            toast: None,
            undo_toast: false,
            autoclip: AutoClipper::new(),
            event_stop: None,
            event_tx,
            inject_note: None,
            filter_games: Vec::new(),
            favorites_only: false,
            filter_group: None,
            shortcuts: Default::default(),
            captions_job: None,
            whats_new: Default::default(),
            snow_view: cx.new(|_| snow::SnowView::new()),
            winter_bg: cx.new(|_| winter_bg::WinterBgView::new()),
            sakura_view: cx.new(|_| sakura::SakuraView::new()),
            tokyo_bg: cx.new(|_| tokyo_bg::TokyoBgView::new()),
            whats_new_history: Some(whats_new::VERSION),
            groups_ui: Default::default(),
            group_name,
            external_only: false,
            search,
            games_open: false,
            rec_menu: false,
            menu_closed_at: None,
            level_tick: false,
            rec_pill: Default::default(),
            games_search,
            quick_open: false,
            quick_scroll: Default::default(),
            quick_track: Default::default(),
            quick_drag: None,
            games_btn: Default::default(),
            view_open: false,
            view_btn: Default::default(),
            filters_top: Default::default(),
            tab_bounds: Default::default(),
            tab_slide: Default::default(),
            clips_ui: Default::default(),
            rename: None,
            tag_open: None,
            tag_search,
            tag_found: None,
            tags_fetched: Default::default(),
            custom_edit: None,
            color_pick: None,
            custom_theme_open: false,
            vol_drag: None,
            vol_bounds: Default::default(),
            scroll: Default::default(),
            update: UpdateState::Idle,
            window_capture_failed: None,
            no_frames_told: None,
            game_monitor: None,
            popout: None,
            hero_h: 470.,
            hero_pick: None,
            hero_path: None,
            more_open: false,
            context_menu: None,
            confirm_unupload: None,
            select_mode: false,
            picked: Default::default(),
            folder_check_running: false,
            folders_at: None,
            folders_running: false,
            folders_seen: Default::default(),
            info_running: false,
            info_tried: Default::default(),
            hover_preview: None,
            upload_ticker: false,
            hero_preview: None,
            discord_copy: None,
            copy_menu: None,
            copy_ask: None,
            medal_db_seen: None,
            editor: None,
            popout_player: None,
            medal: medal_page::MedalState::new(cx),
            uploads: Vec::new(),
            trim_choice: None,
            rebinding: None,
            report: report_page::ReportForm::new(cx),
            clips_dir_input,
            custom_game_input,
            file_name_input,
            phrase_input,
            sound_input,
            settings_section: opened_at.unwrap_or(settings_page::Section::Recorder),
            settings_menu: None,
            settings_search,
            voice: None,
            voice_error: None,
            voice_tx,
            last_disk_warning: None,
            last_logged_mem_mb: None,
            last_unread: 0,
            ticks: 0,
            detected: Default::default(),
            game_hold: Default::default(),
            away_since: None,
            closed_shown: false,
            detecting: false,
            in_tray: false,
            reopening: false,
            last_bounds: None,
            editor_resume: None,
            exports: Vec::new(),
            editor_parked: None,
            editor_left: None,
            session_start: crate::paths::unix_now(),
            tray_menu: None,
            tray_menu_closed: None,
        };
        if show_whats_new {
            this.whats_new.set(true);
        }
        // Re-render on focus loss/gain so animations, video previews, coin
        // rendering and live sound meters pause immediately when clicking off.
        cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
        this.setup_tray(cx);
        // Sleep and shutdown: stop recording first. A full-length recording is
        // saved, and the replay buffer doesn't carry the sleep into a clip.
        {
            let rec = this.recorder.clone();
            crate::tray::on_power(move |e| match e {
                crate::tray::PowerEvent::Suspend => rec.pause_for_power(),
                crate::tray::PowerEvent::Resume => rec.resume_after_power(),
                crate::tray::PowerEvent::EndSession => {
                    rec.pause_for_power();
                    // Windows ends Luma about 5 s after this: finish the file first.
                    rec.wait_for_session(Duration::from_secs(4));
                }
            });
        }
        // Updates: one may already be downloaded; otherwise look right away
        // (in the background, so starting isn't slowed), then every 6 hours.
        if let Some((v, _)) = crate::updater::staged() {
            this.update = UpdateState::Ready(v);
        }
        cx.spawn(async move |this, cx| {
            loop {
                let go_on = this.update(cx, |this, cx| {
                    if this.settings.app.auto_update {
                        this.check_for_update(false, cx);
                    }
                });
                if go_on.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(6 * 3600)).await;
            }
        })
        .detach();
        this.sync_medal_clips(cx);
        this.push_to_medal(cx);
        // Run initial clips-folder scan off the UI thread; save only if changed.
        {
            let dir = PathBuf::from(this.settings.clips_dir());
            let known: Vec<PathBuf> = this.library.clips.iter().chain(&this.library.staged).filter(|c| c.source != crate::folders::SOURCE).map(|c| c.path.clone()).collect();
            spawn_job(cx, move || anyhow::Ok(crate::library::folder_changed(&dir, &known)), |this, changed, cx| {
                if changed.unwrap_or(false) {
                    let dir = PathBuf::from(this.settings.clips_dir());
                    this.library.rescan(&dir);
                    this.library.save();
                    cx.notify();
                }
            });
        }
        this.apply_system_settings();
        this.restart_voice();
        // "Clip that" heard: save a clip.
        cx.spawn(async move |this, cx| {
            while voice_rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.save_clip("voice", this.clip_len(), cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        if start_hidden {
            // Started minimized: straight to the tray, without keeping a window.
            let me = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = me.update(cx, |this, cx| {
                    if this.tray.is_some() {
                        this.to_tray(window, cx);
                        window.remove_window();
                    } else if let Some(h) = this.hwnd {
                        crate::tray::show_window(h);
                    }
                });
            });
        }

        // Recorder events.
        cx.spawn(async move |this, cx| {
            while let Ok(ev) = rec_rx.recv().await {
                if this.update(cx, |this, cx| this.on_recorder(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Hotkeys.
        cx.spawn(async move |this, cx| {
            while let Ok(a) = key_rx.recv().await {
                if this.update(cx, |this, cx| this.on_action(a, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Game events (auto-clip).
        cx.spawn(async move |this, cx| {
            while let Ok(ev) = event_rx.recv().await {
                if this.update(cx, |this, _| this.autoclip.push(&this.settings.autoclip, ev)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Every second: follow the game, finish auto-clips, refresh live numbers.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1000)).await;
            if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        this.tick(cx);
        this.medal.on_start(cx);
        this
    }

    fn setup_tray(&mut self, cx: &mut Context<Self>) {
        if let Some((tray, rx)) = Tray::new() {
            self.tray = Some(tray);
            cx.spawn(async move |this, cx| {
                while let Ok(ev) = rx.recv().await {
                    let r = this.update(cx, |this, cx| match ev {
                        TrayEvent::Open => this.show_window(cx),
                        TrayEvent::Popover => this.toggle_tray_menu(cx),
                        TrayEvent::Readd => {
                            if let Some(t) = &this.tray {
                                t.add();
                            }
                        }
                    });
                    if r.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Opens the tray popover, or closes it if it's open. A click on the icon
    /// while it's open closes it first (it loses focus), so a click that comes
    /// just after it closed doesn't open it again.
    fn toggle_tray_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.tray_menu.take() {
            self.tray_menu_closed = Some(Instant::now());
            let _ = h.update(cx, |_, window, _| window.remove_window());
            return;
        }
        if self.tray_menu_closed.map(|t| t.elapsed() < Duration::from_millis(400)).unwrap_or(false) {
            return;
        }
        // The folder isn't watched in the tray: drop clips deleted meanwhile
        // (the popover updates when the check is done).
        if self.in_tray {
            self.refresh_clips(cx);
        }
        let me = cx.entity();
        gpui::App::defer(cx, move |cx| {
            let h = tray_menu::open(me.clone(), cx);
            me.update(cx, |this, _| this.tray_menu = h);
        });
    }

    /// Looks for a newer Luma on GitHub and downloads it (it installs on
    /// restart). `manual`: asked from Settings, so say when there's nothing new.
    pub fn check_for_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Ready(_)) {
            return;
        }
        self.update = UpdateState::Checking;
        cx.notify();
        spawn_job(cx, crate::updater::check, move |this, r, cx| match r {
            Ok(None) => {
                this.update = UpdateState::UpToDate;
                if manual {
                    this.notify("Luma is up to date", true, cx);
                }
            }
            Ok(Some(av)) => {
                let progress = Arc::new(AtomicU32::new(0));
                this.update = UpdateState::Downloading(av.version, progress.clone());
                let v = av.version;
                spawn_job(cx, move || crate::updater::download(&av, &progress), move |this, r, cx| match r {
                    Ok(_) => {
                        this.update = UpdateState::Ready(v);
                        this.notify(format!("Luma {} is ready: restart to update", crate::updater::version_string(v)), true, cx);
                    }
                    Err(e) => {
                        crate::paths::log(format!("update download failed: {e:#}"));
                        this.update = UpdateState::Failed(format!("{e:#}"));
                        if manual {
                            this.notify(format!("Update failed: {e:#}"), false, cx);
                        }
                    }
                });
            }
            Err(e) => {
                this.update = UpdateState::Failed(format!("{e:#}"));
                if manual {
                    this.notify(format!("Couldn't check for updates: {e:#}"), false, cx);
                }
            }
        });
    }

    /// Test builds' Ctrl+R: starts Luma again and closes this one (the new one
    /// waits for this one to close; see main's single_instance_after).
    pub fn restart_app(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else { return };
        self.recorder.stop();
        self.finish_deletes(cx);
        match std::process::Command::new(exe).arg("--restarted").spawn() {
            Ok(_) => cx.quit(),
            Err(e) => self.notify(format!("Couldn't restart Luma: {e}"), false, cx),
        }
    }

    /// Installs the downloaded update and starts the new Luma.
    pub fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let Some((_, dir)) = crate::updater::staged() else {
            self.update = UpdateState::Idle;
            self.notify("The update isn't there any more; checking again", false, cx);
            self.check_for_update(true, cx);
            return;
        };
        self.recorder.stop();
        self.finish_deletes(cx);
        match crate::updater::apply(&dir, &[]) {
            Ok(()) => cx.quit(),
            Err(e) => self.notify(format!("Couldn't install the update: {e:#}"), false, cx),
        }
    }

    /// Hides into the tray instead of closing, if that's on.
    /// The window closes either way; going to the tray, Luma keeps running
    /// without it (see `to_tray`).
    pub fn on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.settings.app.quit_on_close && self.tray.is_some() {
            self.to_tray(window, cx);
            return true;
        }
        self.recorder.stop();
        true
    }

    /// Going to the tray: lets go of everything only the window needs (players,
    /// previews, decoded pictures) before the window closes. Recording,
    /// hotkeys, auto-clip, uploads and the tray carry on.
    fn to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_rebind();
        self.last_bounds = Some(window.window_bounds());
        self.in_tray = true;
        self.reopening = false;
        self.hwnd = None;
        // The clip in the editor: closed (its picture, sound and decoder use the
        // most memory), and opened again with its edits when Luma comes back.
        if let Some(mut ed) = self.editor.take() {
            if ed.playing {
                ed.pause();
            }
            if ed.watch.is_none() {
                let popout = self.popout.as_ref() == Some(&ed.clip.path);
                let kept = ed.to_resume(self.page, popout);
                if popout {
                    self.popout = None;
                }
                if popout || self.page == Page::Editor {
                    self.editor_resume = Some(kept);
                } else {
                    // Not what was showing: no need to load it with the window.
                    self.editor_parked = Some(kept);
                }
            } else if self.page == Page::Editor {
                // Watching someone's clip from Medal: back to the Medal page.
                self.page = Page::Medal;
            }
        }
        editor::free_closed(window);
        clips::hover_stop(self, window);
        clips::hero_stop(self, window);
        medal_page::free_players(self);
        medal_page::leave(self, window);
        coin_gpu::release();
        icons::release_decor(window);
        app_icon::release(window);
        release_kit_badge(window);
        self.winter_bg.update(cx, |bg, cx| bg.sync(false, false, false, false, false, window, cx));
        self.snow_view.update(cx, |sv, cx| sv.sync(false, false, false, false, cx));
        self.tokyo_bg.update(cx, |bg, cx| bg.sync(false, false, false, false, false, window, cx));
        self.sakura_view.update(cx, |sv, cx| sv.sync(false, false, false, false, cx));
        self.context_menu = None;
        self.more_open = false;
        self.games_open = false;
        self.medal.games_open = false;
        self.rec_menu = false;
        self.recorder.monitor_levels(false, &self.settings.audio);
        self.view_open = false;
        self.quick_open = false;
        // Decoded pictures (thumbnails, Medal images) are kept by GPUI until told
        // otherwise; they're read from their files again when they're shown.
        let thumbs: Vec<PathBuf> = self.library.clips.iter().filter_map(|c| c.thumb.clone()).collect();
        images::free_all(thumbs, cx);
        // Hand the freed memory back to Windows once the window is gone.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            if this.update(cx, |this, _| this.in_tray).unwrap_or(false) {
                crate::system::trim_memory();
            }
        })
        .detach();
    }

    /// Every 30 minutes in the tray. Nothing is drawn there, so nothing
    /// should grow; this lets go of what still could over hours, and hands
    /// memory freed since (by recording sessions starting and stopping, the
    /// Medal page letting go of its data) back to Windows.
    fn tray_upkeep(&mut self) {
        // Finished uploads: their clips carry the Medal link now. Failed
        // ones keep only the newest per clip (it shows the ✕).
        let mut seen = std::collections::HashSet::new();
        let mut keep: Vec<Upload> = Vec::new();
        for u in self.uploads.drain(..).rev() {
            let wanted = !u.done || (u.error.is_some() && seen.insert(u.path.clone()));
            if wanted {
                keep.push(u);
            }
        }
        keep.reverse();
        self.uploads = keep;
        self.uploads.shrink_to_fit();
        crate::system::trim_memory();
    }

    /// A new window is showing the view again (shown from the tray).
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hwnd = crate::tray::hwnd_of(window);
        self.in_tray = false;
        self.reopening = false;
        // Re-register focus/activation observer for the reopened window.
        cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
        // Folder checks were slower in the tray: catch up now.
        self.folders_at = None;
        self.refresh_clips(cx);
        if let Some(r) = self.editor_resume.take() {
            if let Some(clip) = self.library.clips.iter().find(|c| c.path == r.path).cloned() {
                let mut ed = editor::Editor::open(clip, cx);
                self.page = r.page;
                if r.popout {
                    self.popout_player = Some(r.path.clone());
                    self.popout = Some(r.path.clone());
                }
                ed.restore(r, self.settings.clips.captions);
                self.editor = Some(ed);
            } else if self.page == Page::Editor {
                self.page = Page::Clips;
            }
        }
        cx.notify();
    }

    /// Closes the editor's clip once another page has been showing for a
    /// while: its picture, decoder and sound are 100 MB and more. Its tab
    /// stays, and opens it again as it was. `looking`: it's on screen.
    fn park_editor(&mut self, looking: bool, window: &mut Window) {
        let Some(ed) = self.editor.as_ref().filter(|e| !looking && e.watch.is_none() && self.popout_player.is_none()) else {
            self.editor_left = None;
            return;
        };
        let since = *self.editor_left.get_or_insert_with(Instant::now);
        if since.elapsed() < EDITOR_KEPT || ed.busy() || self.captions_job.as_ref().is_some_and(|j| j.is_for(&ed.clip.path)) {
            return;
        }
        self.editor_parked = Some(ed.to_resume(Page::Editor, false));
        self.close_player(window);
        self.editor_left = None;
    }

    /// Closes whatever the player has open.
    fn close_player(&mut self, window: &mut Window) {
        if let Some(mut ed) = self.editor.take() {
            ed.pause();
            editor::captions::forget(&mut ed, window);
            if let Some(img) = ed.take_image() {
                let _ = window.drop_image(img);
            }
        }
    }

    /// Opens the editor's clip again after `park_editor`, in place of what the
    /// player has open. False when there was none (or its file is gone).
    fn unpark_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.editor_parked.take() else { return false };
        let Some(clip) = self.library.clips.iter().find(|c| c.path == r.path).cloned() else { return false };
        self.close_player(window);
        self.medal.autoplay = None;
        self.popout_player = None;
        let mut ed = editor::Editor::open(clip, cx);
        ed.restore(r, self.settings.clips.captions);
        self.editor = Some(ed);
        true
    }

    /// Brings the window up: shows it, or opens a new one if Luma is in the tray.
    pub fn show_window(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.hwnd {
            crate::tray::show_window(h);
            return;
        }
        if self.in_tray && !self.reopening {
            self.reopening = true;
            // Opened once this update is over (the new window draws this view).
            gpui::App::defer(cx, |cx| open_main_window(cx, false));
        }
    }

    pub fn notify(&mut self, msg: impl Into<String>, ok: bool, cx: &mut Context<Self>) {
        // Another notice replaces the one with Undo: the delete goes ahead.
        if std::mem::take(&mut self.undo_toast) {
            self.finish_deletes(cx);
        }
        self.toast = Some((msg.into(), ok, Instant::now()));
        cx.notify();
    }

    /// A notice with an Undo button, for clips just deleted.
    pub fn notify_undo(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some((msg.into(), true, Instant::now()));
        self.undo_toast = true;
        cx.notify();
    }

    /// Sends the clips deleted a moment ago to the Recycle Bin (the time to
    /// undo is over, or Luma is closing).
    pub fn finish_deletes(&mut self, cx: &mut Context<Self>) {
        self.undo_toast = false;
        let (ok, failed) = self.library.commit_staged();
        if ok > 0 {
            self.forget_deleted_in_medal(cx);
        }
        if failed > 0 {
            let what = if failed == 1 { "1 clip".to_string() } else { format!("{failed} clips") };
            self.toast = Some((format!("Couldn't delete {what}: the file is in use"), false, Instant::now()));
            cx.notify();
        }
    }

    /// Brings back the clips deleted a moment ago.
    pub fn undo_delete(&mut self, cx: &mut Context<Self>) {
        self.undo_toast = false;
        let n = self.library.undo_staged();
        self.toast = (n > 0).then(|| (if n == 1 { "Clip restored".to_string() } else { format!("{n} clips restored") }, true, Instant::now()));
        cx.notify();
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) {
        let voice_before = settings::load().voice;
        settings::save(&self.settings);
        self.hotkeys.set(self.settings.hotkeys.clone());
        overlay::SLIDE.store(self.settings.app.animate(), Ordering::Relaxed);
        self.overlay.send(overlay::Command::WindowEnabled(self.settings.overlay.window_overlay));
        self.overlay.send(overlay::Command::Corner(overlay::corner_index(&self.settings.overlay.corner)));
        self.recorder.apply_live(&self.settings.audio);
        self.apply_system_settings();
        if voice_before != self.settings.voice {
            self.restart_voice();
        }
        // Settings that need the encoder restarted are picked up on the next tick.
        self.tick(cx);
        self.sync_medal_clips(cx);
        self.push_to_medal(cx);
        cx.notify();
    }

    /// What Discord shows: the game and its clips while one is open, "Browsing
    /// clips" while Luma's window is up, otherwise nothing.
    fn update_discord(&self) {
        // (A closed game is still kept for a while, but isn't being played.)
        let p = match self.game.as_ref().filter(|_| !self.detected.closed) {
            Some(g) => {
                let state = match (self.recorder.is_recording(), self.game_clips) {
                    (false, _) => "Not recording".to_string(),
                    (true, 0) => "Recording".to_string(),
                    (true, 1) => "1 clip saved".to_string(),
                    (true, n) => format!("{n} clips saved"),
                };
                Some(crate::discord::Presence { details: format!("{} with Luma", g.name), state, start: Some(self.game_since) })
            }
            None if !self.in_tray => Some(crate::discord::Presence { details: "Browsing clips in Luma".into(), state: String::new(), start: None }),
            None => None,
        };
        crate::discord::set(p);
    }

    /// Says so when the mic that should be in the recording isn't (once a
    /// second, from `tick`).
    fn watch_mic(&mut self) {
        use crate::capture::mic_watch::{is_sound, Trouble};
        let a = &self.settings.audio;
        let mic = &self.recorder.mic;
        let recording = self.recorder.is_recording() && a.microphone && a.mic_volume > 0.0;
        let peak = mic.raw_peak.swap(0, Ordering::Relaxed) as f32 / 1e6;
        let since = self.recorder.state().started_at.filter(|_| recording);
        let trouble = self.mic_watch.second(since, mic.here.load(Ordering::Relaxed), peak, self.settings.app.has_mic);
        if recording && is_sound(peak) && !self.settings.app.has_mic {
            self.settings.app.has_mic = true;
            settings::save(&self.settings);
        }
        let Some(trouble) = trouble else { return };
        crate::paths::log(format!("the mic isn't being recorded: {trouble:?}"));
        if !self.settings.overlay.mic_warning {
            return;
        }
        let (title, detail) = match trouble {
            Trouble::Gone => ("Your mic isn't being recorded", "Is it plugged in and turned on?"),
            Trouble::Silent => ("Your mic is silent", "Nothing from it so far. Is it muted?"),
        };
        if self.settings.overlay.window_overlay {
            self.overlay.warn(title, detail);
        } else if let Some(t) = &self.tray {
            t.notify(title, detail);
        }
    }

    fn apply_system_settings(&self) {
        // (A test build opened for a look doesn't change Windows.)
        if crate::LOOK.load(Ordering::Relaxed) {
            return;
        }
        // The keyboard & mouse overlay in recordings (picked up live by the video thread).
        self.recorder.video.input_overlay.store(self.settings.overlay.input_overlay_code(), std::sync::atomic::Ordering::Relaxed);
        let a = &self.settings.app;
        PERF_MODE.store(a.performance_mode, std::sync::atomic::Ordering::Relaxed);
        gpui::SMOOTH_SCROLL.store(a.smooth_scrolling && !a.performance_mode, std::sync::atomic::Ordering::Relaxed);
        crate::system::set_autostart(a.launch_automatically, a.start_minimized);
        crate::discord::set_enabled(a.discord_presence);
        if a.disable_game_mode {
            crate::system::set_game_mode(false);
        }
    }

    pub fn restart_voice(&mut self) {
        self.voice = None;
        self.voice_error = None;
        if !self.settings.voice.enabled {
            return;
        }
        let tx = self.voice_tx.clone();
        match crate::voice::start(&self.settings.voice.phrase, move || {
            let _ = tx.try_send(());
        }) {
            Ok(v) => self.voice = Some(v),
            Err(e) => {
                crate::paths::log(format!("voice clipping: {e:#}"));
                self.voice_error = Some(format!("{e:#}"));
            }
        }
    }

    /// Picks up changes to the clips folder and to Medal's library without
    /// blocking the window; replaces the old Refresh button.
    fn refresh_clips(&mut self, cx: &mut Context<Self>) {
        self.refresh_folders(cx);
        self.read_clip_lengths(cx);
        if !self.folder_check_running {
            self.folder_check_running = true;
            let dir = PathBuf::from(self.settings.clips_dir());
            let known: Vec<PathBuf> = self.library.clips.iter().chain(&self.library.staged).filter(|c| c.source != crate::folders::SOURCE).map(|c| c.path.clone()).collect();
            let check_medal = self.settings.storage.show_medal_clips || self.settings.storage.add_to_medal;
            spawn_job(
                cx,
                move || {
                    let changed = crate::library::folder_changed(&dir, &known);
                    let stamp = if check_medal { crate::medal_local::db_stamp() } else { None };
                    anyhow::Ok((changed, stamp))
                },
                |this, r, cx| {
                    this.folder_check_running = false;
                    let Ok((changed, stamp)) = r else { return };
                    if changed {
                        let dir = PathBuf::from(this.settings.clips_dir());
                        this.library.rescan(&dir);
                        this.library.save();
                        this.picked.retain(|p| this.library.clips.iter().any(|c| &c.path == p));
                        cx.notify();
                    }
                    if stamp.is_some() && stamp != this.medal_db_seen {
                        this.medal_db_seen = stamp;
                        this.sync_medal_clips(cx);
                        this.check_medal_deletes(cx);
                        this.push_to_medal(cx);
                    }
                },
            );
        }
    }

    /// Looks through the added folders in the background: every 30 seconds
    /// (they can be big, or on slow drives), or at once after a change to them.
    pub fn refresh_folders(&mut self, cx: &mut Context<Self>) {
        let dirs = self.settings.storage.folders.clone();
        let none = dirs.is_empty() && !self.library.clips.iter().any(|c| self.library.is_external(c));
        if none || self.folders_running || self.folders_at.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        self.folders_running = true;
        let clips_dir = PathBuf::from(self.settings.clips_dir());
        let looked = dirs.clone();
        spawn_job(cx, move || anyhow::Ok(crate::folders::scan(&looked, &clips_dir)), move |this, r, cx| {
            this.folders_running = false;
            // The list changed meanwhile: look again with the new one.
            if this.settings.storage.folders != dirs {
                this.folders_at = None;
                return this.refresh_folders(cx);
            }
            this.folders_at = Some(Instant::now());
            let Ok(scans) = r else { return };
            this.folders_seen = scans.iter().map(|s| (s.dir.clone(), (s.online, s.clips.len()))).collect();
            if this.library.sync_folders(&dirs, scans) {
                this.library.save();
                this.read_clip_lengths(cx);
            }
            cx.notify();
        });
    }

    /// The added folders changed (Settings → Clips): show it now.
    pub fn folders_changed(&mut self, cx: &mut Context<Self>) {
        self.library.show_folders(&self.settings.storage.folders);
        if self.settings.storage.folders.is_empty() {
            // Its filter goes with the last folder.
            self.external_only = false;
        }
        self.folders_at = None;
        self.refresh_folders(cx);
        cx.notify();
    }

    /// Reads the length and size of videos Luma found rather than recorded,
    /// a few at a time in the background, newest first.
    fn read_clip_lengths(&mut self, cx: &mut Context<Self>) {
        if self.info_running {
            return;
        }
        let next: Vec<PathBuf> = self
            .library
            .clips
            .iter()
            .filter(|c| !c.screenshot && c.duration <= 0.0 && c.source != "medal" && !self.info_tried.contains(&c.path))
            .take(12)
            .map(|c| c.path.clone())
            .collect();
        if next.is_empty() {
            return;
        }
        self.info_running = true;
        self.info_tried.extend(next.iter().cloned());
        spawn_job(
            cx,
            move || {
                crate::capture::mf::init_thread();
                anyhow::Ok(next.into_iter().filter(|p| !online_only(p)).filter_map(|p| crate::media::info(&p).ok().map(|i| (p, i))).collect::<Vec<_>>())
            },
            |this, r, cx| {
                this.info_running = false;
                for (p, info) in r.unwrap_or_default() {
                    if let Some(c) = this.library.get_mut(&p) {
                        (c.duration, c.width, c.height) = (info.duration, info.width, info.height);
                    }
                }
                this.read_clip_lengths(cx);
                if !this.info_running {
                    this.library.save();
                }
                cx.notify();
            },
        );
    }

    /// Shows the Medal app's clips (read from its library on this PC).
    pub fn sync_medal_clips(&mut self, cx: &mut Context<Self>) {
        if !self.settings.storage.show_medal_clips {
            if self.library.drop_medal() {
                self.library.save();
                cx.notify();
            }
            // Luma's own clips in Medal's library still get their tags from it.
            if self.settings.storage.add_to_medal && crate::medal_local::installed() {
                spawn_job(cx, crate::medal_local::read_clips, |this, r, cx| {
                    if let Ok(list) = r {
                        if this.library.apply_medal_tags(&list) {
                            this.library.save();
                            cx.notify();
                        }
                    }
                });
            }
            return;
        }
        if !crate::medal_local::installed() {
            return;
        }
        // Medal may have just synced down a clip Luma uploaded: link it to its file.
        self.link_medal_uploads(cx);
        spawn_job(cx, crate::medal_local::read_clips, |this, r, cx| match r {
            Ok(list) => {
                if this.settings.storage.show_medal_clips && this.library.sync_medal(list) {
                    this.library.save();
                    cx.notify();
                }
            }
            Err(e) => crate::paths::log(format!("reading Medal's library: {e:#}")),
        });
    }

    /// Adds Luma's clips that aren't in the Medal app's library yet.
    pub fn push_to_medal(&mut self, cx: &mut Context<Self>) {
        // (Not a test build opened for a look: its clips are only for a test.)
        if !self.settings.storage.add_to_medal || !crate::medal_local::installed() || crate::LOOK.load(Ordering::Relaxed) {
            return;
        }
        // Clips already added to this Medal library aren't added again: one
        // that left it was deleted in Medal (see `check_medal_deletes`).
        let db = crate::medal_local::db_name();
        let clips: Vec<Clip> = self.library.clips.iter().filter(|c| c.own() && (db.is_none() || c.in_medal != db)).cloned().collect();
        spawn_job(
            cx,
            move || {
                crate::capture::mf::init_thread();
                // Clips deleted before Luma took them out of Medal too.
                match crate::medal_local::prune_missing() {
                    Ok(0) => {}
                    Ok(n) => crate::paths::log(format!("removed {n} deleted clip(s) from Medal's library")),
                    Err(e) => crate::paths::log(format!("removing deleted clips from Medal: {e:#}")),
                }
                crate::medal_local::add_clips(&clips)
            },
            move |this, r, cx| match r {
                Ok((n, present)) => {
                    let mut marked = false;
                    for c in this.library.clips.iter_mut().filter(|c| present.contains(&c.path)) {
                        c.in_medal = db.clone();
                        marked = true;
                    }
                    if marked {
                        this.library.save();
                    }
                    if n > 0 {
                        crate::paths::log(format!("added {n} clip(s) to Medal's library"));
                        this.notify(format!("Added {n} clip{} to Medal's library", if n == 1 { "" } else { "s" }), true, cx);
                    }
                }
                Err(e) => crate::paths::log(format!("adding clips to Medal: {e:#}")),
            },
        );
    }

    /// Clips deleted in the Medal app: Luma's clips whose row left Medal's
    /// library. Their files go to the Recycle Bin, as a delete in Luma does.
    pub fn check_medal_deletes(&mut self, cx: &mut Context<Self>) {
        if !self.settings.storage.add_to_medal {
            return;
        }
        let Some(db) = crate::medal_local::db_name() else { return };
        let mine: Vec<PathBuf> = self.library.clips.iter().filter(|c| c.own() && c.in_medal.as_deref() == Some(db.as_str()) && c.path.exists()).map(|c| c.path.clone()).collect();
        if mine.is_empty() {
            return;
        }
        spawn_job(cx, move || crate::medal_local::not_in_library(&mine).map(|gone| (gone, mine.len())), |this, r, cx| {
            let ((mut gone, others), checked) = match r {
                Ok(v) => v,
                Err(e) => return crate::paths::log(format!("checking Medal's library for deleted clips: {e:#}")),
            };
            if gone.is_empty() {
                return;
            }
            // Every one gone at once is Medal's library being reset, not the
            // user deleting them all: add them again instead. (One or two may
            // well be all there is: then it's a reset if nothing else is left.)
            if gone.len() == checked && (checked >= 3 || others == 0) {
                crate::paths::log(format!("all {checked} of Luma's clips left Medal's library at once: adding them again instead of deleting"));
                for c in this.library.clips.iter_mut().filter(|c| gone.contains(&c.path)) {
                    c.in_medal = None;
                }
                this.library.save();
                this.push_to_medal(cx);
                return;
            }
            // (One that's being exported is needed still.)
            gone.retain(|p| !this.exports.iter().any(|e| e.is_of(p)));
            let n = this.library.deleted_in_medal(&gone);
            // Their rows are already gone: this only tidies up after them.
            this.forget_deleted_in_medal(cx);
            if n > 0 {
                crate::paths::log(format!("deleted {n} clip(s) that were deleted in Medal"));
                this.picked.retain(|p| this.library.clips.iter().any(|c| &c.path == p));
                if this.popout.as_ref().map(|p| !p.exists()).unwrap_or(false) {
                    this.popout = None;
                }
                this.notify(format!("Deleted in Medal: moved {n} clip{} to the Recycle Bin", if n == 1 { "" } else { "s" }), true, cx);
            }
        });
    }

    /// Takes clips just deleted in Luma out of the Medal app's library too.
    pub fn forget_deleted_in_medal(&mut self, cx: &mut Context<Self>) {
        let gone = self.library.take_deleted();
        if gone.is_empty() || !crate::medal_local::installed() {
            return;
        }
        // Medal may have noticed first and cleared the row's file path: the prune catches those.
        spawn_job(cx, move || Ok(crate::medal_local::remove_files(&gone)? + crate::medal_local::prune_missing()?), |_, r: anyhow::Result<usize>, _| match r {
            Ok(0) => {}
            Ok(n) => crate::paths::log(format!("removed {n} deleted clip(s) from Medal's library")),
            Err(e) => crate::paths::log(format!("removing deleted clips from Medal: {e:#}")),
        });
    }

    /// One line for luma.log: memory, and what could be using it.
    fn memory_report(&self) -> String {
        let mb = |b: usize| b / 1_000_000;
        let mut parts = vec![match crate::system::process_memory() {
            Some((private, ram)) => format!("memory: {} MB private, {} MB in RAM", mb(private), mb(ram)),
            None => "memory: unknown".to_string(),
        }];
        if self.recorder.is_recording() {
            let st = self.recorder.state();
            let (w, h) = *self.recorder.video.size.lock();
            let r = &self.settings.recording;
            parts.push(format!("recording {w}x{h}@{} {} Mbit/s with {}", r.fps, r.bitrate_mbps, st.encoder));
            let buffer = self.recorder.ring.lock().memory_bytes();
            parts.push(format!("buffer {} MB ({:.0} s)", mb(buffer), self.recorder.buffered_secs()));
        } else {
            parts.push("not recording".to_string());
        }
        if self.recorder.session_running().is_some() {
            parts.push("full recording".to_string());
        }
        if !self.exports.is_empty() {
            parts.push("exporting".to_string());
        }
        let previews = self.hover_preview.is_some() as u8 + self.hero_preview.is_some() as u8;
        if previews > 0 {
            parts.push(format!("{previews} preview(s) playing"));
        }
        parts.push(format!("{} clips", self.library.clips.len()));
        if self.in_tray {
            parts.push("in tray".to_string());
        }
        parts.join(" | ")
    }

    /// Moves the oldest clips to the Recycle Bin while the library is over the
    /// storage limit. Brings the clip list up to date with the folder first
    /// (in the background), so clips deleted or added outside Luma are counted
    /// right: the folder isn't checked while Luma is in the tray.
    fn enforce_storage_limit(&mut self, cx: &mut Context<Self>) {
        if !self.settings.storage.auto_delete {
            return;
        }
        let dir = PathBuf::from(self.settings.clips_dir());
        let known: Vec<PathBuf> = self.library.clips.iter().chain(&self.library.staged).filter(|c| c.source != crate::folders::SOURCE).map(|c| c.path.clone()).collect();
        spawn_job(cx, move || anyhow::Ok(crate::library::folder_changed(&dir, &known)), |this, changed, cx| {
            if changed.unwrap_or(false) {
                let dir = PathBuf::from(this.settings.clips_dir());
                this.library.rescan(&dir);
                this.library.save();
                this.picked.retain(|p| this.library.clips.iter().any(|c| &c.path == p));
            }
            let st = &this.settings.storage;
            if !st.auto_delete {
                return;
            }
            let n = this.library.enforce_limit(st.limit_gb, st.only_delete_long);
            this.forget_deleted_in_medal(cx);
            if n > 0 {
                this.notify(format!("Storage limit: moved {n} old clip(s) to the Recycle Bin"), true, cx);
            }
        });
    }

    /// Clip length for the current game (per-game override or the normal one).
    pub fn clip_len(&self) -> u32 {
        let g = self.settings.game(&self.game_name());
        if g.clip_seconds > 0 { g.clip_seconds } else { self.settings.recording.clip_seconds }
    }

    fn play(&self, a: Alert) {
        sounds::play(a, &self.settings.sounds);
    }

    /// The sound level meters (the status menu and the Audio settings) read the
    /// audio devices only while one of them is on screen, and redraw about 20
    /// times a second meanwhile. Everything stops once they're closed.
    fn update_level_meters(&mut self, focused: bool, cx: &mut Context<Self>) {
        let showing = focused && !perf_mode() && (self.rec_menu || (self.page == Page::Settings && self.settings_section == settings_page::Section::Audio));
        self.recorder.monitor_levels(showing && !self.in_tray, &self.settings.audio);
        if showing && !self.level_tick {
            self.level_tick = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let _ = this.update(cx, |this, cx| {
                    this.level_tick = false;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// A dropdown closed because of a click outside it.
    pub fn closed_menu(&mut self, menu: &'static str) {
        self.menu_closed_at = Some((menu, Instant::now()));
    }

    /// This dropdown just closed from this same click: its button shouldn't reopen it.
    pub fn just_closed_menu(&mut self, menu: &'static str) -> bool {
        if let Some((m, t)) = self.menu_closed_at {
            if m == menu && t.elapsed() < Duration::from_millis(400) {
                self.menu_closed_at = None;
                return true;
            }
        }
        false
    }

    /// Clipping was stopped by hand.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Stops clipping (the replay buffer too) until resumed or a game opens.
    pub fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        self.for_session = None;
        if paused {
            self.manual = false;
            self.recorder.stop();
        } else {
            self.tick(cx);
        }
        cx.notify();
    }

    fn clips_dir(&self) -> PathBuf {
        PathBuf::from(self.settings.clips_dir())
    }

    fn request(&self, trigger: &str, before: u32, after: u32) -> ClipRequest {
        ClipRequest {
            game: self.game_name(),
            before,
            after,
            trigger: trigger.into(),
            name_pattern: self.settings.storage.file_name.clone(),
            ..Default::default()
        }
    }

    fn game_name(&self) -> String {
        self.game.as_ref().map(|g| g.name.clone()).unwrap_or_default()
    }

    /// Looks for a running game in the background: listing processes and
    /// their windows can take long enough to stutter the window. A game
    /// opening or closing is acted on as soon as the check finishes.
    fn detect_game(&mut self, cx: &mut Context<Self>) {
        if self.detecting {
            return;
        }
        self.detecting = true;
        let custom: Vec<(String, String)> = self.settings.custom_games.clone();
        let unknown = self.settings.recording.record_unknown_games;
        let current = self.game.as_ref().map(|g| g.pid);
        // Not `spawn_job`: that redraws the window after every check.
        cx.spawn(async move |this, cx| {
            let seen = cx.background_executor().spawn(async move { games::look(&custom, unknown, current) }).await;
            let _ = this.update(cx, |this, cx| {
                this.detecting = false;
                let pid = |s: &games::Seen| s.game.as_ref().map(|g| g.pid);
                let changed = pid(&seen) != pid(&this.detected);
                this.detected = seen;
                this.fso_found(cx);
                if changed {
                    this.tick(cx);
                }
            });
        })
        .detach();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticks += 1;
        // Woke from a sleep Windows didn't announce: start recording afresh
        // (below, this same tick), and hand back what the old one used.
        if crate::capture::WOKE_UP.swap(false, Ordering::Relaxed) && self.recorder.is_recording() {
            crate::paths::log("the PC slept while recording (no notice from Windows): restarting recording");
            self.recorder.stop();
            crate::system::trim_memory();
        }
        // Check every second while a game is open; relax to every 3 s when idle.
        if self.game.is_some() || self.detected.game.is_some() || self.ticks % 3 == 0 {
            self.detect_game(cx);
        }
        let hold = if self.settings.recording.record_desktop || self.recorder.session_running().is_some() { games::HOLD_SHORT } else { games::HOLD };
        let game = self.game_hold.settle(self.game.as_ref(), &self.detected, hold, Instant::now());
        // Medal's "auto focus": the game closed, bring Luma up. (Straight
        // away, not once it's been waited for.)
        let closed = self.detected.closed && self.detected.game.is_none() && self.game.as_ref().is_some_and(|g| self.detected.current.map(|c| c.0) == Some(g.pid));
        if closed && !self.closed_shown && self.settings.app.auto_focus {
            self.show_window(cx);
        }
        self.closed_shown = closed;
        self.fso_raise(cx);
        if closed {
            // Nothing left to watch for auto-clips (it starts again with the game).
            if let Some(stop) = self.event_stop.take() {
                stop.store(true, Ordering::Relaxed);
            }
        }
        // Uploads go slower (about 3 MB/s) while a game is open, so it keeps its bandwidth.
        crate::medal::UPLOAD_RATE.store(if game.is_some() && !self.detected.closed { 3_000_000 } else { 0 }, Ordering::Relaxed);
        let changed = game.as_ref().map(|g| g.pid) != self.game.as_ref().map(|g| g.pid);
        if changed {
            // New game (or the game closed): restart its event source.
            if let Some(stop) = self.event_stop.take() {
                stop.store(true, Ordering::Relaxed);
            }
            if let Some(g) = &game {
                // A game opened: record it, like Medal, even if recording was
                // paused earlier with the hotkey.
                self.paused = false;
                if let Some(was_paused) = self.for_session.as_mut() {
                    *was_paused = false;
                }
                let stop = Arc::new(AtomicBool::new(false));
                if self.settings.autoclip.screen_detection || g.events != games::EventSource::Screen {
                    crate::events::start_for(g, self.event_tx.clone(), stop.clone(), self.recorder.video.clone());
                }
                self.event_stop = Some(stop);
                self.maybe_inject(g);
            }
            // The same game in a new process (Roblox going to another place) carries on.
            if let Some((g, path)) = game.as_ref().and_then(|g| Some((g, win::process_path(g.pid)?))) {
                let exes = &mut self.settings.overlay.game_exes;
                if exes.get(&g.name) != Some(&path) {
                    exes.insert(g.name.clone(), path);
                    settings::save(&self.settings);
                }
            }
            let same = self.game.as_ref().zip(game.as_ref()).is_some_and(|(a, b)| a.name == b.name);
            self.game = game.clone();
            overlay::GAME_PID.store(self.game.as_ref().map_or(0, |g| g.pid), Ordering::Relaxed);
            if !same {
                self.game_since = crate::paths::unix_now();
                self.game_clips = 0;
            }
            self.window_capture_failed = None;
        }
        self.update_discord();
        // The game's window can change while it runs (a splash screen closes,
        // the game recreates its window when going full screen): follow it.
        if let Some(g) = self.game.as_mut() {
            if !g.window.map(win::window_alive).unwrap_or(false) {
                let found = win::main_window_of(g.pid);
                if found != g.window {
                    crate::paths::log(format!("{}: now recording window {:?}", g.name, found));
                }
                g.window = found;
            }
        }

        // Back from an alt-tab, but its window gives no picture: its screen then.
        if self.recorder.video.window_stuck.swap(false, Ordering::Relaxed) {
            if let Some(g) = &self.game {
                crate::paths::log(format!("{}: no picture from its window, using its screen while it fills it", g.name));
                self.window_capture_failed = Some(g.pid);
            }
        }
        let r = &self.settings.recording;
        let game_allowed = self.game.as_ref().map(|g| self.settings.game(&g.name).record).unwrap_or(false);
        // The full recording that recording was turned on for is over.
        if self.for_session.is_some() && self.recorder.session_running().is_none() && !self.recorder.session_starting() {
            self.paused = self.for_session.take().unwrap_or(false);
            self.manual = false;
        }
        if game_allowed || !self.manual {
            self.desktop_by_hand = false;
        }
        let desktop = r.record_desktop || self.desktop_by_hand;
        let by_hand = self.manual || self.recorder.session_running().is_some();
        let want = !self.paused && wants_recording(r.enabled, by_hand, game_allowed, desktop);
        // What to record. With "Just the game" it's the game's own window and
        // nothing else: no fallback to the whole screen while its window
        // isn't up yet (Luma waits for it instead).
        let source: Option<Source> = match (&self.game, r.capture) {
            (Some(g), CaptureMode::GameWindow) if game_allowed => g.window.and_then(|h| {
                // Minimized (alt-tabbed out of a full-screen game like Valorant):
                // the game draws nothing, so a capture started now gets no
                // frames and fails. Keep what's recording, or wait for the game.
                if !win::is_visible(h) {
                    return if self.recorder.is_recording() { self.recorder.state().source } else { None };
                }
                // Some exclusive-full-screen games can't be captured by window: when
                // that failed and the game fills its screen, that screen is just the game.
                Some(if self.window_capture_failed == Some(g.pid) && win::covers_monitor(h) {
                    Source::MonitorOf(h)
                } else {
                    Source::Window(h)
                })
            }),
            // "Whole monitor": the monitor the game is on, by the monitor itself,
            // not the game's window. The game swapping windows or briefly having
            // none (loading screens, Roblox between places) used to look like a
            // new source and restart recording: the sound devices reopened, the
            // replay emptied and a full recording ended.
            (Some(g), _) if game_allowed => {
                if let Some(h) = g.window {
                    self.game_monitor = Some((g.pid, win::monitor_of(h)));
                }
                match self.game_monitor {
                    Some((pid, m)) if pid == g.pid => Some(Source::Monitor(m)),
                    _ => Some(Source::PrimaryMonitor),
                }
            }
            _ if !desktop => None,
            _ => Some(
                crate::capture::d3d::monitors()
                    .into_iter()
                    .find(|(_, name, _)| !r.monitor.is_empty() && name == &r.monitor)
                    .map(|(h, _, _)| Source::Monitor(h))
                    .unwrap_or(Source::PrimaryMonitor),
            ),
        };
        // The game is away (alt-tabbed out and minimized, between windows, or
        // closed): the buffer is kept as it is, and goes on when the game is
        // back, however long that takes; closed, for up to `hold`. Not under a
        // full recording: that has to carry on (and `hold` is short then).
        let full = self.recorder.session_running().is_some() || self.recorder.session_starting();
        let away = game_allowed
            && !full
            && !self.game.as_ref().is_some_and(|g| {
                g.window.is_some_and(|h| match r.capture {
                    // (One that's recorded by its screen: only while it fills it.)
                    CaptureMode::GameWindow => win::is_visible(h) && (self.window_capture_failed != Some(g.pid) || win::covers_monitor(h)),
                    _ => win::window_alive(h),
                })
            });
        let gone = away && !self.game.as_ref().and_then(|g| g.window).is_some_and(win::window_alive);
        let over = gone && self.away_since.get_or_insert_with(Instant::now).elapsed() >= hold;
        if !gone {
            self.away_since = None;
        }
        let recording = self.recorder.is_recording();
        // (A closed game's screen isn't recorded; nor is anything once it's been away too long.)
        let want = want && !(away && (over || (self.detected.closed && !recording)));
        let waiting = want && away && recording;
        self.recorder.hold(waiting);
        if waiting {
            // On hold.
        } else if let (true, Some(source)) = (want, source) {
            let was = self.recorder.is_recording();
            // Enough for a clip and for an auto-clip's "seconds before".
            let a = &self.settings.autoclip;
            let keep = self.clip_len().max(a.before_secs + a.after_secs + 10);
            let game_name = if game_allowed { self.game_name() } else { String::new() };
            self.recorder.start(&StartConfig {
                rec: r.clone(),
                audio: self.settings.audio.clone(),
                source,
                game: game_name,
                has_mic: self.settings.app.has_mic,
                game_pid: self.game.as_ref().filter(|_| game_allowed).map(|g| g.pid),
                keep_secs: keep,
            });
            if !was && self.recorder.is_recording() {
                if self.settings.overlay.show_recording_start && game_allowed {
                    self.overlay.toast("Luma is recording", format!("{} to save a clip", self.settings.hotkeys.save_clip.label()));
                }
            }
        } else if self.recorder.is_recording() && !(want && source.is_none() && self.recorder.session_running().is_some()) {
            // Not wanted, or the game's window stayed away (a new one is picked up next time).
            self.recorder.stop();
        }

        if let Some(plan) = self.autoclip.poll(&self.settings.autoclip) {
            let label = plan.events.iter().map(|e| e.1.clone()).collect::<Vec<_>>().join(", ");
            if self.settings.game(&plan.game).autoclip {
                let title = if self.settings.autoclip.title_from_events { plan.events.last().map(|e| e.1.clone()).unwrap_or_default() } else { String::new() };
                let notice = self.recorder.is_recording().then(|| {
                    self.play(Alert::AutoClip);
                    self.overlay.clip("Clip Saved", format!("{label} · auto-clip"), duration((plan.before as f64).min(self.recorder.buffered_secs())))
                });
                self.recorder.save_clip(
                    self.clips_dir(),
                    ClipRequest {
                        game: plan.game,
                        before: plan.before,
                        after: 0,
                        trigger: plan.trigger,
                        events: plan.events,
                        name_pattern: self.settings.storage.file_name.clone(),
                        title,
                        notice,
                    },
                );
                crate::paths::log(format!("auto-clip: {label}"));
            }
        }
        if let Some(msg) = crate::events::vision::LAST_TEACH.lock().take() {
            self.overlay.toast("Luma", msg.clone());
            self.notify(msg, true, cx);
        }
        // Every 3 seconds while the window is open, in the background: clips
        // added to or removed from the clips folder (rescanned only when
        // something changed), and the Medal app's clips when Medal's library
        // changed. Not in the tray: nobody's looking, and what reads the list
        // there checks first (the window opening, the tray popover, the
        // storage limit). Luma's own new clips are added as they're saved.
        if !self.in_tray && self.ticks % 3 == 0 {
            self.refresh_clips(cx);
        }
        // Luma clips (new ones and edits) are pushed to Medal on startup,
        // window show, clip save, settings change, and Medal DB stamp change.
        self.watch_mic();
        // No room left would cost all of a full recording, not just its end:
        // it's finished while there still is some.
        if self.recorder.session_running().is_some() && crate::system::free_space(self.settings.clips_dir()).is_some_and(|free| free < 500_000_000) {
            crate::paths::log("disk almost full: ending the full recording");
            self.recorder.end_session();
            self.play(Alert::DiskFull);
            self.ended_for_space = true;
        }
        // Low disk space (checked every minute, warned at most every 10 minutes).
        if self.ticks % 60 == 1 {
            if let Some(free) = crate::system::free_space(self.settings.clips_dir()) {
                let warned_recently = self.last_disk_warning.map(|t| t.elapsed() < Duration::from_secs(600)).unwrap_or(false);
                if free < 2_000_000_000 && !warned_recently {
                    self.last_disk_warning = Some(Instant::now());
                    self.play(Alert::DiskFull);
                    self.overlay.toast("Disk almost full", format!("{} free where clips are saved", crate::library::human_size(free)));
                }
            }
        }
        // Memory use in luma.log once a minute while recording or when it shifts
        // noticeably (≥20 MB), so idle tray time doesn't keep waking the disk.
        if self.ticks % 60 == 30 {
            let mb = crate::system::process_memory().map(|(p, _)| p / 1_000_000);
            let shifted = self.last_logged_mem_mb.is_none_or(|prev| mb.is_none_or(|cur| cur.abs_diff(prev) >= 20));
            if self.recorder.is_recording() || shifted {
                crate::paths::log(self.memory_report());
                self.last_logged_mem_mb = mb;
            }
        }
        // The Medal page checks every 3 seconds whether what it shows is
        // older than its cache time (3 minutes); only then does it ask Medal.
        if self.page == Page::Medal && !self.in_tray && self.ticks % 3 == 0 {
            self.medal.refresh_shown(cx);
        }
        // In the tray for hours: keep memory from creeping up.
        if self.in_tray && self.ticks % 1800 == 900 {
            self.tray_upkeep();
        }
        // A few minutes away from the Medal page (or in the tray): its data
        // is let go (saved to disk first, read back when it's shown again).
        if self.ticks % 5 == 2 {
            self.medal.unload_if_away(self.page != Page::Medal || self.in_tray);
        }
        // What the Medal page fetched goes to disk once a minute (if it changed).
        if self.ticks % 60 == 45 {
            self.medal.save_disk_cache();
        }
        // New Medal notifications (checked every 3 minutes).
        if self.ticks % 180 == 90 && self.medal.signed_in() {
            self.medal.refresh_notifications(cx);
        }
        let unread = self.medal.unread();
        if unread > self.last_unread {
            if self.settings.app.notification_popups {
                if let Some(t) = &self.tray {
                    t.notify("Medal", &format!("{unread} new notification{}", if unread == 1 { "" } else { "s" }));
                }
            }
            self.play(Alert::Notification);
        }
        self.last_unread = unread;
        // Finished uploads.
        let mut changed_any = false;
        for u in &self.uploads {
            if !u.done && u.progress.load(Ordering::Relaxed) >= 1000 {
                changed_any = true;
            }
        }
        if !self.in_tray && (changed_any || self.recorder.is_recording() || self.editor.is_some() || (self.page == Page::Medal && self.medal.is_waiting())) {
            cx.notify();
        }
        if let Some((_, _, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
                if self.undo_toast {
                    self.finish_deletes(cx);
                }
                cx.notify();
            }
        }
    }

    fn maybe_inject(&mut self, g: &RunningGame) {
        self.inject_note = None;
        if !self.settings.overlay.injected_overlay {
            return;
        }
        if let Some(why) = overlay::inject_blocked(g, &self.settings.overlay.inject_allow) {
            self.inject_note = Some(why);
            return;
        }
        let (game, allow, started) = (g.clone(), self.settings.overlay.inject_allow.clone(), win::started(g.pid));
        // Give the game a few seconds to create its window and renderer.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            // Still that game, and still allowed (an anti-cheat may have started since)?
            if started.is_none() || win::started(game.pid) != started {
                return;
            }
            if let Some(why) = overlay::inject_blocked(&game, &allow) {
                crate::paths::log(format!("in-game overlay: not loaded, {why}"));
                return;
            }
            if let Err(e) = overlay::inject(game.pid) {
                crate::paths::log(format!("in-game overlay: {e:#}"));
            }
        });
        self.inject_note = Some(format!("In-game overlay loaded into {}", g.exe));
    }

    /// Recording, turned on with a hotkey: the game, or with none open the desktop.
    fn turn_on_by_hand(&mut self, cx: &mut Context<Self>) {
        self.manual = true;
        self.paused = false;
        self.desktop_by_hand = !self.game.as_ref().is_some_and(|g| self.settings.game(&g.name).record);
        self.tick(cx);
    }

    fn on_action(&mut self, a: Action, cx: &mut Context<Self>) {
        match a {
            Action::SaveClip => self.save_clip("hotkey", self.clip_len(), cx),
            Action::Bookmark => {
                // Keeps recording for the auto-clip "seconds after" so the clip includes what happens next.
                if self.recorder.is_recording() {
                    self.play(Alert::Bookmark);
                    // Where in the recording: the full recording's time, or the replay buffer's.
                    let at = self.recorder.session_running().or_else(|| self.recorder.state().started_at.map(|t| t.elapsed()));
                    self.overlay.pill(match at {
                        Some(d) => format!("Bookmarked {}", hms(d.as_secs())),
                        None => "Bookmarked".into(),
                    });
                    let req = self.request("bookmark", self.clip_len(), self.settings.autoclip.after_secs);
                    self.recorder.save_clip(self.clips_dir(), req);
                }
            }
            Action::Screenshot => {
                self.recorder.screenshot(self.clips_dir(), self.game_name(), self.settings.storage.file_name.clone());
            }
            Action::ToggleSession => {
                if !self.recorder.is_recording() {
                    // Already on by hand, it stays on after.
                    let was_paused = (!self.manual).then_some(self.paused);
                    self.turn_on_by_hand(cx);
                    self.for_session = was_paused;
                }
                let req = self.request("session", 0, 0);
                let was_starting = self.recorder.session_starting();
                let started = self.recorder.toggle_session(self.clips_dir(), req);
                if started {
                    // The start sound and notice come when it really starts
                    // (RecorderEvent::SessionStarted); "Starting…" meanwhile.
                } else if was_starting {
                    self.overlay.toast("Full recording cancelled", "Stopped before it started");
                } else {
                    self.play(Alert::SessionStop);
                    // (Its notice comes when it's saved, usually at once.)
                    self.session_sounded = true;
                }
                cx.notify();
            }
            Action::ToggleRecording => {
                self.for_session = None;
                if self.recorder.is_recording() {
                    self.paused = true;
                    self.manual = false;
                    self.recorder.stop();
                    self.overlay.toast("Recording paused", "Press the hotkey again to resume");
                } else {
                    self.turn_on_by_hand(cx);
                    self.overlay.toast("Recording", "Replay buffer is running");
                }
                cx.notify();
            }
            Action::Teach => {
                crate::events::vision::TEACH.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn save_clip(&mut self, trigger: &str, seconds: u32, cx: &mut Context<Self>) {
        if !self.recorder.is_recording() {
            // From a hotkey or by voice while playing, Luma's own window isn't
            // in sight: say it over the game too, or nothing seems to happen.
            if matches!(trigger, "hotkey" | "voice") && (self.in_tray || self.game.is_some()) {
                self.overlay.pill("Not recording, no clip saved");
            }
            self.notify("Not recording right now", false, cx);
            return;
        }
        let mut req = self.request(trigger, seconds, 0);
        // Said at once: what's in the clip is settled the moment it's asked for.
        self.play(Alert::ClipSaved);
        let game = if req.game.is_empty() { "Desktop".to_string() } else { req.game.clone() };
        req.notice = Some(self.overlay.clip("Clip Saved", game, duration((seconds as f64).min(self.recorder.buffered_secs()))));
        self.recorder.save_clip(self.clips_dir(), req);
    }

    pub fn toggle_session(&mut self, cx: &mut Context<Self>) {
        self.on_action(Action::ToggleSession, cx);
    }

    fn on_recorder(&mut self, ev: RecorderEvent, cx: &mut Context<Self>) {
        match ev {
            RecorderEvent::ClipSaved { path, request } => {
                let info = crate::media::info(&path).ok();
                let clip = Clip {
                    size_bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    path: path.clone(),
                    game: if request.game.is_empty() { "Desktop".into() } else { request.game.clone() },
                    created: crate::paths::unix_now(),
                    duration: info.as_ref().map(|i| i.duration).unwrap_or(0.0),
                    width: info.as_ref().map(|i| i.width).unwrap_or(0),
                    height: info.as_ref().map(|i| i.height).unwrap_or(0),
                    trigger: request.trigger.clone(),
                    events: request.events.clone(),
                    title: request.title.clone(),
                    ..Default::default()
                };
                let secs = clip.duration;
                if self.game.as_ref().is_some_and(|g| g.name == clip.game) {
                    self.game_clips += 1;
                    self.update_discord();
                }
                self.library.add(clip);
                let auto = !matches!(request.trigger.as_str(), "hotkey" | "bookmark" | "session" | "voice" | "test");
                let no_space = request.trigger == "session" && std::mem::take(&mut self.ended_for_space);
                let what = match request.trigger.as_str() {
                    "bookmark" => "Bookmark saved",
                    "session" if no_space => "Disk almost full",
                    _ => "Clip Saved",
                };
                let game = if request.game.is_empty() { "Desktop".to_string() } else { request.game.clone() };
                let detail = if no_space {
                    "Recording stopped and saved".to_string()
                } else if auto {
                    format!("{} · auto-clip", request.events.iter().map(|e| e.1.clone()).collect::<Vec<_>>().join(", "))
                } else if !request.title.is_empty() {
                    request.title.clone()
                } else if request.trigger == "session" {
                    format!("{game} · full recording")
                } else {
                    game
                };
                let sounded = request.notice.is_some() || (request.trigger == "session" && std::mem::take(&mut self.session_sounded));
                let id = match request.notice {
                    // Up since it was asked for: it only gets its picture.
                    Some(id) => id,
                    None => self.overlay.clip(what, detail, duration(secs)),
                };
                // The notice shows a placeholder until the thumbnail is made.
                let overlay = self.overlay.clone();
                let thumb_of = path.clone();
                std::thread::spawn(move || {
                    crate::capture::mf::init_thread();
                    if let Ok(t) = crate::media::thumbnail(&thumb_of, false) {
                        overlay.thumb(id, t);
                    }
                });
                if !sounded {
                    self.play(match request.trigger.as_str() {
                        "bookmark" => Alert::ClipSaved,
                        "session" => Alert::SessionStop,
                        _ if auto => Alert::AutoClip,
                        _ => Alert::ClipSaved,
                    });
                }
                let up = match self.settings.upload.auto_upload {
                    AutoUpload::Off => false,
                    AutoUpload::All => request.trigger != "session",
                    AutoUpload::AutoClipsOnly => auto,
                };
                if up && self.medal.signed_in() {
                    self.upload(path, cx);
                }
                self.push_to_medal(cx);
                self.enforce_storage_limit(cx);
                cx.notify();
            }
            RecorderEvent::ScreenshotSaved(path) => {
                self.library.add(Clip {
                    size_bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    path,
                    game: if self.game_name().is_empty() { "Desktop".into() } else { self.game_name() },
                    created: crate::paths::unix_now(),
                    screenshot: true,
                    trigger: "screenshot".into(),
                    ..Default::default()
                });
                self.overlay.toast("Screenshot saved", self.game_name());
                self.play(Alert::Screenshot);
                cx.notify();
            }
            RecorderEvent::Error(e) => {
                // The same capture failure again for this game: say it once, not
                // at every retry (the retries carry on quietly).
                let pid = self.game.as_ref().map(|g| g.pid);
                if e.contains("no frames") && pid.is_some() && self.no_frames_told == pid {
                    return;
                }
                if e.contains("no frames") {
                    self.no_frames_told = pid;
                }
                // Capturing the game's window didn't work (some exclusive-full-screen
                // games): if it fills its screen, record that screen instead (next tick).
                // Only actual capture failures count — a failed screenshot, clip save,
                // or full recording must not disable recording for a windowed game.
                if e.starts_with("Recording stopped:") {
                    if let (Some(Source::Window(_)), Some(g)) = (self.recorder.state().source, self.game.as_ref()) {
                        if self.window_capture_failed != Some(g.pid) {
                            crate::paths::log(format!("{}: window capture failed ({e}); using its screen if it's full screen", g.name));
                            self.window_capture_failed = Some(g.pid);
                        }
                    }
                }
                self.overlay.toast("Luma", e.clone());
                self.notify(e, false, cx);
            }
            RecorderEvent::SessionStarted => {
                // The full recording's file has really started (sound devices awake).
                self.session_sounded = false;
                self.play(Alert::SessionStart);
                self.overlay.toast("Full recording started", format!("{} to stop", self.settings.hotkeys.toggle_session.label()));
                cx.notify();
            }
            RecorderEvent::Started | RecorderEvent::Stopped => cx.notify(),
        }
    }

    /// "Share to Medal" from the clip: for a trimmed clip, first asks
    /// whether to upload the trim or the full clip (see `clips::trim_choice`).
    pub fn share_to_medal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let trimmed = self.library.clips.iter().find(|c| c.path == path).and_then(|c| c.trimmed_parts()).is_some();
        if trimmed {
            self.trim_choice = Some(path);
        } else {
            self.upload(path, cx);
        }
        cx.notify();
    }

    /// Uploads only the clip's trim: makes the trim the clip (see
    /// `apply_trim`), then uploads it.
    pub fn upload_trim(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.apply_trim(path, true, cx);
    }

    /// "Save trim": makes the trimmed file and puts it in place of the
    /// clip's file (the full one goes to the Recycle Bin), so from then on
    /// only the trim is kept. With `then_upload`, uploads it after.
    pub fn apply_trim(&mut self, path: PathBuf, then_upload: bool, cx: &mut Context<Self>) {
        if self.uploads.iter().any(|u| u.path == path && !u.done) {
            return;
        }
        let Some(clip) = self.library.clips.iter().find(|c| c.path == path).cloned() else { return };
        let Some(keep) = clip.trimmed_parts() else {
            if then_upload {
                self.upload(path, cx);
            }
            return;
        };
        if self.exports.iter().any(|e| e.is_of(&path)) {
            return self.notify("This clip is being exported. Save the trim once that's done.", false, cx);
        }
        // Nothing may hold the file open while it's replaced.
        self.release_file(&path);
        let progress = Arc::new(AtomicU32::new(0));
        self.uploads.push(Upload { path: path.clone(), progress: progress.clone(), error: None, done: false, trimming: true });
        // Ends in ".part.mp4" so the clips-folder scan leaves it alone.
        let out = path.with_extension("trim.part.mp4");
        let job = crate::media::ExportJob { input: path.clone(), output: out.clone(), keep: keep.clone(), volumes: Vec::new(), height: 0, bitrate_kbps: self.settings.recording.bitrate_mbps * 1000, captions: None };
        let created = clip.created;
        spawn_job(
            cx,
            move || {
                let cancel = AtomicBool::new(false);
                crate::media::export(&job, &progress, &cancel)?;
                editor::keep_file_date(&out, created);
                // The full clip to the Recycle Bin, the trim in its place.
                if !crate::library::recycle(&job.input) {
                    let _ = std::fs::remove_file(&out);
                    anyhow::bail!("the full clip is in use, so it couldn't be replaced");
                }
                // (A virus scanner can hold on to a new file for a moment.)
                let mut moved = std::fs::rename(&out, &job.input);
                for _ in 0..20 {
                    if moved.is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    moved = std::fs::rename(&out, &job.input);
                }
                moved.map_err(|e| anyhow::anyhow!("couldn't put the trimmed clip in place ({e}); it's saved as {}", out.display()))?;
                let info = crate::media::info(&job.input)?;
                let size = std::fs::metadata(&job.input).map(|m| m.len()).unwrap_or(0);
                if crate::medal_local::installed() {
                    if let Err(e) = crate::medal_local::set_trimmed(&job.input, &keep, info.duration, size) {
                        crate::paths::log(format!("trim in Medal's library: {e:#}"));
                    }
                }
                anyhow::Ok((info, size, keep))
            },
            move |this, r, cx| {
                this.uploads.retain(|u| !(u.path == path && u.trimming));
                match r {
                    Ok((info, size, keep)) => {
                        if let Some(c) = this.library.get_mut(&path) {
                            c.duration = info.duration;
                            c.width = info.width;
                            c.height = info.height;
                            c.size_bytes = size;
                            c.trim = None;
                            c.cuts.clear();
                            c.events = c.events.iter().filter_map(|(t, n)| crate::library::remap_time(*t, &keep).map(|t| (t, n.clone()))).collect();
                            c.captions = c.captions.as_ref().map(|x| x.trimmed(&keep));
                            // Medal's picture was of the full clip.
                            c.thumb = None;
                        }
                        this.library.save();
                        let _ = std::fs::remove_file(crate::media::thumb_path(&path));
                        images::forget_thumb(&path, cx);
                        if then_upload {
                            this.upload(path.clone(), cx);
                        } else {
                            this.notify("Trim saved. The full clip is in the Recycle Bin.", true, cx);
                        }
                    }
                    Err(e) => {
                        crate::paths::log(format!("saving a trim: {e:#}"));
                        this.uploads.push(Upload { path: path.clone(), progress: Arc::default(), error: Some(format!("{e:#}")), done: true, trimming: false });
                        this.notify(format!("Couldn't trim the clip: {e:#}"), false, cx);
                    }
                }
                cx.notify();
            },
        );
        self.watch_uploads(cx);
        cx.notify();
    }

    /// Redraws a few times a second while an upload or trim runs, so its
    /// progress bar fills smoothly. Stops when none is left.
    fn watch_uploads(&mut self, cx: &mut Context<Self>) {
        if self.upload_ticker {
            return;
        }
        self.upload_ticker = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let more = this
                .update(cx, |this, cx| {
                    let running = this.uploads.iter().any(|u| !u.done);
                    if running && !this.in_tray {
                        cx.notify();
                    }
                    this.upload_ticker = running;
                    running
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }

    /// Closes every player that has `path` open (popout, previews, editor),
    /// so the file can be replaced.
    fn release_file(&mut self, path: &std::path::Path) {
        if self.popout_player.as_deref() == Some(path) {
            self.popout_player = None;
        }
        self.editor_parked.take_if(|r| r.path == path);
        if self.editor.as_ref().is_some_and(|e| e.clip.path == path && e.watch.is_none()) {
            self.editor = None;
            if self.page == Page::Editor {
                self.page = Page::Clips;
            }
        }
        self.hover_preview = None;
        self.hero_preview = None;
    }

    pub fn upload(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.uploads.iter().any(|u| u.path == path && !u.done) {
            return;
        }
        let Some(clip) = self.library.clips.iter().find(|c| c.path == path).cloned() else { return };
        let progress = Arc::new(AtomicU32::new(0));
        self.uploads.push(Upload { path: path.clone(), progress: progress.clone(), error: None, done: false, trimming: false });
        self.watch_uploads(cx);
        let client = self.medal.client.clone();
        let privacy = self.settings.upload.privacy.clone();
        let public = privacy == "public";
        let copy_link = self.settings.upload.auto_copy_links;
        let comments = self.settings.upload.comments.clone();
        spawn_job(
            cx,
            move || {
                let c = crate::medal::Client::snapshot(&client);
                let thumb = crate::media::thumb_path(&clip.path);
                let req = crate::medal::UploadClip {
                    path: clip.path.clone(),
                    title: clip.display_title(),
                    category_id: crate::medal_local::category_id(&clip.game).unwrap_or_default(),
                    duration: clip.duration,
                    privacy,
                    comments,
                    auto: !matches!(clip.trigger.as_str(), "hotkey" | "bookmark" | "voice" | ""),
                    thumbnail: thumb.exists().then_some(thumb),
                    tagged: crate::library::Tagged::ids(&clip.tagged),
                };
                c.upload(&req, progress)
            },
            move |this, r: anyhow::Result<medal::Content>, cx| {
                if let Some(u) = this.uploads.iter_mut().find(|u| u.path == path && !u.done) {
                    u.done = true;
                    match &r {
                        Ok(_) => {}
                        Err(e) => u.error = Some(format!("{e:#}")),
                    }
                }
                match r {
                    Ok(content) => {
                        if let Some(c) = this.library.get_mut(&path) {
                            c.medal_id = Some(content.id.clone());
                            c.medal_url = Some(content.url.clone());
                            c.medal_public = public;
                        }
                        this.library.save();
                        this.link_medal_uploads(cx);
                        let what = if public { "Posted to your Medal profile" } else { "Medal share link ready" };
                        if copy_link {
                            if crate::win::copy_text_to_clipboard(&content.url) {
                                this.notify(format!("{what} — link copied"), true, cx);
                                this.overlay.toast("Share link copied", content.url.clone());
                            } else {
                                this.notify(format!("{what}, but the link couldn't be copied"), false, cx);
                            }
                        } else {
                            this.notify(what, true, cx);
                        }
                    }
                    Err(e) => this.notify(format!("Upload failed: {e:#}"), false, cx),
                }
            },
        );
    }

    /// Points the Medal app's row for each uploaded clip at its upload, so
    /// Medal shows the clip once (with its file) instead of twice.
    pub fn link_medal_uploads(&mut self, cx: &mut Context<Self>) {
        if !crate::medal_local::installed() {
            return;
        }
        let ups: Vec<(PathBuf, String)> = self.library.clips.iter().filter_map(|c| c.medal_id.clone().map(|id| (c.path.clone(), id))).collect();
        if ups.is_empty() {
            return;
        }
        spawn_job(cx, move || crate::medal_local::link_uploads(&ups), |_, r, _| match r {
            Ok(0) => {}
            Ok(n) => crate::paths::log(format!("linked {n} uploaded clip(s) in Medal's library")),
            Err(e) => crate::paths::log(format!("linking uploads in Medal's library: {e:#}")),
        });
    }

    /// Renames a clip in Luma, in the Medal app's library, and on Medal if
    /// it's uploaded. Empty = back to the automatic name.
    pub fn rename_clip(&mut self, path: PathBuf, text: String, cx: &mut Context<Self>) {
        let Some(c) = self.library.get_mut(&path) else { return };
        c.title = text;
        c.title_from_medal = false;
        let title = c.display_title();
        let id = c.medal_id.clone();
        self.library.save();
        if crate::medal_local::installed() {
            let (p, id) = (path.clone(), id.clone());
            spawn_job(cx, move || crate::medal_local::set_title(&p, id.as_deref(), &title), |_, r, _| {
                if let Err(e) = r {
                    crate::paths::log(format!("renaming in Medal's library: {e:#}"));
                }
            });
        }
        if let Some(id) = id {
            let title = self.library.clips.iter().find(|c| c.path == path).map(|c| c.display_title()).unwrap_or_default();
            let client = self.medal.client.clone();
            spawn_job(cx, move || crate::medal::Client::snapshot(&client).update_content(&id, Some(&title), None), |this, r, cx| {
                if let Err(e) = r {
                    this.notify(format!("Renamed here, but not on Medal: {e:#}"), false, cx);
                }
            });
        }
        cx.notify();
    }

    /// Deletes a clip's upload from Medal. The file stays; the share link stops working.
    pub fn remove_from_medal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(id) = self.library.clips.iter().find(|c| c.path == path).and_then(|c| c.medal_id.clone()) else { return };
        let client = self.medal.client.clone();
        spawn_job(
            cx,
            move || {
                crate::medal::Client::snapshot(&client).delete_content(&id)?;
                if crate::medal_local::installed() {
                    if let Err(e) = crate::medal_local::unlink_upload(&id) {
                        crate::paths::log(format!("unlinking upload in Medal's library: {e:#}"));
                    }
                }
                anyhow::Ok(())
            },
            move |this, r, cx| match r {
                Ok(()) => {
                    if let Some(c) = this.library.get_mut(&path) {
                        c.medal_id = None;
                        c.medal_url = None;
                        c.medal_public = false;
                    }
                    this.uploads.retain(|u| u.path != path);
                    this.library.save();
                    this.notify("Removed from Medal (the clip is still here)", true, cx);
                }
                Err(e) => this.notify(format!("Couldn't remove it from Medal: {e:#}"), false, cx),
            },
        );
        cx.notify();
    }

    /// Puts an uploaded clip on your Medal profile, or takes it off (it keeps
    /// its share link either way), like Medal's "Show on profile".
    pub fn set_on_profile(&mut self, path: PathBuf, on: bool, cx: &mut Context<Self>) {
        let Some(id) = self.library.clips.iter().find(|c| c.path == path).and_then(|c| c.medal_id.clone()) else { return };
        // Show it straight away; put it back if Medal says no.
        if let Some(c) = self.library.get_mut(&path) {
            c.medal_public = on;
        }
        self.library.save();
        let client = self.medal.client.clone();
        spawn_job(cx, move || crate::medal::Client::snapshot(&client).set_on_profile(&id, on), move |this, r, cx| match r {
            Ok(()) => this.notify(if on { "Posted to your Medal profile" } else { "Taken off your profile (the link still works)" }, true, cx),
            Err(e) => {
                if let Some(c) = this.library.get_mut(&path) {
                    c.medal_public = !on;
                }
                this.library.save();
                this.notify(format!("Couldn't change it on Medal: {e:#}"), false, cx);
            }
        });
        cx.notify();
    }

    /// Sets who is tagged in a clip: in Luma, in the Medal app's library, and
    /// on Medal if it's uploaded. `tagged` is the whole new list.
    pub fn set_tagged(&mut self, path: PathBuf, tagged: Vec<crate::library::Tagged>, cx: &mut Context<Self>) {
        let Some(c) = self.library.get_mut(&path) else { return };
        if crate::library::Tagged::ids(&c.tagged) == crate::library::Tagged::ids(&tagged) {
            c.tagged = tagged;
            return;
        }
        let before = std::mem::replace(&mut c.tagged, tagged);
        let ids = crate::library::Tagged::ids(&c.tagged);
        let before_ids = crate::library::Tagged::ids(&before);
        let id = c.medal_id.clone();
        let list = c.tagged.clone();
        self.library.save();
        if crate::medal_local::installed() {
            let (p, id) = (path.clone(), id.clone());
            spawn_job(cx, move || crate::medal_local::set_tagged(&p, id.as_deref(), &list), |this, r, cx| {
                if let Err(e) = r {
                    crate::paths::log(format!("tagging in Medal's library: {e:#}"));
                    this.notify(format!("Couldn't save the tags in the Medal app: {e:#}"), false, cx);
                }
            });
        }
        if let Some(id) = id {
            let client = self.medal.client.clone();
            spawn_job(cx, move || crate::medal::Client::snapshot(&client).set_tagged(&id, &before_ids, &ids), move |this, r, cx| {
                if let Err(e) = r {
                    crate::paths::log(format!("tagging on Medal: {e:#}"));
                    // Put the old tags back, so Luma shows what Medal has.
                    if let Some(c) = this.library.get_mut(&path) {
                        c.tagged = before;
                    }
                    this.library.save();
                    this.notify(format!("Couldn't change the tags on Medal: {e:#}"), false, cx);
                }
            });
        }
        cx.notify();
    }

    /// Gets an uploaded clip's tags from Medal (they may have been changed on
    /// medal.tv), once per clip each time Luma runs.
    pub fn refresh_tags(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(id) = self.library.clips.iter().find(|c| c.path == path).and_then(|c| c.medal_id.clone()) else { return };
        if !self.medal.signed_in() || !self.tags_fetched.insert(path.to_path_buf()) {
            return;
        }
        let client = self.medal.client.clone();
        let path = path.to_path_buf();
        spawn_job(cx, move || crate::medal::Client::snapshot(&client).content(&id), move |this, r, cx| match r {
            Ok(content) => {
                let Some(fresh) = content.tagged else { return };
                let Some(c) = this.library.get_mut(&path) else { return };
                if crate::library::Tagged::ids(&fresh) != crate::library::Tagged::ids(&c.tagged) {
                    c.tagged = crate::library::Tagged::merge_names(fresh, &c.tagged);
                    this.library.save();
                    this.fill_tag_names(&path, cx);
                    cx.notify();
                }
            }
            Err(e) => {
                crate::paths::log(format!("reading tags from Medal: {e:#}"));
                this.tags_fetched.remove(&path);
            }
        });
    }

    /// Looks up the names and pictures of tagged people Luma knows only by id.
    pub fn fill_tag_names(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(c) = self.library.clips.iter().find(|c| c.path == path) else { return };
        let missing: Vec<String> = c.tagged.iter().filter(|t| t.name.is_empty()).map(|t| t.id.clone()).collect();
        if missing.is_empty() || !self.medal.signed_in() {
            return;
        }
        // Friends first: no request needed for them.
        let friends = self.medal.friend_list();
        let client = self.medal.client.clone();
        let path = path.to_path_buf();
        spawn_job(
            cx,
            move || {
                let c = crate::medal::Client::snapshot(&client);
                let found: Vec<crate::library::Tagged> = missing
                    .iter()
                    .filter_map(|id| {
                        let u = friends.iter().find(|f| &f.id == id).cloned().or_else(|| c.user(id).ok())?;
                        Some(crate::library::Tagged::from(&u))
                    })
                    .collect();
                anyhow::Ok(found)
            },
            move |this, r, cx| {
                let Ok(found) = r else { return };
                let Some(c) = this.library.get_mut(&path) else { return };
                c.tagged = crate::library::Tagged::merge_names(std::mem::take(&mut c.tagged), &found);
                this.library.save();
                cx.notify();
            },
        );
    }

    /// Something else is opened from the tray: what was open before it doesn't
    /// come back over it with the window. (It's kept for the editor's tab.)
    fn dont_resume(&mut self) {
        if let Some(r) = self.editor_resume.take() {
            self.editor_parked = Some(r);
        }
    }

    pub fn open_editor(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.dont_resume();
        // Already open (say, playing in the popout): carry on from there.
        if self.editor.as_ref().map(|e| e.watch.is_none() && e.clip.path == path).unwrap_or(false) {
            // The editor keeps it now (and wants its whole sound).
            if self.popout_player.take().is_some() {
                if let Some(ed) = self.editor.as_ref() {
                    ed.load_full_audio();
                }
            }
            self.popout = None;
            self.page = Page::Editor;
            cx.notify();
            return;
        }
        let clip = self.library.clips.iter().find(|c| c.path == path).cloned();
        if let Some(clip) = clip {
            if clip.screenshot {
                crate::win::shell_open(&clip.path.to_string_lossy());
                return;
            }
            let mut ed = editor::Editor::open(clip, cx);
            // The one that was open here before, with its edits.
            if let Some(r) = self.editor_parked.take().filter(|r| r.path == path) {
                ed.restore(r, self.settings.clips.captions);
            }
            self.editor = Some(ed);
            self.popout_player = None;
            self.popout = None;
            self.page = Page::Editor;
            cx.notify();
        }
    }

    /// Plays a clip someone posted on Medal in the player, streamed from
    /// Medal (nothing downloaded), without the editing tools.
    pub fn open_watch(&mut self, c: crate::medal::Content, cx: &mut Context<Self>) {
        self.dont_resume();
        let ed = Self::stream_player(&c, &c.video_url, cx);
        self.editor = Some(ed);
        self.page = Page::Editor;
        cx.notify();
    }

    /// A player streaming a Medal clip from `url` (not shown yet: it opens the
    /// stream and gets its first picture and sound ready).
    pub fn stream_player(c: &crate::medal::Content, url: &str, cx: &mut Context<Self>) -> editor::Editor {
        let clip = crate::library::Clip {
            path: PathBuf::from(&c.id),
            title: if c.title.is_empty() { "Untitled".into() } else { c.title.clone() },
            game: c.game.clone(),
            duration: c.duration,
            ..Default::default()
        };
        let mut ed = editor::Editor::open_stream(clip, url.to_string(), c.duration, cx);
        ed.watch = Some(editor::Watch { author: c.author.clone(), author_id: c.author_id.clone(), views: c.views, url: c.url.clone() });
        ed
    }

    pub fn upload_state(&self, path: &std::path::Path) -> Option<&Upload> {
        self.uploads.iter().rev().find(|u| u.path == path)
    }

    /// The top bar: logo, page tabs, search, recording pill and the save buttons.
    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The recorder: one button, showing the game and how full the buffer
        // is. A click opens its menu, which saves a clip and has the rest.
        if clips::menu_fx_note("rec-menu", self.rec_menu, self.settings.app.animate()) {
            window.request_animation_frame();
        }
        let deck = self.recorder_button(f32::from(window.viewport_size().width), cx);
        // The active tab's highlight slides from tab to tab. Each tab's place
        // is measured as it's drawn; until it is, the active tab is lit by itself.
        let bounds = *self.tab_bounds.borrow();
        let active_ix = tab_index(self.page);
        let slide = match (bounds[active_ix], bounds[4]) {
            (Some((x, w)), Some((row_x, _))) => {
                let (pos, moving) = self.tab_slide.borrow_mut().aim((x - row_x, w));
                if moving {
                    window.request_animation_frame();
                }
                Some(pos)
            }
            _ => None,
        };
        let highlight = slide.map(|(x, w)| div().absolute().top_0().bottom_0().left(px(x)).w(px(w)).rounded(px(8.)).bg(rgb(PANEL_2)));
        // (Icons where there's room for them.)
        let icons_on = f32::from(window.viewport_size().width) >= 1120.;
        let tab = |id: &'static str, glyph: &'static str, label: &'static str, page: Page, active: bool, badge: Option<String>| {
            let cell = self.tab_bounds.clone();
            let ix = tab_index(page);
            let lit = active && slide.is_none();
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .child(gpui::canvas(
                        move |b, window, _| {
                            // Moved or resized (its icon came or went): draw the highlight again.
                            if cell.borrow_mut()[ix].replace((f32::from(b.origin.x), f32::from(b.size.width))) != Some((f32::from(b.origin.x), f32::from(b.size.width))) {
                                window.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    ).absolute().top_0().left_0().right_0().bottom_0())
                .when(lit, |d| d.bg(rgb(PANEL_2)))
                .when(active, |d| d.text_color(rgb(TEXT)))
                .when(!active, |d| d.text_color(rgb(MUTED)).hover(|s| s.text_color(rgb(TEXT))))
                .when(icons_on, |d| d.child(icons::icon(glyph, 16., rgb(if active { ACCENT } else { MUTED }))))
                .child(label)
                .children(badge.map(|b| {
                    div().px(px(6.)).rounded(px(999.)).bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)).text_size(px(11.)).font_weight(gpui::FontWeight::BOLD).child(b)
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.cancel_rebind();
                    this.page = page;
                    if page == Page::Editor {
                        this.unpark_editor(window, cx);
                        this.popout = None;
                    }
                    if page == Page::Medal {
                        this.medal.on_open(cx);
                    }
                    cx.notify();
                }))
        };
        let unread = self.medal.unread();
        // The Editor tab is there while a clip is being edited: one only
        // playing in the Clips page's popout (the same player) doesn't count.
        let editing = self.editor_parked.is_some() || (self.popout_player.is_none() && self.editor.as_ref().is_some_and(|e| e.watch.is_none()));

        // Small until it's clicked, then it opens out to type in; a click
        // anywhere else closes it up again.
        let typing = self.search.read(cx).focus_handle(cx).is_focused(window);
        let (width, moving) = search_width(typing, self.settings.app.animate());
        if moving {
            window.request_animation_frame();
        }
        let search = div()
            .id("search")
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.search.read(cx).focus_handle(cx).focus(window)))
            .when(typing, |d| d.on_mouse_down_out(cx.listener(|this, _, window, _| this.focus.focus(window))))
            .flex()
            .items_center()
            .gap(px(space::SM))
            .w(px(width))
            .min_w(px(100.))
            .flex_shrink()
            .h(px(36.))
            .px(px(space::MD))
            .rounded(px(radius::MD))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .child(icons::icon("search", 16., rgb(MUTED)))
            .child(div().flex_1().min_w(px(0.)).child(self.search.clone()));


        div()
            .h(px(HEADER_H))
            .flex_none()
            .flex()
            .items_center()
            .relative()
            .gap(px(20.))
            .pl(px(28.))
            // Room for the compact window buttons.
            .pr(px(3. * WINDOW_BUTTON_W + 20.))
            .border_b_1()
            .border_color(rgb(LINE))
            // Empty parts of the bar drag the window (and double-click maximizes).
            // It starts below the top edge so the window can still be resized there;
            // everything clickable on the bar blocks it (occlude). The drag layer itself
            // occludes too: otherwise the root view takes the click for keyboard focus,
            // and Windows never gets it to start the drag.
            .child(div().absolute().top(px(4.)).left_0().right_0().bottom_0().occlude().window_control_area(WindowControlArea::Drag))
            // The logo, or on the Medal page back and forward in its place.
            // Both get the same width, so the tabs after them never shift.
            .child(if self.page == Page::Medal && self.medal.signed_in() {
                let arrow = |id: &'static str, name: &'static str, on: bool| {
                    div()
                        .id(id)
                        .occlude()
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(99.))
                        .when(on, |d| d.cursor_pointer().hover(|s| s.bg(rgb(PANEL_2))))
                        .child(icons::icon(name, 18., rgb(if on { TEXT } else { BORDER_2 })))
                };
                div()
                    .w(px(LOGO_W))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(arrow("medal-back", "chevron-left", self.medal.can_back()).on_click(cx.listener(|this, _, _, cx| this.medal_back(cx))))
                    .child(arrow("medal-forward", "chevron-right", self.medal.can_forward()).on_click(cx.listener(|this, _, _, cx| this.medal_forward(cx))))
                    .into_any_element()
            } else {
                div()
                    .w(px(LOGO_W))
                    .flex_none()
                    .flex()
                    .items_center()
                    .text_size(px(19.))
                    .whitespace_nowrap()
                    .font_weight(gpui::FontWeight::EXTRA_BOLD)
                    .child(match (app_icon::picture(window, (26. * window.scale_factor()).round() as u32), theme::decor()) {
                        // Your own icon (Settings → App → Look) comes first.
                        (Some(picture), _) => div().size(px(26.)).flex_none().mr(px(8.)).child(gpui::img(picture).size_full()),
                        (None, theme::Decor::Dragons) => kit_badge(window).mr(px(8.)),
                        // The ring has room around it in its box: less gap.
                        (None, theme::Decor::None) => logo_mark(window).mr(px(5.)),
                    })
                    .child(wordmark(19., window))
                    .into_any_element()
            })
            .child(
                div()
                    .occlude()
                    // The tabs block clicks from reaching the window (which takes
                    // the focus from text boxes), so they take it themselves.
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| this.focus.focus(window)))
                    .relative()
                    .flex()
                    .gap(px(4.))
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child({
                        let cell = self.tab_bounds.clone();
                        gpui::canvas(move |b, _, _| cell.borrow_mut()[4] = Some((f32::from(b.origin.x), 0.)), |_, _, _, _| {}).absolute().top_0().left_0().right_0().bottom_0()
                    })
                    .children(highlight)
                    .child(tab("nav-clips", "film", "Clips", Page::Clips, self.page == Page::Clips, None))
                    // (A Medal clip plays in the Medal page's popout: no tab for it.)
                    .when(editing, |d| d.child(tab("nav-editor", "scissors", "Editor", Page::Editor, self.page == Page::Editor, None)))
                    .child(tab("nav-medal", "users", "Medal", Page::Medal, self.page == Page::Medal, (unread > 0).then(|| unread.to_string())))
                    .child(tab("nav-settings", "sliders", "Settings", Page::Settings, self.page == Page::Settings, None)),
            )
            .child(div().flex_1())
            // A downloaded update: one click installs it and restarts Luma.
            .when_some(if let UpdateState::Ready(v) = &self.update { Some(*v) } else { None }, |d, v| {
                d.child(
                    div()
                        .id("update-ready")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(36.))
                        .px(px(12.))
                        .rounded(px(10.))
                        .bg(rgba(0xff5a3c26))
                        .border_1()
                        .border_color(rgb(ACCENT))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xff5a3c40)))
                        .child(icons::icon("refresh", 15., rgb(ACCENT)))
                        .child(format!("Restart to update ({})", crate::updater::version_string(v)))
                        .tooltip(|_, cx| cx.new(|_| Tip("Installs the new Luma and opens it again".into())).into())
                        .on_click(cx.listener(|this, _, _, cx| this.restart_to_update(cx))),
                )
            })
            .child(search.occlude())
            .child(deck)
    }

    /// The recorder's button. Luma always holds the last moments of the game:
    /// the strip shows them as marks, the newest at the right, lighting up
    /// from there as the buffer fills. A click opens the recording menu.
    fn recorder_button(&self, window_w: f32, cx: &mut Context<Self>) -> gpui::Div {
        const MARKS: usize = 18;
        // How far open its menu is (0 to 1), fading in and out like the filters' menus.
        let (_, fx) = clips::menu_fx("rec-menu");
        let shown = if self.rec_menu { fx } else { 1. - fx };
        // A narrow window has no room for the strip.
        let strip = window_w >= 1040.;
        let st = self.recorder.state();
        let rec = self.recorder.is_recording();
        let session = self.recorder.session_running();
        let cap = (self.clip_len() as f64).max(1.);
        let have = if rec { self.recorder.buffered_secs().min(cap) } else { 0. };
        let what = if st.game.is_empty() { "Desktop".to_string() } else { st.game.clone() };
        let hold = rec && self.recorder.on_hold();
        let (name, state, live): (String, String, bool) = if rec && self.recorder.session_starting() {
            (what, "Starting".into(), true)
        } else if let (true, Some(d)) = (rec, session) {
            (what, format!("REC {}", duration(d.as_secs_f64())), true)
        } else if hold {
            // The game is away: what's in the buffer waits for it.
            (what, "On hold".into(), false)
        } else if rec {
            // Counts up while the buffer fills, then "Ready" once a full-length clip can be saved.
            (what, if have >= cap { "Ready".into() } else { duration(have.floor()) }, true)
        } else if self.paused {
            ("Paused".into(), String::new(), false)
        } else if !self.settings.recording.enabled {
            ("Recording off".into(), String::new(), false)
        } else {
            ("Waiting for a game".into(), String::new(), false)
        };
        let lit = ((have / cap) * MARKS as f64).round() as usize;
        let marks = (0..MARKS).map(|i| {
            let on = MARKS - i <= lit;
            // Brighter towards now; dim while the game is away.
            let glow = 0.45 + 0.55 * (i as f32 / (MARKS - 1) as f32);
            div()
                .w(px(2.))
                .h_full()
                .rounded(px(1.))
                .bg(rgb(if on { if hold { MUTED } else { ACCENT } } else { BORDER_2 }))
                .when(on, |d| d.opacity(glow))
        });
        let status = div()
            .id("rec-pill")
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(32.))
            .min_w(px(0.))
            .px(px(10.))
            .rounded(px(radius::MD))
            .cursor_pointer()
            .text_size(px(type_scale::SM))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .bg(rgb(settings_page::mix(SURFACE, PANEL_2, shown)))
            .border_1()
            .border_color(rgb(BORDER))
            .hover(|s| s.bg(rgb(PANEL_2)))
            .child({
                let cell = self.rec_pill.clone();
                gpui::canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().right_0().bottom_0()
            })
            .child(div().size(px(8.)).flex_none().rounded(px(radius::PILL)).bg(rgb(if session.is_some() { RED } else if live { ACCENT } else { MUTED })))
            .child(div().min_w(px(0.)).max_w(px(130.)).truncate().child(name))
            .when(strip, |d| d.child(div().flex_none().w(px(70.)).h(px(12.)).flex().justify_between().children(marks)))
            .when(!state.is_empty(), |d| d.child(div().flex_none().font_family(DISPLAY).text_color(rgb(if live { ACCENT } else { MUTED })).child(state)))
            // The arrow turns over as the menu opens.
            .child(icons::icon("chevron-down", 12., rgb(MUTED)).with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5 * shown))))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.rec_menu && this.just_closed_menu("rec-menu") {
                    return;
                }
                this.rec_menu = !this.rec_menu;
                this.settings_menu = None;
                cx.notify();
            }));
        // Under the button, lined up with its right edge.
        let menu = (self.rec_menu || shown > 0.).then(|| {
            let panel = settings_page::recording_menu(self, cx).occlude();
            let panel = if self.rec_menu {
                panel.on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                    this.rec_menu = false;
                    this.closed_menu("rec-menu");
                    this.settings_menu = None;
                    cx.notify();
                }))
            } else {
                // On its way out: nothing in it can be clicked.
                panel.child(div().absolute().top_0().left_0().size_full().occlude())
            };
            div().absolute().right_0().top(px(40.)).child(gpui::deferred(clips::menu_drop(panel, shown)).with_priority(1))
        });
        div().flex_none().relative().occlude().child(status).children(menu)
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A small tooltip bubble.
pub struct Tip(pub String);

/// A tooltip that shows only after the mouse rests for `LateTip::DELAY`
/// (GPUI's own tooltips show at once). Until then it draws nothing.
pub struct LateTip {
    text: String,
    since: std::time::Instant,
    waiting: bool,
}

impl LateTip {
    pub const DELAY: Duration = Duration::from_millis(1750);

    pub fn new(text: String) -> Self {
        LateTip { text, since: std::time::Instant::now(), waiting: false }
    }
}

impl Render for LateTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = Self::DELAY.saturating_sub(self.since.elapsed());
        if !left.is_zero() {
            if !self.waiting {
                self.waiting = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(left).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            return div();
        }
        Tip(self.text.clone()).render_tip()
    }
}

impl Tip {
    fn render_tip(&self) -> Div {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER))
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .font_family(FONT)
            .child(self.0.clone())
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.render_tip()
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        editor::free_closed(window);
        settings_page::set_animate(self.settings.app.animate());
        theme::set_custom(&self.settings.app.custom_theme);
        theme::set_theme(&self.settings.app.theme, self.settings.app.animate());
        if let Some(given) = self.themed_icon.show(self.hwnd, self.tray.as_mut()) {
            // Once Luma has had time to draw, and once more for a slow PC.
            cx.spawn(async move |this, cx| {
                for wait in [1500, 4000] {
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                    let _ = this.update(cx, |this, _| this.themed_icon.again(given, this.hwnd, this.tray.as_mut()));
                }
            })
            .detach();
        }
        let focused = window.is_window_active();
        if theme::begin_frame() && focused {
            window.request_animation_frame();
        }
        clips::release_popout_player(self, window);
        self.update_level_meters(focused, cx);
        // Left the editor (another tab, a link to the Medal page...): stop the
        // clip, unless it's playing in the Clips page's popout.
        let in_popout = self.page == Page::Clips && self.popout.is_some() && self.editor.as_ref().map(|e| Some(&e.clip.path) == self.popout.as_ref()).unwrap_or(false);
        // ...or in the Medal page's popout.
        let in_popout = in_popout
            || (self.page == Page::Medal
                && self.medal.popout.as_ref().map(|c| self.editor.as_ref().map(|e| e.clip.path == std::path::Path::new(&c.id)).unwrap_or(false)).unwrap_or(false))
            // ...or playing by itself in the Medal feed.
            || (self.page == Page::Medal && medal_page::autoplaying(self));
        if self.page != Page::Medal {
            medal_page::drop_preloaded(self, window);
        }
        if self.page != Page::Editor && !in_popout {
            if let Some(ed) = self.editor.as_mut() {
                if ed.playing {
                    ed.pause();
                }
            }
        }
        if self.page == Page::Editor {
            if self.editor.is_none() {
                self.unpark_editor(window, cx);
            } else if self.editor.as_ref().is_some_and(|e| e.watch.is_none()) {
                self.editor_parked = None; // another clip has its place now
            }
        }
        self.park_editor(self.page == Page::Editor || in_popout, window);
        let body = match self.page {
            Page::Clips => {
                let t0 = std::time::Instant::now();
                let e = clips::render(self, window, cx);
                if std::env::var_os("LUMA_PERF").is_some() {
                    crate::paths::log(format!("perf clips render {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0));
                }
                e
            }
            Page::Editor => editor::render(self, window, cx),
            Page::Medal => medal_page::render(self, window, cx),
            Page::Settings => settings_page::render(self, window, cx),
        };
        let scroll_body = div()
            .id(match self.page {
                Page::Clips => "body-clips",
                Page::Editor => "body-editor",
                Page::Medal => "body-medal",
                Page::Settings => "body-settings",
            })
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(body);
        // The big clip only plays while the Clips page is showing.
        if self.page != Page::Clips {
            clips::hero_stop(self, window);
        }
        if self.page != Page::Medal {
            medal_page::leave(self, window);
        }
        // The Clips page gets a scroll slider and middle-mouse autoscroll.
        let page_body = if self.page == Page::Clips {
            let tracked = scroll_body.track_scroll(&self.scroll.handle);
            scroller::wrap(self, tracked, window, cx)
        } else if self.page == Page::Medal {
            // The Medal page's top row (bell, your picture) stays put; the rest scrolls.
            match medal_page::top_bar(self, window, cx) {
                Some(bar) => div().flex_1().min_h(px(0.)).flex().flex_col().child(bar).child(scroll_body).into_any_element(),
                None => scroll_body.into_any_element(),
            }
        } else if self.page == Page::Settings {
            // Settings scrolls its own columns, so the section list stays put.
            div().flex_1().min_h(px(0.)).flex().flex_col().child(scroll_body.overflow_hidden().flex().flex_col()).into_any_element()
        } else {
            scroll_body.into_any_element()
        };
        let toast = self.toast.as_ref().map(|(msg, ok, _)| {
            div()
                .absolute()
                .bottom(px(24.))
                .right(px(28.))
                .max_w(px(440.))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(12.))
                .bg(rgb(PANEL_2))
                .border_1()
                .border_color(rgb(BORDER))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .rounded(px(99.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(if *ok { ACCENT } else { RED }))
                        .child(icons::icon(if *ok { "check" } else { "x" }, 14., rgb(ON_ACCENT))),
                )
                .child(msg.clone())
                .when(self.undo_toast, |d| {
                    d.child(
                        div()
                            .id("toast-undo")
                            .ml(px(4.))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(SURFACE)))
                            .child("Undo")
                            .on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                    )
                })
        });
        let header_visible = !(self.page == Page::Editor && self.editor.as_ref().map(|e| e.fullscreen).unwrap_or(false));
        let winter_active = theme::is_winter();
        self.winter_bg.update(cx, |bg, cx| bg.sync(winter_active, self.settings.app.animate(), focused, header_visible, self.settings.app.winter_village, window, cx));
        let snow_active = winter_active && self.settings.app.winter_snow && self.settings.app.animate();
        let shovel_allowed = snow_active && !self.whats_new.is_open() && self.welcome.is_none();
        self.snow_view.update(cx, |sv, cx| sv.sync(snow_active, focused, shovel_allowed, header_visible, cx));
        let anime_active = theme::is_anime();
        self.tokyo_bg.update(cx, |bg, cx| bg.sync(anime_active, self.settings.app.animate(), focused, header_visible, self.settings.app.anime_skyline, window, cx));
        let sakura_active = anime_active && self.settings.app.anime_sakura && self.settings.app.animate();
        let fan_allowed = sakura_active && !self.whats_new.is_open() && self.welcome.is_none();
        self.sakura_view.update(cx, |sv, cx| sv.sync(sakura_active, focused, fan_allowed, header_visible, cx));
        let winter_promo = snow::promo_popup(self, window, cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .text_color(rgb(TEXT))
            .font_family(FONT)
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, |_, _, _| {})
            // The mouse's back and forward buttons move through the Medal page's views.
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| {
                if this.page == Page::Medal {
                    this.medal_back(cx);
                }
            }))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _, _, cx| {
                if this.page == Page::Medal {
                    this.medal_forward(cx);
                }
            }))
            // Editor keys: Space plays/pauses, Esc leaves the maximized video.
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                // Test builds: Ctrl+R restarts Luma (to try a fresh build or setting).
                let m = &e.keystroke.modifiers;
                if e.keystroke.key == "r" && m.control && !m.shift && !m.alt && is_test_build() {
                    this.restart_app(cx);
                    return;
                }
                // The page behind "Get started" gets no keys.
                if this.welcome.is_some() {
                    return;
                }
                // ? shows every shortcut (not while typing: then it's text).
                // While it's up, Esc or ? closes it and other keys wait.
                let typing_now = window.focused(cx).map(|f| f != this.focus).unwrap_or(false);
                let question = shortcuts::is_question(e.keystroke.key.as_str(), e.keystroke.key_char.as_deref());
                // Pixelated snow shovel: Esc throws it back into the bottom snowbank.
                if e.keystroke.key == "escape" && this.snow_view.read(cx).is_shovel_held() {
                    this.snow_view.update(cx, |sv, cx| sv.throw_back(cx));
                    return;
                }
                // Sakura folding fan: Esc tosses it gently back into the bottom petal rim.
                if e.keystroke.key == "escape" && this.sakura_view.read(cx).is_fan_held() {
                    this.sakura_view.update(cx, |sv, cx| sv.put_back(cx));
                    return;
                }
                // The question about a game: Esc leaves it for later.
                if this.fso_asking() {
                    if e.keystroke.key == "escape" {
                        this.fso_later(cx);
                    }
                    return;
                }
                if this.fso_list.is_some() {
                    if e.keystroke.key == "escape" {
                        this.fso_list = None;
                        cx.notify();
                    }
                    return;
                }
                // What's new: Esc closes it, and other keys wait.
                if this.whats_new.is_open() {
                    if e.keystroke.key == "escape" {
                        this.whats_new.set(false);
                        cx.notify();
                    }
                    return;
                }
                if this.shortcuts.is_open() {
                    if e.keystroke.key == "escape" || question {
                        this.shortcuts.set(false);
                        cx.notify();
                    }
                    return;
                }
                if question && !typing_now && !m.control && !m.alt {
                    this.shortcuts.set(true);
                    cx.notify();
                    return;
                }
                // Left / Right arrows cycle featured themes when the v1.1 override popup is open.
                if !typing_now && !m.control && !m.alt && !m.shift && snow::is_promo_open(this) {
                    if matches!(e.keystroke.key.as_str(), "left" | "right") {
                        snow::cycle_promo_theme(this, cx);
                        return;
                    }
                }
                // Alt+Left / Alt+Right: back and forward on the Medal page.
                if this.page == Page::Medal && m.alt && !m.control && !m.shift && this.medal.popout.is_none() {
                    match e.keystroke.key.as_str() {
                        "left" => return this.medal_back(cx),
                        "right" => return this.medal_forward(cx),
                        _ => {}
                    }
                }
                // Esc closes the clip popout (or its rename box first); Space
                // plays or pauses its clip; the arrow keys go to the clip
                // before or after it.
                if this.page == Page::Clips && this.popout.is_some() {
                    let typing = window.focused(cx).map(|f| f != this.focus).unwrap_or(false);
                    match e.keystroke.key.as_str() {
                        "escape" => {
                            if this.rename.is_some() {
                                this.rename = None;
                            } else {
                                clips::close_popout(this);
                            }
                            cx.notify();
                        }
                        "space" if !typing => {
                            editor::toggle_play(this);
                            cx.notify();
                        }
                        "left" if !typing => clips::step_popout(this, false, window, cx),
                        "right" if !typing => clips::step_popout(this, true, window, cx),
                        _ => {}
                    }
                    return;
                }
                // Esc closes the enlarged coin on the Medal page.
                if this.page == Page::Medal && e.keystroke.key == "escape" && medal_page::close_big_coin(this) {
                    cx.notify();
                    return;
                }
                // The same for a Medal clip playing over the Medal page.
                if this.page == Page::Medal && this.medal.popout.is_some() {
                    let typing = window.focused(cx).map(|f| f != this.focus).unwrap_or(false);
                    match e.keystroke.key.as_str() {
                        "escape" => {
                            medal_page::close_popout(this, Some(window));
                            cx.notify();
                        }
                        "space" if !typing => {
                            editor::toggle_play(this);
                            cx.notify();
                        }
                        _ => {}
                    }
                    return;
                }
                // Esc closes a group's name box or menu.
                if this.page == Page::Clips && e.keystroke.key == "escape" && groups::escape(this) {
                    this.focus.focus(window);
                    cx.notify();
                    return;
                }
                // Esc leaves a clip name being typed on the Clips page, unchanged.
                if this.page == Page::Clips && this.rename.is_some() && e.keystroke.key == "escape" {
                    this.rename = None;
                    this.focus.focus(window);
                    cx.notify();
                    return;
                }
                if this.page == Page::Clips && this.select_mode && e.keystroke.key == "escape" {
                    clips::end_select(this);
                    cx.notify();
                    return;
                }
                // The grid's keys: focus ring, open, favourite, delete, search, pick all, undo.
                if this.page == Page::Clips && this.rename.is_none() {
                    let typing = window.focused(cx).map(|f| f != this.focus).unwrap_or(false);
                    let ctrl = e.keystroke.modifiers.control;
                    if clips::handle_key(this, e.keystroke.key.as_str(), ctrl, typing, window, cx) {
                        return;
                    }
                }
                if this.page != Page::Editor || this.editor.is_none() {
                    return;
                }
                let renaming = this.editor.as_ref().map(|ed| ed.title_input.is_some()).unwrap_or(false);
                let fullscreen = this.editor.as_ref().map(|ed| ed.fullscreen).unwrap_or(false);
                // Typing in a text box (the search, the rename box): keys are text.
                let typing = window.focused(cx).map(|f| f != this.focus).unwrap_or(false);
                match e.keystroke.key.as_str() {
                    "escape" if editor::captions::commit(this, window, cx) => {}
                    "escape" if renaming => editor::cancel_rename(this, window, cx),
                    "escape" if fullscreen => {
                        editor::set_fullscreen(this, false, window);
                        cx.notify();
                    }
                    "escape" => {
                        // Back to the clips (the editor stays open in its tab),
                        // or to the Medal tab when watching someone's clip.
                        let watching = this.editor.as_ref().map(|e| e.watch.is_some()).unwrap_or(false);
                        this.page = if watching { Page::Medal } else { Page::Clips };
                        if let Some(ed) = this.editor.as_mut() {
                            ed.pause();
                        }
                        this.focus.focus(window);
                        cx.notify();
                    }
                    "space" if !typing => {
                        editor::toggle_play(this);
                        cx.notify();
                    }
                    key if !typing && !renaming => {
                        let m = &e.keystroke.modifiers;
                        editor::handle_key(this, key, m.control, m.shift, cx);
                    }
                    _ => {}
                }
            }))
            .children(decor_layer(window, self.hwnd))
            .when(header_visible, |d| d.child(self.header(window, cx)))
            .child(page_body)
            .when(self.page == Page::Clips, |d| d.children(clips::floating_select(self, window, cx)))
            .when(self.page == Page::Clips, |d| d.children(clips::popout(self, window, cx)))
            .when(self.page == Page::Medal, |d| d.children(medal_page::popout(self, window, cx)))
            .children(clips::trim_choice(self, cx))
            .children(fso_ask::render_list(self, window, cx))
            .children(fso_ask::render(self, cx))
            .children(welcome::render(self, window, cx))
            .children(toast)
            .children(shortcuts::sheet(self, window, cx))
            .children(whats_new::sheet(self, window, cx))
            .children(winter_promo)
            // Last, so they stay usable over a clip popout.
            .when(!(self.page == Page::Editor && self.editor.as_ref().map(|e| e.fullscreen).unwrap_or(false)), |d| d.child(window_buttons(window)))
    }
}

/// Compact window control button width.
const WINDOW_BUTTON_W: f32 = 32.;

/// Minimize, maximize / restore and close, in the window's top right corner.
/// Windows itself acts on the clicks (so Snap layouts work on maximize), and
/// close behaves like the old title bar's: to the tray unless "Quit on close".
fn window_buttons(window: &Window) -> gpui::Div {
    let button = |id: &'static str, glyph: &'static str, area: WindowControlArea, hover: u32| {
        div()
            .id(id)
            .w(px(WINDOW_BUTTON_W))
            .h(px(28.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .window_control_area(area)
            .hover(move |s| s.bg(rgb(hover)))
            .child(icons::icon(glyph, 14., rgb(TEXT)))
    };
    let max = if window.is_maximized() { "window-restore" } else { "window-max" };
    div()
        .absolute()
        .top_0()
        .right(px(10.))
        .h(px(HEADER_H - 1.))
        .flex()
        .items_center()
        .gap(px(1.))
        .child(button("window-min", "window-min", WindowControlArea::Min, PANEL_2))
        .child(button("window-max", max, WindowControlArea::Max, PANEL_2))
        .child(button("window-close", "window-close", WindowControlArea::Close, 0xc42b1c))
}

/// The height of the bar with the tabs at the top of the window.
pub const HEADER_H: f32 = 56.;

/// The search box's width, closed and while typing in it.
const SEARCH_W: f32 = 130.;
const SEARCH_OPEN_W: f32 = 300.;

/// How wide the search box is now, and whether it's still opening or closing.
fn search_width(open: bool, animate: bool) -> (f32, bool) {
    const TIME: f32 = 0.18;
    thread_local! {
        /// Whether it was open, the width it set off from, and when.
        static STATE: std::cell::Cell<(bool, f32, Option<Instant>)> = const { std::cell::Cell::new((false, SEARCH_W, None)) };
    }
    let (was, from, at) = STATE.get();
    let t = at.map_or(1., |at| (at.elapsed().as_secs_f32() / TIME).min(1.));
    let end = |open: bool| if open { SEARCH_OPEN_W } else { SEARCH_W };
    let now = from + (end(was) - from) * (1. - (1. - t).powi(3));
    if was != open {
        // Turned round halfway: it goes on from where it is.
        let at = animate.then(Instant::now);
        STATE.set((open, now, at));
        return (if animate { now } else { end(open) }, animate);
    }
    (now, t < 1.)
}

/// A length of time in a few letters: "30s", "2 min", "1:30".
fn span_label(secs: u32) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{}:{:02}", s / 60, s % 60),
    }
}

/// A page's tab, by position in the header (4 is the tab row itself).
fn tab_index(page: Page) -> usize {
    match page {
        Page::Clips => 0,
        Page::Editor => 1,
        Page::Medal => 2,
        Page::Settings => 3,
    }
}

/// The header's sliding tab highlight: where it's going (x and width, from
/// the tab row's left), where it set off from, and when.
#[derive(Default)]
pub struct TabSlide {
    from: (f32, f32),
    to: Option<(f32, f32)>,
    start: Option<Instant>,
}

impl TabSlide {
    const TIME: f32 = 0.24;

    /// Heads for `target` (starting a slide when it changes); returns where
    /// the highlight is now, and whether it's still moving.
    fn aim(&mut self, target: (f32, f32)) -> ((f32, f32), bool) {
        let now = Instant::now();
        match self.to {
            // The first time: just be there.
            None => self.to = Some(target),
            Some(to) if (to.0 - target.0).abs() > 0.5 || (to.1 - target.1).abs() > 0.5 => {
                self.from = self.at(now).0;
                self.to = Some(target);
                self.start = Some(now);
            }
            _ => {}
        }
        self.at(now)
    }

    fn at(&self, now: Instant) -> ((f32, f32), bool) {
        let to = self.to.unwrap_or_default();
        let Some(start) = self.start.filter(|_| !perf_mode()) else { return (to, false) };
        let t = now.duration_since(start).as_secs_f32() / Self::TIME;
        if t >= 1. {
            return (to, false);
        }
        // Ease-out cubic.
        let e = 1. - (1. - t).powi(3);
        ((self.from.0 + (to.0 - self.from.0) * e, self.from.1 + (to.1 - self.from.1) * e), true)
    }
}

/// Settings → App → Performance mode (kept here so any drawing code can check it).
static PERF_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Performance mode is on: skip animations, smooth scrolling, clip autoplay,
/// the live sound meters, and the Medal coin's wings, spinning and GPU drawing.
pub fn perf_mode() -> bool {
    PERF_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The Dragon Kit's crest, in place of Luma's star: a dark six-sided badge
/// with an accent edge and the letters in it (or your own picture, see
/// `local_kit_badge`).
/// The top bar's first slot: the logo (icon and "Luma"), or the Medal
/// page's back and forward arrows.
const LOGO_W: f32 = 88.;

/// Luma's name as the logo writes it: lowercase "luma" in Inter Tight
/// ExtraBold, its letters 0.04 em closer than usual and the "a" closer
/// still. GPUI has no letter spacing, so the word is shaped once (keeping
/// the font's kerning) and each letter is placed where the shaping put it,
/// less its pull (in em). Letters in their own boxes don't work: GPUI rounds
/// each box's width up to a whole pixel, which pushes them apart.
fn wordmark(size: f32, window: &Window) -> gpui::Div {
    const WORD: &str = "luma";
    const PULL: [f32; 4] = [0., 0.04, 0.04, 0.05];
    let font = gpui::Font { weight: gpui::FontWeight::EXTRA_BOLD, ..gpui::font(FONT) };
    let run = gpui::TextRun { len: WORD.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(WORD.into(), px(size), &[run], None);
    let mut pulled = 0.;
    let mut word = div().relative().flex_none().h(px(size)).text_size(px(size)).line_height(px(size)).font_weight(gpui::FontWeight::EXTRA_BOLD);
    for (i, letter) in WORD.char_indices() {
        pulled += size * PULL[i];
        word = word.child(div().absolute().top_0().left(line.x_for_index(i) - px(pulled)).child(letter.to_string()));
    }
    word.w(line.width - px(pulled))
}

/// The mark's box in the top bar. The ring in it stands a little taller
/// than the 19 px "luma" beside it, as in the design's lockup.
const MARK: f32 = 22.;

/// Luma's mark in the picked theme's colours, `size` px square: drawn once
/// at the screen's exact pixel size (and again for a new theme or display
/// scale). Each size is kept apart, so the top bar's and What's new's don't
/// redraw each other.
pub(crate) fn mark_picture(window: &mut Window, size: f32) -> Option<Arc<gpui::RenderImage>> {
    use std::sync::Mutex;
    static KEPT: Mutex<Vec<(u32, u32, mark::Colors, Arc<gpui::RenderImage>)>> = Mutex::new(Vec::new());
    let (slot, side) = (size.round() as u32, (size * window.scale_factor()).round() as u32);
    let colors = mark::Colors::picked();
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let at = kept.iter().position(|k| k.0 == slot);
    if let Some(i) = at.filter(|&i| kept[i].1 == side && kept[i].2 == colors) {
        return Some(kept[i].3.clone());
    }
    let mut img = mark::rgba(side, &colors, false)?;
    // GPUI's pictures are BGRA.
    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let picture = Arc::new(gpui::RenderImage::new([image::Frame::new(img)]));
    let new = (slot, side, colors, picture.clone());
    match at {
        Some(i) => {
            let _ = window.drop_image(std::mem::replace(&mut kept[i], new).3);
        }
        None => kept.push(new),
    }
    Some(picture)
}

/// Luma's mark for the top bar.
fn logo_mark(window: &mut Window) -> gpui::Div {
    let slot = div().size(px(MARK)).flex_none();
    match mark_picture(window, MARK) {
        Some(picture) => slot.child(gpui::img(picture).size_full()),
        None => slot,
    }
}

fn kit_badge(window: &mut Window) -> gpui::Div {
    if let Some(picture) = local_kit_badge(window, (26. * window.scale_factor()).round() as u32) {
        return div().size(px(26.)).flex_none().child(gpui::img(picture).size_full());
    }
    let layer = |name: &'static str, c| icons::icon(name, 26., c).absolute().top_0().left_0();
    div()
        .relative()
        .size(px(26.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(layer("badge-fill", gpui::rgb(0x111111)))
        .child(layer("badge-edge", rgb(ACCENT)))
        .child(div().relative().text_size(px(8.5)).font_weight(gpui::FontWeight::EXTRA_BOLD).italic().text_color(gpui::rgb(0xffffff)).child("PRX"))
}

type KitBadgeCache = (u32, Option<Arc<gpui::RenderImage>>);
static KIT_BADGE: std::sync::Mutex<Option<KitBadgeCache>> = std::sync::Mutex::new(None);

fn release_kit_badge(window: &mut Window) {
    let old = KIT_BADGE.lock().ok().and_then(|mut k| k.take()).and_then(|(_, img)| img);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
}

/// A badge picture of your own for the Dragon Kit: `kit-badge.png` in Luma's
/// data folder, shown instead of the six-sided badge when it's there. It's
/// never part of Luma itself. Shrunk once to exactly `px` pixels with a
/// high-quality filter (shrinking a big picture on the fly looks blocky), and
/// cut to a circle with a smooth edge.
fn local_kit_badge(window: &mut Window, px: u32) -> Option<Arc<gpui::RenderImage>> {
    {
        let kept = KIT_BADGE.lock().ok()?;
        if let Some((size, picture)) = kept.as_ref() {
            if *size == px {
                return picture.clone();
            }
        }
    }
    let picture = (|| {
        let source = image::open(crate::paths::data_dir().join("kit-badge.png")).ok()?.to_rgba8();
        let px = px.max(8);
        let mut small = image::imageops::resize(&source, px, px, image::imageops::FilterType::Lanczos3);
        let c = px as f32 / 2.;
        for (x, y, p) in small.enumerate_pixels_mut() {
            // Coverage of a circle filling the square, so the edge is smooth.
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let cover = (c - d + 0.5).clamp(0., 1.);
            p.0[3] = (p.0[3] as f32 * cover).round() as u8;
            // GPUI's pictures are BGRA.
            p.0.swap(0, 2);
        }
        Some(Arc::new(gpui::RenderImage::new([image::Frame::new(small)])))
    })();
    let old = KIT_BADGE.lock().ok()?.replace((px, picture.clone())).and_then(|(_, img)| img);
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
    picture
}

/// Running a test build: straight from the project's build folder
/// (target/release or target/debug), not an installed or downloaded copy.
/// A OneDrive-style file that isn't on this PC: reading it would download it.
fn online_only(p: &std::path::Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    std::fs::metadata(p).map(|m| m.file_attributes() & RECALL_ON_DATA_ACCESS != 0).unwrap_or(true)
}

/// "2 Mar 2025"-style dates and local days, for self-tests.
pub fn date(unix: i64) -> String {
    let (y, m, d) = theme::local_date(unix);
    format!("{y}-{m:02}-{d:02}")
}

#[cfg(test)]
pub fn local_day(unix: i64) -> (i32, u32, u32) {
    theme::local_date(unix)
}

fn is_test_build() -> bool {
    crate::updater::is_test_build()
}

/// The picked theme's decoration, behind everything: for the Dragon Kit,
/// faint dragons wound across the page and thin cracks through them.
fn decor_layer(window: &mut Window, hwnd: Option<isize>) -> Option<gpui::Div> {
    if theme::decor() != theme::Decor::Dragons {
        icons::release_decor(window);
        release_kit_badge(window);
        return None;
    }
    // One picture of the whole page, drawn once at about the monitor's size
    // and stretched to cover the window (like the page's own "cover" fit):
    // drawing it again at every size a resize passes through froze Luma.
    let view = window.viewport_size();
    let scale = window.scale_factor().max(0.1);
    let (mw, mh) = hwnd
        .map(|h| {
            let (_, _, w, h) = crate::win::monitor_rect_of(h);
            (w as f32, h as f32)
        })
        .unwrap_or((f32::from(view.width) * scale, f32::from(view.height) * scale));
    let w = (mw.max(mh * 1.6) / 100.).ceil() * 100.;
    // Bottom to top: white veins, gold cracks, the dragons, white on the dragons.
    // (The kit's own colours, not the ones mid-fade, so it's drawn once.)
    let kit = &theme::KITS[0];
    let layers = [
        ("deco-white", 0xffffff30),
        ("deco-cracks", kit.gold << 8 | 0x2e),
        ("deco-dragons", kit.blue << 8 | 0x1c),
        ("deco-dragon-lights", 0xffffff2a),
    ];
    let picture = icons::decor_image(window, w as u32, (w / 1.6) as u32, &layers)?;
    Some(div().absolute().top_0().left_0().size_full().overflow_hidden().child(gpui::img(picture).size_full().object_fit(gpui::ObjectFit::Cover)))
}

/// Whether to record: by itself (`auto`) or asked for (`by_hand`), and only a
/// game, or the desktop if that may be recorded.
fn wants_recording(auto: bool, by_hand: bool, game: bool, desktop: bool) -> bool {
    (auto || by_hand) && (game || desktop)
}

#[cfg(test)]
mod tests {
    use super::wants_recording;

    #[test]
    fn desktop_only_if_allowed() {
        for (auto, by_hand) in [(true, false), (false, true), (true, true)] {
            assert!(wants_recording(auto, by_hand, true, false));
            assert!(wants_recording(auto, by_hand, false, true));
            assert!(!wants_recording(auto, by_hand, false, false));
        }
        assert!(!wants_recording(false, false, true, true));
    }
}
