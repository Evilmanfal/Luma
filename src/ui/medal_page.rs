//! The Medal page: sign in to your Medal account, then see the clips of
//! people you follow, your own uploads, your friends and notifications.
//! (No Discover, Quests or Premium.)

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, Entity, SharedString};
use parking_lot::Mutex;

use super::images;
use super::theme::*;
use super::{spawn_job, AppView};
use crate::medal::{self, Client, Content, LoginResult, Notification, User};
use crate::text_input::{Submitted, TextInput};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Following,
    Mine,
    Friends,
    Notifications,
}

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
    user_input: Entity<TextInput>,
    pass_input: Entity<TextInput>,
    code_input: Entity<TextInput>,
    challenge: Option<String>,
    /// The browser sign-in a 2FA code belongs to.
    challenge_callback: Option<String>,
    /// Sign-in providers for the "Continue with…" buttons.
    providers: Vec<String>,
    providers_loaded: bool,
    /// A browser sign-in in progress: (provider, page URL, when it started).
    browser: Option<(String, String, std::time::Instant)>,
    /// Bumped to cancel a browser sign-in's polling.
    browser_gen: u64,
    more_providers: bool,
    /// When each tab was last fetched.
    loaded_at: [Option<std::time::Instant>; 4],
    busy: bool,
    error: Option<String>,
    feed: Load<Vec<Content>>,
    mine: Load<Vec<Content>>,
    friends: Load<Vec<User>>,
    notes: Load<Vec<Notification>>,
    comments: Option<(String, Load<Vec<medal::Comment>>, Entity<TextInput>)>,
    conns: Option<Vec<(String, String)>>,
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
            tab: Tab::Following,
            user_input,
            pass_input,
            code_input,
            challenge: None,
            challenge_callback: None,
            providers: ["google", "discord", "steam", "twitch", "twitter", "riot", "xbox", "apple"].iter().map(|s| s.to_string()).collect(),
            providers_loaded: false,
            browser: None,
            browser_gen: 0,
            more_providers: false,
            loaded_at: [None; 4],
            busy: false,
            error: None,
            feed: Load::Idle,
            mine: Load::Idle,
            friends: Load::Idle,
            notes: Load::Idle,
            comments: None,
            conns: None,
        }
    }

    /// A browser sign-in is waiting (the page counts the seconds).
    pub fn is_waiting(&self) -> bool {
        self.browser.is_some()
    }

    pub fn signed_in(&self) -> bool {
        self.client.try_lock().map(|c| c.signed_in()).unwrap_or(true)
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
            load_tab(self, Tab::Notifications, cx);
        }
    }

    pub fn on_open(&mut self, cx: &mut Context<AppView>) {
        if self.signed_in() && matches!(self.feed, Load::Idle) {
            let tab = self.tab;
            load_tab(self, tab, cx);
        }
        if !self.signed_in() && !self.providers_loaded {
            self.providers_loaded = true;
            let client = self.client.clone();
            spawn_job(cx, move || Ok(client.lock().clone().auth_providers()), |this, r: anyhow::Result<Vec<String>>, _| {
                if let Ok(p) = r {
                    if !p.is_empty() {
                        this.medal.providers = p;
                    }
                }
            });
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
        spawn_job(cx, move || client.lock().clone().connections(), |this, r, _| this.medal.conns = Some(r.unwrap_or_default()));
    }
}

/// Runs a call that may sign in or out on a copy of the client (so the
/// shared one is never locked during a request), then stores the session back.
fn with_session<T>(client: &Arc<Mutex<Client>>, f: impl FnOnce(&mut Client) -> anyhow::Result<T>) -> anyhow::Result<T> {
    let mut c = client.lock().clone();
    let r = f(&mut c);
    client.lock().session = c.session.clone();
    r
}

fn load_profile(m: &MedalState, cx: &mut Context<AppView>) {
    let client = m.client.clone();
    spawn_job(cx, move || client.lock().clone().me(), |this, r, _| match r {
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

fn load_tab(m: &mut MedalState, tab: Tab, cx: &mut Context<AppView>) {
    m.loaded_at[tab as usize] = Some(std::time::Instant::now());
    let client = m.client.clone();
    let fail = |e: anyhow::Error| format!("{e:#}");
    match tab {
        Tab::Following => {
            if !matches!(m.feed, Load::Ready(_)) {
                m.feed = Load::Loading;
            }
            spawn_job(cx, move || client.lock().clone().following_feed(30), move |this, r, _| this.medal.feed = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
        }
        Tab::Mine => {
            if !matches!(m.mine, Load::Ready(_)) {
                m.mine = Load::Loading;
            }
            spawn_job(cx, move || client.lock().clone().my_clips(50, 0), move |this, r, _| this.medal.mine = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
        }
        Tab::Friends => {
            if !matches!(m.friends, Load::Ready(_)) {
                m.friends = Load::Loading;
            }
            spawn_job(cx, move || client.lock().clone().friends(), move |this, r, _| this.medal.friends = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
        }
        Tab::Notifications => {
            // Keep showing the old list while refreshing.
            if !matches!(m.notes, Load::Ready(_)) {
                m.notes = Load::Loading;
            }
            spawn_job(cx, move || client.lock().clone().notifications(), move |this, r, _| this.medal.notes = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(fail(e))));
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
        spawn_job(cx, move || client.lock().clone().start_browser_login(&p), move |this, r, cx| {
            this.medal.busy = false;
            match r {
                Ok(login) => {
                    crate::win::shell_open(&login.url);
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
                                // Back to Reel once the browser part is done.
                                if let Some(h) = this.hwnd {
                                    crate::tray::show_window(h);
                                }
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
                let tab = self.medal.tab;
                load_tab(&mut self.medal, tab, cx);
                load_tab(&mut self.medal, Tab::Notifications, cx);
                self.notify("Signed in to Medal", true, cx);
            }
            Ok(LoginResult::NeedsCode { challenge, factors, callback }) => {
                self.medal.challenge = Some(challenge);
                self.medal.challenge_callback = callback;
                self.medal.error = if factors.iter().any(|f| f.eq_ignore_ascii_case("totp")) || factors.is_empty() {
                    None
                } else {
                    Some(format!("This account uses {} for 2-step sign-in; only authenticator codes work in Reel so far", factors.join(", ")))
                };
            }
            Err(e) => self.medal.error = Some(format!("{e:#}")),
        }
    }

    fn medal_set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.medal.tab = tab;
        // Switch right away; only fetch again if it's been a minute.
        let fresh = self.medal.loaded_at[tab as usize].map(|t| t.elapsed().as_secs() < 60).unwrap_or(false);
        if !fresh {
            load_tab(&mut self.medal, tab, cx);
        }
        cx.notify();
    }
}

pub fn render(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    if !this.medal.signed_in() {
        return sign_in(this, cx);
    }
    let streamer = this.settings.app.streamer_mode;
    let m = &this.medal;
    let profile = match &m.user {
        Some(u) => div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(images::avatar(&u.avatar, 44., cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child(if streamer { "Your profile".to_string() } else if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() }))
                    .child(muted(if streamer { format!("{} followers · {} following", count(u.followers), count(u.following)) } else { format!("@{} · {} followers · {} following", u.name, count(u.followers), count(u.following)) })),
            )
            .into_any_element(),
        None => muted("Loading your profile…").into_any_element(),
    };
    let tabs = div()
        .flex()
        .gap(px(6.))
        .child(chip("mt-following", "Following", m.tab == Tab::Following).on_click(cx.listener(|this, _, _, cx| this.medal_set_tab(Tab::Following, cx))))
        .child(chip("mt-mine", "My uploads", m.tab == Tab::Mine).on_click(cx.listener(|this, _, _, cx| this.medal_set_tab(Tab::Mine, cx))))
        .child(chip("mt-friends", "Friends", m.tab == Tab::Friends).on_click(cx.listener(|this, _, _, cx| this.medal_set_tab(Tab::Friends, cx))))
        .child(
            chip("mt-notes", if this.medal.unread() > 0 { format!("Notifications ({})", this.medal.unread()) } else { "Notifications".into() }, m.tab == Tab::Notifications)
                .on_click(cx.listener(|this, _, _, cx| this.medal_set_tab(Tab::Notifications, cx))),
        );
    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(profile)
        .child(div().flex_1())
        .child(button("medal-refresh", "Refresh").on_click(cx.listener(|this, _, _, cx| {
            let tab = this.medal.tab;
            load_tab(&mut this.medal, tab, cx);
            cx.notify();
        })))
        .child(button("medal-web", "Open medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv"))))
        .child(button("medal-out", "Sign out").on_click(cx.listener(|this, _, _, cx| {
            let client = this.medal.client.clone();
            std::thread::spawn(move || with_session(&client, |c| { c.logout(); Ok(()) }));
            this.medal.user = None;
            this.medal.feed = Load::Idle;
            this.medal.mine = Load::Idle;
            this.medal.friends = Load::Idle;
            this.medal.notes = Load::Idle;
            // The thread above signs out; the UI already shows signed out.
            this.notify("Signed out of Medal", true, cx);
        })));

    let body: AnyElement = match this.medal.tab {
        Tab::Following => content_grid(this, true, cx),
        Tab::Mine => content_grid(this, false, cx),
        Tab::Friends => friends(this, cx),
        Tab::Notifications => notifications(this, cx),
    };
    div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(header)
        .children(this.medal.error.clone().map(|e| muted(e).text_color(rgb(RED))))
        .child(tabs)
        .child(body)
        .into_any_element()
}

fn sign_in(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let m = &this.medal;
    let waiting = m.browser.clone();
    let form = if let Some((provider, url, started)) = waiting {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(14.)).child(format!("Finish signing in with {} in your browser", medal::provider_label(&provider))))
            .child(muted(format!(
                "Reel will come back on its own once you're signed in. ({}s)",
                started.elapsed().as_secs()
            )))
            .child(div().flex().gap(px(8.)).child(button("medal-reopen", "Open the page again").on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&url)))).child(
                button("medal-cancel-browser", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.medal.browser = None;
                    this.medal.browser_gen += 1;
                    cx.notify();
                })),
            ))
    } else if m.challenge.is_some() {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(14.)).child("Enter the code from your authenticator app"))
            .child(field(m.code_input.clone()))
            .child(primary("medal-verify", if m.busy { "Checking…" } else { "Verify" }).on_click(cx.listener(|this, _, _, cx| this.medal_verify(cx))))
            .child(button("medal-cancel", "Back").on_click(cx.listener(|this, _, _, cx| {
                this.medal.challenge = None;
                cx.notify();
            })))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(field(m.user_input.clone()))
            .child(field(m.pass_input.clone()))
            .child(primary("medal-login", if m.busy { "Signing in…" } else { "Sign in" }).on_click(cx.listener(|this, _, _, cx| this.medal_login(cx))))
    };
    // "Continue with…" buttons: sign in on the website, then come back.
    let show_providers = m.browser.is_none() && m.challenge.is_none();
    // The usual ones first; the rest behind "More options".
    const MAIN: &[&str] = &["google", "discord", "steam", "riot", "xbox", "twitch"];
    let mut ordered: Vec<String> = MAIN.iter().filter(|p| m.providers.iter().any(|x| x == *p)).map(|s| s.to_string()).collect();
    let others: Vec<String> = m.providers.iter().filter(|p| !MAIN.contains(&p.as_str())).cloned().collect();
    let has_more = !others.is_empty();
    if m.more_providers {
        ordered.extend(others);
    }
    let mut providers = div().flex().flex_wrap().gap(px(8.));
    for p in ordered {
        let label = medal::provider_label(&p);
        providers = providers.child(
            button(SharedString::from(format!("prov-{p}")), format!("Continue with {label}"))
                .w(px(190.))
                .on_click(cx.listener(move |this, _, _, cx| this.medal_browser_login(p.clone(), cx))),
        );
    }
    if has_more {
        providers = providers.child(
            div()
                .id("prov-more")
                .w(px(190.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(TEXT)))
                .child(if m.more_providers { "Fewer options" } else { "More options…" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.medal.more_providers = !this.medal.more_providers;
                    cx.notify();
                })),
        );
    }
    div()
        .p(px(20.))
        .flex()
        .justify_center()
        .child(
            card()
                .w(px(440.))
                .mt(px(40.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(title("Sign in to your Medal account"))
                .child(muted("Upload clips, see clips from people you follow, your friends and notifications. Your password goes straight to Medal; Reel keeps only the session in Windows Credential Manager."))
                .when(show_providers, |d| {
                    d.child(providers).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex_1().h(px(1.)).bg(rgb(BORDER)))
                            .child(muted("or with email"))
                            .child(div().flex_1().h(px(1.)).bg(rgb(BORDER))),
                    )
                })
                .child(form)
                .children(m.error.clone().map(|e| muted(e).text_color(rgb(RED))))
                .child(muted("Reel uses Medal's private API. It isn't made by or affiliated with Medal, it may stop working when Medal changes things, and Medal could restrict accounts that use it.")),
        )
        .into_any_element()
}

fn content_grid(this: &mut AppView, feed: bool, cx: &mut Context<AppView>) -> AnyElement {
    let list = match if feed { &this.medal.feed } else { &this.medal.mine } {
        Load::Idle | Load::Loading => return muted("Loading…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v.clone(),
    };
    if list.is_empty() {
        return muted(if feed { "Nothing from people you follow yet." } else { "You haven't uploaded anything yet." }).into_any_element();
    }
    let mut grid = div().flex().flex_wrap().gap(px(14.));
    for c in list {
        let thumb = images::remote(&c.thumbnail, cx);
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
                    move |this, _, _, cx| {
                        let client = this.medal.client.clone();
                        let id2 = id.clone();
                        // Flip it right away; the request follows.
                        for list in [&mut this.medal.feed, &mut this.medal.mine] {
                            if let Load::Ready(v) = list {
                                if let Some(c) = v.iter_mut().find(|c| c.id == id) {
                                    c.liked = !c.liked;
                                    c.likes += if c.liked { 1 } else { -1 };
                                }
                            }
                        }
                        spawn_job(cx, move || client.lock().clone().like(&id2, !liked), |this, r, cx| {
                            if let Err(e) = r {
                                this.notify(format!("Like failed: {e:#}"), false, cx);
                            }
                        });
                        cx.notify();
                    }
                })),
        );
        actions = actions.child(
            button(SharedString::from(format!("cm-{id}")), format!("💬 {}", count(c.comments))).px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| open_comments(this, id.clone(), cx)
            })),
        );
        actions = actions.child(button(SharedString::from(format!("open-{id}")), "Watch").px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
            let url = url.clone();
            move |_, _, _, _| crate::win::shell_open(&url)
        })));
        actions = actions.child(button(SharedString::from(format!("lnk-{id}")), "Copy link").px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
            let url = url.clone();
            move |this, _, _, cx| {
                crate::win::copy_text_to_clipboard(&url);
                this.notify("Link copied", true, cx);
            }
        })));
        let comments_open = this.medal.comments.as_ref().filter(|(cid, _, _)| cid == &id).map(|(_, l, input)| (match l {
            Load::Ready(v) => v.clone(),
            _ => Vec::new(),
        }, matches!(l, Load::Loading), input.clone()));
        grid = grid.child(
            div()
                .w(px(280.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(images::picture(thumb, 280., 158., 8.))
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(if c.title.is_empty() { "Untitled".to_string() } else { c.title.clone() }))
                .child(muted(format!("{}{} · {} views", if feed && !c.author.is_empty() { format!("{} · ", c.author) } else { String::new() }, c.game, count(c.views))))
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
    let input = cx.new(|cx| TextInput::new(cx, "Write a comment and press Enter", ""));
    {
        let id = id.clone();
        cx.subscribe(&input, move |this, input, _: &Submitted, cx| {
            let text = input.read(cx).text().trim().to_string();
            if text.is_empty() {
                return;
            }
            input.update(cx, |i, cx| i.clear(cx));
            let client = this.medal.client.clone();
            let id2 = id.clone();
            spawn_job(cx, move || {
                let c = client.lock().clone();
                c.comment(&id2, &text)?;
                c.comments(&id2)
            }, move |this, r, cx| match r {
                Ok(list) => {
                    if let Some(cm) = this.medal.comments.as_mut() {
                        cm.1 = Load::Ready(list);
                    }
                }
                Err(e) => this.notify(format!("Comment failed: {e:#}"), false, cx),
            });
        })
        .detach();
    }
    this.medal.comments = Some((id.clone(), Load::Loading, input));
    let client = this.medal.client.clone();
    spawn_job(cx, move || client.lock().clone().comments(&id), |this, r, _| {
        if let Some(cm) = this.medal.comments.as_mut() {
            cm.1 = r.map(Load::Ready).unwrap_or_else(|e| Load::Failed(format!("{e:#}")));
        }
    });
    cx.notify();
}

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
                .child(button(SharedString::from(format!("prof-{}", u.id)), "Profile").on_click(cx.listener(move |_, _, _, _| crate::win::shell_open(&format!("https://medal.tv/u/{name}"))))),
        );
    }
    col.into_any_element()
}

fn notifications(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let list = match &this.medal.notes {
        Load::Idle | Load::Loading => return muted("Loading…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v.clone(),
    };
    let mut col = div().flex().flex_col().gap(px(6.)).child(div().flex().child(div().flex_1()).child(button("mark-read", "Mark all read").on_click(cx.listener(|this, _, _, cx| {
        if let Load::Ready(v) = &mut this.medal.notes {
            for n in v.iter_mut() {
                n.read = true;
            }
        }
        let client = this.medal.client.clone();
        spawn_job(cx, move || client.lock().clone().mark_notifications_read(), |_, _, _| {});
        cx.notify();
    }))));
    if list.is_empty() {
        return col.child(muted("No notifications.")).into_any_element();
    }
    for n in list {
        let url = n.url.clone();
        col = col.child(
            div()
                .id(SharedString::from(format!("note-{}", n.id)))
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER)))
                .on_click(cx.listener(move |_, _, _, _| {
                    if url.starts_with("https://") {
                        crate::win::shell_open(&url);
                    }
                }))
                .bg(rgb(if n.read { PANEL } else { PANEL_2 }))
                .child(div().size(px(8.)).rounded(px(8.)).bg(rgb(if n.read { PANEL } else { ACCENT })))
                .child(div().flex_1().text_size(px(13.)).child(if n.from.is_empty() { n.text.clone() } else { format!("{} {}", n.from, n.text) }))
                .when(n.created > 0, |d| d.child(muted(time_ago(n.created)))),
        );
    }
    col.into_any_element()
}
