//! Medal's notifications: the bell, its panel and each note.

use super::*;

/// The bell (with the unread count): opens the notifications dropdown, like Medal's.
pub(super) fn notes_button(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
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
            if !this.medal.notes_open && this.just_closed_menu("medal-notes") {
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
            this.closed_menu("medal-notes");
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
pub(super) fn mark_all_read(id: &'static str, cx: &mut Context<AppView>) -> gpui::Stateful<Div> {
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
pub(super) fn note_row(n: Notification, cx: &mut Context<AppView>) -> AnyElement {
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
                .when(!n.read, |d| d.cursor_pointer().hover(|s| s.bg(rgb(BORDER_2))).tooltip(|_, cx| cx.new(|_| crate::ui::Tip("Mark as read".into())).into()))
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
