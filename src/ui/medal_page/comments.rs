//! A Medal clip's comments and likes.

use super::*;

pub(super) fn open_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
    if this.medal.comments.as_ref().map(|c| c.0 == id).unwrap_or(false) {
        this.medal.comments = None;
        cx.notify();
        return;
    }
    load_comments(this, id, cx);
}

/// Shows a clip's comments: loads the ones already posted, with a box to
/// write one (Enter or Post sends it).
pub(super) fn load_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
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
pub(super) fn refresh_comments(this: &mut AppView, id: String, cx: &mut Context<AppView>) {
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
pub(super) const COMMENTS_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

/// Width of the comments column beside the Medal popout's video.
pub(super) const COMMENTS_W: f32 = 360.;

/// The comments beside a clip in the Medal popout: the ones already posted
/// (newest Medal sends first), kept up to date, and a box to add one.
pub(super) fn comments_panel(this: &mut AppView, c: &Content, cx: &mut Context<AppView>) -> AnyElement {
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
pub(super) fn toggle_like(this: &mut AppView, id: &str, liked: bool, cx: &mut Context<AppView>) {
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
