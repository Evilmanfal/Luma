//! The friends tagged in a clip, and picking them.

use super::*;

/// The people tagged in a clip, each with an "x" over their picture on
/// hover to untag them, and the button that opens the tag picker.
pub(super) fn tag_row(this: &mut AppView, c: &Clip, in_popout: bool, cx: &mut Context<AppView>) -> AnyElement {
    let path = c.path.clone();
    // One picker at a time: in the popout while it's open (the big clip
    // behind may be the same clip), else on the big clip.
    let open = this.tag_open.as_ref() == Some(&path) && (in_popout || this.popout.is_none());
    let mut row = div().mt(px(10.)).flex().flex_wrap().items_center().gap(px(6.));
    for (i, t) in c.tagged.iter().enumerate() {
        let group = SharedString::from(format!("tagged-{i}"));
        let id = t.id.clone();
        let path = path.clone();
        // The picture, with an "x" over it while it's hovered: a click there untags.
        let pic = div()
            .id(SharedString::from(format!("untag-{}", t.id)))
            .group(group.clone())
            .relative()
            .flex_none()
            .size(px(22.))
            .cursor_pointer()
            .child(images::avatar(&t.avatar, 22., cx))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(22.))
                    .rounded(px(99.))
                    .bg(rgba(0x0a0a0bcc))
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(icon("x", 12., rgb(TEXT))),
            )
            .tooltip(|_, cx| cx.new(|_| Tip("Untag".into())).into())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let Some(c) = this.library.clips.iter().find(|c| c.path == path) else { return };
                let rest = c.tagged.iter().filter(|t| t.id != id).cloned().collect();
                this.set_tagged(path.clone(), rest, cx);
            }));
        row = row.child(
            div()
                .id(SharedString::from(format!("tagged-{}", t.id)))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .pl(px(3.))
                .pr(px(10.))
                .rounded(px(99.))
                .bg(rgba(0x00000080))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(pic)
                .child(if t.name.is_empty() { "Medal user".to_string() } else { t.name.clone() }),
        );
    }
    let label = if c.tagged.is_empty() { "Tag friends" } else { "Tag" };
    let button = div()
        .id("tag-open")
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(99.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_1()
        .border_color(rgb(if open { ACCENT } else { BORDER_2 }))
        .bg(rgba(0x0a0a0bb0))
        .hover(|s| s.bg(rgba(0x0a0a0bd8)))
        .child(icon("user-plus", 14., rgb(TEXT)))
        .child(label)
        .on_click(cx.listener({
            let path = path.clone();
            move |this, _, window, cx| {
                cx.stop_propagation();
                if this.tag_open.is_none() && this.just_closed_menu("tag") {
                    return;
                }
                if this.tag_open.as_ref() == Some(&path) {
                    this.tag_open = None;
                } else {
                    this.more_open = false;
                    this.tag_open = Some(path.clone());
                    this.tag_search.update(cx, |i, cx| i.set_text("", cx));
                    this.tag_search.read(cx).focus_handle(cx).focus(window);
                }
                cx.notify();
            }
        }));
    let mut holder = div().relative().child(button);
    if open {
        let panel = tag_picker(this, c, cx).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.tag_open = None;
            this.closed_menu("tag");
            cx.notify();
        }));
        // Opens upward: the details sit at the bottom of the clip.
        holder = holder.child(div().absolute().left_0().bottom(px(36.)).child(deferred(panel).with_priority(2)));
    }
    row.child(holder).into_any_element()
}

/// The tag picker: your Medal friends, with a search box. A click tags or
/// untags someone; it stays open so more people can be tagged.
fn tag_picker(this: &mut AppView, c: &Clip, cx: &mut Context<AppView>) -> Stateful<Div> {
    let panel = div()
        .id("tag-picker")
        .w(px(320.))
        .p(px(10.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(8.));
    if !this.medal.signed_in() {
        return panel.child(muted("Sign in to Medal to tag friends.")).child(primary("tag-sign-in", "Sign in").on_click(cx.listener(|this, _, _, cx| {
            this.tag_open = None;
            this.popout = None;
            this.page = crate::ui::Page::Medal;
            this.medal.on_open(cx);
            cx.notify();
        })));
    }
    let friends = match this.medal.friends_for_tags(cx) {
        None => return panel.child(muted("Loading friends…")),
        Some(Err(e)) => {
            return panel.child(muted(format!("Couldn't load your friends: {e}")).text_color(rgb(RED))).child(button("tag-retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                this.medal.reload_friends(cx);
                cx.notify();
            })))
        }
        Some(Ok(v)) => v,
    };
    let raw = this.tag_search.read(cx).text().trim().to_string();
    let query = raw.to_lowercase();
    let mut list = div().id("tag-list").max_h(px(280.)).overflow_y_scroll().flex().flex_col().gap(px(2.));
    let mut any = false;
    for u in &friends {
        let name = if u.display_name.is_empty() { &u.name } else { &u.display_name };
        if !query.is_empty() && !name.to_lowercase().contains(&query) && !u.name.to_lowercase().contains(&query) {
            continue;
        }
        any = true;
        list = list.child(tag_person(c, u, cx));
    }
    // Two letters or more: anyone on Medal with that name, under your friends.
    if query.chars().count() >= 2 {
        search_medal_users(this, raw, cx);
        let others: Vec<crate::medal::User> = match this.tag_found.as_ref().and_then(|(_, r)| r.as_ref()) {
            Some(Ok(v)) => v.iter().filter(|u| !friends.iter().any(|f| f.id == u.id)).cloned().collect(),
            _ => Vec::new(),
        };
        let note = match this.tag_found.as_ref().map(|(_, r)| r) {
            Some(None) => Some(muted("Searching Medal…")),
            Some(Some(Err(e))) => Some(muted(format!("Couldn't search Medal: {e}")).text_color(rgb(RED))),
            Some(Some(Ok(_))) if others.is_empty() && !any => Some(muted("Nobody on Medal has that name.")),
            _ => None,
        };
        if !others.is_empty() || note.is_some() {
            list = list.child(div().px(px(8.)).pt(px(if any { 8. } else { 0. })).pb(px(2.)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child("On Medal"));
        }
        for u in &others {
            list = list.child(tag_person(c, u, cx));
        }
        if let Some(n) = note {
            list = list.child(div().px(px(8.)).child(n));
        }
    } else if !any {
        let text = if friends.is_empty() { "No friends on Medal yet. Type a name to find anyone." } else { "No friend matches. Type two letters or more to search Medal." };
        list = list.child(div().px(px(8.)).child(muted(text)));
    }
    panel.child(field(this.tag_search.clone())).child(list)
}

/// Searches Medal for `query` a moment after the typing stops (each new
/// letter starts over). The result lands in `tag_found`.
fn search_medal_users(this: &mut AppView, query: String, cx: &mut Context<AppView>) {
    if this.tag_found.as_ref().is_some_and(|(q, _)| *q == query) {
        return;
    }
    this.tag_found = Some((query.clone(), None));
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
        // Typed on since: a newer search runs instead.
        let client = this.update(cx, |this, _| this.tag_found.as_ref().is_some_and(|(q, _)| *q == query).then(|| this.medal.client.clone())).ok().flatten();
        let Some(client) = client else { return };
        let q = query.clone();
        let r = cx.background_executor().spawn(async move { crate::medal::Client::snapshot(&client).search_users(&q) }).await;
        let _ = this.update(cx, |this, cx| {
            if let Some((q, slot)) = this.tag_found.as_mut() {
                if *q == query {
                    *slot = Some(r.map_err(|e| format!("{e:#}")));
                    cx.notify();
                }
            }
        });
    })
    .detach();
}

/// One person in the tag picker, with a tick when they're tagged in `c`.
/// A click tags or untags them.
fn tag_person(c: &Clip, u: &crate::medal::User, cx: &mut Context<AppView>) -> Stateful<Div> {
    let name = if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() };
    let on = c.tagged.iter().any(|t| t.id == u.id);
    let path = c.path.clone();
    let tag = crate::library::Tagged::from(u);
    div()
        .id(SharedString::from(format!("tag-{}", u.id)))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL_2)))
        .child(images::avatar(&u.avatar, 28., cx))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(div().text_size(px(14.)).truncate().child(name))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).truncate().child(format!("@{}", u.name))),
        )
        .child(
            div()
                .size(px(20.))
                .rounded(px(99.))
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .when(on, |d| d.bg(rgb(ACCENT)).border_color(rgb(ACCENT)).child(icon("check", 12., rgb(ON_ACCENT))))
                .when(!on, |d| d.border_color(rgb(BORDER_2))),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            let Some(c) = this.library.clips.iter().find(|c| c.path == path) else { return };
            let mut next = c.tagged.clone();
            match next.iter().position(|t| t.id == tag.id) {
                Some(i) => {
                    next.remove(i);
                }
                None => next.push(tag.clone()),
            }
            this.set_tagged(path.clone(), next, cx);
        }))
}
