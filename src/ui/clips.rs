//! The Clips page: every saved clip and screenshot, filterable by game,
//! with quick actions (edit, favorite, copy, upload, open folder, delete).

use gpui::{div, prelude::*, px, AnyElement, Context, Focusable, SharedString};

use super::images;
use super::theme::*;
use super::AppView;
use crate::library::Clip;
use crate::text_input::TextInput;

const CARD_W: f32 = 280.;
const THUMB_H: f32 = 158.;

fn trigger_badge(t: &str) -> Option<(&'static str, u32)> {
    match t {
        "kill" => Some(("Kill", ACCENT)),
        "multikill" => Some(("Multi-kill", GOLD)),
        "ace" => Some(("Ace", GOLD)),
        "death" => Some(("Death", RED)),
        "round" => Some(("Round win", BLUE)),
        "objective" => Some(("Objective", BLUE)),
        "bookmark" => Some(("Bookmark", MUTED)),
        "screenshot" => Some(("Screenshot", MUTED)),
        "edit" => Some(("Edited", MUTED)),
        _ => None,
    }
}

pub fn render(this: &mut AppView, cx: &mut Context<AppView>) -> impl IntoElement {
    let query = this.search.read(cx).text().to_lowercase();
    let games = this.library.games();
    let shown: Vec<Clip> = this
        .library
        .clips
        .iter()
        .filter(|c| this.filter_game.as_ref().map(|g| &c.game == g).unwrap_or(true))
        .filter(|c| !this.favorites_only || c.favorite)
        .filter(|c| query.is_empty() || c.display_title().to_lowercase().contains(&query) || c.game.to_lowercase().contains(&query))
        .cloned()
        .collect();

    let filters = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(chip("g-all", format!("All ({})", this.library.clips.len()), this.filter_game.is_none()).on_click(cx.listener(|this, _, _, cx| {
            this.filter_game = None;
            cx.notify();
        })))
        .children(games.into_iter().map(|(g, n)| {
            let on = this.filter_game.as_deref() == Some(g.as_str());
            let g2 = g.clone();
            chip(SharedString::from(format!("g-{g}")), format!("{g} ({n})"), on).on_click(cx.listener(move |this, _, _, cx| {
                this.filter_game = Some(g2.clone());
                cx.notify();
            }))
        }))
        .child(chip("fav-only", "★ Favorites", this.favorites_only).on_click(cx.listener(|this, _, _, cx| {
            this.favorites_only = !this.favorites_only;
            cx.notify();
        })));

    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(title("Clips"))
        .child(div().flex_1())
        .child(field(this.search.clone()).w(px(260.)))
        .child(button("rescan", "Refresh").on_click(cx.listener(|this, _, _, cx| {
            let dir = std::path::PathBuf::from(&this.settings.storage.clips_dir);
            this.library.rescan(&dir);
            this.library.save();
            cx.notify();
        })))
        .child(button("open-folder", "Open folder").on_click(cx.listener(|this, _, _, _| {
            let _ = std::fs::create_dir_all(&this.settings.storage.clips_dir);
            crate::win::shell_open(&this.settings.storage.clips_dir);
        })));

    let empty = shown.is_empty().then(|| {
        card().flex().flex_col().gap(px(6.)).child(div().text_size(px(15.)).child("No clips yet")).child(muted(format!(
            "Press {} in a game to save the last {} seconds. Clips go to {}.",
            this.settings.hotkeys.save_clip.label(),
            this.clip_len(),
            this.settings.storage.clips_dir
        )))
    });

    let cards: Vec<_> = shown.iter().map(|c| clip_card(this, c, cx).into_any_element()).collect();

    div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(header)
        .child(filters)
        .children(empty)
        .child(div().flex().flex_wrap().gap(px(14.)).children(cards))
}

fn clip_card(this: &mut AppView, c: &Clip, cx: &mut Context<AppView>) -> impl IntoElement {
    let path = c.path.clone();
    let key = path.to_string_lossy().to_string();
    let thumb = images::clip_thumb(&c.path, c.screenshot, cx);
    let renaming = this.rename.as_ref().filter(|(p, _)| p == &c.path).map(|(_, input)| input.clone());
    let confirming = this.confirm_delete.as_ref() == Some(&c.path);
    let upload = this.upload_state(&c.path).map(|u| (u.progress.load(std::sync::atomic::Ordering::Relaxed), u.done, u.error.clone()));

    let mut thumb_box = div()
        .id(SharedString::from(format!("thumb-{key}")))
        .relative()
        .w(px(CARD_W))
        .h(px(THUMB_H))
        .cursor_pointer()
        .child(images::picture(thumb, CARD_W, THUMB_H, 8.))
        .on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| this.open_editor(path.clone(), cx)
        }));
    if !c.screenshot && c.duration > 0.0 {
        thumb_box = thumb_box.child(
            div().absolute().bottom(px(6.)).right(px(6.)).px(px(6.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000b0)).text_size(px(11.)).child(duration(c.duration)),
        );
    }
    if let Some((label, color)) = trigger_badge(&c.trigger) {
        thumb_box = thumb_box.child(
            div().absolute().top(px(6.)).left(px(6.)).px(px(6.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000b0)).text_color(rgb(color)).text_size(px(11.)).child(label),
        );
    }
    if c.medal_id.is_some() {
        thumb_box = thumb_box.child(div().absolute().top(px(6.)).right(px(6.)).px(px(6.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000b0)).text_size(px(11.)).child("On Medal"));
    }

    let title_row = match renaming {
        Some(input) => div().flex().gap(px(6.)).child(field(input.clone()).flex_1()).child(primary(SharedString::from(format!("ren-ok-{key}")), "Save").on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                let text = input.read(cx).text().trim().to_string();
                if let Some(c) = this.library.get_mut(&path) {
                    c.title = text;
                }
                this.library.save();
                this.rename = None;
                cx.notify();
            }
        }))).into_any_element(),
        None => div()
            .id(SharedString::from(format!("title-{key}")))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .truncate()
            .cursor_pointer()
            .child(c.display_title())
            .on_click(cx.listener({
                let path = path.clone();
                let current = c.display_title();
                move |this, _, window, cx| {
                    let input = cx.new(|cx| TextInput::new(cx, "Clip title", &current));
                    let fh = input.read(cx).focus_handle(cx);
                    fh.focus(window);
                    this.rename = Some((path.clone(), input));
                    cx.notify();
                }
            }))
            .into_any_element(),
    };
    let _: &AnyElement = &title_row;

    let small = |id: String, label: &str| button(SharedString::from(id), label.to_string()).px(px(8.)).py(px(4.)).text_size(px(12.));
    let mut actions = div().flex().flex_wrap().gap(px(6.));
    actions = actions.child(small(format!("fav-{key}"), if c.favorite { "★" } else { "☆" }).text_color(rgb(if c.favorite { GOLD } else { MUTED })).on_click(cx.listener({
        let path = path.clone();
        move |this, _, _, cx| {
            if let Some(c) = this.library.get_mut(&path) {
                c.favorite = !c.favorite;
            }
            this.library.save();
            cx.notify();
        }
    })));
    if !c.screenshot {
        actions = actions.child(small(format!("edit-{key}"), "Edit").on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| this.open_editor(path.clone(), cx)
        })));
    }
    actions = actions.child(small(format!("copy-{key}"), "Copy").on_click(cx.listener({
        let path = path.clone();
        move |this, _, _, cx| {
            let ok = crate::win::copy_file_to_clipboard(&path.to_string_lossy());
            this.notify(if ok { "Copied — paste it into Discord or anywhere" } else { "Couldn't copy the file" }, ok, cx);
        }
    })));
    match (&c.medal_url, &upload) {
        (Some(url), _) => {
            let url = url.clone();
            actions = actions.child(small(format!("link-{key}"), "Copy link").on_click(cx.listener(move |this, _, _, cx| {
                crate::win::copy_text_to_clipboard(&url);
                this.notify("Medal link copied", true, cx);
            })));
        }
        (None, Some((p, false, _))) => {
            actions = actions.child(muted(format!("Uploading {}%", p / 10)));
        }
        _ if !c.screenshot => {
            actions = actions.child(small(format!("up-{key}"), "Upload").on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    if !this.medal.signed_in() {
                        this.page = super::Page::Medal;
                        this.notify("Sign in to Medal first", false, cx);
                        return;
                    }
                    this.upload(path.clone(), cx);
                    cx.notify();
                }
            })));
        }
        _ => {}
    }
    actions = actions.child(small(format!("show-{key}"), "Show").on_click(cx.listener({
        let path = path.clone();
        move |_, _, _, _| crate::win::reveal_in_explorer(&path.to_string_lossy())
    })));
    actions = if confirming {
        actions.child(danger(SharedString::from(format!("del-yes-{key}")), "Delete?").px(px(8.)).py(px(4.)).text_size(px(12.)).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                let ok = this.library.delete(&path);
                this.confirm_delete = None;
                this.notify(if ok { "Moved to the Recycle Bin" } else { "Couldn't delete the file" }, ok, cx);
            }
        })))
    } else {
        actions.child(small(format!("del-{key}"), "Delete").text_color(rgb(MUTED)).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                this.confirm_delete = Some(path.clone());
                cx.notify();
            }
        })))
    };

    let upload_error = upload.and_then(|(_, done, e)| if done { e } else { None });

    div()
        .w(px(CARD_W))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(thumb_box)
        .child(title_row)
        .child(muted(format!(
            "{} · {}{}",
            c.game,
            time_ago(c.created),
            if c.size_bytes > 0 { format!(" · {}", crate::library::human_size(c.size_bytes)) } else { String::new() }
        )))
        .when(!c.events.is_empty(), |d| d.child(muted(c.events.iter().map(|e| e.1.clone()).collect::<Vec<_>>().join(" · ")).text_color(rgb(ACCENT))))
        .child(actions)
        .children(upload_error.map(|e| muted(format!("Upload failed: {e}")).text_color(rgb(RED))))
}
