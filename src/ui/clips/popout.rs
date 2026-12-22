//! A clip's popout: the player over the page, opening, sliding between
//! clips and closing.

use super::*;

/// An older clip over the Clips page: it plays right there, with its
/// controls, details and buttons under it. Click outside it, the X or Esc
/// to close it.
pub fn popout(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let animate = this.settings.app.animate();
    if menu_fx_note("more", this.more_open, animate) {
        window.request_animation_frame();
    }
    let fx = popout_fx(this, cx);
    if fx.moving {
        window.request_animation_frame();
    }
    // Open, or just closed and fading away (drawn, but not clickable).
    let closing = this.popout.is_none();
    let path = this.popout.clone().or(fx.leaving)?;
    let Some(clip) = this.library.clips.iter().find(|c| c.path == path).cloned() else {
        this.popout = None;
        return None;
    };
    // Match the clip's own aspect ratio (prefer the decoded frame once loaded,
    // else the library dimensions, else 16:9), as big as the window allows.
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    // The card's 1px border, top and bottom, is part of its height too.
    let details_h = POPOUT_DETAILS.with(|d| d.get()) + 2.;
    let aspect = this
        .editor
        .as_ref()
        .filter(|e| e.clip.path == path)
        .and_then(|e| e.picture_size())
        .or_else(|| (clip.width > 0 && clip.height > 0).then_some((clip.width, clip.height)))
        .map(|(cw, ch)| cw as f32 / ch as f32)
        .unwrap_or(16. / 9.);
    let max_w = (vw - 2. * (POPOUT_MARGIN + POPOUT_ARROW_SPACE)).min(POPOUT_MAX_W);
    let max_h = vh - 2. * POPOUT_MARGIN - details_h;
    let (w, video_h) = popout_size(aspect, max_w, max_h, 2.);

    // The card's top corners, inside its 1px border. GPUI doesn't clip to a
    // rounded parent, so everything in the video's box is rounded to match.
    let r = POPOUT_RADIUS - 1.;
    let video = match crate::ui::editor::popout_video(this, &path, [r, r, 0., 0.], window, cx) {
        Some(v) => v,
        // Not loaded (a screenshot, or renamed from the menu): the picture,
        // and for a video a play button that starts it here.
        None => {
            let pic = match &clip.thumb {
                Some(t) => {
                    images::touch(t, cx);
                    Some(t.clone())
                }
                None => images::clip_hero(&clip.path, clip.screenshot, cx),
            };
            let pic = match pic {
                Some(p) => img(p).size_full().rounded_t(px(r)).object_fit(ObjectFit::Contain).into_any_element(),
                None => cover(&clip, r, cx),
            };
            let path = path.clone();
            div()
                .size_full()
                .relative()
                .child(pic)
                // Not while a trim replaces the file: the player would hold it open.
                .when(!clip.screenshot && !this.uploads.iter().any(|u| u.path == path && u.trimming), |d| {
                    d.child(
                        div().absolute().top_0().left_0().right_0().bottom_0().flex().items_center().justify_center().child(
                            div()
                                .id("popout-start")
                                .size(px(76.))
                                .rounded(px(99.))
                                .bg(rgba(0xf4f1ecf2))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(TEXT)))
                                .child(icon("play", 28., rgb(BG)))
                                .on_click(cx.listener(move |this, _, window, cx| crate::ui::editor::play_in_popout(this, path.clone(), window, cx))),
                        ),
                    )
                })
                .into_any_element()
        }
    };
    let controls = crate::ui::editor::popout_controls(this, &path, cx);
    let (info, actions) = clip_details(this, &clip, true, cx);
    let (_, mt) = menu_fx("more");
    let more_shown = if this.more_open { mt } else { 1. - mt };
    let more = (!closing && more_shown > 0.).then(|| more_holder(clip_menu(this, &clip, cx), this.more_open, more_shown, 20.));

    let card = div()
        .id("popout")
        .relative()
        .w(px(w))
        .flex()
        .flex_col()
        .rounded(px(POPOUT_RADIUS))
        .overflow_hidden()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        // Rising into place as it opens; sliding in from the side of the arrow pressed.
        .top(px(18. * (1. - fx.shown)))
        .left(px(fx.slide_x))
        .opacity(fx.card_opacity)
        .child(div().relative().w_full().h(px(video_h)).flex_none().rounded_t(px(r)).bg(rgb(0x000000)).child(video))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(16.))
                .p(px(20.))
                // Measured, so the next frame sizes the video to leave it room
                // (not while closing: the card keeps its size as it fades).
                .child(
                    canvas(
                        move |b, window, _| {
                            if closing {
                                return;
                            }
                            let h = f32::from(b.size.height);
                            if (POPOUT_DETAILS.with(|d| d.replace(h)) - h).abs() > 1. {
                                window.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .children(controls)
                .child(div().flex().items_end().gap(px(24.)).child(info).child(actions)),
        )
        .child(
            div().absolute().top(px(14.)).right(px(14.)).child(
                icon_button("popout-close", "x", 40.).bg(rgba(0x0a0a0bb0)).on_click(cx.listener(|this, _, _, cx| {
                    close_popout(this);
                    cx.notify();
                })),
            ),
        )
        .children(more);
    // The previous and next clips, beside the video. A click outside the
    // card and its arrows closes the popout.
    let (prev, next) = popout_neighbours(this, &path, cx);
    let row = div()
        .relative()
        .flex()
        .items_start()
        .gap(px(POPOUT_ARROW_SPACE - POPOUT_ARROW))
        .child(popout_arrow("popout-prev", "chevron-left", prev, video_h, cx))
        .child(card)
        .child(popout_arrow("popout-next", "chevron-right", next, video_h, cx));
    let row = if closing {
        row.child(div().absolute().top_0().left_0().size_full().occlude())
    } else {
        row.on_mouse_down_out(cx.listener(|this, _, _, cx| {
            close_popout(this);
            cx.notify();
        }))
    };
    Some(
        div()
            .id("popout-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000b8))
            .opacity(fx.shown)
            .occlude()
            .child(row)
            .into_any_element(),
    )
}

/// Closes the player the popout opened, once the popout has closed (and
/// finished fading): its decoder, frames and sound otherwise stay in memory
/// until another clip is played.
pub fn release_popout_player(this: &mut AppView, window: &mut Window) {
    let Some(p) = this.popout_player.clone() else { return };
    if this.popout.as_ref() == Some(&p) {
        return;
    }
    let fading = POPOUT_FX.with(|f| {
        let f = f.borrow();
        // Closed since the last frame: the fade is only noted when the popout
        // is drawn, after this. Without its player the card would lose its
        // play bar and change size as it fades.
        let just_closed = f.last.as_ref() == Some(&p) && this.page == crate::ui::Page::Clips && this.settings.app.animate();
        just_closed || f.closed.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs_f32() < POPOUT_CLOSE_TIME)
    });
    if this.popout.is_none() && fading {
        return;
    }
    this.popout_player = None;
    if this.page == crate::ui::Page::Editor || !this.editor.as_ref().is_some_and(|e| e.clip.path == p && e.watch.is_none()) {
        return;
    }
    if let Some(mut ed) = this.editor.take() {
        ed.pause();
        crate::ui::editor::captions::forget(&mut ed, window);
        if let Some(img) = ed.take_image() {
            let _ = window.drop_image(img);
        }
    }
}

/// How long the popout takes to open, close, and slide to another clip.
const POPOUT_OPEN_TIME: f32 = 0.2;
const POPOUT_CLOSE_TIME: f32 = 0.16;
const POPOUT_SLIDE_TIME: f32 = 0.24;

#[derive(Default)]
struct PopoutFx {
    /// The clip shown last frame.
    pub(super) last: Option<PathBuf>,
    opened: Option<std::time::Instant>,
    /// The clip that was closed, and when.
    pub(super) closed: Option<(PathBuf, std::time::Instant)>,
    /// When the arrows moved to another clip, and which way (1 next, -1 previous).
    slid: Option<(std::time::Instant, f32)>,
}

thread_local! {
    static POPOUT_FX: std::cell::RefCell<PopoutFx> = std::cell::RefCell::new(PopoutFx::default());
}

/// Where the popout is in its animations this frame.
struct PopoutLook {
    /// 0 (gone) to 1 (fully open).
    pub(super) shown: f32,
    /// The card's sideways offset while sliding to another clip.
    slide_x: f32,
    card_opacity: f32,
    /// The clip still fading out after closing.
    pub(super) leaving: Option<PathBuf>,
    /// Still animating: keep drawing.
    pub(super) moving: bool,
}

fn popout_fx(this: &AppView, cx: &gpui::App) -> PopoutLook {
    let animate = this.settings.app.animate();
    let now = std::time::Instant::now();
    let current = this.popout.clone();
    let progress = |at: std::time::Instant, time: f32| (at.elapsed().as_secs_f32() / time).min(1.);
    let ease = |t: f32| 1. - (1. - t).powi(3);
    POPOUT_FX.with(|f| {
        let mut f = f.borrow_mut();
        if f.last != current {
            match (f.last.clone(), &current) {
                (None, Some(_)) => {
                    f.opened = Some(now);
                    f.closed = None;
                    f.slid = None;
                }
                (Some(old), None) => f.closed = Some((old, now)),
                (Some(old), Some(new)) => {
                    let (prev, next) = popout_neighbours(this, &old, cx);
                    let dir = if next.as_ref() == Some(new) { 1. } else if prev.as_ref() == Some(new) { -1. } else { 0. };
                    f.slid = Some((now, dir));
                }
                (None, None) => {}
            }
            f.last = current.clone();
        }
        if !animate {
            *f = PopoutFx { last: current.clone(), ..Default::default() };
        }
        let open_t = f.opened.map(|at| progress(at, POPOUT_OPEN_TIME)).unwrap_or(1.);
        let close_t = f.closed.as_ref().map(|(_, at)| progress(*at, POPOUT_CLOSE_TIME)).unwrap_or(1.);
        let slide_t = f.slid.map(|(at, _)| progress(at, POPOUT_SLIDE_TIME)).unwrap_or(1.);
        let dir = f.slid.map(|(_, d)| d).unwrap_or(0.);
        let leaving = if current.is_none() && close_t < 1. { f.closed.as_ref().map(|(p, _)| p.clone()) } else { None };
        let shown = if current.is_some() { ease(open_t) } else if leaving.is_some() { 1. - ease(close_t) } else { 0. };
        let s = ease(slide_t);
        PopoutLook {
            shown,
            slide_x: 48. * dir * (1. - s),
            card_opacity: 0.35 + 0.65 * s,
            leaving,
            moving: (current.is_some() && (open_t < 1. || slide_t < 1.)) || (current.is_none() && f.closed.is_some() && close_t < 1.),
        }
    })
}

/// Space kept around the popout, its widest size, and about how tall the
/// controls and details under its video are.
const POPOUT_MARGIN: f32 = 48.;
/// The popout card's corner radius.
const POPOUT_RADIUS: f32 = 14.;
const POPOUT_MAX_W: f32 = 1400.;
const POPOUT_DETAILS_H: f32 = 210.;

thread_local! {
    /// How tall the popout's controls and details were last drawn. They
    /// grow with tags, a long title or an error, and the video is sized
    /// to leave them room, so the card always fits in the window.
    static POPOUT_DETAILS: std::cell::Cell<f32> = const { std::cell::Cell::new(POPOUT_DETAILS_H) };
}
/// The popout's arrow buttons, and the space each one takes beside the card.
const POPOUT_ARROW: f32 = 48.;
const POPOUT_ARROW_SPACE: f32 = 64.;

/// The clips before and after `path` on the Clips page, for the popout's arrows.
fn popout_neighbours(this: &AppView, path: &std::path::Path, cx: &gpui::App) -> (Option<PathBuf>, Option<PathBuf>) {
    let list: Vec<&PathBuf> = shown_clips(this, cx).into_iter().map(|c| &c.path).collect();
    let Some(i) = list.iter().position(|p| p.as_path() == path) else { return (None, None) };
    (i.checked_sub(1).map(|j| list[j].clone()), list.get(i + 1).map(|p| (*p).clone()))
}

/// A round arrow beside the popout's video, or an empty space of the same
/// size when there is no clip on that side (so the card doesn't move).
fn popout_arrow(id: &'static str, glyph: &'static str, to: Option<PathBuf>, video_h: f32, cx: &mut Context<AppView>) -> AnyElement {
    let side = div().w(px(POPOUT_ARROW)).h(px(video_h)).flex_none().flex().items_center();
    let Some(to) = to else { return side.into_any_element() };
    side.child(
        div()
            .id(id)
            .size(px(POPOUT_ARROW))
            .rounded(px(99.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0a0a0bb0))
            .border_1()
            .border_color(rgba(0xf4f1ec26))
            .cursor_pointer()
            .hover(|d| d.bg(rgba(0x26262ae0)))
            .child(icon(glyph, 24., rgb(TEXT)))
            .on_click(cx.listener(move |this, _, window, cx| show_in_popout(this, to.clone(), window, cx))),
    )
    .into_any_element()
}

/// Shows the previous (`forward` false) or next clip in the popout: the
/// arrow keys.
pub fn step_popout(this: &mut AppView, forward: bool, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(path) = this.popout.clone() else { return };
    let (prev, next) = popout_neighbours(this, &path, cx);
    if let Some(to) = if forward { next } else { prev } {
        show_in_popout(this, to, window, cx);
    }
}

/// Opens `path` in the popout (in place of the clip there) and plays it.
pub(super) fn show_in_popout(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    if let Some(old) = this.popout.take() {
        crate::ui::editor::pause_popout(this, &old);
    }
    this.popout = Some(path.clone());
    this.refresh_tags(&path, cx);
    this.fill_tag_names(&path, cx);
    crate::ui::editor::play_in_popout(this, path, window, cx);
    cx.notify();
}

/// Shows `path` in the popout without playing it: after Save trim in the
/// editor, while the trim replaces the file. Its play button comes back
/// when the trim is done.
pub fn show_trimming_in_popout(this: &mut AppView, path: PathBuf, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    this.page = crate::ui::Page::Clips;
    this.popout = Some(path.clone());
    this.refresh_tags(&path, cx);
    this.fill_tag_names(&path, cx);
    cx.notify();
}

/// Sizes a popout's card width and inner video height to fit a clip of
/// `aspect` (width / height) inside `(max_w, max_h)`, keeping the card wide
/// enough for the controls and action buttons underneath.
pub(crate) fn popout_size(aspect: f32, max_w: f32, max_h: f32, border_x: f32) -> (f32, f32) {
    let aspect = if aspect.is_finite() && aspect > 0. { aspect.clamp(0.25, 4.0) } else { 16. / 9. };
    let max_w = max_w.max(320.);
    let max_h = max_h.max(180.);
    let max_inner_w = (max_w - border_x).max(1.);
    let (inner_w, video_h) = if max_inner_w / max_h > aspect {
        (max_h * aspect, max_h)
    } else {
        (max_inner_w, max_inner_w / aspect)
    };
    let min_card_w = 520.0_f32.min(max_w);
    let card_w = (inner_w + border_x).max(min_card_w).min(max_w);
    (card_w, video_h)
}

/// Closes the popout and pauses its clip.
pub fn close_popout(this: &mut AppView) {
    if let Some(p) = this.popout.take() {
        crate::ui::editor::pause_popout(this, &p);
    }
    this.rename = None;
    close_menus(this);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popout_size_matches_clip_aspect() {
        let eps = 0.01;
        // 16:9 width-constrained
        let (w, h) = popout_size(16. / 9., 1280., 900., 2.);
        assert!((w - 1280.).abs() < eps);
        assert!(((w - 2.) / h - 16. / 9.).abs() < eps);

        // 4:3 height-constrained
        let (w, h) = popout_size(4. / 3., 1280., 600., 2.);
        assert!((h - 600.).abs() < eps);
        assert!(((w - 2.) / h - 4. / 3.).abs() < eps);

        // 21:9 ultrawide width-constrained
        let (w, h) = popout_size(21. / 9., 1400., 900., 0.);
        assert!((w - 1400.).abs() < eps);
        assert!((w / h - 21. / 9.).abs() < eps);

        // 9:16 portrait clamps card width up to 520 while keeping height
        let (w, h) = popout_size(9. / 16., 1280., 700., 2.);
        assert!((w - 520.).abs() < eps);
        assert!((h - 700.).abs() < eps);

        // Small viewport caps min_card_w to max_w
        let (w, h) = popout_size(9. / 16., 400., 500., 0.);
        assert!((w - 400.).abs() < eps);
        assert!((h - 500.).abs() < eps);

        // Invalid or zero aspect falls back to 16:9
        let expected = popout_size(16. / 9., 1200., 800., 2.);
        assert_eq!(popout_size(0., 1200., 800., 2.), expected);
        assert_eq!(popout_size(-1., 1200., 800., 2.), expected);
        assert_eq!(popout_size(f32::NAN, 1200., 800., 2.), expected);
        assert_eq!(popout_size(f32::INFINITY, 1200., 800., 2.), expected);
    }
}
