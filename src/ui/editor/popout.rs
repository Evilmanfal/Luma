//! The editor's player in the Clips page's popout and the Medal feed.

use super::*;

/// The clip playing in the Clips page's popout, if it's `path`.
fn popout_editor<'a>(this: &'a mut AppView, path: &std::path::Path) -> Option<&'a mut Editor> {
    this.editor.as_mut().filter(|e| e.clip.path == path)
}

/// Starts playing `path` in the popout. A clip already open in the editor
/// is kept as it is; another one is closed, and its tab opens it again.
pub fn play_in_popout(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    if this.editor_parked.as_ref().is_some_and(|r| r.path == path) {
        this.unpark_editor(window, cx);
    }
    if popout_editor(this, &path).is_none() {
        let Some(clip) = this.library.clips.iter().find(|c| c.path == path).cloned() else { return };
        if clip.screenshot {
            return;
        }
        if let Some(mut old) = this.editor.take() {
            if old.watch.is_none() && this.popout_player.is_none() {
                this.editor_parked = Some(old.to_resume(Page::Editor, false));
            }
            old.pause();
            captions::forget(&mut old, window);
            if let Some(img) = old.image.take() {
                let _ = window.drop_image(img);
            }
        }
        this.editor = Some(Editor::open_for_popout(clip, cx));
        // Opened just for the popout: closed again when the popout closes.
        this.popout_player = Some(path.clone());
    }
    if let Some(ed) = this.editor.as_mut() {
        ed.play();
    }
    cx.notify();
}

/// Pauses the clip in the popout (when it closes).
pub fn pause_popout(this: &mut AppView, path: &std::path::Path) {
    if let Some(ed) = popout_editor(this, path) {
        ed.pause();
    }
}

/// The popout's video, when `path` is the clip loaded in the player, with
/// the popout card's corners (`radius`, as for `video_surface`).
pub fn popout_video(this: &mut AppView, path: &std::path::Path, radius: [f32; 4], window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    take_new_frame(ed, window);
    let ed = this.editor.as_ref()?;
    Some(master_drag_handlers(video_surface(ed, &(None, None), true, false, radius, cx).size_full(), cx).into_any_element())
}

/// The Medal feed's player for `path` (a post playing by itself): the video
/// and its volume, no full-screen button. A click on it goes to `on_click`
/// (the feed opens the post's popout), not play/pause.
pub fn feed_video(
    this: &mut AppView,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<AppView>,
    on_click: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    take_new_frame(ed, window);
    let ed = this.editor.as_ref()?;
    Some(
        master_drag_handlers(video_surface(ed, &(None, None), true, true, [12.; 4], cx).size_full(), cx)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .into_any_element(),
    )
}

/// The popout's play button, time and seek bar, when `path` is loaded.
pub fn popout_controls(this: &mut AppView, path: &std::path::Path, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let ed = popout_editor(this, path)?;
    let dur = ed.duration();
    let f = (ed.position / dur).clamp(0.0, 1.0) as f32;
    let playing = ed.playing;
    let tl_bounds = ed.timeline.clone();
    let seek_x = |this: &mut AppView, x: Pixels| -> Option<f64> {
        let ed = this.editor.as_mut()?;
        let b = ed.timeline.get()?;
        Some(((x - b.origin.x) / b.size.width).clamp(0.0, 1.0) as f64 * ed.duration())
    };
    let bar = div()
        .id("popout-seek")
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h(px(24.))
        .cursor_pointer()
        .child(canvas(move |b, _, _| tl_bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        .child(div().absolute().left_0().right_0().top(px(10.)).h(px(4.)).rounded(px(2.)).bg(rgb(BORDER_2)))
        .child(div().absolute().left_0().top(px(10.)).h(px(4.)).rounded(px(2.)).w(gpui::relative(f)).bg(rgb(ACCENT)))
        .child(div().absolute().left(gpui::relative(f)).top(px(5.)).ml(px(-7.)).size(px(14.)).rounded(px(99.)).bg(rgb(TEXT)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            if let Some(t) = seek_x(this, e.position.x) {
                if let Some(ed) = this.editor.as_mut() {
                    ed.begin_scrub(t);
                }
            }
            cx.notify();
        }))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            let scrubbing = this.editor.as_ref().map(|ed| ed.scrubbing).unwrap_or(false);
            if !scrubbing {
                return;
            }
            if e.pressed_button == Some(MouseButton::Left) {
                if let Some(t) = seek_x(this, e.position.x) {
                    if let Some(ed) = this.editor.as_mut() {
                        ed.scrub_to(t);
                    }
                }
            } else if let Some(ed) = this.editor.as_mut() {
                ed.end_scrub();
            }
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut().filter(|ed| ed.scrubbing) {
                ed.end_scrub();
                cx.notify();
            }
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if let Some(ed) = this.editor.as_mut().filter(|ed| ed.scrubbing) {
                ed.end_scrub();
                cx.notify();
            }
        }));
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("popout-play")
                    .size(px(40.))
                    .flex_none()
                    .rounded(px(99.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(TEXT))
                    .cursor_pointer()
                    .child(icon(if playing { "pause" } else { "play" }, 18., rgb(BG)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        toggle_play(this);
                        cx.notify();
                    })),
            )
            .child(div().flex_none().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} / {}", clock(ed.position), clock(dur))))
            .child(bar)
            .into_any_element(),
    )
}
