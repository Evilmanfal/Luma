//! The feed of friends' clips, which play as they scroll into view.

use super::*;

/// The feed: public clips of the people you follow, newest first, one
/// under the other (like Medal's). Click a clip to play it with its comments.
pub(super) fn feed_view(this: &mut AppView, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    let feed = match &this.medal.feed {
        Load::Idle | Load::Loading => return muted("Loading your feed…").into_any_element(),
        Load::Failed(e) => return muted(format!("Couldn't load the feed: {e}")).text_color(rgb(RED)).into_any_element(),
        Load::Ready(v) => v,
    };
    // Only posted (public) clips, yours and other people's: your Medal
    // library also holds clips you never posted (private, or only saved to
    // the cloud), which don't belong here.
    let me = this.medal.user.as_ref().map(|u| u.id.as_str()).unwrap_or("");
    let public = |c: &Content| c.privacy.map(|p| p == 0).unwrap_or(true);
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut items: Vec<(&Content, bool)> = Vec::new();
    if let Load::Ready(own) = &this.medal.mine {
        for c in own {
            if public(c) && seen.insert(c.id.as_str()) {
                items.push((c, true));
            }
        }
    }
    for c in feed.iter().chain(this.medal.feed_more.iter()) {
        if public(c) && seen.insert(c.id.as_str()) {
            let own = !me.is_empty() && c.author_id == me;
            items.push((c, own));
        }
    }
    items.sort_by(|a, b| b.0.created.cmp(&a.0.created));
    let posts: Vec<(Content, bool)> = items.into_iter().map(|(c, own)| (c.clone(), own)).collect();
    if posts.is_empty() {
        let msg = if this.medal.feed_more_busy { "Loading clips from people you follow…" } else { "Nothing here yet: clips the people you follow post show up here." };
        return muted(msg).into_any_element();
    }
    // As wide as the page allows, at most 820 px, with the video at 16:9.
    let w = (f32::from(window.viewport_size().width) - 56. - 24.).clamp(320., 820.);
    let video_h = w * 9. / 16.;
    // The post most on screen plays by itself (muted); the one before stops.
    let in_view = post_in_view(this, &posts, window);
    // Performance mode or unfocused window: nothing plays by itself.
    let at = in_view.filter(|_| !crate::ui::perf_mode() && window.is_window_active()).and_then(|id| posts.iter().position(|(c, _)| c.id == id));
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
        let player = crate::ui::editor::feed_video(this, std::path::Path::new(&id), window, cx, move |this, _, cx| watch(this, open.clone(), cx));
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
                .tooltip(|_, cx| cx.new(|_| crate::ui::Tip("Copy link".into())).into())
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
pub(super) fn fetch_feed_more(this: &mut AppView, feed: &[Content], following: &[User], cx: &mut Context<AppView>) {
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
    if this.medal.popout.is_some() || this.page != crate::ui::Page::Medal {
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
        let wake = ed.wake_rx();
        this.editor = Some(ed);
        // A kept player's redraw loop stopped while it waited: start it again.
        if from_pool {
            crate::ui::editor::Editor::start_ticker(uid, wake, cx);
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
pub(super) fn loading_badge() -> AnyElement {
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
