//! The Clips page, "Theatre" layout: the selected clip big at the top with
//! its actions, tonight's clips beside it, and game filters with a strip of
//! every clip underneath.

use std::path::PathBuf;

use gpui::{anchored, canvas, deferred, div, img, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, Context, Div, Focusable, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, SharedString, Stateful, Window};

use super::icons::icon;
use super::images;
use super::theme::*;
use super::{AppView, Tip};
use crate::library::Clip;
use crate::text_input::TextInput;

/// What a clip is, for its tag: (label, accent-coloured?).
fn tag_of(c: &Clip) -> (&'static str, bool) {
    match c.trigger.as_str() {
        "ace" => ("Ace", true),
        "multikill" => ("Multi-kill", true),
        "kill" => ("Kill", true),
        "round" => ("Round win", true),
        "objective" => ("Objective", true),
        "death" => ("Death", false),
        "bookmark" => ("Bookmark", false),
        "session" => ("Recording", false),
        "screenshot" => ("Screenshot", false),
        "edit" => ("Edited", false),
        "voice" => ("Voice", false),
        "medal" => ("From Medal", false),
        _ => ("Clip", false),
    }
}

/// "Valorant · 4 min ago · Kill, Kill, Ace"
fn meta_line(c: &Clip) -> String {
    let mut parts = vec![c.game.clone(), time_ago(c.created)];
    if !c.events.is_empty() {
        let labels: Vec<String> = c.events.iter().map(|e| e.1.clone()).collect();
        parts.push(if labels.len() > 3 { format!("{} events", labels.len()) } else { labels.join(", ") });
    }
    parts.join(" · ")
}

/// A clip's picture filling its box (or a dark tile while it's made).
fn cover(c: &Clip, cx: &mut Context<AppView>) -> AnyElement {
    if let Some(t) = &c.thumb {
        return match images::small_copy(t, cx) {
            Some(p) => img(p).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => div().size_full().bg(rgb(PANEL_2)).into_any_element(),
        };
    }
    match images::clip_thumb(&c.path, c.screenshot, cx) {
        Some(p) => img(p).size_full().object_fit(ObjectFit::Cover).into_any_element(),
        None => div().size_full().bg(rgb(PANEL_2)).into_any_element(),
    }
}

fn small_tag(text: impl Into<SharedString>) -> Div {
    div().px(px(5.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000b3)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).child(text.into())
}

pub fn render(this: &mut AppView, _window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let query = this.search.read(cx).text().to_lowercase();
    let shown: Vec<Clip> = this
        .library
        .clips
        .iter()
        .filter(|c| this.filter_game.as_ref().map(|g| &c.game == g).unwrap_or(true))
        .filter(|c| !this.favorites_only || c.favorite)
        .filter(|c| query.is_empty() || c.display_title().to_lowercase().contains(&query) || c.game.to_lowercase().contains(&query))
        .cloned()
        .collect();

    // The big clip: the selected one if it's still shown, else the newest.
    let selected = this.selected.as_ref().and_then(|p| shown.iter().find(|c| &c.path == p)).or(shown.first()).cloned();

    // Right-click menu, floating where the mouse was; clicking elsewhere closes it.
    let context_menu = this.context_menu.clone().and_then(|(path, at)| {
        let clip = this.library.clips.iter().find(|c| c.path == path).cloned()?;
        let menu = clip_menu(this, &clip, cx).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.context_menu = None;
            this.confirm_delete = None;
            cx.notify();
        }));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(1))
    });

    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(28.))
        .pt(px(24.))
        .pb(px(28.))
        .child(
            div()
                .flex()
                .gap(px(24.))
                .h(px(470.))
                .flex_none()
                .child(featured(this, selected.as_ref(), cx))
                .child(tonight(this, selected.as_ref(), cx)),
        )
        .child(filters(this, cx))
        .child(strip(this, &shown, selected.as_ref(), cx))
        .children(context_menu)
        .into_any_element()
}

fn featured(this: &mut AppView, clip: Option<&Clip>, cx: &mut Context<AppView>) -> AnyElement {
    let base = div().flex_1().min_w(px(0.)).h_full().relative().rounded(px(14.)).overflow_hidden().bg(rgb(PANEL_2));
    let Some(c) = clip else {
        let hint = format!(
            "Press {} in a game to save the last {} seconds. Clips go to {}.",
            this.settings.hotkeys.save_clip.label(),
            this.clip_len(),
            if this.settings.app.streamer_mode { "your clips folder".to_string() } else { this.settings.storage.clips_dir.clone() }
        );
        return base
            .flex()
            .flex_col()
            .justify_end()
            .p(px(28.))
            .gap(px(8.))
            .bg(linear_gradient(135., linear_color_stop(rgb(0x2b3a55), 0.0), linear_color_stop(rgb(0x8a4b3a), 1.0)))
            .child(div().text_size(px(40.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child("No clips yet"))
            .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(hint))
            .into_any_element();
    };
    let path = c.path.clone();
    let key = path.to_string_lossy().to_string();
    let (tag, hot) = tag_of(c);
    let renaming = this.rename.as_ref().filter(|(p, _)| p == &c.path).map(|(_, i)| i.clone());
    let upload = this.upload_state(&c.path).map(|u| (u.progress.load(std::sync::atomic::Ordering::Relaxed), u.done, u.error.clone()));

    // Title, or the rename box.
    let title_el: AnyElement = match renaming {
        Some(input) => div()
            .flex()
            .gap(px(8.))
            .child(field(input.clone()).w(px(420.)))
            .child(primary("ren-ok", "Save").on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    let text = input.read(cx).text().trim().to_string();
                    if let Some(c) = this.library.get_mut(&path) {
                        c.title = text;
                        c.title_from_medal = false;
                    }
                    this.library.save();
                    this.rename = None;
                    cx.notify();
                }
            })))
            .child(button("ren-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.rename = None;
                cx.notify();
            })))
            .into_any_element(),
        None => div().text_size(px(40.)).line_height(px(42.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(c.display_title()).into_any_element(),
    };

    let mut tags = div().flex().gap(px(8.)).mb(px(10.)).child(
        div()
            .px(px(8.))
            .py(px(3.))
            .rounded(px(6.))
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::BOLD)
            .when(hot, |d| d.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
            .when(!hot, |d| d.bg(rgba(0x00000080)))
            .child(tag),
    );
    if !c.screenshot && c.duration > 0.0 {
        tags = tags.child(div().px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgba(0x00000080)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(duration(c.duration)));
    }
    if c.favorite {
        tags = tags.child(div().flex().items_center().px(px(6.)).rounded(px(6.)).bg(rgba(0x00000080)).child(icon("star-filled", 13., rgb(GOLD))));
    }
    if c.medal_id.is_some() {
        tags = tags.child(div().px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgba(0x00000080)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child("On Medal"));
    }

    // Upload button: upload, progress, or copy the Medal link once it's up.
    let upload_btn: AnyElement = match (&c.medal_url, &upload) {
        (Some(url), _) => {
            let url = url.clone();
            let public = c.medal_public;
            // The share link, and Medal's "Show on profile" switch.
            div()
                .flex()
                .gap(px(8.))
                .child(icon_button("f-link", "link", 44.).tooltip(|_, cx| cx.new(|_| Tip("Copy Medal share link".into())).into()).on_click(cx.listener(move |this, _, _, cx| {
                    crate::win::copy_text_to_clipboard(&url);
                    this.notify("Medal share link copied", true, cx);
                })))
                .child(
                    div()
                        .id("f-profile")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(44.))
                        .px(px(14.))
                        .rounded(px(10.))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .cursor_pointer()
                        .when(public, |d| d.bg(rgba(0xff5a3c33)).text_color(rgb(TEXT)).border_1().border_color(rgb(ACCENT)))
                        .when(!public, |d| d.bg(rgba(0x0a0a0bb0)).text_color(rgb(TEXT)).hover(|s| s.bg(rgba(0x0a0a0bd8))))
                        .child(icon(if public { "check" } else { "upload" }, 16., rgb(TEXT)))
                        .child(if public { "On profile" } else { "Post to profile" })
                        .tooltip(move |_, cx| {
                            cx.new(|_| Tip(if public { "On your Medal profile. Click to take it off (the share link keeps working)".into() } else { "Only people with the link can see it. Click to show it on your Medal profile".into() })).into()
                        })
                        .on_click(cx.listener({
                            let path = path.clone();
                            move |this, _, _, cx| this.set_on_profile(path.clone(), !public, cx)
                        })),
                )
                .into_any_element()
        }
        (None, Some((p, false, _))) => {
            let p = *p;
            icon_button("f-up", "upload", 44.).bg(rgba(0xff5a3c40)).tooltip(move |_, cx| cx.new(|_| Tip(format!("Making a share link… {}%", p / 10))).into()).into_any_element()
        }
        _ => icon_button("f-up", "upload", 44.).tooltip(|_, cx| cx.new(|_| Tip("Get a Medal share link".into())).into()).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                if !this.medal.signed_in() {
                    this.page = super::Page::Medal;
                    this.medal.on_open(cx);
                    this.notify("Sign in to Medal first", false, cx);
                    return;
                }
                this.upload(path.clone(), cx);
                cx.notify();
            }
        })).into_any_element(),
    };

    let actions = div()
        .flex()
        .gap(px(8.))
        .flex_none()
        .child(
            div()
                .id("f-edit")
                .flex()
                .items_center()
                .h(px(44.))
                .px(px(18.))
                .rounded(px(10.))
                .bg(rgb(ACCENT))
                .text_color(rgb(ON_ACCENT))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::BOLD)
                .cursor_pointer()
                .hover(|s| s.bg(rgb(ACCENT_HOVER)))
                .child(if c.screenshot { "Open" } else { "Edit" })
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, _, _, cx| this.open_editor(path.clone(), cx)
                })),
        )
        .child(icon_button("f-copy", "copy", 44.).tooltip(|_, cx| cx.new(|_| Tip("Copy to clipboard (paste into Discord)".into())).into()).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                let ok = crate::win::copy_file_to_clipboard(&path.to_string_lossy());
                this.notify(if ok { "Copied — paste it anywhere" } else { "Couldn't copy the file" }, ok, cx);
            }
        })))
        .when(!c.screenshot, |d| d.child(upload_btn))
        .child(icon_button("f-more", "more", 44.).when(this.more_open, |d| d.bg(rgba(0xf4f1ec3a))).on_click(cx.listener(|this, _, _, cx| {
            this.more_open = !this.more_open;
            this.context_menu = None;
            this.confirm_delete = None;
            cx.notify();
        })));

    let upload_error = upload.and_then(|(_, done, e)| if done { e } else { None });

    let bottom = div()
        .absolute()
        .left(px(28.))
        .right(px(28.))
        .bottom(px(24.))
        .flex()
        .items_end()
        .gap(px(24.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(tags)
                .child(title_el)
                .child(div().mt(px(6.)).text_size(px(14.)).text_color(rgb(SOFT)).truncate().child(meta_line(c)))
                .children(upload_error.map(|e| div().mt(px(4.)).text_size(px(13.)).text_color(rgb(RED)).child(format!("Upload failed: {e}")))),
        )
        .child(actions);

    let more_menu = this.more_open.then(|| more_menu(this, c, &key, cx));

    // A sharp large picture (Medal's own for Medal clips); the small one shows until it's ready.
    let hero_pic = match &c.thumb {
        Some(t) => Some(t.clone()),
        None => images::clip_hero(&c.path, c.screenshot, cx),
    };
    let hero = match hero_pic {
        Some(p) => img(p).size_full().object_fit(ObjectFit::Cover).into_any_element(),
        None => cover(c, cx),
    };
    base.id(SharedString::from(format!("featured-{key}")))
        .child(hero)
        // Darken the bottom so the text reads on any picture.
        .child(div().absolute().top_0().left_0().right_0().bottom_0().bg(linear_gradient(180., linear_color_stop(rgba(0x00000000), 0.45), linear_color_stop(rgba(0x000000d9), 1.0))))
        .child(
            div().absolute().top_0().left_0().right_0().bottom(px(90.)).flex().items_center().justify_center().child(
                div()
                    .id("f-play")
                    .size(px(76.))
                    .rounded(px(99.))
                    .bg(rgba(0xf4f1ecf2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(TEXT)))
                    .child(icon(if c.screenshot { "search" } else { "play" }, 28., rgb(BG)))
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| this.open_editor(path.clone(), cx)
                    })),
            ),
        )
        .child(bottom)
        .children(more_menu)
        .into_any_element()
}

/// The "…" menu under the big clip.
fn more_menu(this: &AppView, c: &Clip, _key: &str, cx: &mut Context<AppView>) -> AnyElement {
    div().absolute().right(px(28.)).bottom(px(80.)).child(clip_menu(this, c, cx)).into_any_element()
}

/// The clip menu (rename, favourite, show in folder, delete), shared by the
/// "…" button and right-clicking a clip.
pub fn clip_menu(this: &AppView, c: &Clip, cx: &mut Context<AppView>) -> Stateful<Div> {
    let path = c.path.clone();
    let confirming = this.confirm_delete.as_ref() == Some(&c.path);
    let item = |id: &'static str, ic: &'static str, label: String, color: u32| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(color))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon(ic, 16., rgb(color)))
            .child(label)
    };
    let title = c.display_title();
    // Medal sharing: the share link (made on first use) and "Post to profile".
    let share: Vec<Stateful<Div>> = if c.screenshot {
        Vec::new()
    } else if let Some(url) = c.medal_url.clone() {
        let public = c.medal_public;
        vec![
            item("m-link", "link", "Copy Medal share link".into(), TEXT).on_click(cx.listener(move |this, _, _, cx| {
                crate::win::copy_text_to_clipboard(&url);
                close_menus(this);
                this.notify("Medal share link copied", true, cx);
            })),
            item("m-profile", if public { "x" } else { "upload" }, if public { "Take off my profile".into() } else { "Post to my profile".into() }, TEXT).on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    close_menus(this);
                    this.set_on_profile(path.clone(), !public, cx);
                }
            })),
        ]
    } else {
        vec![item("m-share", "link", "Get Medal share link".into(), TEXT).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                close_menus(this);
                if !this.medal.signed_in() {
                    this.page = super::Page::Medal;
                    this.medal.on_open(cx);
                    this.notify("Sign in to Medal first", false, cx);
                    return;
                }
                this.upload(path.clone(), cx);
                cx.notify();
            }
        }))]
    };
    div()
        .id("clip-menu")
        .w(px(220.))
        .p(px(6.))
        .rounded(px(12.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_col()
        .child(item("m-rename", "pencil", "Rename".into(), TEXT).on_click(cx.listener({
            let path = path.clone();
            move |this, _, window, cx| {
                // Renaming happens on the big clip, so show this one there.
                let input = cx.new(|cx| TextInput::new(cx, "Clip title", &title));
                let fh = input.read(cx).focus_handle(cx);
                fh.focus(window);
                this.selected = Some(path.clone());
                this.rename = Some((path.clone(), input));
                close_menus(this);
                cx.notify();
            }
        })))
        .child(item("m-fav", if c.favorite { "star-filled" } else { "star" }, if c.favorite { "Remove favourite".into() } else { "Favourite".into() }, TEXT).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                toggle_favorite(this, &path);
                close_menus(this);
                cx.notify();
            }
        })))
        .children(share)
        .child(item("m-show", "folder", "Show in folder".into(), TEXT).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                crate::win::reveal_in_explorer(&path.to_string_lossy());
                close_menus(this);
                cx.notify();
            }
        })))
        .child(item("m-del", "trash", if confirming { "Click again to delete".into() } else { "Delete".into() }, RED).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                if this.confirm_delete.as_ref() != Some(&path) {
                    this.confirm_delete = Some(path.clone());
                    cx.notify();
                    return;
                }
                let ok = this.library.delete(&path);
                close_menus(this);
                if this.selected.as_ref() == Some(&path) {
                    this.selected = None;
                }
                this.notify(if ok { "Moved to the Recycle Bin" } else { "Couldn't delete the file" }, ok, cx);
            }
        })))
}

fn close_menus(this: &mut AppView) {
    this.more_open = false;
    this.context_menu = None;
    this.confirm_delete = None;
}

fn toggle_favorite(this: &mut AppView, path: &std::path::Path) {
    if let Some(c) = this.library.get_mut(path) {
        c.favorite = !c.favorite;
    }
    this.library.save();
}

/// The little star on a thumbnail: one click to (un)favourite, like Medal's.
fn star_button(c: &Clip, id: SharedString, cx: &mut Context<AppView>) -> Stateful<Div> {
    let path = c.path.clone();
    let fav = c.favorite;
    div()
        .id(id)
        .absolute()
        .left(px(6.))
        .top(px(6.))
        .size(px(26.))
        .rounded(px(99.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x0a0a0b99))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x0a0a0bdd)))
        .child(if fav { icon("star-filled", 14., rgb(GOLD)) } else { icon("star", 14., rgba(0xf4f1ecd0)) })
        .tooltip(move |_, cx| cx.new(|_| Tip(if fav { "Remove favourite".into() } else { "Favourite".into() })).into())
        .on_click(cx.listener(move |this, _, _, cx| {
            // Don't also select the clip underneath.
            cx.stop_propagation();
            toggle_favorite(this, &path);
            cx.notify();
        }))
}

/// Right-click on a clip: open the clip menu where the mouse is.
fn open_context_menu(this: &mut AppView, path: PathBuf, at: Point<Pixels>, cx: &mut Context<AppView>) {
    this.more_open = false;
    this.confirm_delete = None;
    this.context_menu = Some((path, at));
    cx.notify();
}

/// "Tonight": the latest few clips (today's, or the newest if none today).
fn tonight(this: &mut AppView, selected: Option<&Clip>, cx: &mut Context<AppView>) -> AnyElement {
    let now = crate::paths::unix_now();
    let today: Vec<Clip> = this.library.clips.iter().filter(|c| now - c.created < 12 * 3600).take(4).cloned().collect();
    let (heading, list) = if today.is_empty() { ("Recent", this.library.clips.iter().take(4).cloned().collect()) } else { ("Tonight", today) };
    let mut col = div().w(px(300.)).flex_none().flex().flex_col().gap(px(12.)).child(section(heading));
    if list.is_empty() {
        col = col.child(muted("Your newest clips show up here."));
    }
    for c in list {
        let is_sel = selected.map(|s| s.path == c.path).unwrap_or(false);
        let path = c.path.clone();
        let path_r = c.path.clone();
        let (tag, _) = tag_of(&c);
        let key = c.path.display().to_string();
        col = col.child(
            div()
                .id(SharedString::from(format!("tn-{key}")))
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(6.))
                .mx(px(-6.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(rgb(PANEL_2)))
                .when(!is_sel, |d| d.hover(|s| s.bg(rgb(SURFACE))))
                .child(
                    div()
                        .relative()
                        .w(px(120.))
                        .h(px(68.))
                        .flex_none()
                        .rounded(px(8.))
                        .overflow_hidden()
                        .child(cover(&c, cx))
                        .child(star_button(&c, SharedString::from(format!("tn-star-{key}")), cx).left(px(4.)).top(px(4.)).size(px(22.)))
                        .when(!c.screenshot && c.duration > 0.0, |d| d.child(div().absolute().right(px(5.)).bottom(px(5.)).child(small_tag(duration(c.duration))))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(c.display_title()))
                        .child(div().text_size(px(13.)).text_color(rgb(MUTED)).truncate().child(format!("{tag} · {}", time_ago(c.created)))),
                )
                .on_click(cx.listener(move |this, _, _, cx| select(this, path.clone(), cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| open_context_menu(this, path_r.clone(), e.position, cx))),
        );
    }
    col.into_any_element()
}

fn select(this: &mut AppView, path: PathBuf, cx: &mut Context<AppView>) {
    this.selected = Some(path);
    this.more_open = false;
    this.rename = None;
    this.confirm_delete = None;
    cx.notify();
}

/// Game filter pills (with counts) and quiet folder actions.
fn filters(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let total = this.library.clips.len();
    let favs = this.library.clips.iter().filter(|c| c.favorite).count();
    let mut row = div().flex().flex_wrap().items_center().gap(px(8.)).child(
        chip("g-all", format!("All {total}"), this.filter_game.is_none() && !this.favorites_only).on_click(cx.listener(|this, _, _, cx| {
            this.filter_game = None;
            this.favorites_only = false;
            cx.notify();
        })),
    );
    for (g, n) in this.library.games() {
        let on = this.filter_game.as_deref() == Some(g.as_str()) && !this.favorites_only;
        let g2 = g.clone();
        row = row.child(chip(SharedString::from(format!("g-{g}")), format!("{g} {n}"), on).on_click(cx.listener(move |this, _, _, cx| {
            this.filter_game = Some(g2.clone());
            this.favorites_only = false;
            cx.notify();
        })));
    }
    row = row.child(chip("g-fav", format!("Favourites {favs}"), this.favorites_only).on_click(cx.listener(|this, _, _, cx| {
        this.favorites_only = !this.favorites_only;
        this.filter_game = None;
        cx.notify();
    })));
    let quiet = |id: &'static str, ic: &'static str, label: &'static str| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .px(px(10.))
            .rounded(px(8.))
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(TEXT)).bg(rgb(SURFACE)))
            .child(icon(ic, 15., rgb(MUTED)))
            .child(label)
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(row.flex_1())
        .child(quiet("rescan", "refresh", "Refresh").on_click(cx.listener(|this, _, _, cx| {
            let dir = std::path::PathBuf::from(this.settings.clips_dir());
            this.library.rescan(&dir);
            this.library.save();
            cx.notify();
        })))
        .child(quiet("open-folder", "folder", "Open folder").on_click(cx.listener(|this, _, _, _| {
            let _ = std::fs::create_dir_all(this.settings.clips_dir());
            crate::win::shell_open(this.settings.clips_dir());
        })))
        .into_any_element()
}

/// Every clip as a picture, six to a row; click one to show it big.
fn strip(this: &mut AppView, shown: &[Clip], selected: Option<&Clip>, cx: &mut Context<AppView>) -> AnyElement {
    if shown.is_empty() {
        let msg = if this.library.clips.is_empty() { "No clips yet." } else { "No clips match." };
        return muted(msg).into_any_element();
    }
    const ROW_H: f32 = 112.;
    const GAP: f32 = 14.;
    let rows = shown.len().div_ceil(6);
    // Only the rows on screen (and a little either side) are built; the rest
    // are empty space of the same height. Hundreds of tiles otherwise make
    // every scroll frame slow. Until the grid's place is known: the first rows.
    let visible = this.scroll.visible_rows(ROW_H, GAP, rows).unwrap_or(0..rows.min(8));
    let spacer = |n: usize| div().flex_none().h(px(n as f32 * ROW_H + (n.saturating_sub(1)) as f32 * GAP));
    // Remember where the grid sits on the page (in page coordinates, so scrolling doesn't change it).
    let (top_cell, handle) = (this.scroll.grid_top.clone(), this.scroll.handle.clone());
    let mut col = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .child(canvas(move |b, _, _| top_cell.set(Some(f32::from(b.origin.y) - f32::from(handle.offset().y))), |_, _, _, _| {}).absolute().top_0().left_0().size(px(1.)));
    if visible.start > 0 {
        col = col.child(spacer(visible.start));
    }
    for row in shown.chunks(6).skip(visible.start).take(visible.end - visible.start) {
        let mut r = div().flex().gap(px(14.));
        for c in row {
            let is_sel = selected.map(|s| s.path == c.path).unwrap_or(false);
            let path = c.path.clone();
            let path_r = c.path.clone();
            let id = SharedString::from(format!("st-{}", c.path.display()));
            r = r.child(
                div()
                    .id(id)
                    .group("tile")
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(112.))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if is_sel { rgb(ACCENT) } else { rgba(0x00000000) })
                    .child(cover(c, cx))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(56.))
                            .bg(linear_gradient(180., linear_color_stop(rgba(0x00000000), 0.0), linear_color_stop(rgba(0x000000c0), 1.0))),
                    )
                    .child(div().absolute().left(px(8.)).right(px(8.)).bottom(px(6.)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(c.display_title()))
                    .when(!c.screenshot && c.duration > 0.0, |d| d.child(div().absolute().right(px(6.)).top(px(6.)).child(small_tag(duration(c.duration)))))
                    .child(star_button(c, SharedString::from(format!("st-star-{}", c.path.display())), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        select(this, path.clone(), cx);
                        // From far down the library: glide up to the big player.
                        super::scroller::show_selected(this, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| open_context_menu(this, path_r.clone(), e.position, cx))),
            );
        }
        // Keep the last row's tiles the same width as the others.
        for _ in row.len()..6 {
            r = r.child(div().flex_1().min_w(px(0.)));
        }
        col = col.child(r.h(px(ROW_H)).flex_none());
    }
    if visible.end < rows {
        col = col.child(spacer(rows - visible.end));
    }
    col.into_any_element()
}
