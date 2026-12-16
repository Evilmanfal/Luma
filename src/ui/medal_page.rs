//! The Medal page: sign in to your Medal account, then a dashboard (your
//! profile and a tile per view: public clips, link-only clips, the feed,
//! friends and notifications), with back and forward through the views.
//! (No Discover, Quests or Premium.)

use std::sync::Arc;

use gpui::{canvas, div, img, prelude::*, px, AnyElement, Context, Div, Entity, Focusable, MouseButton, SharedString};
use parking_lot::Mutex;

use super::icons::icon;
use super::images;
use super::theme::*;
use super::{spawn_job, AppView};
use crate::medal::{self, Client, Content, LoginResult, Notification, User};
use crate::text_input::{Submitted, TextInput};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Mine,
    Friends,
    Notifications,
    /// The feed: public clips of people you follow, newest first.
    Home,
    /// Clips you're tagged in.
    Tagged,
}

/// What the Medal page shows. The page keeps a history of these for the
/// back and forward arrows in the top bar.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum View {
    /// Your profile card and a tile for each of the views below.
    Dashboard,
    /// Clips other people posted with you tagged in them.
    Tagged,
    /// Your clips anyone can find.
    Public,
    /// Your clips only people with the link can see (unlisted).
    LinkOnly,
    Feed,
    Friends,
    Notifications,
    /// Someone's profile (their Medal user id).
    Profile(String),
}

/// How long what the Medal page fetched is shown before it's fetched again
/// (switching views, or sitting on one). Medal is asked again sooner only
/// with the refresh button. Keep this generous: every view switch or few
/// seconds on the page would otherwise be requests to Medal's servers.
const CACHE_FOR: std::time::Duration = std::time::Duration::from_secs(180);

/// What the Medal page last fetched, kept in the cache folder so the page
/// shows it at once after Luma restarts (and isn't fetched again while it's
/// younger than `CACHE_FOR`). Only first pages of the clip lists. Times are
/// Unix seconds. For one account: another account's file is ignored.
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct DiskCache {
    user_id: String,
    user: Option<User>,
    feed: Option<(u64, Vec<Content>)>,
    /// (when, the first page, whether that's every clip)
    mine: Option<(u64, Vec<Content>, bool)>,
    tagged: Option<(u64, Vec<Content>, bool)>,
    friends: Option<(u64, Vec<User>)>,
    notes: Option<(u64, Vec<Notification>)>,
}

fn disk_cache_path() -> std::path::PathBuf {
    crate::paths::cache_dir().join("medal.json")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Reads the saved Medal page (in the background) and shows it where
/// nothing newer has arrived yet. Then fetches notifications if they're old,
/// and with `then_view`, what the view showing needs if it's old.
fn load_disk_cache(then_view: bool, cx: &mut Context<AppView>) {
    spawn_job(
        cx,
        || {
            let text = std::fs::read_to_string(disk_cache_path())?;
            Ok(serde_json::from_str::<DiskCache>(&text)?)
        },
        move |this, r: anyhow::Result<DiskCache>, cx| {
            let m = &mut this.medal;
            m.restoring = false;
            let me = m.client.try_lock().and_then(|c| c.my_id());
            if let Ok(saved) = r {
                if me.as_deref() == Some(saved.user_id.as_str()) {
                    let now = unix_now();
                    let when = |t: u64| std::time::Instant::now().checked_sub(std::time::Duration::from_secs(now.saturating_sub(t)));
                    if m.user.is_none() {
                        m.user = saved.user;
                    }
                    let lists = [(Tab::Home, saved.feed.map(|(t, v)| (t, v, false))), (Tab::Mine, saved.mine), (Tab::Tagged, saved.tagged)];
                    for (tab, got) in lists {
                        let Some((t, v, whole)) = got else { continue };
                        let list = match tab {
                            Tab::Home => &mut m.feed,
                            Tab::Mine => &mut m.mine,
                            _ => &mut m.tagged,
                        };
                        if !matches!(list, Load::Ready(_)) {
                            *list = Load::Ready(v);
                            m.loaded_at[tab as usize] = when(t);
                            m.all_loaded[tab as usize] = whole;
                        }
                    }
                    if let (Some((t, v)), false) = (saved.friends, matches!(m.friends, Load::Ready(_))) {
                        m.friends = Load::Ready(v);
                        m.loaded_at[Tab::Friends as usize] = when(t);
                    }
                    if let (Some((t, v)), false) = (saved.notes, matches!(m.notes, Load::Ready(_))) {
                        m.notes = Load::Ready(v);
                        m.loaded_at[Tab::Notifications as usize] = when(t);
                    }
                }
            }
            let fresh = m.loaded_at[Tab::Notifications as usize].map(|t| t.elapsed() < CACHE_FOR).unwrap_or(false);
            if !fresh {
                load_tab(m, Tab::Notifications, cx);
            }
            if then_view {
                m.load_view(cx);
            }
            cx.notify();
        },
    );
}

/// How long away from the Medal page before its data is let go of
/// (`MedalState::unload_if_away`).
const UNLOAD_AFTER: std::time::Duration = std::time::Duration::from_secs(180);

/// The widest the Medal page's content gets: wider windows centre it.
const PAGE_MAX_W: f32 = 1240.;
/// Space either side of the page's content.
const PAGE_PAD: f32 = 28.;

/// How wide the page's content is in this window.
fn content_w(window: &gpui::Window) -> f32 {
    (f32::from(window.viewport_size().width) - 2. * PAGE_PAD).clamp(280., PAGE_MAX_W)
}

/// Columns of at least `min` px that fill `avail` px with `gap` between
/// them: (how many, each one's width). Widths are rounded down, so a row
/// never comes out a pixel too wide and wraps.
fn columns(avail: f32, min: f32, gap: f32, most: usize) -> (usize, f32) {
    let n = (((avail + gap) / (min + gap)).floor() as usize).clamp(1, most.max(1));
    (n, ((avail - gap * (n - 1) as f32) / n as f32).floor())
}

/// Clip cards: at least this wide, more of them across as the window grows.
const CARD_MIN_W: f32 = 250.;
const CARD_GAP: f32 = 14.;

/// Puts a fresh first page of a list in front of the clips already
/// loaded: new clips are added, changed ones updated, and ones gone from
/// that page's span (deleted, or made private) dropped.
fn merge_newest(old: &[Content], page: Vec<Content>) -> Vec<Content> {
    let full_page = page.len() as u32 >= crate::medal::PAGE;
    let oldest = page.iter().map(|c| c.created).min().unwrap_or(i64::MAX);
    // A short page is the whole list; a full one covers back to its oldest clip.
    let covered = |c: &Content| !full_page || c.created >= oldest;
    let mut out = page;
    for c in old {
        if !covered(c) && !out.iter().any(|p| p.id == c.id) {
            out.push(c.clone());
        }
    }
    out
}

/// Your picture on the dashboard, turned like a coin: drag it sideways to
/// spin it; let go and it keeps turning, slows down and settles face up or
/// face down.
#[derive(Default)]
struct Spin {
    /// Degrees around the upright axis. 0 = your picture, 180 = the back.
    angle: f32,
    /// Degrees a second.
    vel: f32,
    /// Being dragged: where the mouse was last (x), and when.
    drag: Option<(f32, std::time::Instant)>,
    /// How far this drag has moved, to tell a click from a drag.
    dragged: f32,
    /// Where it's settling (a multiple of 180), once it's slow enough.
    target: Option<f32>,
    /// The last animation step.
    last: Option<std::time::Instant>,
}

impl Spin {
    fn moving(&self) -> bool {
        self.drag.is_none() && (self.vel != 0. || self.target.is_some() || self.angle % 180. != 0.)
    }

    /// One animation step: friction while fast, then a critically damped
    /// spring onto a face. The face is the next one in the direction it's
    /// turning, past where it would coast to, so it never swings back, and
    /// the spring takes over at the speed it's going, so there's no jolt.
    /// Worked in small steps however long the frame was, so it moves the
    /// same at any frame rate.
    fn step(&mut self) {
        let now = std::time::Instant::now();
        let mut left = self.last.map(|t| now.duration_since(t).as_secs_f32()).unwrap_or(1. / 60.).min(0.1);
        self.last = Some(now);
        while left > 0. {
            let dt = left.min(1. / 240.);
            left -= dt;
            if self.target.is_none() && self.vel.abs() > SPIN_SETTLE {
                self.vel *= (-SPIN_FRICTION * dt).exp();
                self.angle += self.vel * dt;
                continue;
            }
            let target = *self.target.get_or_insert_with(|| settle_face(self.angle, self.vel));
            let acc = SPIN_SPRING * (target - self.angle) - 2. * SPIN_SPRING.sqrt() * self.vel;
            self.vel += acc * dt;
            self.angle += self.vel * dt;
            if (target - self.angle).abs() < 0.05 && self.vel.abs() < 2. {
                self.angle = target.rem_euclid(360.);
                self.vel = 0.;
                self.target = None;
                self.last = None;
                return;
            }
        }
    }

    /// Flips it to the other face, easing there.
    fn flip(&mut self) {
        self.target = Some((self.angle / 180.).round() * 180. + 180.);
        self.last = None;
    }
}

/// Degrees a second below which the spring takes over from friction.
const SPIN_SETTLE: f32 = 360.;
/// How quickly a fast spin slows (per second).
const SPIN_FRICTION: f32 = 1.4;
/// The settling spring's stiffness (critically damped).
const SPIN_SPRING: f32 = 70.;

/// The face (a multiple of 180°) a coin at `angle` turning at `vel`
/// settles on: the next one past where it would coast to, in the
/// direction it's going (the nearest when it's still).
fn settle_face(angle: f32, vel: f32) -> f32 {
    // A critically damped spring starting at `vel` travels vel / ω further.
    let coast = angle + vel / SPIN_SPRING.sqrt();
    if vel > 1. {
        (coast / 180.).ceil() * 180.
    } else if vel < -1. {
        (coast / 180.).floor() * 180.
    } else {
        (angle / 180.).round() * 180.
    }
}

#[derive(Clone)]
pub enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

pub struct MedalState {
    pub client: Arc<Mutex<Client>>,
    pub user: Option<User>,
    pub tab: Tab,
    /// Views visited, oldest first, and which one is showing.
    hist: Vec<View>,
    at: usize,
    /// The game picked on a clip view; `None` = every game.
    game: Option<String>,
    spin: Spin,
    /// The coin's face pictures, and what they were made from (picture,
    /// whether it was downloaded yet, clip count).
    coin_faces: Option<Arc<super::coin::Faces>>,
    coin_key: String,
    /// The coin as last drawn: (angle, size in pixels, picture).
    coin_img: Option<(f32, u32, Arc<gpui::RenderImage>)>,
    /// A made-up clip count picked with the test tier buttons (debug
    /// builds), shown instead of the real one; `None` = the real count.
    test_clips: Option<i64>,
    /// The coin is being drawn in the background.
    coin_busy: bool,
    /// The coin is enlarged over the dimmed page.
    coin_big: bool,
    /// When the last coin picture was started (to keep it to ~60 a second).
    coin_started: Option<std::time::Instant>,
    /// Coin pictures replaced, to let go of on the next frame.
    coin_spare: Vec<Arc<gpui::RenderImage>>,
    user_input: Entity<TextInput>,
    pass_input: Entity<TextInput>,
    code_input: Entity<TextInput>,
    challenge: Option<String>,
    /// The browser sign-in a 2FA code belongs to.
    challenge_callback: Option<String>,
    /// What you can sign in with, for the icon buttons.
    providers: Vec<String>,
    providers_loaded: bool,
    /// A browser sign-in in progress: (provider, page URL, when it started).
    browser: Option<(String, String, std::time::Instant)>,
    /// Bumped to cancel a browser sign-in's polling.
    browser_gen: u64,
    /// When each tab was last fetched.
    loaded_at: [Option<std::time::Instant>; 5],
    busy: bool,
    error: Option<String>,
    feed: Load<Vec<Content>>,
    mine: Load<Vec<Content>>,
    tagged: Load<Vec<Content>>,
    friends: Load<Vec<User>>,
    notes: Load<Vec<Notification>>,
    /// The notifications dropdown is open.
    pub notes_open: bool,
    comments: Option<(String, Load<Vec<medal::Comment>>, Entity<TextInput>)>,
    conns: Option<Vec<(String, String)>>,
    /// Someone's profile opened inside Luma (shown instead of the tabs).
    profile: Option<ProfileView>,
    /// A clip being downloaded to watch: (content id, progress 0..=1000).
    watching: Option<(String, std::sync::Arc<std::sync::atomic::AtomicU32>)>,
    /// A posted clip playing in the popout over the Medal page (streamed).
    pub popout: Option<Content>,
    /// The menu under your profile picture is open.
    menu_open: bool,
    /// Requests from the last refresh still running (don't stack them up).
    busy_refresh: bool,
    /// A page of a list being fetched (by `Tab`), so it isn't fetched twice at once.
    paging: [bool; 5],
    /// What was last written to the disk cache (a hash), to skip rewriting it.
    disk_hash: u64,
    /// Since when the Medal page hasn't been showing (another tab, or Luma
    /// in the tray).
    away_since: Option<std::time::Instant>,
    /// Its data was let go while away (`unload_if_away`): read back from the
    /// disk cache when it's shown again.
    unloaded: bool,
    /// Reading it back from disk: nothing is fetched meanwhile (what's on
    /// disk may still be fresh).
    restoring: bool,
    /// Every page of a list is loaded (by `Tab`).
    all_loaded: [bool; 5],
    /// A page failed to load (by `Tab`): not tried again before then.
    more_after: [Option<std::time::Instant>; 5],
    /// Where the end of a paged clip list was drawn last frame (its top, in
    /// window pixels): near the bottom of the window, the next page loads.
    list_end: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    /// More clips from the people you follow (their own recent uploads), for
    /// the feed: Medal's following feed only has each person's newest one.
    feed_more: Vec<Content>,
    /// What the following feed looked like when `feed_more` was fetched, and
    /// when: it's fetched again when someone posts, or after a minute.
    feed_more_key: Vec<String>,
    feed_more_at: Option<std::time::Instant>,
    feed_more_busy: bool,
    /// Where each feed post was drawn last frame (content id → bounds), to
    /// tell which one is in view.
    feed_bounds: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<String, gpui::Bounds<gpui::Pixels>>>>,
    /// The feed post playing by itself (its content id).
    autoplay: Option<String>,
    /// Players for the feed posts either side of the one playing (paused,
    /// muted): opened ahead, or kept when scrolled away from, so scrolling
    /// either way starts at once.
    pool: Vec<super::editor::Editor>,
}

/// A Medal profile shown in Luma: the person and their posted clips.
pub struct ProfileView {
    id: String,
    user: Load<User>,
    clips: Load<Vec<Content>>,
}

impl MedalState {
    pub fn new(cx: &mut Context<AppView>) -> Self {
        let user_input = cx.new(|cx| TextInput::new(cx, "Email or username", ""));
        let pass_input = cx.new(|cx| TextInput::new(cx, "Password", "").masked());
        let code_input = cx.new(|cx| TextInput::new(cx, "6-digit code", ""));
        cx.subscribe(&pass_input, |this, _, _: &Submitted, cx| this.medal_login(cx)).detach();
        cx.subscribe(&code_input, |this, _, _: &Submitted, cx| this.medal_verify(cx)).detach();
        MedalState {
            client: Arc::new(Mutex::new(Client::new())),
            user: None,
            tab: Tab::Mine,
            hist: vec![View::Dashboard],
            at: 0,
            game: None,
            spin: Spin::default(),
            coin_faces: None,
            coin_key: String::new(),
            coin_img: None,
            test_clips: None,
            coin_busy: false,
            coin_big: false,
            coin_started: None,
            coin_spare: Vec::new(),
            user_input,
            pass_input,
            code_input,
            challenge: None,
            challenge_callback: None,
            providers: medal::PROVIDERS.iter().map(|s| s.to_string()).collect(),
            providers_loaded: false,
            browser: None,
            browser_gen: 0,
            loaded_at: [None; 5],
            busy: false,
            error: None,
            feed: Load::Idle,
            mine: Load::Idle,
            tagged: Load::Idle,
            friends: Load::Idle,
            notes: Load::Idle,
            notes_open: false,
            comments: None,
            conns: None,
            profile: None,
            watching: None,
            popout: None,
            menu_open: false,
            busy_refresh: false,
            paging: [false; 5],
            disk_hash: 0,
            away_since: None,
            unloaded: false,
            restoring: false,
            all_loaded: [false; 5],
            more_after: [None; 5],
            list_end: Default::default(),
            feed_more: Vec::new(),
            feed_more_key: Vec::new(),
            feed_more_at: None,
            feed_more_busy: false,
            feed_bounds: Default::default(),
            autoplay: None,
            pool: Vec::new(),
        }
    }

    /// A browser sign-in is waiting (the page counts the seconds).
    pub fn is_waiting(&self) -> bool {
        self.browser.is_some()
    }

    pub fn signed_in(&self) -> bool {
        self.client.try_lock().map(|c| c.signed_in()).unwrap_or(true)
    }

    /// Your Medal friends, if they're loaded.
    pub fn friend_list(&self) -> Vec<User> {
        match &self.friends {
            Load::Ready(v) => v.clone(),
            _ => Vec::new(),
        }
    }

    /// Your friends for the tag picker: `None` while loading (started here
    /// when needed), `Err` if they couldn't be loaded.
    pub fn friends_for_tags(&mut self, cx: &mut Context<AppView>) -> Option<Result<Vec<User>, String>> {
        match &self.friends {
            Load::Ready(v) => Some(Ok(v.clone())),
            Load::Failed(e) => Some(Err(e.clone())),
            Load::Loading => None,
            Load::Idle => {
                load_tab(self, Tab::Friends, cx);
                None
            }
        }
    }

    /// Loads your friends again (the tag picker's "Try again").
    pub fn reload_friends(&mut self, cx: &mut Context<AppView>) {
        self.friends = Load::Idle;
        load_tab(self, Tab::Friends, cx);
    }

    pub fn unread(&self) -> usize {
        match &self.notes {
            Load::Ready(n) => n.iter().filter(|n| !n.read).count(),
            _ => 0,
        }
    }

    /// At startup: if a session is saved, load the profile and notifications quietly.
    pub fn on_start(&mut self, cx: &mut Context<AppView>) {
        if self.signed_in() {
            load_profile(self, cx);
            // What was saved last time shows at once; notifications are
            // fetched after it if they're old (or weren't saved).
            load_disk_cache(false, cx);
        }
    }

    /// After `UNLOAD_AFTER` away from the Medal page, lets go of what it
    /// keeps in memory: the lists, the feed's extra clips, a profile, open
    /// comments and the coin's faces. They're saved to disk first and read
    /// back from there when the page is shown again (see `render`), so
    /// coming back doesn't ask Medal for anything that's still fresh.
    /// Called every few seconds; `away`: the page isn't showing.
    pub fn unload_if_away(&mut self, away: bool) {
        if !away || self.unloaded || !self.signed_in() {
            return;
        }
        let since = *self.away_since.get_or_insert_with(std::time::Instant::now);
        if since.elapsed() < UNLOAD_AFTER || self.paging.iter().any(|b| *b) || self.busy_refresh {
            return;
        }
        self.save_disk_cache();
        self.feed = Load::Idle;
        self.mine = Load::Idle;
        self.tagged = Load::Idle;
        self.friends = Load::Idle;
        // (Notifications stay: the bell's count and the pop-ups use them.)
        for t in [Tab::Home, Tab::Mine, Tab::Tagged, Tab::Friends] {
            self.loaded_at[t as usize] = None;
            self.all_loaded[t as usize] = false;
        }
        self.feed_more = Vec::new();
        self.feed_more_key = Vec::new();
        self.feed_more_at = None;
        // A profile only if it isn't the view to come back to.
        if !matches!(self.view(), View::Profile(_)) {
            self.profile = None;
        }
        self.comments = None;
        self.coin_faces = None;
        self.coin_key = String::new();
        self.unloaded = true;
    }

    /// Saves what the page has fetched to `disk_cache_path()` (first pages
    /// only), on a background thread. Skipped when nothing changed since the
    /// last save. Called every minute.
    pub fn save_disk_cache(&mut self) {
        if !self.signed_in() {
            return;
        }
        let Some(user_id) = self.client.try_lock().and_then(|c| c.my_id()) else { return };
        let now = unix_now();
        let at = |tab: Tab| self.loaded_at[tab as usize].map(|i| now.saturating_sub(i.elapsed().as_secs()));
        let page = |l: &Load<Vec<Content>>| match l {
            Load::Ready(v) => Some(v.iter().take(crate::medal::PAGE as usize).cloned().collect::<Vec<_>>()),
            _ => None,
        };
        let whole = |tab: Tab, l: &Load<Vec<Content>>| self.all_loaded[tab as usize] && matches!(l, Load::Ready(v) if v.len() as u32 <= crate::medal::PAGE);
        let saved = DiskCache {
            user_id,
            user: self.user.clone(),
            feed: page(&self.feed).zip(at(Tab::Home)).map(|(v, t)| (t, v)),
            mine: page(&self.mine).zip(at(Tab::Mine)).map(|(v, t)| (t, v, whole(Tab::Mine, &self.mine))),
            tagged: page(&self.tagged).zip(at(Tab::Tagged)).map(|(v, t)| (t, v, whole(Tab::Tagged, &self.tagged))),
            friends: match &self.friends {
                Load::Ready(v) => at(Tab::Friends).map(|t| (t, v.clone())),
                _ => None,
            },
            notes: match &self.notes {
                Load::Ready(v) => at(Tab::Notifications).map(|t| (t, v.clone())),
                _ => None,
            },
        };
        let Ok(json) = serde_json::to_string(&saved) else { return };
        // The times change every save, so they're left out of "changed?".
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(&DiskCache { feed: saved.feed.map(|(_, v)| (0, v)), mine: saved.mine.map(|(_, v, w)| (0, v, w)), tagged: saved.tagged.map(|(_, v, w)| (0, v, w)), friends: saved.friends.map(|(_, v)| (0, v)), notes: saved.notes.map(|(_, v)| (0, v)), ..DiskCache::default() }).unwrap_or_default().hash(&mut h);
            saved.user.as_ref().map(|u| (&u.id, u.clips, u.followers, u.following, &u.avatar)).hash(&mut h);
            h.finish()
        };
        if hash == self.disk_hash {
            return;
        }
        self.disk_hash = hash;
        std::thread::spawn(move || {
            let path = disk_cache_path();
            // Written whole, then renamed: a half-written file is never read.
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }

    /// Reloads what the Medal page shows once it's older than `CACHE_FOR`,
    /// quietly (the old list stays up meanwhile). Called every few seconds
    /// while the page is open; most calls find it fresh and do nothing.
    pub fn refresh_shown(&mut self, cx: &mut Context<AppView>) {
        if !self.signed_in() || self.profile.is_some() || self.busy_refresh || self.unloaded || self.restoring {
            return;
        }
        self.load_view(cx);
    }

    /// The refresh button: fetches what the view shows now, cache or not.
    fn refresh_now(&mut self, cx: &mut Context<AppView>) {
        self.loaded_at = [None; 5];
        self.feed_more_at = None;
        self.load_view(cx);
    }

    pub fn on_open(&mut self, cx: &mut Context<AppView>) {
        // (Let go of while away: render() reads it back from disk first.)
        if self.signed_in() && !self.unloaded && !self.restoring {
            self.load_view(cx);
        }
        if !self.signed_in() && !self.providers_loaded {
            self.providers_loaded = true;
            let client = self.client.clone();
            spawn_job(cx, move || Ok(crate::medal::Client::snapshot(&client).auth_providers()), |this, r: anyhow::Result<Vec<String>>, _| {
                if let Ok(p) = r {
                    if !p.is_empty() {
                        this.medal.providers = p;
                    }
                }
            });
        }
    }

    /// The view showing.
    pub fn view(&self) -> &View {
        &self.hist[self.at]
    }

    pub fn can_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_forward(&self) -> bool {
        self.at + 1 < self.hist.len()
    }

    /// Fetches what the view showing needs, unless it was fetched less than
    /// `CACHE_FOR` ago.
    fn load_view(&mut self, cx: &mut Context<AppView>) {
        let tabs: &[Tab] = match self.view() {
            View::Dashboard => &[Tab::Mine, Tab::Tagged, Tab::Friends, Tab::Notifications],
            View::Tagged => &[Tab::Tagged],
            View::Public | View::LinkOnly => &[Tab::Mine],
            View::Feed => &[Tab::Home],
            View::Friends => &[Tab::Friends],
            View::Notifications => &[Tab::Notifications],
            View::Profile(_) => &[],
        };
        if let Some(&t) = tabs.first() {
            // What refresh_shown() fetches again while the page is open.
            self.tab = t;
        }
        for &t in tabs {
            let fresh = self.loaded_at[t as usize].map(|at| at.elapsed() < CACHE_FOR).unwrap_or(false);
            if !fresh {
                load_tab(self, t, cx);
            }
        }
    }

    pub fn refresh_notifications(&mut self, cx: &mut Context<AppView>) {
        load_tab(self, Tab::Notifications, cx);
    }

    /// Connected accounts (provider, name), once loaded.
    pub fn connections(&self) -> Option<Vec<(String, String)>> {
        self.conns.clone()
    }

    pub fn load_connections(&mut self, cx: &mut Context<AppView>) {
        if !self.signed_in() {
            return;
        }
        let client = self.client.clone();
        spawn_job(cx, move || crate::medal::Client::snapshot(&client).connections(), |this, r, _| this.medal.conns = Some(r.unwrap_or_default()));
    }
}

/// Runs a call that may sign in or out on a copy of the client (so the
/// shared one is never locked during a request), then stores the session back.
fn with_session<T>(client: &Arc<Mutex<Client>>, f: impl FnOnce(&mut Client) -> anyhow::Result<T>) -> anyhow::Result<T> {
    let mut c = crate::medal::Client::snapshot(&client);
    let r = f(&mut c);
    client.lock().session = c.session.clone();
    r
}

fn load_profile(m: &MedalState, cx: &mut Context<AppView>) {
    let client = m.client.clone();
    spawn_job(cx, move || crate::medal::Client::snapshot(&client).me(), |this, r, _| match r {
        Ok(u) => this.medal.user = Some(u),
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("signed you out") {
                let client = this.medal.client.clone();
                std::thread::spawn(move || with_session(&client, |c| { c.logout(); Ok(()) }));
                this.medal.user = None;
            }
            this.medal.error = Some(msg);
        }
    });
}

/// The list a paged `Tab` fills.
fn paged_list(m: &mut MedalState, tab: Tab) -> &mut Load<Vec<Content>> {
    if tab == Tab::Mine { &mut m.mine } else { &mut m.tagged }
}

/// A paged list's first page: loads it, or once loaded, merges it in (new
/// clips in front, changed ones updated). Cheap enough to do every few
/// seconds; the pages after it stay as they are.
///
/// WARNING: keep the regular refresh to this one page. Fetching the whole
/// list again every few seconds would hammer Medal's servers (see
/// `medal::PAGE`).
fn refresh_newest(m: &mut MedalState, tab: Tab, cx: &mut Context<AppView>) {
    if m.paging[tab as usize] {
        return;
    }
    m.paging[tab as usize] = true;
    if !matches!(paged_list(m, tab), Load::Ready(_)) {
        *paged_list(m, tab) = Load::Loading;
    }
    let client = m.client.clone();
    spawn_job(
        cx,
        move || {
            let c = crate::medal::Client::snapshot(&client);
            if tab == Tab::Mine { c.my_clips(crate::medal::PAGE, 0) } else { c.tagged_clips(crate::medal::PAGE, 0) }
        },
        move |this, r: anyhow::Result<Vec<Content>>, cx| {
            let m = &mut this.medal;
            m.paging[tab as usize] = false;
            let first = !matches!(paged_list(m, tab), Load::Ready(_));
            match r {
                Ok(page) if first => {
                    m.all_loaded[tab as usize] = (page.len() as u32) < crate::medal::PAGE;
                    *paged_list(m, tab) = Load::Ready(page);
                    cx.notify();
                }
                Ok(page) => {
                    if let Load::Ready(old) = paged_list(m, tab) {
                        let merged = merge_newest(old, page);
                        if *old != merged {
                            *old = merged;
                            cx.notify();
                        }
                    }
                }
                Err(e) if first => *paged_list(m, tab) = Load::Failed(format!("{e:#}")),
                // A failed refresh keeps the list already shown.
                Err(_) => {}
            }
        },
    );
}

/// The next page of a paged list (scrolled near its end).
///
/// WARNING: this is the only place a list grows past its first page, one
/// page per call, and only when its end is about to be shown. Don't make it
/// fetch ahead or fetch every page in one go: that would hold thousands of
/// clips in memory and hit Medal's servers with a burst of requests (see
/// `medal::PAGE`). Lists also cut back to one page when left (`trim_list`).
fn load_more(m: &mut MedalState, tab: Tab, cx: &mut Context<AppView>) {
    let have = match paged_list(m, tab) {
        Load::Ready(v) => v.len(),
        _ => return,
    };
    let waiting = m.more_after[tab as usize].map(|t| std::time::Instant::now() < t).unwrap_or(false);
    if m.paging[tab as usize] || m.all_loaded[tab as usize] || waiting {
        return;
    }
    m.paging[tab as usize] = true;
    let client = m.client.clone();
    spawn_job(
        cx,
        move || {
            let c = crate::medal::Client::snapshot(&client);
            let offset = have as u32;
            if tab == Tab::Mine { c.my_clips(crate::medal::PAGE, offset) } else { c.tagged_clips(crate::medal::PAGE, offset) }
        },
        move |this, r: anyhow::Result<Vec<Content>>, cx| {
            let m = &mut this.medal;
            m.paging[tab as usize] = false;
            let page = match r {
                Ok(page) => page,
                Err(_) => {
                    m.more_after[tab as usize] = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
                    return;
                }
            };
            // Measured again once the new clips are drawn.
            m.list_end.set(None);
            let short = (page.len() as u32) < crate::medal::PAGE;
            let mut done = short;
            if let Load::Ready(list) = paged_list(m, tab) {
                // Trimmed or reloaded meanwhile: this page no longer follows on.
                if list.len() != have {
                    return;
                }
                let before = list.len();
                for c in page {
                    if !list.iter().any(|x| x.id == c.id) {
                        list.push(c);
                    }
                }
                // Only repeats: Medal has nothing after them.
                done |= list.len() == before;
            }
            m.all_loaded[tab as usize] = done;
            cx.notify();
        },
    );
}

/// Lets go of the coin's drawn picture (off the dashboard).
fn drop_coin(this: &mut AppView, window: &mut gpui::Window) {
    this.medal.coin_big = false;
    if let Some((_, _, picture)) = this.medal.coin_img.take() {
        let _ = window.drop_image(picture);
    }
    for old in this.medal.coin_spare.drain(..) {
        let _ = window.drop_image(old);
    }
}

/// Off the Medal page: lets go of what only it shows (the coin's picture,
/// the clip lists' extra pages). Cheap when there's nothing to let go.
pub fn leave(this: &mut AppView, window: &mut gpui::Window) {
    drop_coin(this, window);
    trim_list(&mut this.medal, Tab::Mine);
    trim_list(&mut this.medal, Tab::Tagged);
}

/// Lets go of the pages after the first of a list no longer shown (they
/// load again when scrolled to).
fn trim_list(m: &mut MedalState, tab: Tab) {
    if let Load::Ready(v) = paged_list(m, tab) {
        if v.len() as u32 > crate::medal::PAGE {
            v.truncate(crate::medal::PAGE as usize);
            v.shrink_to_fit();
            m.all_loaded[tab as usize] = false;
        }
    }
}

fn load_tab(m: &mut MedalState, tab: Tab, cx: &mut Context<AppView>) {
    m.loaded_at[tab as usize] = Some(std::time::Instant::now());
    let client = m.client.clone();
    let fail = |e: anyhow::Error| format!("{e:#}");
    match tab {
        Tab::Home => {
            if !matches!(m.feed, Load::Ready(_)) {
                m.feed = Load::Loading;
            }
            m.busy_refresh = true;
            spawn_job(
                cx,
                move || {
                    let c = crate::medal::Client::snapshot(&client);
                    // The following list too: people whose newest clip is
                    // too old for Medal's following feed are still in it.
                    Ok((c.following_feed(30)?, c.my_clips(crate::medal::PAGE, 0).unwrap_or_default(), c.following().unwrap_or_default()))
                },
                move |this, r: anyhow::Result<(Vec<Content>, Vec<Content>, Vec<User>)>, cx| {
                    this.medal.busy_refresh = false;
                    match r {
                        Ok((feed, mine, following)) => {
                            fetch_feed_more(this, &feed, &following, cx);
                            // Your newest clips go in front of the whole list, if it's loaded.
                            let mine = match &this.medal.mine {
                                Load::Ready(old) => merge_newest(old, mine),
                                _ => {
                                    this.medal.all_loaded[Tab::Mine as usize] = (mine.len() as u32) < crate::medal::PAGE;
                                    mine
                                }
                            };
                            let changed = !matches!(&this.medal.feed, Load::Ready(v) if *v == feed) || !matches!(&this.medal.mine, Load::Ready(v) if *v == mine);
                            this.medal.feed = Load::Ready(feed);
                            this.medal.mine = Load::Ready(mine);
                            if changed {
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            if !matches!(this.medal.feed, Load::Ready(_)) {
                                this.medal.feed = Load::Failed(fail(e));
                            }
                        }
                    }
                },
            );
        }
        // Paged lists: the first page; once loaded, its newest page merged in.
        Tab::Mine | Tab::Tagged => refresh_newest(m, tab, cx),
        Tab::Friends => {
            if !matches!(m.friends, Load::Ready(_)) {
                m.friends = Load::Loading;
            }
            spawn_job(cx, move || crate::medal::Client::snapshot(&client).friends(), move |this, r, _| this.medal.friends = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
        }
        Tab::Notifications => {
            // Keep showing the old list while refreshing.
            if !matches!(m.notes, Load::Ready(_)) {
                m.notes = Load::Loading;
            }
            spawn_job(cx, move || crate::medal::Client::snapshot(&client).notifications(), move |this, r, _| this.medal.notes = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
        }
    }
}

impl AppView {
    fn medal_login(&mut self, cx: &mut Context<Self>) {
        let user = self.medal.user_input.read(cx).text().trim().to_string();
        let pass = self.medal.pass_input.read(cx).text().to_string();
        if user.is_empty() || pass.is_empty() {
            self.medal.error = Some("Enter your email (or username) and password".into());
            cx.notify();
            return;
        }
        self.medal.busy = true;
        self.medal.error = None;
        let client = self.medal.client.clone();
        spawn_job(cx, move || with_session(&client, |c| c.login(&user, &pass)), |this, r, cx| {
            this.medal.busy = false;
            this.medal.pass_input.update(cx, |i, cx| i.clear(cx));
            this.after_login(r, cx);
        });
        cx.notify();
    }

    /// "Continue with Google/Discord/…": opens Medal's sign-in page in the
    /// browser, then checks every 2 seconds until it's finished there.
    fn medal_browser_login(&mut self, provider: String, cx: &mut Context<Self>) {
        self.medal.error = None;
        self.medal.busy = true;
        self.medal.browser_gen += 1;
        let gen = self.medal.browser_gen;
        let client = self.medal.client.clone();
        let p = provider.clone();
        spawn_job(cx, move || crate::medal::Client::snapshot(&client).start_browser_login(&p), move |this, r, cx| {
            this.medal.busy = false;
            match r {
                Ok(login) => {
                    if crate::SIGN_IN_PAGE.load(std::sync::atomic::Ordering::Relaxed) {
                        crate::paths::log(format!("sign-in page for {provider}: {}", login.url.split('?').next().unwrap_or("")));
                    } else {
                        crate::win::shell_open(&login.url);
                    }
                    this.medal.browser = Some((provider, login.url, std::time::Instant::now()));
                    this.medal_poll_browser(login.callback_id, gen, cx);
                }
                Err(e) => this.medal.error = Some(format!("{e:#}")),
            }
        });
        cx.notify();
    }

    fn medal_poll_browser(&mut self, callback_id: String, gen: u64, cx: &mut Context<Self>) {
        let client = self.medal.client.clone();
        cx.spawn(async move |this, cx| {
            // Up to 10 minutes, like Medal's app.
            for _ in 0..300 {
                cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                let still_wanted = this.update(cx, |this, _| this.medal.browser_gen == gen && this.medal.browser.is_some()).unwrap_or(false);
                if !still_wanted {
                    return;
                }
                let (client2, id) = (client.clone(), callback_id.clone());
                let r = cx.background_executor().spawn(async move { with_session(&client2, |c| c.poll_browser_login(&id)) }).await;
                let done = this
                    .update(cx, |this, cx| {
                        if this.medal.browser_gen != gen {
                            return true;
                        }
                        let finished = match r {
                            Ok(None) => false,
                            Ok(Some(result)) => {
                                this.medal.browser = None;
                                let ok = matches!(result, LoginResult::Ok(_));
                                this.after_login(Ok(result), cx);
                                // Back to Luma once the browser part is done.
                                this.show_window(cx);
                                let _ = ok;
                                true
                            }
                            Err(e) => {
                                this.medal.browser = None;
                                this.medal.error = Some(format!("{e:#}"));
                                true
                            }
                        };
                        cx.notify();
                        finished
                    })
                    .unwrap_or(true);
                if done {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.medal.browser_gen == gen {
                    this.medal.browser = None;
                    this.medal.error = Some("The browser sign-in timed out. Try again.".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn medal_verify(&mut self, cx: &mut Context<Self>) {
        let Some(ch) = self.medal.challenge.clone() else { return };
        let cb = self.medal.challenge_callback.clone();
        let code = self.medal.code_input.read(cx).text().trim().to_string();
        self.medal.busy = true;
        let client = self.medal.client.clone();
        spawn_job(cx, move || with_session(&client, |c| c.verify_totp(&ch, &code, cb.as_deref())), |this, r, cx| {
            this.medal.busy = false;
            this.medal.code_input.update(cx, |i, cx| i.clear(cx));
            this.after_login(r, cx);
        });
        cx.notify();
    }

    fn after_login(&mut self, r: anyhow::Result<LoginResult>, cx: &mut Context<Self>) {
        match r {
            Ok(LoginResult::Ok(_)) => {
                self.medal.challenge = None;
                self.medal.challenge_callback = None;
                self.medal.error = None;
                load_profile(&self.medal, cx);
                self.medal.loaded_at = [None; 5];
                self.medal.load_view(cx);
                load_tab(&mut self.medal, Tab::Notifications, cx);
                self.notify("Signed in to Medal", true, cx);
            }
            Ok(LoginResult::NeedsCode { challenge, factors, callback }) => {
                self.medal.challenge = Some(challenge);
                self.medal.challenge_callback = callback;
                self.medal.error = if factors.iter().any(|f| f.eq_ignore_ascii_case("totp")) || factors.is_empty() {
                    None
                } else {
                    Some(format!("This account uses {} for 2-step sign-in; only authenticator codes work in Luma so far", factors.join(", ")))
                };
            }
            Err(e) => self.medal.error = Some(format!("{e:#}")),
        }
    }

    /// Opens a view; the ones after the current one in the history are dropped.
    pub fn medal_go(&mut self, view: View, cx: &mut Context<Self>) {
        let m = &mut self.medal;
        if *m.view() != view {
            m.hist.truncate(m.at + 1);
            m.hist.push(view);
            if m.hist.len() > 50 {
                m.hist.remove(0);
            }
            m.at = m.hist.len() - 1;
        }
        self.medal_show(cx);
    }

    pub fn medal_back(&mut self, cx: &mut Context<Self>) {
        if self.medal.can_back() {
            self.medal.at -= 1;
            self.medal_show(cx);
        }
    }

    pub fn medal_forward(&mut self, cx: &mut Context<Self>) {
        if self.medal.can_forward() {
            self.medal.at += 1;
            self.medal_show(cx);
        }
    }

    /// Shows the view `at` points to. Switches right away; data is only
    /// fetched again if it's been a minute.
    fn medal_show(&mut self, cx: &mut Context<Self>) {
        let m = &mut self.medal;
        m.menu_open = false;
        m.notes_open = false;
        m.game = None;
        m.list_end.set(None);
        let view = m.view().clone();
        if !matches!(view, View::Public | View::LinkOnly) {
            trim_list(m, Tab::Mine);
        }
        if view != View::Tagged {
            trim_list(m, Tab::Tagged);
        }
        match view {
            View::Profile(id) => {
                if m.profile.as_ref().map(|p| p.id != id).unwrap_or(true) {
                    load_profile_view(self, id, cx);
                }
            }
            _ => {
                m.profile = None;
                m.load_view(cx);
            }
        }
        cx.notify();
    }
}

pub fn render(this: &mut AppView, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    if !this.medal.signed_in() {
        return sign_in(this, cx);
    }
    // Showing again: if its data was let go while away, read it back.
    this.medal.away_since = None;
    if this.medal.unloaded {
        this.medal.unloaded = false;
        this.medal.restoring = true;
        load_disk_cache(true, cx);
    }
    let view = this.medal.view().clone();
    if view != View::Feed {
        // Not on the feed: the clip opened ahead for it isn't needed.
        drop_preloaded(this, window);
    }
    if view != View::Dashboard {
        drop_coin(this, window);
    }
    // (The title, bell and your picture are in top_bar(), which stays put
    // above the scrolling page.)
    let w = content_w(window);
    let body: AnyElement = match view {
        View::Dashboard => dashboard(this, w, window, cx),
        View::Tagged | View::Public | View::LinkOnly => clip_view(this, w, window, cx),
        View::Feed => feed_view(this, window, cx),
        View::Friends => friends(this, cx),
        View::Notifications => notes_page(this, cx),
        View::Profile(_) => profile_view(this, w, cx),
    };
    // One column, centred in wide windows; the top bar lines up with it.
    div()
        .px(px(PAGE_PAD)).pt(px(8.)).pb(px(24.))
        .flex()
        .justify_center()
        .child(
            div()
                .w(px(w))
                .flex()
                .flex_col()
                .gap(px(14.))
                .children(this.medal.error.clone().map(|e| muted(e).text_color(rgb(RED))))
                .child(body),
        )
        .into_any_element()
}

/// The Medal page's home: your profile card with the coin, and a tile for
/// each view.
fn dashboard(this: &mut AppView, avail: f32, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    // Wide: the profile card beside the tiles. Narrow: the card on top,
    // full width, and the tiles under it.
    const CARD_W: f32 = 340.;
    const SIDE_GAP: f32 = 20.;
    const TILE_GAP: f32 = 12.;
    let beside = avail >= CARD_W + SIDE_GAP + 3. * 180. + 2. * TILE_GAP;
    let card_w = if beside { CARD_W } else { avail };
    let tiles_w = if beside { avail - CARD_W - SIDE_GAP } else { avail };
    let (per_row, tile_w) = columns(tiles_w, 170., TILE_GAP, 3);
    let streamer = this.settings.app.streamer_mode;
    let profile: AnyElement = match this.medal.user.clone() {
        None => muted("Loading your profile…").into_any_element(),
        Some(u) => {
            let name = if streamer { "Your profile".to_string() } else if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() };
            let stat = |n: i64, label: &'static str| div().flex().items_baseline().gap(px(5.)).child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(count(n))).child(label);
            let handle = u.name.clone();
            div()
                .w(px(card_w))
                .flex_none()
                .px(px(24.))
                .py(px(28.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(14.))
                .rounded(px(18.))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .child(coin(this, &u, 132., false, window, cx))
                .children(tier_badge(this, &u))
                .children(test_tiers(this, cx))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(div().max_w_full().text_size(px(22.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(name))
                        .when(!streamer, |d| d.child(div().text_size(px(14.)).text_color(rgb(MUTED)).child(format!("@{}", u.name)))),
                )
                .child(div().flex().gap(px(24.)).text_size(px(13.)).text_color(rgb(MUTED)).child(stat(u.followers, "followers")).child(stat(u.following, "following")))
                .child(
                    div()
                        .id("dash-web")
                        .mt(px(4.))
                        .h(px(40.))
                        .px(px(18.))
                        .flex()
                        .items_center()
                        .rounded(px(99.))
                        .bg(rgb(PANEL_2))
                        .border_1()
                        .border_color(rgb(BORDER_2))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(BORDER_2)))
                        .child("Open on medal.tv")
                        .on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&format!("https://medal.tv/u/{handle}")))),
                )
                .into_any_element()
        }
    };

    // Counts on the tiles, once their lists are loaded.
    let mine = match &this.medal.mine {
        Load::Ready(v) => Some(v.clone()),
        _ => None,
    };
    let mine_all = this.medal.all_loaded[Tab::Mine as usize];
    let of_privacy = |p: u32| {
        mine.as_ref().map(|v| {
            let n = v.iter().filter(|c| c.privacy.unwrap_or(0) == p).count();
            // More may be on pages not loaded yet.
            if mine_all { n.to_string() } else { format!("{n}+") }
        })
    };
    let friends = match &this.medal.friends {
        Load::Ready(v) => Some(v.len().to_string()),
        _ => None,
    };
    let tagged = match &this.medal.tagged {
        Load::Ready(v) => Some(v.clone()),
        _ => None,
    };
    let tagged_all = this.medal.all_loaded[Tab::Tagged as usize];
    let tagged_n = tagged.as_ref().map(|v| if tagged_all { v.len().to_string() } else { format!("{}+", v.len()) });
    let notes = matches!(this.medal.notes, Load::Ready(_)).then(|| this.medal.unread().to_string());
    // (id, icon, its tile's colours (background, icon), title, count, view)
    let tiles = [
        ("tile-tagged", "tag", (ACCENT, BG), "Clips you're in", tagged_n, View::Tagged),
        ("tile-public", "globe", (0x1d2a36, BLUE), "Public clips", of_privacy(0), View::Public),
        ("tile-link", "link-2", (BORDER_2, SOFT), "Link only", of_privacy(1), View::LinkOnly),
        ("tile-feed", "film-strip", (BORDER_2, SOFT), "Feed", None, View::Feed),
        ("tile-friends", "users", (BORDER_2, SOFT), "Friends", friends, View::Friends),
        ("tile-notes", "bell-2", (0x352c12, GOLD), "Notifications", notes, View::Notifications),
    ];
    let mut rows = div().w(px(tiles_w)).flex_none().flex().flex_col().gap(px(TILE_GAP));
    let mut tiles = tiles.into_iter().peekable();
    while tiles.peek().is_some() {
        // Beside the card, the rows share its height (the tiles stretch).
        let mut row = div().flex().gap(px(TILE_GAP)).when(beside, |d| d.flex_1());
        for _ in 0..per_row {
            let Some((id, icon_name, (bg, fg), label, n, view)) = tiles.next() else { break };
            row = row.child(
                div()
                    .id(id)
                    .w(px(tile_w))
                    .flex_none()
                    .min_h(px(150.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .rounded(px(16.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL_2)).border_color(rgb(BORDER_2)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().size(px(36.)).flex_none().rounded(px(10.)).bg(rgb(bg)).flex().items_center().justify_center().child(icon(icon_name, 18., rgb(fg))))
                            .children(n.map(|n| div().text_size(px(24.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(n))),
                    )
                    .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.medal_go(view.clone(), cx))),
            );
        }
        rows = rows.child(row);
    }
    // The newest clips you're tagged in, under the tiles.
    let preview = tagged.filter(|v| !v.is_empty()).map(|v| {
        let head = div()
            .flex()
            .items_baseline()
            .gap(px(10.))
            .child(div().text_size(px(20.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child("Clips you're in"))
            .child(div().flex_1())
            .child(
                div()
                    .id("tagged-all")
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(ACCENT_HOVER))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child("See all")
                    .on_click(cx.listener(|this, _, _, cx| this.medal_go(View::Tagged, cx))),
            );
        // One full row, however many fit across.
        let (across, _) = columns(avail, CARD_MIN_W, CARD_GAP, usize::MAX);
        let cards = clip_cards(this, v.into_iter().take(across).collect(), true, avail, cx);
        div().flex().flex_col().gap(px(14.)).child(head).child(cards)
    });
    // The coin enlarged over everything, while it's open.
    let big_coin = match (this.medal.coin_big && !super::perf_mode(), this.medal.user.clone()) {
        (true, Some(u)) => Some(coin_overlay(this, &u, window, cx)),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(28.))
        .child(
            // Beside: the card and the tiles end on the same line (the
            // shorter of the two stretches). Stacked: each its own height.
            div().flex().when(!beside, |d| d.flex_col().items_start()).gap(px(SIDE_GAP)).child(profile).child(rows),
        )
        .children(preview)
        .children(big_coin)
        .into_any_element()
}

/// Inter Tight, for the clip count on the coin's back.
const COIN_FONTS: [&[u8]; 2] = [include_bytes!("../../assets/fonts/InterTight-Bold.ttf"), include_bytes!("../../assets/fonts/InterTight-ExtraBold.ttf")];

/// Your picture as a 3D coin you can spin: drag it sideways (or click it to
/// flip it). Its back shows how many clips you've posted. Drawn by
/// `coin::draw` again each frame it turns. `big`: the enlarged one over the
/// dimmed page. Only the one showing is live (it turns, takes the mouse and
/// is drawn at its size); the other just shows the same picture, so the two
/// sizes never take turns redrawing it.
fn coin(this: &mut AppView, u: &User, size: f32, big: bool, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    // Performance mode: a plain coin (no wings or rim stars), drawn once on
    // the CPU when it changes, no spinning or enlarging; a click flips it
    // straight to the other face.
    let perf = super::perf_mode();
    let live = big == (this.medal.coin_big && !perf);
    let sp = &mut this.medal.spin;
    if perf && sp.moving() {
        sp.angle = sp.target.unwrap_or_else(|| settle_face(sp.angle, sp.vel)).rem_euclid(360.);
        sp.vel = 0.;
        sp.target = None;
        sp.last = None;
    } else if live && sp.moving() {
        sp.step();
        window.request_animation_frame();
    }
    let dragging = sp.drag.is_some();
    let angle = sp.angle;

    // The face pictures, made in the background; again when your picture
    // arrives or the count changes.
    let pic = images::remote(&u.avatar, cx);
    // Medal's count; if its reply had none, the clips loaded so far ("50+"
    // while there are more pages).
    let n = match clip_total(this, u) {
        Some((c, true)) => count(c),
        Some((c, false)) => format!("{}+", count(c)),
        None => "–".to_string(),
    };
    let tier = super::coin::tier_for(clip_total(this, u).map(|(c, _)| c).unwrap_or(0));
    // Your handle on the back, left off in streamer mode (like the card).
    let handle = if this.settings.app.streamer_mode { String::new() } else { u.name.clone() };
    let key = format!("{}|{}|{n}|{tier}|{handle}|{perf}", u.avatar, pic.is_some());
    if this.medal.coin_key != key {
        this.medal.coin_key = key.clone();
        spawn_job(
            cx,
            move || {
                use super::coin;
                let front = pic.as_deref().and_then(coin::front_face).unwrap_or_else(coin::blank_face);
                let back = coin::back_face(&handle, &n, tier, &COIN_FONTS).unwrap_or_else(|| image::RgbaImage::from_pixel(coin::TEX, coin::TEX, image::Rgba([0xff, 0x5a, 0x3c, 255])));
                // No wings (or the stars on them) in performance mode: a
                // smaller picture to draw and no wings texture to keep.
                let wings = if perf { None } else { coin::wings(tier) };
                Ok(Arc::new(coin::Faces { front, back, tier, wings }))
            },
            move |this, r: anyhow::Result<Arc<super::coin::Faces>>, cx| {
                if let (true, Ok(faces)) = (this.medal.coin_key == key, r) {
                    this.medal.coin_faces = Some(faces);
                    // Drawn again with the new faces.
                    if let Some(drawn) = this.medal.coin_img.as_mut() {
                        drawn.0 = f32::NAN;
                    }
                    cx.notify();
                }
            },
        );
    }
    // Pictures replaced since the last frame: let go of them here, where
    // the window is to hand.
    for old in this.medal.coin_spare.drain(..) {
        let _ = window.drop_image(old);
    }
    // Ray traced in the background, one picture at a time: the page keeps
    // showing the newest one finished, and the next starts from wherever
    // the coin has got to by then. So rendering never waits on it, and it
    // never draws more than one frame's worth at once. Turns of under a
    // tenth of a degree aren't drawn again.
    let px_n = (size * window.scale_factor()).round().max(1.) as u32;
    let want = (angle * 10.).round() / 10.;
    if let (Some(faces), false, true) = (this.medal.coin_faces.clone(), this.medal.coin_busy, live) {
        let stale = this.medal.coin_img.as_ref().map(|(a, p, _)| *a != want || *p != px_n).unwrap_or(true);
        // At most about 60 a second while it turns: a faster screen would
        // otherwise have it traced every refresh. Too soon: look again
        // next frame, so the last angle still gets drawn.
        let soon = this.medal.coin_started.map(|t| t.elapsed() < std::time::Duration::from_millis(16)).unwrap_or(false);
        if stale && soon {
            window.request_animation_frame();
        } else if stale {
            this.medal.coin_started = Some(std::time::Instant::now());
            this.medal.coin_busy = true;
            let used = faces.clone();
            spawn_job(
                cx,
                // On the GPU when it can be; on the CPU otherwise. Always the
                // CPU in performance mode, which then lets go of the GPU.
                move || {
                    if perf {
                        super::coin_gpu::release();
                        return Ok(super::coin::draw(&faces, want, px_n));
                    }
                    Ok(super::coin_gpu::draw(&faces, want, px_n).unwrap_or_else(|| super::coin::draw(&faces, want, px_n)))
                },
                move |this, r: anyhow::Result<image::RgbaImage>, cx| {
                    this.medal.coin_busy = false;
                    let Ok(pixels) = r else { return };
                    // Made from faces since replaced: shown, but drawn again.
                    let current = this.medal.coin_faces.as_ref().map(|f| Arc::ptr_eq(f, &used)).unwrap_or(false);
                    let picture = Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)]));
                    if let Some((_, _, old)) = this.medal.coin_img.replace((if current { want } else { f32::NAN }, px_n, picture)) {
                        this.medal.coin_spare.push(old);
                    }
                    cx.notify();
                },
            );
        }
    }
    // With wings the picture is wider and taller than the coin, spilling
    // out round it (the coin keeps its place in the layout).
    let (l, t, w, h) = this.medal.coin_faces.as_deref().map(super::coin::picture_rect).unwrap_or((0., 0., 1., 1.));
    let drawn: AnyElement = match &this.medal.coin_img {
        Some((_, _, picture)) => img(picture.clone()).absolute().left(px(size * l)).top(px(size * t)).w(px(size * w)).h(px(size * h)).into_any_element(),
        None => div().size(px(size)).rounded(px(size)).bg(rgb(PANEL_2)).into_any_element(),
    };
    // While dragging, follow the mouse anywhere in the window.
    let watcher = dragging.then(|| {
        let entity = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            coin_move(this, f32::from(ev.position.x), cx);
                        } else {
                            coin_up(this, cx);
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                        e.update(cx, |this, cx| coin_up(this, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    });
    // On the small coin: a button to see it big.
    let enlarge = (!big && live && !perf).then(|| {
        div()
            .id("coin-enlarge")
            .absolute()
            .right(px(-6.))
            .bottom(px(-2.))
            .size(px(28.))
            .rounded(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER_2))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER_2)))
            .child(icon("maximize", 13., rgb(SOFT)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.medal.coin_big = true;
                // Focused, so Esc reaches the app's keys to close it.
                this.focus.focus(window);
                cx.notify();
            }))
    });
    div()
        .id(if big { "coin-big" } else { "coin" })
        .relative()
        .size(px(size))
        // Room above for wings that sweep up past the coin.
        .mt(px((-t * size - 16.).max(0.)))
        .flex_none()
        .when(live && dragging, |d| d.cursor_grabbing())
        .when(live && !dragging, |d| d.cursor_grab())
        .child(drawn)
        .children(live.then_some(watcher).flatten())
        .children(enlarge)
        .when(live, |d| {
            d.on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                let sp = &mut this.medal.spin;
                if super::perf_mode() {
                    // Straight to the other face, no turning in between.
                    sp.angle = ((sp.angle / 180.).round() * 180. + 180.).rem_euclid(360.);
                    sp.vel = 0.;
                    sp.target = None;
                    sp.last = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                sp.drag = Some((f32::from(e.position.x), std::time::Instant::now()));
                sp.dragged = 0.;
                sp.vel = 0.;
                sp.target = None;
                sp.last = None;
                // Not a click on the dimmed page behind the big one.
                cx.stop_propagation();
                cx.notify();
            }))
        })
        .into_any_element()
}

/// Closes the enlarged coin (Esc); `false` if it wasn't open.
pub fn close_big_coin(this: &mut AppView) -> bool {
    let open = this.medal.coin_big;
    this.medal.coin_big = false;
    this.medal.spin.drag = None;
    open
}

/// The coin enlarged over the dimmed page, to spin it big: drag to spin,
/// click to flip; click outside it or the close button to go back.
fn coin_overlay(this: &mut AppView, u: &User, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    // As big as fits with room for the wings and the badge under it.
    let (_, _, pw, ph) = this.medal.coin_faces.as_deref().map(super::coin::picture_rect).unwrap_or((0., 0., 1., 1.));
    let size = (vw * 0.82 / pw).min(vh * 0.62 / ph).clamp(120., 560.);
    let close = |this: &mut AppView, cx: &mut Context<AppView>| {
        this.medal.coin_big = false;
        // Let go of a drag in progress, so the small coin doesn't think
        // it's still being held.
        this.medal.spin.drag = None;
        cx.notify();
    };
    let backdrop = div()
        .id("coin-backdrop")
        .w(px(vw))
        .h(px(vh))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(18.))
        .bg(gpui::rgba(0x000000c0))
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| close(this, cx)))
        .child(
            div()
                .id("coin-big-close")
                .absolute()
                .top(px(20.))
                .right(px(20.))
                .size(px(36.))
                .rounded(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(PANEL_2))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER_2)))
                .child(icon("x", 16., rgb(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
        )
        .child(
            // The coin and its badge: clicks here don't close it.
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(18.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(coin(this, u, size, true, window, cx))
                .children(tier_badge(this, u))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("Drag to spin · click to flip · Esc to close")),
        );
    gpui::deferred(gpui::anchored().position(gpui::point(px(0.), px(0.))).child(backdrop)).with_priority(3).into_any_element()
}

/// How many clips you've posted on Medal: Medal's count, else the clips
/// loaded so far. `true` when it's exact (not "at least").
fn clip_total(this: &AppView, u: &User) -> Option<(i64, bool)> {
    if let Some(c) = this.medal.test_clips {
        return Some((c, true));
    }
    match &this.medal.mine {
        _ if u.clips > 0 => Some((u.clips, true)),
        Load::Ready(v) => Some((v.len() as i64, this.medal.all_loaded[Tab::Mine as usize])),
        _ => None,
    }
}

/// For testing (debug builds only): a button per tier that shows the coin
/// and badge as if you had that many clips, and "Real" to go back.
fn test_tiers(this: &AppView, cx: &mut Context<AppView>) -> Option<AnyElement> {
    use super::coin::TIERS;
    if !cfg!(debug_assertions) {
        return None;
    }
    // A count partway into each tier, so the progress bar shows too.
    let pick = |i: usize| match TIERS.get(i + 1) {
        Some(next) => TIERS[i].min + (next.min - TIERS[i].min) * 2 / 5,
        None => TIERS[i].min + 204,
    };
    let chip = |id: SharedString, label: SharedString, color: u32, on: bool, clips: Option<i64>| {
        div()
            .id(id)
            .px(px(7.))
            .py(px(2.))
            .rounded(px(99.))
            .border_1()
            .border_color(rgb(if on { color } else { BORDER_2 }))
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(if on { color } else { MUTED }))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(color)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.medal.test_clips = clips;
                cx.notify();
            }))
    };
    let mut row = div().flex().flex_wrap().justify_center().gap(px(4.)).child(chip("test-tier-real".into(), "Real".into(), TEXT, this.medal.test_clips.is_none(), None));
    for (i, t) in TIERS.iter().enumerate() {
        let clips = pick(i);
        let on = this.medal.test_clips.map(super::coin::tier_for) == Some(i);
        row = row.child(chip(format!("test-tier-{i}").into(), t.name.into(), t.color, on, Some(clips)));
    }
    Some(div().flex().flex_col().items_center().gap(px(4.)).child(div().text_size(px(10.)).text_color(rgb(MUTED)).child("Test tier (debug build)")).child(row).into_any_element())
}

/// Under the coin: its tier, and how far it is to the next one.
fn tier_badge(this: &AppView, u: &User) -> Option<AnyElement> {
    use super::coin::{tier_for, TIERS};
    let (clips, _) = clip_total(this, u)?;
    let i = tier_for(clips);
    let t = &TIERS[i];
    let next = TIERS.get(i + 1);
    let (frac, note) = match next {
        Some(nx) => {
            let span = (nx.min - t.min).max(1) as f32;
            (((clips - t.min) as f32 / span).clamp(0., 1.), format!("{} more to {}", count(nx.min - clips), nx.name))
        }
        None => (1., "Top tier".to_string()),
    };
    const BAR_W: f32 = 180.;
    Some(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(99.))
                    .border_1()
                    .border_color(rgb(t.color))
                    .text_color(rgb(t.color))
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::EXTRA_BOLD)
                    .child(icon("star-filled", 12., rgb(t.color)))
                    .child(format!("{} coin", t.name)),
            )
            .child(
                div()
                    .w(px(BAR_W))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(rgb(BORDER_2))
                    .child(div().h_full().w(px(BAR_W * frac)).rounded(px(2.)).bg(rgb(t.color))),
            )
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(note))
            .into_any_element(),
    )
}

/// Degrees the coin turns for each pixel the mouse moves.
const COIN_DEG_PER_PX: f32 = 1.3;

fn coin_move(this: &mut AppView, x: f32, cx: &mut Context<AppView>) {
    let sp = &mut this.medal.spin;
    let Some((last_x, last_t)) = sp.drag else { return };
    let now = std::time::Instant::now();
    let dt = now.duration_since(last_t).as_secs_f32().max(0.001);
    let turn = (x - last_x) * COIN_DEG_PER_PX;
    sp.angle += turn;
    // Smoothed, so one jumpy event doesn't decide the spin.
    sp.vel = sp.vel * 0.6 + turn / dt * 0.4;
    sp.dragged += (x - last_x).abs();
    sp.drag = Some((x, now));
    cx.notify();
}

fn coin_up(this: &mut AppView, cx: &mut Context<AppView>) {
    let sp = &mut this.medal.spin;
    let Some((_, last_t)) = sp.drag.take() else { return };
    sp.last = None;
    if sp.dragged < 3. {
        // A click: flip it over.
        sp.vel = 0.;
        sp.flip();
        cx.notify();
        return;
    }
    if last_t.elapsed().as_millis() > 80 {
        // Held still before letting go: no spin.
        sp.vel = 0.;
    }
    sp.vel = sp.vel.clamp(-2400., 2400.);
    sp.target = None;
    cx.notify();
}

/// The clips you're tagged in, or your public or link-only clips, with a
/// chip per game.
fn clip_view(this: &mut AppView, avail: f32, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let (source, keep, empty): (&Load<Vec<Content>>, Option<u32>, &str) = match this.medal.view() {
        View::Tagged => (&this.medal.tagged, None, "Nobody has tagged you in a clip yet."),
        View::LinkOnly => (&this.medal.mine, Some(1), "No link-only clips yet."),
        _ => (&this.medal.mine, Some(0), "No public clips yet."),
    };
    // Someone else's clips show who posted them.
    let show_author = keep.is_none();
    let list: Vec<Content> = match source {
        Load::Idle | Load::Loading => return muted("Loading…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v.iter().filter(|c| keep.map(|p| c.privacy.unwrap_or(0) == p).unwrap_or(true)).cloned().collect(),
    };
    // The next page loads once the list's end comes within a screen of view.
    let tab = if keep.is_none() { Tab::Tagged } else { Tab::Mine };
    let more = !this.medal.all_loaded[tab as usize];
    if more {
        match this.medal.list_end.get() {
            Some(top) if top < f32::from(window.viewport_size().height) * 2. => load_more(&mut this.medal, tab, cx),
            Some(_) => {}
            // Not drawn yet: one more frame to measure it.
            None => window.request_animation_frame(),
        }
    }
    if list.is_empty() && !more {
        return muted(empty).into_any_element();
    }
    // Games, the one with most clips first.
    let mut games: Vec<(String, usize)> = Vec::new();
    for c in list.iter().filter(|c| !c.game.is_empty()) {
        match games.iter_mut().find(|(g, _)| *g == c.game) {
            Some(g) => g.1 += 1,
            None => games.push((c.game.clone(), 1)),
        }
    }
    games.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let pick = this.medal.game.clone().filter(|g| games.iter().any(|(x, _)| x == g));
    let shown: Vec<Content> = list.into_iter().filter(|c| pick.as_ref().map(|g| c.game == *g).unwrap_or(true)).collect();
    let chips = (games.len() > 1).then(|| {
        let mut row = div().flex().flex_wrap().gap(px(8.)).child(chip("game-all", "All games", pick.is_none()).on_click(cx.listener(|this, _, _, cx| {
            this.medal.game = None;
            cx.notify();
        })));
        for (i, (g, _)) in games.into_iter().enumerate() {
            let on = pick.as_deref() == Some(g.as_str());
            row = row.child(chip(SharedString::from(format!("game-{i}")), g.clone(), on).on_click(cx.listener(move |this, _, _, cx| {
                this.medal.game = if on { None } else { Some(g.clone()) };
                cx.notify();
            })));
        }
        row
    });
    let end = this.medal.list_end.clone();
    let loading_more = this.medal.paging[tab as usize];
    div()
        .id("clip-view")
        .flex()
        .flex_col()
        .gap(px(14.))
        .children(chips)
        .child(clip_cards(this, shown, show_author, avail, cx))
        .when(more, |d| {
            d.child(
                div()
                    .relative()
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .when(loading_more, |d| d.child(muted("Loading more…")))
                    .child(canvas(move |b, _, _| end.set(Some(f32::from(b.origin.y))), |_, _, _, _| {}).absolute().size_full()),
            )
        })
        // Scrolling: check again whether the end is near.
        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
        .into_any_element()
}

/// Notifications as a page of their own (the bell's list, full size).
fn notes_page(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let mut list = div().w_full().max_w(px(680.)).rounded(px(14.)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER)).py(px(6.)).flex().flex_col();
    match &this.medal.notes {
        Load::Idle | Load::Loading => list = list.child(div().p(px(16.)).child(muted("Loading…"))),
        Load::Failed(e) => list = list.child(div().p(px(16.)).child(muted(format!("Couldn't load: {e}")).text_color(rgb(RED)))),
        Load::Ready(v) if v.is_empty() => list = list.child(div().p(px(16.)).child(muted("No notifications."))),
        Load::Ready(v) => {
            for n in v.clone() {
                list = list.child(note_row(n, cx));
            }
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .when(this.medal.unread() > 0, |d| d.child(div().flex().child(mark_all_read("notes-page-read-all", cx))))
        .child(list)
        .into_any_element()
}

/// The Medal page's top row (title, notifications bell, your picture and its
/// menu). Drawn above the page's scrolling part, so it stays in view while
/// the feed scrolls. None when signed out (the sign-in page has its own).
pub fn top_bar(this: &mut AppView, window: &gpui::Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    if !this.medal.signed_in() {
        return None;
    }
    let title = match this.medal.view() {
        View::Dashboard => "Home",
        View::Tagged => "Clips you're in",
        View::Public => "Public clips",
        View::LinkOnly => "Link only",
        View::Feed => "Feed",
        View::Friends => "Friends",
        View::Notifications => "Notifications",
        View::Profile(_) => "Profile",
    };
    let w = content_w(window);
    Some(
        div()
            .flex_none()
            .px(px(PAGE_PAD))
            .pt(px(24.))
            .pb(px(14.))
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(w))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().min_w(px(0.)).truncate().text_size(px(22.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(title))
                    .child(div().flex_1())
                    .child(refresh_button(this, cx))
                    .child(notes_button(this, cx))
                    .child(account_menu(this, cx)),
            )
            .into_any_element(),
    )
}

/// A provider's logo.
fn brand(p: &str) -> &'static str {
    match p {
        "discord" => "brand-discord",
        "google" => "brand-google",
        "tiktok" => "brand-tiktok",
        "steam" => "brand-steam",
        "twitter" => "brand-twitter",
        "riot" => "brand-riot",
        "roblox" => "brand-roblox",
        "nexon" => "brand-nexon",
        "facebook" => "brand-facebook",
        "apple" => "brand-apple",
        "xbox" => "brand-xbox",
        _ => "globe",
    }
}

/// The sign-in card: what it's for, then one of three steps (pick how to sign
/// in, finish in the browser, or enter a two-step code).
fn sign_in(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    const W: f32 = 440.;
    const PAD: f32 = 28.;
    const GAP: f32 = 8.;
    const ACROSS: f32 = 6.;
    let m = &this.medal;
    let head = |mark: &'static str, title: &'static str, text: String| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(52.)).mb(px(6.)).rounded(px(16.)).bg(rgba(0xf4f1ec10)).flex().items_center().justify_center().child(icon(mark, 24., rgb(ACCENT))))
            .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::EXTRA_BOLD).text_center().child(title))
            .child(muted(text).text_center())
    };
    let error = m.error.clone().map(|e| {
        div().px(px(12.)).py(px(9.)).rounded(px(10.)).bg(gpui::Hsla::from(rgb(RED)).opacity(0.12)).text_size(px(13.)).text_color(rgb(RED)).child(e)
    });
    let body = if let Some((provider, url, _)) = m.browser.clone() {
        let name = medal::provider_label(&provider);
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(head(brand(&provider), "Finish in your browser", format!("Sign in with {name} there, and Luma comes back on its own.")))
            .child(
                div()
                    .flex()
                    .gap(px(GAP))
                    .child(button("medal-cancel-browser", "Cancel").flex_1().on_click(cx.listener(|this, _, _, cx| {
                        this.medal.browser = None;
                        this.medal.browser_gen += 1;
                        cx.notify();
                    })))
                    .child(button("medal-reopen", "Open the page again").flex_1().on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&url)))),
            )
    } else if m.challenge.is_some() {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(head("check-circle", "Two-step sign-in", "Enter the code from your authenticator app.".into()).mb(px(8.)))
            .child(field(m.code_input.clone()).h(px(42.)))
            .children(error)
            .child(primary("medal-verify", if m.busy { "Checking…" } else { "Verify" }).h(px(42.)).on_click(cx.listener(|this, _, _, cx| this.medal_verify(cx))))
            .child(button("medal-cancel", "Back").h(px(42.)).on_click(cx.listener(|this, _, _, cx| {
                this.medal.challenge = None;
                this.medal.error = None;
                cx.notify();
            })))
    } else {
        // A whole number of these fills the card.
        let tile = ((W - 2. * PAD - 2. - (ACROSS - 1.) * GAP) / ACROSS).floor();
        let mut tiles = div().flex().flex_wrap().justify_center().gap(px(GAP));
        for p in m.providers.clone() {
            let tip = format!("Continue with {}", medal::provider_label(&p));
            tiles = tiles.child(
                div()
                    .id(SharedString::from(format!("prov-{p}")))
                    .w(px(tile))
                    .h(px(46.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .cursor_pointer()
                    .when(m.busy, |d| d.opacity(0.5))
                    .hover(|s| s.bg(rgba(0xf4f1ec14)).border_color(rgb(MUTED)))
                    .active(|s| s.opacity(0.7))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into())
                    .child(icon(brand(&p), 19., rgb(TEXT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.medal.busy {
                            this.medal_browser_login(p.clone(), cx);
                        }
                    })),
            );
        }
        let line = || div().flex_1().h(px(1.)).bg(rgb(BORDER));
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(head("sparkle", "Sign in to Medal", "Share your clips, and see what your friends post.".into()))
            .child(tiles)
            .child(div().flex().items_center().gap(px(12.)).child(line()).child(muted("or with your email").text_size(px(12.))).child(line()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(field(m.user_input.clone()).h(px(42.)))
                    .child(field(m.pass_input.clone()).h(px(42.)))
                    .children(error)
                    .child(primary("medal-login", if m.busy { "One moment…" } else { "Sign in" }).h(px(42.)).mt(px(4.)).on_click(cx.listener(|this, _, _, cx| {
                        if !this.medal.busy {
                            this.medal_login(cx);
                        }
                    }))),
            )
    };
    let small = |text: &'static str| muted(text).text_size(px(12.)).text_center();
    div()
        .px(px(28.))
        .py(px(40.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(18.))
        .child(card().w(px(W)).p(px(PAD)).rounded(px(20.)).child(body))
        .child(
            div()
                .w(px(W - 2. * PAD))
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(m.browser.is_none() && m.challenge.is_none(), |d| d.child(small("Your password goes straight to Medal. Luma only keeps you signed in, in Windows Credential Manager.")))
                .child(small("Luma isn't made by Medal. It uses Medal's private API, which may stop working when Medal changes it, and Medal could restrict accounts that use it.")),
        )
        .into_any_element()
}

/// Clip cards (thumbnail, title, who/what, like, comments, copy link).
/// Click the thumbnail to play it in Luma; click the poster's name for their profile.
/// `avail`: the width they fill (as many across as fit, at least
/// `CARD_MIN_W` each).
fn clip_cards(this: &mut AppView, list: Vec<Content>, show_author: bool, avail: f32, cx: &mut Context<AppView>) -> AnyElement {
    let feed = show_author;
    let (_, card_w) = columns(avail, CARD_MIN_W, CARD_GAP, usize::MAX);
    let thumb_h = (card_w * 9. / 16.).round();
    let mut grid = div().w(px(avail)).flex().flex_wrap().gap(px(CARD_GAP));
    for c in list {
        let thumb = images::remote(&c.thumbnail, cx);
        let loading = this.medal.watching.as_ref().filter(|(w, _)| w == &c.id).map(|(_, p)| p.load(std::sync::atomic::Ordering::Relaxed));
        let id = c.id.clone();
        let url = c.url.clone();
        let liked = c.liked;
        let mut actions = div().flex().gap(px(6.));
        actions = actions.child(
            button(SharedString::from(format!("like-{id}")), format!("{} {}", if liked { "♥" } else { "♡" }, count(c.likes)))
                .px(px(8.))
                .py(px(4.))
                .text_size(px(12.))
                .text_color(rgb(if liked { RED } else { MUTED }))
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| toggle_like(this, &id, liked, cx)
                })),
        );
        actions = actions.child(
            button(SharedString::from(format!("cm-{id}")), format!("💬 {}", count(c.comments))).px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| open_comments(this, id.clone(), cx)
            })),
        );
        actions = actions.child(button(SharedString::from(format!("lnk-{id}")), "Copy link").px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
            let url = url.clone();
            move |this, _, _, cx| {
                if crate::win::copy_text_to_clipboard(&url) {
                    this.notify("Link copied", true, cx);
                } else {
                    this.notify("Couldn't copy the link. Try again.", false, cx);
                }
            }
        })));
        let comments_open = this.medal.comments.as_ref().filter(|(cid, _, _)| cid == &id).map(|(_, l, input)| (match l {
            Load::Ready(v) => v.clone(),
            _ => Vec::new(),
        }, matches!(l, Load::Loading), input.clone()));
        grid = grid.child(
            div()
                .w(px(card_w))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .id(SharedString::from(format!("th-{id}")))
                        .relative()
                        .cursor_pointer()
                        .child(images::picture(thumb, card_w, thumb_h, 10.))
                        // A play sign (or the download progress) over the thumbnail.
                        .child(
                            div().absolute().top_0().left_0().right_0().bottom_0().flex().items_center().justify_center().child(
                                div()
                                    .min_w(px(44.))
                                    .h(px(44.))
                                    .px(px(10.))
                                    .rounded(px(22.))
                                    .bg(rgba(0x0a0a0bb0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(match loading {
                                        Some(p) => div().child(format!("{}%", p / 10)).into_any_element(),
                                        None => icon("play", 18., rgb(TEXT)).into_any_element(),
                                    }),
                            ),
                        )
                        .on_click(cx.listener({
                            let c = c.clone();
                            move |this, _, _, cx| watch(this, c.clone(), cx)
                        })),
                )
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(if c.title.is_empty() { "Untitled".to_string() } else { c.title.clone() }))
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .when(feed && !c.author.is_empty(), |d| {
                            let author_id = c.author_id.clone();
                            d.child(
                                div()
                                    .id(SharedString::from(format!("au-{id}")))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(SOFT))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(rgb(ACCENT)))
                                    .child(c.author.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !author_id.is_empty() {
                                            open_profile(this, author_id.clone(), cx);
                                        }
                                    })),
                            )
                            .child("·")
                        })
                        .child(format!("{} · {} views", c.game, count(c.views))),
                )
                .child(actions)
                .children(comments_open.map(|(list, loading, input)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(rgb(PANEL))
                        .when(loading, |d| d.child(muted("Loading comments…")))
                        .children(list.into_iter().take(20).map(|cm| div().text_size(px(12.)).child(format!("{}: {}", cm.author, cm.text))))
                        .child(field(input))
                })),
        );
    }
    grid.into_any_element()
}

fn open_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    if this.medal.comments.as_ref().map(|c| c.0 == id).unwrap_or(false) {
        this.medal.comments = None;
        cx.notify();
        return;
    }
    load_comments(this, id, cx);
}

/// Shows a clip's comments: loads the ones already posted, with a box to
/// write one (Enter or Post sends it).
fn load_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    let input = cx.new(|cx| TextInput::new(cx, "Add a comment…", ""));
    {
        let id = id.clone();
        cx.subscribe(&input, move |this, input, _: &Submitted, cx| post_comment(this, id.clone(), input, cx)).detach();
    }
    this.medal.comments = Some((id.clone(), Load::Loading, input));
    refresh_comments(this, id, cx);
    cx.notify();
}

/// Fetches a clip's comments again (keeps showing the old list meanwhile).
fn refresh_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    let client = this.medal.client.clone();
    let for_id = id.clone();
    spawn_job(cx, move || crate::medal::Client::snapshot(&client).comments(&id), move |this, r, cx| {
        if let Some(cm) = this.medal.comments.as_mut().filter(|c| c.0 == for_id) {
            match r {
                Ok(list) => cm.1 = Load::Ready(list),
                // A failed refresh keeps the comments already shown.
                Err(e) if !matches!(cm.1, Load::Ready(_)) => cm.1 = Load::Failed(format!("{e:#}")),
                Err(_) => {}
            }
            cx.notify();
        }
    });
}

/// Posts what's in `input` as a comment on clip `id`, then reloads the list.
fn post_comment(this: &mut AppView, id: String, input: Entity<TextInput>, cx: &mut Context<AppView>) {
    let text = input.read(cx).text().trim().to_string();
    if text.is_empty() {
        return;
    }
    input.update(cx, |i, cx| i.clear(cx));
    let client = this.medal.client.clone();
    let for_id = id.clone();
    spawn_job(cx, move || {
        let c = crate::medal::Client::snapshot(&client);
        c.comment(&id, &text)?;
        c.comments(&id)
    }, move |this, r, cx| match r {
        Ok(list) => {
            if let Some(cm) = this.medal.comments.as_mut().filter(|c| c.0 == for_id) {
                cm.1 = Load::Ready(list);
            }
            cx.notify();
        }
        Err(e) => this.notify(format!("Comment failed: {e:#}"), false, cx),
    });
}

/// How often the popout's comments are checked for new ones.
const COMMENTS_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

fn friends(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let list = match &this.medal.friends {
        Load::Idle | Load::Loading => return muted("Loading…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v.clone(),
    };
    if list.is_empty() {
        return muted("No friends on Medal yet.").into_any_element();
    }
    let mut col = div().flex().flex_col().gap(px(8.));
    for u in list {
        let name = u.name.clone();
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(images::avatar(&u.avatar, 32., cx))
                .child(div().flex().flex_col().child(div().text_size(px(14.)).child(if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() })).child(muted(format!("@{}", u.name))))
                .child(div().flex_1())
                .child(button(SharedString::from(format!("prof-{}", u.id)), "Profile").on_click(cx.listener({
                    let id = u.id.clone();
                    let _ = &name;
                    move |this, _, _, cx| open_profile(this, id.clone(), cx)
                }))),
        );
    }
    col.into_any_element()
}


/// Fetches the view again now (otherwise it's kept for `CACHE_FOR`).
fn refresh_button(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let busy = this.medal.busy_refresh || this.medal.paging.iter().any(|b| *b);
    div()
        .id("medal-refresh")
        .size(px(40.))
        .flex_none()
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(BORDER))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BORDER_2)))
        .child(icon("refresh", 17., rgb(if busy { MUTED } else { TEXT })))
        .tooltip(|_, cx| cx.new(|_| super::Tip("Refresh".into())).into())
        .on_click(cx.listener(|this, _, _, cx| {
            match this.medal.view().clone() {
                View::Profile(id) => load_profile_view(this, id, cx),
                _ => this.medal.refresh_now(cx),
            }
            cx.notify();
        }))
        .into_any_element()
}

/// The bell (with the unread count): opens the notifications dropdown, like Medal's.
fn notes_button(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let unread = this.medal.unread();
    let open = this.medal.notes_open;
    let bell = div()
        .id("notes-bell")
        .relative()
        .size(px(40.))
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(rgb(if open { BORDER_2 } else { PANEL_2 }))
        .border_1()
        .border_color(rgb(BORDER))
        .hover(|s| s.bg(rgb(BORDER_2)))
        .child(icon("bell", 18., rgb(TEXT)))
        .on_click(cx.listener(|this, _, _, cx| {
            if !this.medal.notes_open && this.just_closed_menu() {
                return;
            }
            this.medal.notes_open = !this.medal.notes_open;
            if this.medal.notes_open && !matches!(this.medal.notes, Load::Ready(_)) {
                load_tab(&mut this.medal, Tab::Notifications, cx);
            }
            cx.notify();
        }));
    // The unread count sits on the bell's corner. It's the button's sibling,
    // drawn after it, so the button's border doesn't cut across it.
    let badge = (unread > 0).then(|| {
        div()
            .absolute()
            .top(px(-7.))
            .right(px(-7.))
            .min_w(px(20.))
            .h(px(20.))
            .px(px(4.))
            .rounded(px(10.))
            .bg(rgb(ACCENT))
            .border_2()
            .border_color(rgb(BG))
            .text_color(rgb(ON_ACCENT))
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child(if unread > 99 { "99+".to_string() } else { unread.to_string() })
    });
    let mut wrap = div().relative().child(bell).children(badge);
    if open {
        let panel = notes_panel(this, cx).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.medal.notes_open = false;
            this.closed_menu();
            cx.notify();
        }));
        // Hangs from the bell's right edge.
        wrap = wrap.child(
            div()
                .absolute()
                .top(px(48.))
                .right_0()
                .child(gpui::deferred(gpui::anchored().anchor(gpui::Corner::TopRight).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(1)),
        );
    }
    wrap.into_any_element()
}

/// "Mark all as read": marks them read here at once, then on Medal.
fn mark_all_read(id: &'static str, cx: &mut Context<AppView>) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(BORDER_2))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BORDER)))
        .child(icon("check-circle", 15., rgb(TEXT)))
        .child("Mark all as read")
        .on_click(cx.listener(|this, _, _, cx| {
            if let Load::Ready(v) = &mut this.medal.notes {
                for n in v.iter_mut() {
                    n.read = true;
                }
            }
            let client = this.medal.client.clone();
            spawn_job(cx, move || crate::medal::Client::snapshot(&client).mark_notifications_read(), |this, r, cx| {
                if let Err(e) = r {
                    this.notify(format!("Couldn't mark them read on Medal: {e:#}"), false, cx);
                    load_tab(&mut this.medal, Tab::Notifications, cx);
                }
            });
            cx.notify();
        }))
}

fn notes_panel(this: &mut AppView, cx: &mut Context<AppView>) -> gpui::Stateful<Div> {
    let mark_all = mark_all_read("notes-read-all", cx);
    let header = div()
        .flex()
        .items_center()
        .px(px(16.))
        .py(px(12.))
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(div().flex_1().text_size(px(17.)).font_weight(gpui::FontWeight::BOLD).child("Notifications"))
        .child(mark_all);

    let mut list = div().id("notes-list").flex().flex_col().max_h(px(520.)).overflow_y_scroll().py(px(6.));
    match &this.medal.notes {
        Load::Idle | Load::Loading => list = list.child(div().p(px(16.)).child(muted("Loading…"))),
        Load::Failed(e) => list = list.child(div().p(px(16.)).child(muted(format!("Couldn't load: {e}")).text_color(rgb(RED)))),
        Load::Ready(v) if v.is_empty() => list = list.child(div().p(px(16.)).child(muted("No notifications."))),
        Load::Ready(v) => {
            for n in v.clone() {
                list = list.child(note_row(n, cx));
            }
        }
    }
    div()
        .id("notes-panel")
        .w(px(460.))
        .rounded(px(12.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .flex()
        .flex_col()
        .child(header)
        .child(list)
}

/// One notification: avatar, the text (names in bold), when, a Follow button
/// or the clip's thumbnail, and a dot while unread. Clicking opens it on medal.tv.
fn note_row(n: Notification, cx: &mut Context<AppView>) -> AnyElement {
    let url = n.url.clone();
    let mut text = div().flex().flex_wrap().text_size(px(14.)).line_height(px(19.)).text_color(rgb(if n.read { SOFT } else { TEXT }));
    let parts = if n.parts.is_empty() { vec![(n.text.clone(), false)] } else { n.parts.clone() };
    for (i, (t, bold)) in parts.into_iter().enumerate() {
        // Words wrap one by one so a sentence flows over several lines.
        for (j, w) in t.split_inclusive(' ').enumerate() {
            text = text.child(
                div()
                    .id(SharedString::from(format!("np-{}-{i}-{j}", n.id)))
                    .whitespace_nowrap()
                    .when(bold, |d| d.font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)))
                    .child(w.replace(' ', "\u{a0}")),
            );
        }
    }
    let mut middle = div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(text);
    if n.created > 0 {
        middle = middle.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(time_ago(n.created)));
    }
    if let Some((uid, following)) = n.follow.clone() {
        let id = n.id.clone();
        middle = middle.child(
            div().flex().child(
                div()
                    .id(SharedString::from(format!("nf-{}", n.id)))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(!following, |d| d.bg(rgb(TEXT)).text_color(rgb(BG)).hover(|s| s.opacity(0.85)))
                    .when(following, |d| d.bg(rgb(PANEL_2)).text_color(rgb(SOFT)).border_1().border_color(rgb(BORDER_2)))
                    .child(if following { "Following" } else { "Follow" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let client = this.medal.client.clone();
                        let (uid, id) = (uid.clone(), id.clone());
                        let on = !following;
                        // Show it straight away; put it back if Medal says no.
                        set_note_follow(this, &id, on);
                        spawn_job(cx, move || crate::medal::Client::snapshot(&client).follow(&uid, on), move |this, r, cx| {
                            if let Err(e) = r {
                                set_note_follow(this, &id, !on);
                                this.notify(format!("Follow failed: {e:#}"), false, cx);
                            }
                        });
                        cx.notify();
                    })),
            ),
        );
    }
    let thumb = (!n.image.is_empty()).then(|| {
        let p = images::remote(&n.image, cx);
        div()
            .relative()
            .w(px(104.))
            .h(px(58.))
            .flex_none()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(rgb(PANEL_2))
            .children(p.map(|p| img(p).size_full().object_fit(gpui::ObjectFit::Cover)))
            .child(
                div().absolute().top_0().left_0().right_0().bottom_0().flex().items_center().justify_center().child(
                    div().size(px(26.)).rounded(px(99.)).bg(rgba(0x000000a0)).flex().items_center().justify_center().child(icon("play", 13., rgb(TEXT))),
                ),
            )
    });
    div()
        .id(SharedString::from(format!("note-{}", n.id)))
        .flex()
        .items_start()
        .gap(px(12.))
        .px(px(16.))
        .py(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL_2)))
        .child(images::avatar(&n.avatar, 40., cx))
        .child(middle)
        .children(thumb)
        .child(
            // The unread dot: click it to mark just this one read (without opening it).
            div()
                .id(SharedString::from(format!("nd-{}", n.id)))
                .flex_none()
                .size(px(20.))
                .mt(px(-2.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .when(!n.read, |d| d.cursor_pointer().hover(|s| s.bg(rgb(BORDER_2))).tooltip(|_, cx| cx.new(|_| super::Tip("Mark as read".into())).into()))
                .child(div().size(px(8.)).rounded(px(8.)).when(!n.read, |d| d.bg(rgb(ACCENT))))
                .on_click(cx.listener({
                    let (id, unread) = (n.id.clone(), !n.read);
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        if unread {
                            set_note_state(this, &id, "read", cx);
                        }
                    }
                })),
        )
        .on_click(cx.listener({
            let (id, unread) = (n.id.clone(), !n.read);
            move |this, _, _, cx| {
                if url.starts_with("https://") {
                    crate::win::shell_open(&url);
                }
                // Opening it counts as read on Medal too ("clicked", like Medal's app).
                if unread {
                    set_note_state(this, &id, "clicked", cx);
                }
                this.medal.notes_open = false;
                cx.notify();
            }
        }))
        .into_any_element()
}

/// Marks one notification read here at once, and on Medal (`state` "read" or "clicked").
fn set_note_state(this: &mut AppView, id: &str, state: &'static str, cx: &mut Context<AppView>) {
    if let Load::Ready(v) = &mut this.medal.notes {
        if let Some(n) = v.iter_mut().find(|n| n.id == id) {
            n.read = true;
        }
    }
    let client = this.medal.client.clone();
    let ids = vec![id.to_string()];
    spawn_job(cx, move || crate::medal::Client::snapshot(&client).mark_notifications(Some(&ids), state), |this, r, cx| {
        if let Err(e) = r {
            this.notify(format!("Couldn't update it on Medal: {e:#}"), false, cx);
            load_tab(&mut this.medal, Tab::Notifications, cx);
        }
    });
    cx.notify();
}

fn set_note_follow(this: &mut AppView, id: &str, on: bool) {
    if let Load::Ready(v) = &mut this.medal.notes {
        if let Some(n) = v.iter_mut().find(|n| n.id == id) {
            if let Some(f) = n.follow.as_mut() {
                f.1 = on;
            }
        }
    }
}

/// Plays a posted clip in a popout over the Medal page (like the Clips page's),
/// streamed straight from Medal: nothing is downloaded first. Clips Medal
/// gives no video address for open on medal.tv.
pub fn watch(this: &mut AppView, c: Content, cx: &mut Context<AppView>) {
    if c.video_url.is_empty() {
        crate::win::shell_open(&c.url);
        return;
    }
    this.medal.notes_open = false;
    if this.medal.autoplay.as_deref() == Some(c.id.as_str()) && autoplaying(this) {
        // Already playing in the feed: the popout carries on with it, sound on
        // (no new stream, no waiting).
        if let Some(ed) = this.editor.as_mut() {
            ed.unmute();
            if !ed.playing {
                ed.play();
            }
        }
    } else {
        this.open_watch(c.clone(), cx);
        // open_watch shows the clip in the player page: stay on the Medal page instead.
        this.page = super::Page::Medal;
        if let Some(ed) = this.editor.as_mut() {
            ed.play();
        }
    }
    this.medal.autoplay = None;
    let id = c.id.clone();
    this.medal.popout = Some(c);
    load_comments(this, id.clone(), cx);
    // New comments show up while the clip is open.
    cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(COMMENTS_REFRESH).await;
        let open = this
            .update(cx, |this, cx| {
                let open = this.medal.popout.as_ref().map(|p| p.id == id).unwrap_or(false);
                if open {
                    refresh_comments(this, id.clone(), cx);
                }
                open
            })
            .unwrap_or(false);
        if !open {
            break;
        }
    })
    .detach();
    cx.notify();
}

/// Closes the Medal popout and stops its stream.
pub fn close_popout(this: &mut AppView, window: Option<&mut gpui::Window>) {
    let Some(c) = this.medal.popout.take() else { return };
    if this.medal.comments.as_ref().map(|cm| cm.0 == c.id).unwrap_or(false) {
        this.medal.comments = None;
    }
    // Back on the feed: it keeps playing there, muted (the feed stops it if
    // it's scrolled out of view).
    let on_feed = *this.medal.view() == View::Feed;
    if on_feed && this.editor.as_ref().map(|e| e.watch.is_some() && e.clip.path == std::path::Path::new(&c.id)).unwrap_or(false) {
        if let Some(ed) = this.editor.as_mut() {
            ed.mute();
        }
        this.medal.autoplay = Some(c.id);
        return;
    }
    let path = std::path::PathBuf::from(&c.id);
    if this.editor.as_ref().map(|e| e.watch.is_some() && e.clip.path == path).unwrap_or(false) {
        if let Some(mut ed) = this.editor.take() {
            ed.pause();
            if let (Some(img), Some(w)) = (ed.take_image(), window) {
                let _ = w.drop_image(img);
            }
        }
    }
}


/// Opens someone's Medal profile inside Luma (in place of the tabs).
pub fn open_profile(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    this.medal_go(View::Profile(id), cx);
}

/// Fetches a profile and its clips for the profile view.
fn load_profile_view(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    this.medal.profile = Some(ProfileView { id: id.clone(), user: Load::Loading, clips: Load::Loading });
    let client = this.medal.client.clone();
    {
        let (client, id, fetch_id) = (client.clone(), id.clone(), id.clone());
        spawn_job(cx, move || crate::medal::Client::snapshot(&client).user(&fetch_id), move |this, r, _| {
            if let Some(p) = this.medal.profile.as_mut().filter(|p| p.id == id) {
                p.user = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(format!("{e:#}")));
            }
        });
    }
    let id2 = id.clone();
    spawn_job(cx, move || crate::medal::Client::snapshot(&client).user_clips(&id2, 40, 0), move |this, r, _| {
        if let Some(p) = this.medal.profile.as_mut().filter(|p| p.id == id) {
            p.clips = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(format!("{e:#}")));
        }
    });
    cx.notify();
}

/// A profile: picture, names, counts, bio, Follow, and their clips.
fn profile_view(this: &mut AppView, avail: f32, cx: &mut Context<AppView>) -> AnyElement {
    let Some(p) = this.medal.profile.as_ref() else { return div().into_any_element() };
    // (From the loaded profile: locking the client here could wait on a running request.)
    let me = this.medal.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
    let own = p.id == me;
    let head: AnyElement = match &p.user {
        Load::Idle | Load::Loading => muted("Loading profile…").into_any_element(),
        Load::Failed(e) => muted(format!("Couldn't load the profile: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(u) => {
            let u = u.clone();
            let name = if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() };
            let following = u.is_following;
            let uid = u.id.clone();
            let handle = u.name.clone();
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .p(px(20.))
                .rounded(px(14.))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .child(images::avatar(&u.avatar, 84., cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(26.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(name))
                        .child(muted(format!("@{} · {} followers · {} following", u.name, count(u.followers), count(u.following))))
                        .when(!u.slogan.is_empty(), |d| d.child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(u.slogan.clone()))),
                )
                .when(!own, |d| {
                    d.child(
                        if following { button("prof-follow", "Following") } else { primary("prof-follow", "Follow") }.on_click(cx.listener(move |this, _, _, cx| {
                            let on = !following;
                            let set = |this: &mut AppView, v: bool| {
                                if let Some(Load::Ready(u)) = this.medal.profile.as_mut().map(|p| &mut p.user) {
                                    u.is_following = v;
                                    u.followers += if v { 1 } else { -1 };
                                }
                            };
                            // Show it straight away; put it back if Medal says no.
                            set(this, on);
                            let client = this.medal.client.clone();
                            let uid = uid.clone();
                            spawn_job(cx, move || crate::medal::Client::snapshot(&client).follow(&uid, on), move |this, r, cx| {
                                if let Err(e) = r {
                                    set(this, !on);
                                    this.notify(format!("Follow failed: {e:#}"), false, cx);
                                }
                            });
                            cx.notify();
                        })),
                    )
                })
                .child(button("prof-web", "Open on medal.tv").on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&format!("https://medal.tv/u/{handle}")))))
                .into_any_element()
        }
    };
    let clips: AnyElement = match &p.clips {
        Load::Idle | Load::Loading => muted("Loading clips…").into_any_element(),
        Load::Failed(e) => muted(format!("Couldn't load their clips: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) if v.is_empty() => muted("No posted clips yet.").into_any_element(),
        Load::Ready(v) => {
            let v = v.clone();
            clip_cards(this, v, false, avail, cx)
        }
    };
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(head)
        .child(caps("CLIPS"))
        .child(clips)
        .into_any_element()
}

/// A posted clip over the Medal page: it plays right there, with its
/// controls and details under it. Click outside it, the X or Esc to close it.
pub fn popout(this: &mut AppView, window: &mut gpui::Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let c = this.medal.popout.clone()?;
    let path = std::path::PathBuf::from(&c.id);
    // Same size rules as the Clips page's popout: 16:9 video, details under it.
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    let w = (vw - 96. - COMMENTS_W).min((vh - 96. - 190.) * 16. / 9.).min(1200.).max(320.);
    let video_h = w * 9. / 16.;
    // The video sits in the card's top-left corner (inside its 1px border).
    let r = 13.;
    let Some(video) = super::editor::popout_video(this, &path, [r, 0., 0., 0.], window, cx) else {
        // The player went to another clip (one opened on the Clips page): close.
        this.medal.popout = None;
        return None;
    };
    // Until its first picture comes, the thumbnail stays, marked "Loading…".
    let video = if this.editor.as_ref().map(|e| e.has_picture()).unwrap_or(false) {
        video
    } else {
        div()
            .relative()
            .size_full()
            .child(match images::remote(&c.thumbnail, cx) {
                Some(p) => img(p).size_full().rounded_tl(px(r)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
                None => div().size_full().into_any_element(),
            })
            .child(loading_badge())
            .into_any_element()
    };
    let controls = super::editor::popout_controls(this, &path, cx);
    let title = if c.title.is_empty() { "Untitled".to_string() } else { c.title.clone() };
    let mut meta: Vec<String> = Vec::new();
    if !c.game.is_empty() {
        meta.push(c.game.clone());
    }
    meta.push(format!("{} views", count(c.views)));
    if c.created > 0 {
        meta.push(time_ago(c.created));
    }
    let author_id = c.author_id.clone();
    let info = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().text_size(px(30.)).font_weight(gpui::FontWeight::BOLD).truncate().child(title))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.))
                .text_color(rgb(SOFT))
                .when(!c.author.is_empty(), |d| {
                    d.child(
                        div()
                            .id("mp-author")
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(format!("by {}", c.author))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                close_popout(this, Some(window));
                                open_profile(this, author_id.clone(), cx);
                            })),
                    )
                    .child("·")
                })
                .child(meta.join(" · ")),
        );
    let url = c.url.clone();
    let actions = div().flex().gap(px(8.)).child(button("mp-web", "Open on medal.tv").on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&url))));
    let close = div().absolute().top(px(14.)).right(px(14.)).child(
        icon_button("mp-close", "x", 40.).bg(rgba(0x0a0a0bb0)).on_click(cx.listener(|this, _, window, cx| {
            close_popout(this, Some(window));
            cx.notify();
        })),
    );
    let left = div()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .child(div().relative().w_full().h(px(video_h)).flex_none().rounded_tl(px(r)).bg(rgb(0x000000)).child(video).child(close))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .p(px(20.))
                .children(controls)
                .child(div().flex().items_end().gap(px(24.)).child(info).child(actions)),
        );
    let card = div()
        .id("medal-popout")
        .relative()
        .flex()
        .rounded(px(14.))
        .overflow_hidden()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .child(left)
        .child(comments_panel(this, &c, cx))
        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
            close_popout(this, Some(window));
            cx.notify();
        }));
    Some(
        div()
            .id("medal-popout-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000b8))
            .occlude()
            .child(card)
            .into_any_element(),
    )
}

/// Width of the comments column beside the Medal popout's video.
const COMMENTS_W: f32 = 360.;

/// The comments beside a clip in the Medal popout: the ones already posted
/// (newest Medal sends first), kept up to date, and a box to add one.
fn comments_panel(this: &mut AppView, c: &Content, cx: &mut Context<AppView>) -> AnyElement {
    let state = this.medal.comments.as_ref().filter(|cm| cm.0 == c.id).map(|(_, l, input)| (l.clone(), input.clone()));
    let mut panel = div()
        .w(px(COMMENTS_W))
        .flex_none()
        .flex()
        .flex_col()
        .border_l_1()
        .border_color(rgb(BORDER))
        .bg(rgb(BG));
    let Some((load, input)) = state else {
        return panel.child(div().p(px(16.)).child(muted("Loading comments…"))).into_any_element();
    };
    let n = match &load {
        Load::Ready(list) => list.len() as i64,
        _ => c.comments,
    };
    panel = panel.child(
        div()
            .px(px(16.))
            .py(px(14.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child("Comments"))
            .child(div().text_size(px(13.)).text_color(rgb(MUTED)).child(count(n))),
    );
    let body: AnyElement = match load {
        Load::Idle | Load::Loading => div().p(px(16.)).child(muted("Loading comments…")).into_any_element(),
        Load::Failed(e) => div().p(px(16.)).child(muted(format!("Couldn't load the comments: {e}"))).into_any_element(),
        Load::Ready(list) if list.is_empty() => div().p(px(16.)).child(muted("No comments yet. Be the first!")).into_any_element(),
        Load::Ready(list) => {
            let mut rows = div().flex().flex_col().gap(px(14.)).p(px(16.));
            for (i, cm) in list.into_iter().enumerate() {
                let author_id = cm.author_id.clone();
                let name = if cm.author.is_empty() { "Someone".to_string() } else { cm.author.clone() };
                rows = rows.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(images::avatar(&cm.avatar, 32., cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("cm-au-{i}")))
                                                .text_size(px(13.))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(rgb(ACCENT)))
                                                .child(name)
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if !author_id.is_empty() {
                                                        close_popout(this, Some(window));
                                                        open_profile(this, author_id.clone(), cx);
                                                    }
                                                })),
                                        )
                                        .when(cm.created > 0, |d| d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(time_ago(cm.created)))),
                                )
                                .child(div().text_size(px(13.)).text_color(rgb(SOFT)).child(cm.text.clone()))
                                .when(cm.likes > 0, |d| d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(format!("♥ {}", count(cm.likes))))),
                        ),
                );
            }
            rows.into_any_element()
        }
    };
    let id = c.id.clone();
    let post_input = input.clone();
    panel
        .child(div().id("mp-comments").flex_1().min_h(px(0.)).overflow_y_scroll().child(body))
        .child(
            div()
                .p(px(12.))
                .border_t_1()
                .border_color(rgb(BORDER))
                .flex()
                .gap(px(8.))
                .child({
                    // Clicking anywhere on the box puts the cursor in it.
                    let focus_input = input.clone();
                    field(input).flex_1().id("mp-comment-box").cursor_text().on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| {
                        focus_input.read(cx).focus_handle(cx).focus(window);
                    }))
                })
                .child(primary("mp-post", "Post").on_click(cx.listener(move |this, _, _, cx| post_comment(this, id.clone(), post_input.clone(), cx)))),
        )
        .into_any_element()
}

/// Likes or unlikes a clip: flipped on screen right away, the request follows.
fn toggle_like(this: &mut AppView, id: &str, liked: bool, cx: &mut Context<AppView>) {
    let client = this.medal.client.clone();
    let id2 = id.to_string();
    let profile_clips = this.medal.profile.as_mut().map(|p| &mut p.clips);
    for list in [Some(&mut this.medal.feed), Some(&mut this.medal.mine), profile_clips].into_iter().flatten() {
        if let Load::Ready(v) = list {
            if let Some(c) = v.iter_mut().find(|c| c.id == id) {
                c.liked = !liked;
                c.likes += if liked { -1 } else { 1 };
            }
        }
    }
    spawn_job(cx, move || crate::medal::Client::snapshot(&client).like(&id2, !liked), |this, r, cx| {
        if let Err(e) = r {
            this.notify(format!("Like failed: {e:#}"), false, cx);
        }
    });
    cx.notify();
}

/// Your picture at the top right: opens a menu of the Medal page's views.
fn account_menu(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let avatar = this.medal.user.as_ref().map(|u| u.avatar.clone()).unwrap_or_default();
    let open = this.medal.menu_open;
    let btn = div()
        .id("medal-me")
        .flex()
        .items_center()
        .gap(px(4.))
        .p(px(3.))
        .rounded(px(99.))
        .cursor_pointer()
        .border_2()
        .border_color(if open { rgb(ACCENT) } else { rgba(0x00000000) })
        .hover(|s| s.bg(rgb(SURFACE)))
        .child(images::avatar(&avatar, 34., cx))
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(MUTED)))
        .on_click(cx.listener(|this, _, _, cx| {
            if !this.medal.menu_open && this.just_closed_menu() {
                return;
            }
            this.medal.menu_open = !this.medal.menu_open;
            this.medal.notes_open = false;
            cx.notify();
        }));
    let mut holder = div().relative().child(btn);
    if open {
        let view = this.medal.view().clone();
        let item = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(9.))
                .rounded(px(8.))
                .text_size(px(14.))
                .cursor_pointer()
                .when(on, |d| d.bg(rgba(0xff5a3c22)).text_color(rgb(ACCENT)).font_weight(gpui::FontWeight::SEMIBOLD))
                .when(!on, |d| d.hover(|s| s.bg(rgb(PANEL_2))))
                .child(label)
        };
        let go = |to: View| {
            move |this: &mut AppView, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<AppView>| this.medal_go(to.clone(), cx)
        };
        let name = match &this.medal.user {
            Some(_) if this.settings.app.streamer_mode => "Signed in".to_string(),
            Some(u) => if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() },
            None => "Medal".to_string(),
        };
        let menu = div()
            .id("medal-me-menu")
            .w(px(230.))
            .p(px(6.))
            .rounded(px(12.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .flex()
            .flex_col()
            .child(div().px(px(12.)).py(px(8.)).text_size(px(12.)).text_color(rgb(MUTED)).truncate().child(name))
            .child(item("mm-home", "Home", view == View::Dashboard).on_click(cx.listener(go(View::Dashboard))))
            .child(item("mm-feed", "Feed", view == View::Feed).on_click(cx.listener(go(View::Feed))))
            .child(item("mm-friends", "Friends", view == View::Friends).on_click(cx.listener(go(View::Friends))))
            .child(div().my(px(4.)).h(px(1.)).bg(rgb(BORDER)))
            .child(item("mm-web", "Open medal.tv", false).on_click(cx.listener(|this, _, _, cx| {
                this.medal.menu_open = false;
                crate::win::shell_open("https://medal.tv");
                cx.notify();
            })))
            .child(item("mm-out", "Sign out", false).text_color(rgb(RED)).on_click(cx.listener(|this, _, _, cx| {
                this.medal.menu_open = false;
                let client = this.medal.client.clone();
                std::thread::spawn(move || with_session(&client, |c| { c.logout(); Ok(()) }));
                this.medal.user = None;
                this.medal.feed = Load::Idle;
                this.medal.mine = Load::Idle;
                this.medal.tagged = Load::Idle;
                this.medal.friends = Load::Idle;
                this.medal.notes = Load::Idle;
                this.medal.profile = None;
                this.medal.hist = vec![View::Dashboard];
                this.medal.at = 0;
                this.medal.loaded_at = [None; 5];
                this.medal.disk_hash = 0;
                // What was saved for this account goes too.
                let _ = std::fs::remove_file(disk_cache_path());
                // The thread above signs out; the page already shows signed out.
                this.notify("Signed out of Medal", true, cx);
            })))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.medal.menu_open = false;
                this.closed_menu();
                cx.notify();
            }));
        holder = holder.child(div().absolute().right_0().top(px(50.)).child(gpui::deferred(menu).with_priority(1)));
    }
    holder.into_any_element()
}

/// The feed: public clips of the people you follow, newest first, one
/// under the other (like Medal's). Click a clip to play it with its comments.
fn feed_view(this: &mut AppView, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let feed = match &this.medal.feed {
        Load::Idle | Load::Loading => return muted("Loading your feed…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load the feed: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v.clone(),
    };
    // Only posted (public) clips, yours and other people's: your Medal
    // library also holds clips you never posted (private, or only saved to
    // the cloud), which don't belong here.
    let me = this.medal.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
    let mut posts: Vec<(Content, bool)> = Vec::new();
    let mut own_posts = match &this.medal.mine {
        Load::Ready(v) => v.clone(),
        _ => Vec::new(),
    };
    let public = |c: &Content| c.privacy.map(|p| p == 0).unwrap_or(true);
    own_posts.retain(public);
    posts.extend(own_posts.into_iter().map(|c| (c, true)));
    for c in feed.into_iter().chain(this.medal.feed_more.iter().cloned()) {
        let own = !me.is_empty() && c.author_id == me;
        if public(&c) && !posts.iter().any(|(p, _)| p.id == c.id) {
            posts.push((c, own));
        }
    }
    posts.sort_by(|a, b| b.0.created.cmp(&a.0.created));
    if posts.is_empty() {
        let msg = if this.medal.feed_more_busy { "Loading clips from people you follow…" } else { "Nothing here yet: clips the people you follow post show up here." };
        return muted(msg).into_any_element();
    }
    // As wide as the page allows, at most 820 px, with the video at 16:9.
    let w = (f32::from(window.viewport_size().width) - 56. - 24.).clamp(320., 820.);
    let video_h = w * 9. / 16.;
    // The post most on screen plays by itself (muted); the one before stops.
    let in_view = post_in_view(this, &posts, window);
    // Performance mode: nothing plays by itself.
    let at = in_view.filter(|_| !super::perf_mode()).and_then(|id| posts.iter().position(|(c, _)| c.id == id));
    let next = at.and_then(|i| posts.iter().skip(i + 1).find(|(c, _)| !c.video_url.is_empty()).map(|(c, _)| c.clone()));
    let prev = at.and_then(|i| posts[..i].iter().rev().find(|(c, _)| !c.video_url.is_empty()).map(|(c, _)| c.clone()));
    autoplay_to(this, at.map(|i| posts[i].0.clone()), prev, next, window, cx);
    let mut col = div().w(px(w)).flex().flex_col();
    for (i, (c, own)) in posts.into_iter().enumerate() {
        col = col.child(feed_post(this, c, own, w, video_h, i > 0, window, cx));
    }
    // Not measured yet (first time shown): one more frame to find the post in view.
    if this.medal.feed_bounds.borrow().is_empty() {
        window.request_animation_frame();
    }
    div()
        .id("medal-feed")
        .w_full()
        .flex()
        .justify_center()
        .child(col)
        // Scrolling: look again for the post in view.
        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
        .into_any_element()
}

/// One post in the feed.
fn feed_post(this: &mut AppView, c: Content, own: bool, w: f32, video_h: f32, divider: bool, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let id = c.id.clone();
    // Playing here by itself: the player instead of the picture.
    let mut loading_here = false;
    let playing_here = if this.medal.autoplay.as_deref() == Some(id.as_str()) && this.medal.popout.is_none() {
        // A click on the playing video opens it in the popout (with comments).
        let open = c.clone();
        let player = super::editor::feed_video(this, std::path::Path::new(&id), window, cx, move |this, _, cx| watch(this, open.clone(), cx));
        // Until its first picture comes, the thumbnail stays, marked "Loading…".
        if this.editor.as_ref().map(|e| e.has_picture()).unwrap_or(false) {
            player
        } else {
            loading_here = player.is_some();
            None
        }
    } else {
        None
    };
    let (name, avatar) = if own {
        let u = this.medal.user.as_ref();
        let name = if this.settings.app.streamer_mode {
            "You".to_string()
        } else {
            u.map(|u| if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() }).unwrap_or_else(|| c.author.clone())
        };
        (name, u.map(|u| u.avatar.clone()).unwrap_or_default())
    } else {
        (if c.author.is_empty() { "Someone".to_string() } else { c.author.clone() }, c.author_avatar.clone())
    };
    let author_id = c.author_id.clone();
    let thumb = images::remote(&c.thumbnail, cx);
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(images::avatar(&avatar, 42., cx))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("fp-au-{id}")))
                        .text_size(px(15.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .truncate()
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !author_id.is_empty() {
                                open_profile(this, author_id.clone(), cx);
                            }
                        })),
                )
                .child(div().text_size(px(13.)).text_color(rgb(MUTED)).child(if c.created > 0 { time_ago(c.created) } else { String::new() })),
        )
        .child(chip(SharedString::from(format!("fp-rel-{id}")), if own { "You" } else { "Following" }, false));
    let video = if let Some(player) = playing_here {
        div()
            .id(SharedString::from(format!("fp-v-{id}")))
            .relative()
            .w(px(w))
            .h(px(video_h))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(rgb(0x000000))
            .child(player)
    } else {
        div()
        .id(SharedString::from(format!("fp-v-{id}")))
        .relative()
        .w(px(w))
        .h(px(video_h))
        .rounded(px(12.))
        .overflow_hidden()
        .bg(rgb(0x000000))
        .cursor_pointer()
        .child(images::picture(thumb, w, video_h, 12.))
        .when(!loading_here, |d| {
            d.child(
                div().absolute().top_0().left_0().right_0().bottom_0().flex().items_center().justify_center().child(
                    div().size(px(64.)).rounded(px(99.)).bg(rgba(0x0a0a0bb0)).flex().items_center().justify_center().child(icon("play", 26., rgb(TEXT))),
                ),
            )
        })
        .when(loading_here, |d| d.child(loading_badge()))
        .when(c.duration > 0.0, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(12.))
                    .bottom(px(12.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(rgba(0x0a0a0bc0))
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(duration(c.duration)),
            )
        })
        .on_click(cx.listener({
            let c = c.clone();
            move |this, _, _, cx| watch(this, c.clone(), cx)
        }))
    };
    let title_row = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().flex_1().min_w(px(0.)).text_size(px(20.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(if c.title.is_empty() { "Untitled".to_string() } else { c.title.clone() }))
        .when(!c.game.is_empty(), |d| d.child(chip(SharedString::from(format!("fp-g-{id}")), c.game.clone(), false)));
    let liked = c.liked;
    let url = c.url.clone();
    let actions = div()
        .flex()
        .items_center()
        .gap(px(18.))
        .child(
            div()
                .id(SharedString::from(format!("fp-like-{id}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(15.))
                .text_color(rgb(if liked { RED } else { SOFT }))
                .hover(|s| s.text_color(rgb(RED)))
                .child(if liked { "♥" } else { "♡" })
                .child(count(c.likes))
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| toggle_like(this, &id, liked, cx)
                })),
        )
        .child(
            div()
                .id(SharedString::from(format!("fp-cm-{id}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(15.))
                .text_color(rgb(SOFT))
                .hover(|s| s.text_color(rgb(TEXT)))
                .child("💬")
                .child(count(c.comments))
                .on_click(cx.listener({
                    let c = c.clone();
                    move |this, _, _, cx| watch(this, c.clone(), cx)
                })),
        )
        .child(
            div()
                .id(SharedString::from(format!("fp-link-{id}")))
                .cursor_pointer()
                .text_color(rgb(SOFT))
                .hover(|s| s.text_color(rgb(TEXT)))
                .child(icon("link", 17., rgb(SOFT)))
                .tooltip(|_, cx| cx.new(|_| super::Tip("Copy link".into())).into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if crate::win::copy_text_to_clipboard(&url) {
                        this.notify("Link copied", true, cx);
                    } else {
                        this.notify("Couldn't copy the link. Try again.", false, cx);
                    }
                })),
        );
    let bounds = this.medal.feed_bounds.clone();
    let bounds_id = id.clone();
    div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(12.))
        .py(px(22.))
        .when(divider, |d| d.border_t_1().border_color(rgb(BORDER)))
        // Where the post is on screen (for autoplay).
        .child(canvas(move |b, _, _| { bounds.borrow_mut().insert(bounds_id.clone(), b); }, |_, _, _, _| {}).absolute().size_full())
        .child(head)
        .child(video)
        .child(title_row)
        .child(actions)
        .into_any_element()
}

/// Clips per followed person fetched for the feed.
const FEED_PER_PERSON: u32 = 10;

/// Fetches the recent uploads of everyone in the following feed, when the
/// feed changed (someone posted) or a minute went by; the feed shows them
/// with your own, newest first.
fn fetch_feed_more(this: &mut AppView, feed: &[Content], following: &[User], cx: &mut Context<AppView>) {
    let mut key: Vec<String> = feed.iter().map(|c| c.id.clone()).chain(following.iter().map(|u| format!("u:{}", u.id))).collect();
    key.sort();
    // It asks Medal once per person followed: only when someone posts, or
    // once the cache is old.
    let stale = this.medal.feed_more_at.map(|t| t.elapsed() > CACHE_FOR).unwrap_or(true);
    if this.medal.feed_more_busy || (key == this.medal.feed_more_key && !stale) {
        return;
    }
    // Each person once, with the name and picture the feed gave for them.
    let mut people: Vec<(String, String, String)> = Vec::new();
    for c in feed {
        if !c.author_id.is_empty() && !people.iter().any(|p| p.0 == c.author_id) {
            people.push((c.author_id.clone(), c.author.clone(), c.author_avatar.clone()));
        }
    }
    for u in following {
        if !u.id.is_empty() && !people.iter().any(|p| p.0 == u.id) {
            let name = if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() };
            people.push((u.id.clone(), name, u.avatar.clone()));
        }
    }
    let me = this.medal.user.as_ref().map(|u| u.id.clone()).unwrap_or_default();
    people.retain(|p| p.0 != me);
    if people.is_empty() {
        return;
    }
    this.medal.feed_more_busy = true;
    let client = this.medal.client.clone();
    spawn_job(
        cx,
        move || {
            let c = crate::medal::Client::snapshot(&client);
            let mut out = Vec::new();
            for (id, name, avatar) in people {
                // One person's clips failing doesn't stop the others.
                if let Ok(list) = c.user_clips(&id, FEED_PER_PERSON, 0) {
                    for mut clip in list {
                        if clip.author_id.is_empty() {
                            clip.author_id = id.clone();
                        }
                        if clip.author.is_empty() {
                            clip.author = name.clone();
                        }
                        if clip.author_avatar.is_empty() {
                            clip.author_avatar = avatar.clone();
                        }
                        out.push(clip);
                    }
                }
            }
            Ok(out)
        },
        move |this, r: anyhow::Result<Vec<Content>>, cx| {
            this.medal.feed_more_busy = false;
            this.medal.feed_more_at = Some(std::time::Instant::now());
            this.medal.feed_more_key = key;
            if let Ok(list) = r {
                if list != this.medal.feed_more {
                    this.medal.feed_more = list;
                    cx.notify();
                }
            }
        },
    );
}

/// Whether the player holds the feed post that's playing by itself.
/// Drops the clip opened ahead for the feed (leaving the feed or the Medal page).
pub fn drop_preloaded(this: &mut AppView, window: &mut gpui::Window) {
    for mut e in this.medal.pool.drain(..) {
        if let Some(img) = e.take_image() {
            let _ = window.drop_image(img);
        }
    }
}

pub fn autoplaying(this: &AppView) -> bool {
    match (&this.medal.autoplay, &this.editor) {
        (Some(id), Some(ed)) => ed.watch.is_some() && ed.clip.path == std::path::Path::new(id),
        _ => false,
    }
}

/// The feed post most on screen (at least 60% of its video visible), from
/// where the posts were drawn last frame.
fn post_in_view(this: &AppView, posts: &[(Content, bool)], window: &gpui::Window) -> Option<String> {
    let vh = f32::from(window.viewport_size().height);
    // Below Luma's top bar and the Medal page's pinned title row.
    let (top, bottom) = (140.0f32, vh);
    let bounds = this.medal.feed_bounds.borrow();
    let mut best: Option<(String, f32)> = None;
    for (c, _) in posts {
        let Some(b) = bounds.get(&c.id) else { continue };
        let (y0, y1) = (f32::from(b.origin.y), f32::from(b.origin.y + b.size.height));
        let seen = (y1.min(bottom) - y0.max(top)).max(0.0);
        let h = (y1 - y0).max(1.0);
        if seen / h >= 0.6 && best.as_ref().map(|(_, s)| seen > *s).unwrap_or(true) {
            best = Some((c.id.clone(), seen));
        }
    }
    best.map(|(id, _)| id)
}

/// Plays `c` in the feed by itself (muted), stopping the one before; None
/// stops it. Leaves the player alone while a clip is open in the Editor tab
/// (your own clip, with edits) or the popout is open.
fn autoplay_to(this: &mut AppView, c: Option<Content>, prev: Option<Content>, next: Option<Content>, window: &mut gpui::Window, cx: &mut Context<AppView>) {
    if this.medal.popout.is_some() || this.page != super::Page::Medal {
        return;
    }
    let want = c.as_ref().map(|c| c.id.clone());
    if want == this.medal.autoplay && (want.is_none() || autoplaying(this)) {
        return;
    }
    // Your own clip is open in the editor: don't close it for autoplay.
    if this.editor.as_ref().map(|e| e.watch.is_none()).unwrap_or(false) {
        this.medal.autoplay = None;
        return;
    }
    // The one before: paused and kept (scrolling back resumes it at once).
    if autoplaying(this) {
        if let Some(mut ed) = this.editor.take() {
            ed.pause();
            ed.mute();
            this.medal.pool.push(ed);
        }
    }
    this.medal.autoplay = None;
    let c = c.filter(|c| !c.video_url.is_empty());
    if let Some(c) = &c {
        // Already open (the post before or after): ready at once.
        let found = this.medal.pool.iter().position(|e| e.clip.path == std::path::Path::new(&c.id));
        let (ed, from_pool) = match found {
            Some(i) => (this.medal.pool.remove(i), true),
            None => (AppView::stream_player(c, &c.video_url_small, cx), false),
        };
        let uid = ed.uid();
        this.editor = Some(ed);
        // A kept player's redraw loop stopped while it waited: start it again.
        if from_pool {
            super::editor::Editor::start_ticker(uid, cx);
        }
        if let Some(ed) = this.editor.as_mut() {
            ed.mute();
            ed.play();
        }
        this.medal.autoplay = Some(c.id.clone());
    }
    // Keep the posts on either side ready; close the rest.
    let keep: Vec<String> = [&prev, &next].into_iter().flatten().filter(|n| !n.video_url.is_empty()).map(|n| n.id.clone()).collect();
    let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut this.medal.pool).into_iter().partition(|e| keep.iter().any(|k| e.clip.path == std::path::Path::new(k)));
    this.medal.pool = kept;
    for mut e in gone {
        if let Some(img) = e.take_image() {
            let _ = window.drop_image(img);
        }
    }
    if c.is_some() {
        for n in [next, prev].into_iter().flatten().filter(|n| !n.video_url.is_empty()) {
            if !this.medal.pool.iter().any(|e| e.clip.path == std::path::Path::new(&n.id)) {
                let mut p = AppView::stream_player(&n, &n.video_url_small, cx);
                p.mute();
                this.medal.pool.push(p);
            }
        }
    }
    cx.notify();
}

/// A small "Loading…" pill in the middle of a clip's thumbnail while its
/// stream starts.
fn loading_badge() -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .px(px(14.))
                .py(px(7.))
                .rounded(px(99.))
                .bg(rgba(0x0a0a0bc8))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Loading…"),
        )
        .into_any_element()
}

/// Closes the Medal page's players (the feed's autoplay and the ones opened
/// ahead, and the popout): Luma went to the tray.
pub fn free_players(this: &mut AppView) {
    this.medal.pool.clear();
    this.medal.autoplay = None;
    this.medal.popout = None;
}
