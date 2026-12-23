//! "Would you like to enable fullscreen optimizations?", for games that have
//! the screen to themselves, where Luma's notices can't be seen (see fso.rs).
//!
//! Asked in Luma's window, never over a game: right there when it's open,
//! else once no game is running. Several games: one after the other.

use gpui::{AnyElement, SharedString};

use super::*;

/// A game to ask about.
pub struct Ask {
    pub name: String,
    /// Its file's name, small letters: what an answer is remembered by (the
    /// folder can change with every update, as Roblox's does).
    exe: String,
    path: String,
    pid: u32,
    /// Answered with Yes while it was open: it has to be started again.
    restart: bool,
}

impl Ask {
    fn running(&self) -> bool {
        win::process_path(self.pid).as_deref() == Some(self.path.as_str())
    }
}

/// The games to ask about, and those already looked at.
#[derive(Default)]
pub struct Asks {
    list: Vec<Ask>,
    /// The games (process ids) asked about, so "later" lasts until it's opened again.
    asked: Vec<u32>,
    /// Luma's window was brought up for the ones in the list.
    raised: bool,
    /// Since when no game has been running.
    no_game: Option<Instant>,
}

/// A game in Settings' list.
#[derive(Clone)]
struct Listed {
    name: String,
    /// Its .exe files; none when it hasn't been found yet.
    exes: Vec<String>,
    on: bool,
}

/// Settings' list of games (`None` while they're being looked for).
#[derive(Default)]
pub struct List {
    games: Option<Vec<Listed>>,
}

fn file_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_lowercase()
}

/// How long no game must have been running before Luma comes up to ask
/// (a game can close and open again by itself).
const QUIET: Duration = Duration::from_secs(5);

impl Asks {
    /// A game is in front with the screen to itself and them turned off.
    /// True when it's a new one to ask about.
    fn found(&mut self, g: &RunningGame, path: &str, answered: &[String]) -> bool {
        let exe = file_name(path);
        if self.asked.contains(&g.pid) || answered.contains(&exe) {
            return false;
        }
        self.asked.push(g.pid);
        if self.list.iter().any(|a| a.exe == exe) {
            return false;
        }
        self.list.push(Ask { name: g.name.clone(), exe, path: path.into(), pid: g.pid, restart: false });
        self.raised = false;
        true
    }

    pub fn is_open(&self) -> bool {
        !self.list.is_empty()
    }

    /// Whether to bring Luma's window up now; true once per game found.
    fn raise(&mut self, game_running: bool, now: Instant) -> bool {
        if game_running {
            self.no_game = None;
            return false;
        }
        let since = *self.no_game.get_or_insert(now);
        if self.list.is_empty() || self.raised || now.duration_since(since) < QUIET {
            return false;
        }
        self.raised = true;
        true
    }
}

impl AppView {
    /// The question is on screen: it waits for Luma's own popups to be closed.
    pub(super) fn fso_asking(&self) -> bool {
        self.fso_asks.is_open() && !self.whats_new.is_open() && self.welcome.is_none() && !snow::is_promo_open(self)
    }

    /// What a look at the running games found (see `games::Seen::exclusive_off`).
    pub(super) fn fso_found(&mut self, cx: &mut Context<Self>) {
        let (Some(g), Some(path)) = (self.detected.game.clone(), self.detected.exclusive_off.clone()) else { return };
        if self.settings.overlay.window_overlay && self.fso_asks.found(&g, &path, &self.settings.overlay.fso_asked) {
            crate::paths::log(format!("{}: exclusive full screen with fullscreen optimizations off, asking about them", g.name));
            cx.notify();
        }
    }

    /// Brings Luma up to ask once nothing is being played.
    pub(super) fn fso_raise(&mut self, cx: &mut Context<Self>) {
        // It was closed: nothing left to say.
        if self.fso_asks.list.first().is_some_and(|a| a.restart && !a.running()) {
            self.fso_asks.list.remove(0);
            cx.notify();
        }
        let playing = self.detected.game.is_some() || games::fullscreen_foreground().is_some();
        if self.fso_asks.raise(playing, Instant::now()) {
            self.show_window(cx);
        }
    }

    /// Yes or No, for the first game in the list. Either way it's never asked again.
    fn fso_answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if !self.fso_asks.is_open() {
            return;
        }
        let mut a = self.fso_asks.list.remove(0);
        self.fso_dont_ask(&a.path);
        if yes {
            match crate::fso::turn_on(&a.path) {
                // Still open: it only goes by them once it's started again.
                Ok(()) if a.running() => {
                    a.restart = true;
                    self.fso_asks.list.insert(0, a);
                }
                Ok(()) => self.notify(format!("Enabled for {}", a.name), true, cx),
                Err(e) => self.notify(e, false, cx),
            }
        }
        cx.notify();
    }

    /// The game at `path` was decided about.
    fn fso_dont_ask(&mut self, path: &str) {
        let exe = file_name(path);
        if !self.settings.overlay.fso_asked.contains(&exe) {
            self.settings.overlay.fso_asked.push(exe);
            settings::save(&self.settings);
        }
    }

    /// Settings → Alerts and overlay → Choose games.
    pub(super) fn fso_open_list(&mut self, cx: &mut Context<Self>) {
        self.fso_list = Some(List::default());
        let mut names = settings_page::games_listed(self);
        let played = self.settings.overlay.game_exes.clone();
        names.extend(played.iter().filter(|(_, p)| std::path::Path::new(p).exists()).map(|(n, _)| n.clone()));
        spawn_job(
            cx,
            move || {
                let mut found = crate::launchers::exes_on_this_pc();
                for n in names {
                    found.entry(n).or_default();
                }
                for (name, path) in played {
                    if let Some(exes) = found.get_mut(&name).filter(|e| !e.iter().any(|e| e.eq_ignore_ascii_case(&path))) {
                        if std::path::Path::new(&path).exists() {
                            exes.push(path);
                        }
                    }
                }
                let mut games: Vec<Listed> = found.into_iter().map(|(name, exes)| Listed { on: !exes.iter().any(|e| crate::fso::is_off(e)), name, exes }).collect();
                games.sort_by_key(|g| g.name.to_lowercase());
                Ok(games)
            },
            |this, games, _| {
                if let (Some(l), Ok(games)) = (this.fso_list.as_mut(), games) {
                    l.games = Some(games);
                }
            },
        );
        cx.notify();
    }

    /// Turns them on or off for the game called `name` in the list.
    fn fso_switch(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(g) = self.fso_list.as_ref().and_then(|l| l.games.as_ref()).and_then(|g| g.iter().find(|g| g.name == name)).cloned() else { return };
        let on = !g.on;
        let result = g.exes.iter().try_for_each(|e| if on { crate::fso::turn_on(e) } else { crate::fso::turn_off(e) });
        // Chosen here: no need to ask any more, now or later.
        g.exes.iter().for_each(|e| self.fso_dont_ask(e));
        self.fso_asks.list.retain(|a| a.restart || !g.exes.iter().any(|e| file_name(e) == a.exe));
        // As Windows has it now, whatever came of it.
        let now = !g.exes.iter().any(|e| crate::fso::is_off(e));
        if let Some(l) = self.fso_list.as_mut().and_then(|l| l.games.as_mut()).and_then(|l| l.iter_mut().find(|l| l.name == name)) {
            l.on = now;
        }
        match result {
            Err(e) => self.notify(e, false, cx),
            Ok(()) if self.detected.game.as_ref().is_some_and(|r| r.name == name) || self.game.as_ref().is_some_and(|r| r.name == name && win::process_path(r.pid).is_some()) => {
                self.notify(format!("{}. Restart {name} for it to apply", if on { "Enabled" } else { "Disabled" }), true, cx)
            }
            Ok(()) => cx.notify(),
        }
    }

    /// OK, or Esc (without an answer: asked again the next time the game is opened).
    pub(super) fn fso_later(&mut self, cx: &mut Context<Self>) {
        if self.fso_asks.is_open() {
            self.fso_asks.list.remove(0);
            cx.notify();
        }
    }
}

/// The question, over everything, for the first game in the list.
pub fn render(this: &AppView, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let a = this.fso_asks.list.first().filter(|_| this.fso_asking())?;
    let more = this.fso_asks.list.len() - 1;
    let card = div().id("fso-ask").w(px(440.)).p(px(space::XL)).rounded(px(radius::LG)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER_2)).shadow_lg().flex().flex_col().gap(px(space::MD)).occlude();
    let title = |t: String| div().text_size(px(17.)).font_weight(gpui::FontWeight::BOLD).child(t);
    let row = div().flex().items_center().gap(px(space::SM)).pt(px(space::SM)).child(
        div().flex_1().children((more > 0).then(|| muted(if more == 1 { "1 more game after this".to_string() } else { format!("{more} more games after this") }))),
    );
    let card = if a.restart {
        card.child(title(format!("Restart {} to finish", a.name)))
            .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child("Fullscreen optimizations are enabled. The game is still open, and it only picks them up when it starts, so close it and open it again when you're ready."))
            .child(row.child(primary("fso-ok", "OK").on_click(cx.listener(|this, _, _, cx| this.fso_later(cx)))))
    } else {
        card.child(title("To use overlays in game, you need to enable fullscreen optimizations".into()))
            .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(format!("Would you like to enable it for {}?", a.name)))
            .child(muted("This setting can be changed in Alerts and overlay."))
            .child(
                row.child(button("fso-no", "No").on_click(cx.listener(|this, _, _, cx| this.fso_answer(false, cx))))
                    .child(primary("fso-yes", "Yes").on_click(cx.listener(|this, _, _, cx| this.fso_answer(true, cx)))),
            )
    };
    Some(div().id("fso-scrim").absolute().top_0().left_0().size_full().bg(rgba(0x0a0a0b99)).flex().items_center().justify_center().occlude().child(card).into_any_element())
}

/// Settings' list of the games found, each with a switch.
pub fn render_list(this: &AppView, window: &Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let list = this.fso_list.as_ref()?;
    let mut rows = div().id("fso-games").flex().flex_col().max_h(px((f32::from(window.viewport_size().height) - 320.).clamp(160., 460.))).overflow_y_scroll();
    match &list.games {
        None => rows = rows.child(muted("Looking for games on this PC…")),
        Some(g) if g.is_empty() => rows = rows.child(muted("No games found on this PC yet.")),
        Some(games) => {
            for g in games {
                let (name, found, key) = (g.name.clone(), !g.exes.is_empty(), format!("fso-g-{}", g.name));
                let row = div()
                    .id(SharedString::from(key.clone()))
                    .flex()
                    .items_center()
                    .gap(px(space::MD))
                    .py(px(space::MD))
                    .pr(px(space::MD))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).when(!found, |d| d.text_color(rgb(MUTED))).child(g.name.clone()));
                rows = rows.child(if found {
                    row.child(muted(if g.on { "Enabled" } else { "Disabled" })).child(settings_page::knob_for(&key, g.on)).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        settings_page::pulse(&key);
                        this.fso_switch(&name, cx);
                    }))
                } else {
                    row.child(muted("Play it once with Luma open"))
                });
            }
        }
    }
    let close = |this: &mut AppView, cx: &mut Context<AppView>| {
        this.fso_list = None;
        cx.notify();
    };
    let card = div()
        .id("fso-list-card")
        .w(px(460.))
        .p(px(space::XL))
        .rounded(px(radius::LG))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(space::MD))
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(div().text_size(px(17.)).font_weight(gpui::FontWeight::BOLD).child("Fullscreen optimizations"))
        .child(muted("Choose the games to enable them for. A game that's open has to be restarted."))
        .child(rows)
        .child(div().flex().justify_end().pt(px(space::SM)).child(primary("fso-list-done", "Done").on_click(cx.listener(move |this, _, _, cx| close(this, cx)))));
    Some(
        div()
            .id("fso-list-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(rgba(0x0a0a0b99))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_click(cx.listener(move |this, _, _, cx| close(this, cx)))
            .child(card)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, pid: u32) -> RunningGame {
        RunningGame { name: name.into(), exe: String::new(), pid, window: None, anti_cheat: true, events: games::EventSource::None }
    }

    #[test]
    fn two_games_one_after_the_other() {
        let mut a = Asks::default();
        assert!(a.found(&game("A", 1), r"C:\A\a.exe", &[]));
        // Looked at again every second: asked about once.
        assert!(!a.found(&game("A", 1), r"C:\A\a.exe", &[]));
        assert!(a.found(&game("B", 2), r"C:\B\B.exe", &[]));
        assert_eq!(a.list.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        // The first answered, or left for later: not asked again while it runs.
        a.list.remove(0);
        assert!(!a.found(&game("A", 1), r"C:\A\a.exe", &[]));
        assert_eq!(a.list[0].name, "B");
        // Opened again: asked again, unless it was answered.
        assert!(!a.found(&game("A", 3), r"C:\A\a.exe", &["a.exe".into()]));
        assert!(a.found(&game("A", 4), r"C:\A\a.exe", &[]));
    }

    #[test]
    fn waits_until_nothing_is_played() {
        let (mut a, t) = (Asks::default(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        a.found(&game("A", 1), r"C:\A\a.exe", &[]);
        assert!(!a.raise(true, at(0)));
        // Closed, but another game opens right after.
        assert!(!a.raise(false, at(1)));
        assert!(!a.raise(true, at(4)));
        assert!(!a.raise(false, at(10)));
        assert!(a.raise(false, at(15)));
        // Once.
        assert!(!a.raise(false, at(16)));
    }
}
