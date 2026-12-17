//! The Clips page, "Theatre" layout: the newest clip big at the top with its
//! actions, tonight's clips beside it, and game filters with a strip of every
//! clip underneath. An older clip opens in a popout over the page.

use std::path::PathBuf;

use gpui::AnimationExt;
use gpui::{anchored, canvas, deferred, div, img, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, Context, Div, Focusable, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, SharedString, Stateful, Window};

use super::icons::icon;
use super::images;
use super::theme::*;
use super::settings_page::mix;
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

/// A clip's whole picture in its tile, with the tile's rounded corners
/// (`radius`). Tiles are 16:9, so a 16:9 clip fills it; any other shape gets
/// black bars instead of being cut. A dark tile while the picture is made.
fn cover(c: &Clip, radius: f32, cx: &mut Context<AppView>) -> AnyElement {
    let pic = match &c.thumb {
        Some(t) => images::small_copy(t, cx),
        None => images::clip_thumb(&c.path, c.screenshot, cx),
    };
    match pic {
        Some(p) => div().size_full().rounded(px(radius)).bg(rgb(0x000000)).child(img(p).size_full().rounded(px(radius)).object_fit(ObjectFit::Contain)).into_any_element(),
        None => div().size_full().rounded(px(radius)).bg(rgb(PANEL_2)).into_any_element(),
    }
}

fn small_tag(text: impl Into<SharedString>) -> Div {
    div().px(px(5.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000b3)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).child(text.into())
}

/// The clips the Clips page shows (game filter, favourites, search), in the
/// order picked in the View dropdown.
fn shown_clips<'a>(this: &'a AppView, cx: &gpui::App) -> Vec<&'a Clip> {
    let query = this.search.read(cx).text().to_lowercase();
    let mut list: Vec<&Clip> = this
        .library
        .clips
        .iter()
        .filter(|c| this.filter_games.is_empty() || this.filter_games.contains(&c.game))
        .filter(|c| !this.favorites_only || c.favorite)
        .filter(|c| !this.external_only || this.library.is_external(c))
        .filter(|c| this.filter_group.as_ref().is_none_or(|g| c.groups.contains(g)))
        .filter(|c| query.is_empty() || c.display_title().to_lowercase().contains(&query) || c.game.to_lowercase().contains(&query))
        .collect();
    match Sort::of(this) {
        Sort::Newest => list.sort_by(|a, b| b.created.cmp(&a.created)),
        Sort::Oldest => list.sort_by_key(|c| c.created),
        Sort::Largest => list.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes)),
    }
    list
}

/// The Clips page's order.
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Newest,
    Oldest,
    Largest,
}

impl Sort {
    const ALL: [Sort; 3] = [Sort::Newest, Sort::Oldest, Sort::Largest];

    fn of(this: &AppView) -> Sort {
        match this.settings.clips.sort.as_str() {
            "oldest" => Sort::Oldest,
            "largest" => Sort::Largest,
            _ => Sort::Newest,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Sort::Newest => "newest",
            Sort::Oldest => "oldest",
            Sort::Largest => "largest",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sort::Newest => "Newest first",
            Sort::Oldest => "Oldest first",
            Sort::Largest => "Largest first",
        }
    }

    /// Sorted by date, the grid is grouped under month headings.
    fn by_date(self) -> bool {
        self != Sort::Largest
    }
}

/// The video clips before and after `path` on the Clips page (screenshots skipped).
pub fn neighbours(this: &AppView, path: &std::path::Path, cx: &gpui::App) -> (Option<PathBuf>, Option<PathBuf>) {
    let list: Vec<&Clip> = shown_clips(this, cx).into_iter().filter(|c| !c.screenshot || c.path == path).collect();
    let Some(i) = list.iter().position(|c| c.path == path) else { return (None, None) };
    let prev = i.checked_sub(1).map(|j| list[j].path.clone());
    let next = list.get(i + 1).map(|c| c.path.clone());
    (prev, next)
}

pub fn render(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let viewport = window.viewport_size();
    let viewport_h = f32::from(viewport.height);
    show_preview_frame(this, window);
    let shown: Vec<Clip> = shown_clips(this, cx).into_iter().cloned().collect();

    // The page's content width, inside its side padding.
    let page_w = (f32::from(viewport.width) - 2. * PAGE_PAD).max(400.);
    let grid = GridShape::fit(page_w, this.settings.clips.large_grid);

    // The big clip leaves room for the filters, a month heading and two rows
    // of the grid below it, between 300 px (small windows) and 470 px. It
    // fills the row beside "Recent", cropped to fit.
    let below = 20. + 36. + 20. + 34. + 2. * grid.row_h + GRID_GAP + 28.;
    let hero_h = (viewport_h - super::HEADER_H - 24. - below).clamp(300., 470.);
    this.hero_h = hero_h;

    // "Recent" (the last three days) includes the big clip. The big clip is
    // the one last hovered in "Recent", else the newest (whatever the sort
    // order); other clips open in the popout. "Recent" can be hidden, and the
    // big clip then takes its room.
    // Both can be turned off in Settings, leaving just the filters and the grid.
    let show_top = !this.settings.clips.hide_top;
    let show_recent = show_top && !this.settings.clips.hide_recent;
    // Hidden or shown a moment ago: "Recent" slides out (or in) while the big
    // clip grows (or shrinks) into its room.
    let slide = RECENT_SLIDE.get().filter(|(_, _, at)| at.elapsed() < RECENT_SLIDE_TIME && this.settings.app.animate()).map(|(h, n, _)| (h, n));
    let leaving = show_top && slide.is_some_and(|(hidden, _)| hidden);
    let recent = if show_recent || leaving { recent_clips(this) } else { Vec::new() };
    let menus_moving = menu_fx_note("games", this.games_open, this.settings.app.animate())
        | menu_fx_note("view", this.view_open, this.settings.app.animate())
        | menu_fx_note("more", this.more_open, this.settings.app.animate())
        | chips_fading(this.settings.app.animate());
    if slide.is_some() || menus_moving {
        // Keep drawing until the slide ends (and then once more, to drop the list).
        window.request_animation_frame();
    }
    if this.hero_pick.as_ref().is_some_and(|p| !recent.iter().any(|c| &c.path == p)) {
        this.hero_pick = None;
    }
    let newest = if !show_top {
        None
    } else {
        this.hero_pick
            .as_ref()
            .and_then(|p| recent.iter().find(|c| &c.path == p))
            .cloned()
            .or_else(|| shown.iter().reduce(|a, b| if b.created > a.created { b } else { a }).cloned())
    };
    this.hero_path = newest.as_ref().map(|c| c.path.clone());
    let open = this.popout.clone();
    hero_autoplay(this, newest.as_ref(), window, cx);

    // Right-click menu, floating where the mouse was; clicking elsewhere closes it.
    let context_menu = this.context_menu.clone().and_then(|(path, at)| {
        let clip = this.library.clips.iter().find(|c| c.path == path).cloned()?;
        let menu = clip_menu(this, &clip, cx).occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.context_menu = None;
            super::groups::clip_menu_closed(this);
            this.confirm_unupload = None;
            cx.notify();
        }));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(1))
    });

    // Every clip is in the grid below, the big one and "Recent" ones too.
    let hero_path = this.hero_path.clone();

    // With "Recent" hidden, a button on the big clip's corner brings it back.
    let show_recent_btn = (show_top && !show_recent && !leaving).then(|| {
        div().absolute().top(px(14.)).right(px(14.)).occlude().child(
            icon_button("recent-show", "sidebar", 36.)
                .bg(rgba(0x0a0a0bb0))
                .tooltip(|_, cx| cx.new(|_| Tip("Show recent clips".into())).into())
                .on_click(cx.listener(|this, _, _, cx| set_recent_hidden(this, false, cx))),
        )
    });

    // Where the filters row is, to show a Select button once it's scrolled away.
    let (top_cell, handle) = (this.filters_top.clone(), this.scroll.handle.clone());
    this.groups_ui.set_viewport_h(viewport_h);
    let groups_row = super::groups::row(this, cx);
    let group_menu = super::groups::menu(this, cx);
    let filters_row = div()
        .relative()
        .child(canvas(move |b, _, _| top_cell.set(Some(f32::from(b.origin.y) - f32::from(handle.offset().y))), |_, _, _, _| {}).absolute().top_0().left_0().size(px(1.)))
        .child(filters(this, viewport_h, cx));

    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(PAGE_PAD))
        .pt(px(24.))
        .pb(px(28.))
        .when(show_top, |d| {
            d.child(
                div()
                    .relative()
                    .flex()
                    .h(px(hero_h))
                    .flex_none()
                    .child(featured(this, newest.as_ref(), cx))
                    .when(show_recent || leaving, |d| {
                        // "Recent" with the gap before it, in a box that narrows (or
                        // widens) while the list slides out to the right (or in).
                        let list = tonight(this, recent, hero_path.as_deref(), open.as_deref(), cx);
                        let w = RECENT_W + 24.;
                        let holder = div().flex_none().h_full().overflow_hidden().flex().justify_end().child(div().relative().w(px(w)).h_full().pl(px(24.)).child(list));
                        match slide {
                            Some((hidden, n)) => d.child(holder.with_animation(SharedString::from(format!("recent-slide-{n}-{hidden}")), gpui::Animation::new(RECENT_SLIDE_TIME), move |h, t| {
                                let e = 1. - (1. - t).powi(3);
                                let open = if hidden { 1. - e } else { e };
                                h.w(px(w * open)).opacity(open)
                            })),
                            None => d.child(holder.w(px(w))),
                        }
                    })
                    .children(show_recent_btn),
            )
        })
        .child(filters_row)
        .child(groups_row)
        .child({
            let grid = strip(this, &shown, grid, newest.as_ref().map(|c| c.path.as_path()), open.as_deref(), cx);
            super::groups::grid_fade(this, grid)
        })
        .children(drag_overlay(this, window, cx))
        .children(carry_overlay(this, window, cx))
        .children(context_menu)
        .children(group_menu)
        .into_any_element()
}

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
    // The video at 16:9, as big as the window allows with the details under it.
    let vp = window.viewport_size();
    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
    // The card's 1px border, top and bottom, is part of its height too.
    let details_h = POPOUT_DETAILS.with(|d| d.get()) + 2.;
    let w = (vw - 2. * (POPOUT_MARGIN + POPOUT_ARROW_SPACE)).min((vh - 2. * POPOUT_MARGIN - details_h) * 16. / 9.).min(POPOUT_MAX_W).max(320.);
    let video_h = w * 9. / 16.;

    // The card's top corners, inside its 1px border. GPUI doesn't clip to a
    // rounded parent, so everything in the video's box is rounded to match.
    let r = POPOUT_RADIUS - 1.;
    let video = match super::editor::popout_video(this, &path, [r, r, 0., 0.], window, cx) {
        Some(v) => v,
        // Not loaded (a screenshot, or renamed from the menu): the picture,
        // and for a video a play button that starts it here.
        None => {
            let pic = match &clip.thumb {
                Some(t) => Some(t.clone()),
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
                                .on_click(cx.listener(move |this, _, window, cx| super::editor::play_in_popout(this, path.clone(), window, cx))),
                        ),
                    )
                })
                .into_any_element()
        }
    };
    let controls = super::editor::popout_controls(this, &path, cx);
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
                // Measured, so the next frame sizes the video to leave it room.
                .child(
                    canvas(
                        |b, window, _| {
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
    let fading = POPOUT_FX.with(|f| f.borrow().closed.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs_f32() < POPOUT_CLOSE_TIME));
    if this.popout.is_none() && fading {
        return;
    }
    this.popout_player = None;
    if this.page == super::Page::Editor || !this.editor.as_ref().is_some_and(|e| e.clip.path == p && e.watch.is_none() && e.export.is_none()) {
        return;
    }
    if let Some(mut ed) = this.editor.take() {
        ed.pause();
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
    last: Option<PathBuf>,
    opened: Option<std::time::Instant>,
    /// The clip that was closed, and when.
    closed: Option<(PathBuf, std::time::Instant)>,
    /// When the arrows moved to another clip, and which way (1 next, -1 previous).
    slid: Option<(std::time::Instant, f32)>,
}

thread_local! {
    static POPOUT_FX: std::cell::RefCell<PopoutFx> = std::cell::RefCell::new(PopoutFx::default());
}

/// Where the popout is in its animations this frame.
struct PopoutLook {
    /// 0 (gone) to 1 (fully open).
    shown: f32,
    /// The card's sideways offset while sliding to another clip.
    slide_x: f32,
    card_opacity: f32,
    /// The clip still fading out after closing.
    leaving: Option<PathBuf>,
    /// Still animating: keep drawing.
    moving: bool,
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
fn show_in_popout(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    if let Some(old) = this.popout.take() {
        super::editor::pause_popout(this, &old);
    }
    this.popout = Some(path.clone());
    this.refresh_tags(&path, cx);
    this.fill_tag_names(&path, cx);
    super::editor::play_in_popout(this, path, window, cx);
    cx.notify();
}

/// Shows `path` in the popout without playing it: after Save trim in the
/// editor, while the trim replaces the file. Its play button comes back
/// when the trim is done.
pub fn show_trimming_in_popout(this: &mut AppView, path: PathBuf, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    this.page = super::Page::Clips;
    this.popout = Some(path.clone());
    this.refresh_tags(&path, cx);
    this.fill_tag_names(&path, cx);
    cx.notify();
}

/// Closes the popout and pauses its clip.
pub fn close_popout(this: &mut AppView) {
    if let Some(p) = this.popout.take() {
        super::editor::pause_popout(this, &p);
    }
    this.rename = None;
    close_menus(this);
}

/// Opens a clip in the popout: from the grid, the Recent list or the big
/// clip alike.
fn open_clip(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    show_in_popout(this, path, window, cx);
}

/// The big clip view: the newest clip at the top of the page.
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
            .child(div().text_size(px(40.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child("No clips yet"))
            .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(hint))
            .into_any_element();
    };
    let path = c.path.clone();
    let key = path.to_string_lossy().to_string();
    let (info, actions) = clip_details(this, c, false, cx);
    // Its own clicks (buttons, tags, title) stay with it: the picture behind opens the popout.
    let bottom = div().absolute().left(px(28.)).right(px(28.)).bottom(px(24.)).flex().items_end().gap(px(24.)).occlude().child(info).child(actions);
    let open_it = div().id("featured-open").absolute().top_0().left_0().right_0().bottom_0().cursor_pointer().on_click(cx.listener({
        let path = path.clone();
        move |this, _, window, cx| open_clip(this, path.clone(), window, cx)
    }));

    // The "…" menu shows on the popout while it's open, else on the big clip.
    let (_, mt) = menu_fx("more");
    let more_shown = if this.more_open { mt } else { 1. - mt };
    let more_menu = (this.popout.is_none() && more_shown > 0.).then(|| more_menu(this, c, &key, more_shown, cx));

    // A sharp large picture (Medal's own for Medal clips); the small one shows until it's ready.
    let hero_pic = match &c.thumb {
        Some(t) => Some(t.clone()),
        None => images::clip_hero(&c.path, c.screenshot, cx),
    };
    let hero = match hero_pic {
        // Rounded like the box: overflow_hidden clips square, so square
        // corners would show past the orange ring.
        Some(p) => img(p).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover).into_any_element(),
        None => cover(c, 14., cx),
    };
    // Playing by itself (muted) over the still picture, once its first frame is in.
    let playing = this.hero_preview.as_ref().filter(|h| h.path == c.path).and_then(|h| h.image.clone());
    base.id(SharedString::from(format!("featured-{key}")))
        .child(hero)
        .children(playing.map(|i| div().absolute().top_0().left_0().right_0().bottom_0().child(img(i).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover))))
        // Darken the bottom so the text reads on any picture.
        .child(div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(14.)).bg(linear_gradient(180., linear_color_stop(rgba(0x00000000), 0.45), linear_color_stop(rgba(0x000000d9), 1.0))))
        .child(open_it)
        .child(bottom)
        .child(corner_mask(14.))
        // The same ring marks this clip in the Tonight list and the grid.
        .child(accent_ring(14.))
        .children(more_menu)
        .into_any_element()
}

/// Paints the page colour over a box's four corners, outside a curve of
/// `radius`. GPUI clips to square boxes only, and a picture cropped to fill
/// its box (ObjectFit::Cover) is rounded at its full size, outside the box,
/// so its square corners would show past the rounded ring. A border of the
/// page colour sitting just outside the box: its inner edge is the curve.
fn corner_mask(radius: f32) -> Div {
    let w = radius;
    div()
        .absolute()
        .top(px(-w))
        .left(px(-w))
        .right(px(-w))
        .bottom(px(-w))
        .rounded(px(radius + w))
        .border(px(w))
        .border_color(rgb(BG))
}

/// The orange ring around the clip shown big at the top, and around the
/// same clip in the lists.
fn accent_ring(radius: f32) -> Div {
    div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(radius)).border_2().border_color(rgb(ACCENT))
}

/// A clip's tags, title (or rename box), details and upload error, and its
/// buttons (Edit, copy, share, "…"): for the big clip and the popout
/// (`in_popout`; both can show the same clip).
fn clip_details(this: &mut AppView, c: &Clip, in_popout: bool, cx: &mut Context<AppView>) -> (Div, Div) {
    let path = c.path.clone();
    let (tag, hot) = tag_of(c);
    let renaming = this.rename.as_ref().filter(|(p, _)| p == &c.path && this.clips_ui.rename_spot == RenameSpot::Big && (in_popout || this.popout.is_none())).map(|(_, i)| i.clone());
    let upload = this.upload_state(&c.path).map(|u| (u.progress.load(std::sync::atomic::Ordering::Relaxed), u.done, u.error.clone()));
    let trimming = this.upload_state(&c.path).is_some_and(|u| u.trimming && !u.done);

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
                    this.rename_clip(path.clone(), text, cx);
                    this.rename = None;
                    cx.notify();
                }
            })))
            .child(button("ren-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.rename = None;
                cx.notify();
            })))
            .into_any_element(),
        // Hover the name for a pencil; click it to type a new one right there.
        None => {
            let path = path.clone();
            let title = c.display_title();
            // Long names get a smaller font; past that, they end in "…".
            let (size, line) = match title.chars().count() {
                0..=28 => (40., 42.),
                29..=44 => (32., 36.),
                _ => (26., 30.),
            };
            // The pencil sits in the row's right padding, out of the text's
            // way: the text is the row's only child, so it's measured
            // against the room there is and the "…" lands where it's cut.
            div()
                .id("big-title")
                .group("big-title")
                .relative()
                .flex()
                .items_center()
                .h(px(42.))
                .min_w(px(0.))
                .max_w_full()
                .pl(px(6.))
                .pr(px(38.))
                .mx(px(-6.))
                .rounded(px(8.))
                .cursor_text()
                .hover(|s| s.bg(rgba(0xf4f1ec1a)))
                .child(div().min_w(px(0.)).text_size(px(size)).line_height(px(line)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(title))
                .child(div().absolute().right(px(8.)).top(px(10.)).invisible().group_hover("big-title", |s| s.visible()).child(icon("pencil", 22., rgb(SOFT))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    close_menus(this);
                    begin_rename(this, path.clone(), RenameSpot::Big, window, cx);
                }))
                .into_any_element()
        }
    };

    // The trigger tag only when it says something ("Kill", "Screenshot"…), not a plain "Clip".
    let mut tags = div().flex().gap(px(8.)).mb(px(10.)).when(tag != "Clip", |d| {
        d.child(
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::BOLD)
                .when(hot, |d| d.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
                .when(!hot, |d| d.bg(rgba(0x00000080)))
                .child(tag),
        )
    });
    if !c.screenshot && c.duration > 0.0 {
        tags = tags.child(div().px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgba(0x00000080)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(duration(c.play_length())));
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
                    if crate::win::copy_text_to_clipboard(&url) {
                        this.notify("Medal share link copied", true, cx);
                    } else {
                        this.notify("Couldn't copy the link. Try again.", false, cx);
                    }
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
        (None, Some((p, false, _))) => progress_button(*p, trimming),
        _ => icon_button("f-up", "upload", 44.).tooltip(|_, cx| cx.new(|_| Tip("Get a Medal share link".into())).into()).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                if !this.medal.signed_in() {
                    this.page = super::Page::Medal;
                    this.medal.on_open(cx);
                    this.notify("Sign in to Medal first", false, cx);
                    return;
                }
                this.share_to_medal(path.clone(), cx);
                cx.notify();
            }
        })).into_any_element(),
    };

    // "Save trim": the trim becomes the clip. While trimming, the progress
    // shows on the upload button.
    let save_trim = (!c.screenshot && c.trimmed_parts().is_some() && upload.as_ref().map_or(true, |(_, done, _)| *done)).then(|| {
        div()
            .id("f-save-trim")
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(44.))
            .px(px(14.))
            .rounded(px(10.))
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::BOLD)
            .cursor_pointer()
            .bg(rgba(0x0a0a0bb0))
            .border_1()
            .border_color(rgb(BORDER_2))
            .hover(|s| s.bg(rgba(0x0a0a0bd8)))
            .child(icon("check", 16., rgb(TEXT)))
            .child(format!("Save trim ({})", duration(c.play_length())))
            .tooltip(|_, cx| cx.new(|_| Tip("Keep only the trim. The full clip goes to the Recycle Bin".into())).into())
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| this.apply_trim(path.clone(), false, cx)
            }))
    });
    let actions = div()
        .flex()
        .gap(px(8.))
        .flex_none()
        .children(save_trim)
        .when(in_popout && !c.screenshot, |d| d.child(super::editor::loop_button("f-loop", 44., this.settings.clips.loop_play, cx)))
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
        .child(super::discord_copy::copy_button(this, &path, c.screenshot, in_popout, cx))
        .when(!c.screenshot, |d| d.child(upload_btn))
        .child(icon_button("f-more", "more", 44.).bg(rgba(0xf4f1ec00 | (0x24 + ((0x3a - 0x24) as f32 * more_lit(this)).round() as u32))).on_click(cx.listener(|this, _, _, cx| {
            this.more_open = !this.more_open;
            this.context_menu = None;
            this.confirm_unupload = None;
            cx.notify();
        })));

    let upload_error = upload.and_then(|(_, done, e)| if done { e } else { None });

    let info = div()
        .flex_1()
        .min_w(px(0.))
        .child(tags)
        .child(title_el)
        .child(div().mt(px(6.)).text_size(px(14.)).text_color(rgb(SOFT)).truncate().child(meta_line(c)))
        .child(tag_row(this, c, in_popout, cx))
        .children(upload_error.map(|e| div().mt(px(4.)).text_size(px(13.)).text_color(rgb(RED)).child(format!("Upload failed: {e}"))));
    (info, actions)
}

/// The upload button while a clip uploads (or is trimmed first): a bar that
/// fills with the progress (`p` in tenths of a percent).
fn progress_button(p: u32, trimming: bool) -> AnyElement {
    let frac = (p as f32 / 1000.).clamp(0., 1.);
    let label = if trimming { format!("Trimming {}%", p / 10) } else { format!("Uploading {}%", p / 10) };
    const W: f32 = 150.;
    const INNER: f32 = 9.;
    div()
        .id("f-up")
        .relative()
        .h(px(44.))
        .w(px(W))
        .flex_none()
        .rounded(px(INNER + 1.))
        .overflow_hidden()
        .bg(rgba(0x0a0a0bb0))
        .border_1()
        .border_color(rgb(BORDER_2))
        // GPUI clips children to a rectangle, not to the rounded corners,
        // so the fill is rounded itself: on the left always, on the right as
        // it reaches the end.
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .bottom_0()
                .w(gpui::relative(frac))
                .rounded_l(px(INNER))
                .rounded_r(px((INNER - (W - 2.) * (1. - frac)).max(0.)))
                .bg(rgba((ACCENT << 8) | 0x73)),
        )
        .child(
            div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::BOLD)
                .child(icon("upload", 16., rgb(TEXT)))
                .child(label),
        )
        .into_any_element()
}

/// The people tagged in a clip, each with an "x" over their picture on
/// hover to untag them, and the button that opens the tag picker.
fn tag_row(this: &mut AppView, c: &Clip, in_popout: bool, cx: &mut Context<AppView>) -> AnyElement {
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
                if this.tag_open.is_none() && this.just_closed_menu() {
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
            this.closed_menu();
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
            this.page = super::Page::Medal;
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

/// The "…" menu under the big clip.
fn more_menu(this: &AppView, c: &Clip, _key: &str, shown: f32, cx: &mut Context<AppView>) -> AnyElement {
    more_holder(clip_menu(this, c, cx), this.more_open, shown, 28.).into_any_element()
}

/// How lit the "…" button is (0 closed, 1 with its menu open), fading between.
fn more_lit(this: &AppView) -> f32 {
    let (_, t) = menu_fx("more");
    if this.more_open { t } else { 1. - t }
}

/// The "…" menu above its button, `shown` of the way in: faded, and a little
/// lower than its place. While fading out it can't be clicked.
fn more_holder(menu: Stateful<Div>, open: bool, shown: f32, right: f32) -> Div {
    let menu = if open { menu } else { menu.relative().child(div().absolute().top_0().left_0().size_full().occlude()) };
    // (Over the big clip, its clicks aren't the picture's.)
    div().absolute().right(px(right)).bottom(px(80. - 8. * (1. - shown))).opacity(shown).occlude().child(menu)
}

/// The clip menu (rename, favourite, show in folder, delete), shared by the
/// "…" button and right-clicking a clip.
pub fn clip_menu(this: &AppView, c: &Clip, cx: &mut Context<AppView>) -> Stateful<Div> {
    let path = c.path.clone();
    let unuploading = this.confirm_unupload.as_ref() == Some(&c.path);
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
    // Medal sharing: the share link (made on first use) and "Post to profile".
    let share: Vec<Stateful<Div>> = if c.screenshot {
        Vec::new()
    } else if let Some(url) = c.medal_url.clone() {
        let public = c.medal_public;
        vec![
            item("m-link", "link", "Copy Medal share link".into(), TEXT).on_click(cx.listener(move |this, _, _, cx| {
                close_menus(this);
                if crate::win::copy_text_to_clipboard(&url) {
                    this.notify("Medal share link copied", true, cx);
                } else {
                    this.notify("Couldn't copy the link. Try again.", false, cx);
                }
            })),
            item("m-profile", if public { "x" } else { "upload" }, if public { "Take off my profile".into() } else { "Post to my profile".into() }, TEXT).on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    close_menus(this);
                    this.set_on_profile(path.clone(), !public, cx);
                }
            })),
            item("m-unupload", "x", if unuploading { "Click again to remove".into() } else { "Remove from Medal".into() }, RED).on_click(cx.listener({
                let path = path.clone();
                move |this, _, _, cx| {
                    if this.confirm_unupload.as_ref() != Some(&path) {
                        this.confirm_unupload = Some(path.clone());
                        cx.notify();
                        return;
                    }
                    close_menus(this);
                    this.remove_from_medal(path.clone(), cx);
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
                this.share_to_medal(path.clone(), cx);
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
                // Renaming happens on the big clip, or in the popout for an older clip.
                if this.hero_path.as_ref() != Some(&path) {
                    this.popout = Some(path.clone());
                }
                close_menus(this);
                begin_rename(this, path.clone(), RenameSpot::Big, window, cx);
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
        .child(item("m-del", "trash", "Delete".into(), RED).on_click(cx.listener({
            let path = path.clone();
            move |this, _, window, cx| {
                close_menus(this);
                delete_clips(this, vec![path.clone()], window, cx);
            }
        })))
        // Its groups: click one to add the clip or take it out.
        .children(super::groups::clip_menu_lines(this, c, cx))
}

pub(super) fn close_menus(this: &mut AppView) {
    super::groups::close(this);
    this.more_open = false;
    this.copy_menu = None;
    this.tag_open = None;
    this.context_menu = None;
    this.confirm_unupload = None;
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

/// A grid tile's star, top right: gold on a favourite, else shown on hover
/// to make it one.
fn tile_star(c: &Clip, cx: &mut Context<AppView>) -> Stateful<Div> {
    let path = c.path.clone();
    let fav = c.favorite;
    div()
        .id(SharedString::from(format!("st-star-{}", c.path.display())))
        .absolute()
        .right(px(6.))
        .top(px(6.))
        .size(px(28.))
        .rounded(px(99.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x0a0a0b99)))
        .when(!fav, |d| d.invisible().group_hover("tile", |s| s.visible()))
        .child(if fav { icon("star-filled", 18., rgb(GOLD)) } else { icon("star", 18., rgba(0xf4f1ecd0)) })
        .tooltip(move |_, cx| cx.new(|_| Tip(if fav { "Remove favourite".into() } else { "Favourite".into() })).into())
        .on_click(cx.listener(move |this, _, _, cx| {
            // Don't also open the clip underneath.
            cx.stop_propagation();
            toggle_favorite(this, &path);
            cx.notify();
        }))
}

/// Right-click on a clip: open the clip menu where the mouse is.
fn open_context_menu(this: &mut AppView, path: PathBuf, at: Point<Pixels>, cx: &mut Context<AppView>) {
    this.more_open = false;
    this.confirm_unupload = None;
    this.context_menu = Some((path, at));
    cx.notify();
}

/// "Recent": the newest clips from today, yesterday and the day before, as
/// many as fit beside the big clip.
fn recent_clips(this: &AppView) -> Vec<Clip> {
    // Each row is 80 px (67.5 px picture, 12 px gap) under a ~30 px heading.
    let fits = (((this.hero_h - 30.) / 80.).floor() as usize).clamp(1, 4);
    let now = crate::paths::unix_now();
    let days = [local_date(now), local_date(now - 86_400), local_date(now - 2 * 86_400)];
    this.library.clips.iter().filter(|c| days.contains(&local_date(c.created))).take(fits).cloned().collect()
}

/// The "Recent" list beside the big clip; hovering a clip makes it the big one.
fn tonight(_this: &mut AppView, list: Vec<Clip>, hero: Option<&std::path::Path>, open: Option<&std::path::Path>, cx: &mut Context<AppView>) -> AnyElement {
    // The heading, with a button that hides the list (the big clip takes its room).
    let hide = div()
        .id("recent-hide")
        .size(px(30.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SURFACE)))
        .child(icon("sidebar", 17., rgb(MUTED)))
        .tooltip(|_, cx| cx.new(|_| Tip("Hide recent clips".into())).into())
        .on_click(cx.listener(|this, _, _, cx| set_recent_hidden(this, true, cx)));
    let head = div().flex().items_center().justify_between().child(section("Recent")).child(hide);
    let mut col = div().w(px(RECENT_W)).flex_none().flex().flex_col().gap(px(12.)).child(head);
    if list.is_empty() {
        col = col.child(muted("Clips from today, yesterday and the day before show up here."));
    }
    for c in list {
        let is_sel = open == Some(c.path.as_path());
        let is_hero = hero == Some(c.path.as_path());
        let path = c.path.clone();
        let path_r = c.path.clone();
        let (tag, _) = tag_of(&c);
        let key = c.path.display().to_string();
        col = col.child(
            div()
                .id(SharedString::from(format!("tn-{key}")))
                .relative()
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
                        .h(px(67.5))
                        .flex_none()
                        .rounded(px(8.))
                        .overflow_hidden()
                        .child(cover(&c, 8., cx))
                        .child(star_button(&c, SharedString::from(format!("tn-star-{key}")), cx).left(px(4.)).top(px(4.)).size(px(22.)))
                        .when(!c.screenshot && c.duration > 0.0, |d| d.child(div().absolute().right(px(5.)).bottom(px(5.)).child(small_tag(duration(c.play_length()))))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(div().flex().min_w(px(0.)).child(rename_label(_this, &c, RenameSpot::Recent, 14., cx)))
                        .child(div().text_size(px(13.)).text_color(rgb(MUTED)).truncate().child(format!("{tag} · {}", time_ago(c.created)))),
                )
                .when(is_hero, |d| d.child(accent_ring(10.)))
                .on_hover(cx.listener({
                    let path = c.path.clone();
                    move |this, hovered: &bool, _, cx| {
                        if *hovered && this.hero_pick.as_ref() != Some(&path) {
                            this.hero_pick = Some(path.clone());
                            this.more_open = false;
                            cx.notify();
                        }
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| open_clip(this, path.clone(), window, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| open_context_menu(this, path_r.clone(), e.position, cx))),
        );
    }
    col.into_any_element()
}

/// Game filter pills (with counts) and quiet folder actions.
fn filters(this: &mut AppView, viewport_h: f32, cx: &mut Context<AppView>) -> AnyElement {
    if this.select_mode {
        return select_bar(this, super::groups::Bar::Page, cx);
    }
    // One "Games" button (like Medal's filter) instead of a chip per game.
    let open = this.games_open;
    // The Favourites and External filters live in this dropdown: the button says when they're on.
    let mut label = games_label(&this.filter_games);
    for (_, name) in [(this.favorites_only, "Favourites"), (this.external_only, "External")].iter().filter(|(on, _)| *on) {
        label.push_str(&format!(" · {name}"));
    }
    let filtering = !this.filter_games.is_empty() || this.favorites_only || this.external_only;
    let (_, gt) = menu_fx("games");
    // How lit the button is: fully when filtering, else with the menu.
    let lit = if filtering { 1. } else if open { gt } else { 1. - gt };
    let games_btn = div()
        .id("games-filter")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(99.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_1()
        .bg(rgb(mix(SURFACE, TEXT, lit)))
        .border_color(rgb(mix(BORDER, TEXT, lit)))
        .text_color(rgb(mix(TEXT, BG, lit)))
        .when(lit == 0., |d| d.hover(|s| s.bg(rgb(PANEL_2))))
        .child(label)
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(mix(MUTED, BG, lit))))
        .on_click(cx.listener(|this, _, window, cx| {
            if !this.games_open && this.just_closed_menu() {
                return;
            }
            this.games_open = !this.games_open;
            if this.games_open {
                this.games_search.update(cx, |i, cx| i.clear(cx));
                this.games_search.read(cx).focus_handle(cx).focus(window);
            }
            cx.notify();
        }));
    let bounds = this.games_btn.clone();
    let mut games = div()
        .relative()
        .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        .child(games_btn);
    let shown = if open { gt } else { 1. - gt };
    if open || shown > 0. {
        let panel = games_panel(this, cx).occlude();
        let panel = if open {
            panel.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.games_open = false;
                this.closed_menu();
                cx.notify();
            }))
        } else {
            // Fading out: it can't be clicked any more.
            panel.child(div().absolute().top_0().left_0().size_full().occlude())
        };
        // Below the button, like Medal; above it when there's no room below.
        let room_below = this.games_btn.get().map(|b| viewport_h - f32::from(b.origin.y + b.size.height)).unwrap_or(f32::MAX);
        let holder = div().absolute().left_0();
        let holder = if room_below < GAMES_PANEL_H + 16.0 { holder.bottom(px(44.)) } else { holder.top(px(44.)) };
        games = games.child(holder.child(deferred(menu_drop(panel, shown)).with_priority(1)));
    }
    let row = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(games)
        .child(view_dropdown(this, viewport_h, cx));
    let quiet = |id: &'static str, ic: &'static str, label: &'static str| {
        super::settings_page::press(div()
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
            .child(label), id, 8.)
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(row.flex_1())
        .children(storage_bar(this))
        .child(quiet("select", "check-circle", "Select").on_click(cx.listener(|this, _, _, cx| start_select(this, cx))))
        .child(quiet("open-folder", "folder", "Open folder").on_click(cx.listener(|this, _, _, _| {
            let _ = std::fs::create_dir_all(this.settings.clips_dir());
            crate::win::shell_open(this.settings.clips_dir());
        })))
        .into_any_element()
}

/// How full the storage limit is, when clips are deleted past it.
fn storage_bar(this: &AppView) -> Option<AnyElement> {
    let st = &this.settings.storage;
    if !st.auto_delete || st.limit_gb == 0 {
        return None;
    }
    let used = this.library.total_bytes();
    let limit = st.limit_gb as u64 * 1_000_000_000;
    let full = (used as f64 / limit as f64).clamp(0.0, 1.0) as f32;
    const W: f32 = 96.;
    Some(
        div()
            .id("storage-bar")
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(format!("{} of {} GB", crate::library::human_size(used), st.limit_gb))
            .child(div().w(px(W)).h(px(4.)).rounded(px(2.)).bg(rgb(SURFACE)).child(div().h_full().w(px(W * full)).rounded(px(2.)).bg(rgb(if full >= 0.9 { RED } else { ACCENT }))))
            .tooltip(|_, cx| cx.new(|_| Tip("Past this, the oldest clips go to the Recycle Bin (never favourites)".into())).into())
            .into_any_element(),
    )
}

/// Starts picking clips (Select).
fn start_select(this: &mut AppView, cx: &mut Context<AppView>) {
    close_popout(this);
    close_menus(this);
    this.view_open = false;
    this.games_open = false;
    this.select_mode = true;
    this.picked.clear();
    cx.notify();
}

/// Hides or shows the "Recent" list beside the big clip (remembered).
fn set_recent_hidden(this: &mut AppView, hidden: bool, cx: &mut Context<AppView>) {
    let n = RECENT_SLIDE.get().map(|s| s.1 + 1).unwrap_or(0);
    RECENT_SLIDE.set(Some((hidden, n, std::time::Instant::now())));
    this.settings.clips.hide_recent = hidden;
    this.hero_pick = None;
    crate::settings::save(&this.settings);
    cx.notify();
}

// --- The filter buttons' menus fading open and shut ---
//
// Each render notes whether a menu is open; when that changes, the button's
// fill fades between dark and white and the menu fades in (sliding down a
// little) or out, all from one clock, so the two stay in step.

/// How long a filter menu takes to open or close.
const MENU_FX_TIME: std::time::Duration = std::time::Duration::from_millis(160);

thread_local! {
    /// Per menu: whether it's open, and when that last changed (None: not animated).
    static MENU_FX: std::cell::RefCell<std::collections::HashMap<&'static str, (bool, Option<std::time::Instant>)>> = std::cell::RefCell::new(Default::default());
}

/// Notes whether a menu is open; true while it's still fading.
fn menu_fx_note(key: &'static str, open: bool, animate: bool) -> bool {
    MENU_FX.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry(key).or_insert((open, None));
        if e.0 != open {
            *e = (open, animate.then(std::time::Instant::now));
        }
        e.1.is_some_and(|at| at.elapsed() < MENU_FX_TIME)
    })
}

/// Whether a menu is open, and how far its last change has got (0 to 1, eased).
fn menu_fx(key: &'static str) -> (bool, f32) {
    MENU_FX.with(|m| {
        let (open, at) = m.borrow().get(key).copied().unwrap_or((false, None));
        let t = at.map(|at| (at.elapsed().as_secs_f32() / MENU_FX_TIME.as_secs_f32()).min(1.)).unwrap_or(1.);
        (open, 1. - (1. - t).powi(3))
    })
}

/// A menu `shown` of the way in: faded, and a little above its place.
fn menu_drop(panel: Stateful<Div>, shown: f32) -> Stateful<Div> {
    panel.opacity(shown).mt(px(-8. * (1. - shown)))
}

/// The "Recent" list's width.
const RECENT_W: f32 = 300.;
/// How long "Recent" takes to slide out or in.
const RECENT_SLIDE_TIME: std::time::Duration = std::time::Duration::from_millis(320);

thread_local! {
    /// The last time "Recent" was hidden or shown: (hidden, its number, when).
    static RECENT_SLIDE: std::cell::Cell<Option<(bool, u32, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

/// The View dropdown's height, to open it above its button when there's no room below.
const VIEW_PANEL_H: f32 = 250.;

/// The View button: the sort order and grid size, in one dropdown.
fn view_dropdown(this: &mut AppView, viewport_h: f32, cx: &mut Context<AppView>) -> AnyElement {
    let open = this.view_open;
    let sort = Sort::of(this);
    let (_, vt) = menu_fx("view");
    let lit = if open { vt } else { 1. - vt };
    let btn = div()
        .id("view-filter")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(99.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_1()
        .bg(rgb(mix(SURFACE, TEXT, lit)))
        .border_color(rgb(mix(BORDER, TEXT, lit)))
        .text_color(rgb(mix(TEXT, BG, lit)))
        .when(lit == 0., |d| d.hover(|s| s.bg(rgb(PANEL_2))))
        .child(icon("sort", 15., rgb(mix(MUTED, BG, lit))))
        .child(sort.label())
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(mix(MUTED, BG, lit))))
        .on_click(cx.listener(|this, _, _, cx| {
            if !this.view_open && this.just_closed_menu() {
                return;
            }
            this.view_open = !this.view_open;
            this.games_open = false;
            cx.notify();
        }));
    let bounds = this.view_btn.clone();
    let mut holder = div().relative().child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full()).child(btn);
    if open || lit > 0. {
        let option = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|s| s.bg(rgb(BORDER)))
                .child(div().w(px(16.)).flex_none().children(on.then(|| icon("check", 16., rgb(ACCENT)))))
                .child(label)
        };
        let mut panel = div().id("view-panel").w(px(220.)).p(px(6.)).rounded(px(12.)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER_2)).shadow_lg().flex().flex_col();
        panel = panel.child(div().px(px(10.)).pt(px(4.)).pb(px(4.)).child(caps("Sort by")));
        for s in Sort::ALL {
            let id = match s {
                Sort::Newest => "view-newest",
                Sort::Oldest => "view-oldest",
                Sort::Largest => "view-largest",
            };
            panel = panel.child(option(id, s.label(), sort == s).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.clips.sort = s.key().into();
                crate::settings::save(&this.settings);
                this.view_open = false;
                cx.notify();
            })));
        }
        let large = this.settings.clips.large_grid;
        panel = panel.child(div().h(px(1.)).mx(px(6.)).my(px(6.)).bg(rgb(BORDER))).child(div().px(px(10.)).pb(px(4.)).child(caps("Grid size")));
        for (id, label, big) in [("view-grid-normal", "Normal", false), ("view-grid-large", "Large", true)] {
            panel = panel.child(option(id, label, large == big).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.clips.large_grid = big;
                crate::settings::save(&this.settings);
                this.view_open = false;
                cx.notify();
            })));
        }
        let panel = panel.occlude();
        let panel = if open {
            panel.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.view_open = false;
                this.closed_menu();
                cx.notify();
            }))
        } else {
            panel.child(div().absolute().top_0().left_0().size_full().occlude())
        };
        let room_below = this.view_btn.get().map(|b| viewport_h - f32::from(b.origin.y + b.size.height)).unwrap_or(f32::MAX);
        let place = div().absolute().left_0();
        let place = if room_below < VIEW_PANEL_H + 16.0 { place.bottom(px(44.)) } else { place.top(px(44.)) };
        holder = holder.child(place.child(deferred(menu_drop(panel, lit)).with_priority(1)));
    }
    holder.into_any_element()
}

/// A Select button near the bottom of the window once the filters row (and
/// its Select) is scrolled out of sight; while picking, the select bar there.
/// Sharing a trimmed clip to Medal: upload the trim (which then replaces
/// the full clip) or the full clip. Drawn over everything, centered.
pub fn trim_choice(this: &mut AppView, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let path = this.trim_choice.clone()?;
    let Some(c) = this.library.clips.iter().find(|c| c.path == path) else {
        this.trim_choice = None;
        return None;
    };
    let trim_len = c.play_length();
    let full_len = c.duration;
    let option = |id: &'static str, ic: &'static str, title: String, note: &'static str, primary: bool| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(10.))
            .cursor_pointer()
            .border_1()
            .border_color(rgb(if primary { ACCENT } else { BORDER_2 }))
            .bg(if primary { rgba(0xff5a3c22) } else { rgba(0x00000000) })
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon(ic, 18., rgb(TEXT)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).child(title))
                    .child(div().text_size(px(12.)).text_color(rgb(SOFT)).child(note)),
            )
    };
    let card = div()
        .id("trim-choice")
        .w(px(380.))
        .p(px(18.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(10.))
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::BOLD).child("Share to Medal"))
        .child(muted("This clip is trimmed. Which one should be uploaded?"))
        .child(option("tc-trim", "pencil", format!("Upload the trim ({})", duration(trim_len)), "Only the trim is kept from now on", true).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                this.trim_choice = None;
                this.upload_trim(path.clone(), cx);
            }
        })))
        .child(option("tc-full", "film", format!("Upload the full clip ({})", duration(full_len)), "The clip stays as it is", false).on_click(cx.listener({
            let path = path.clone();
            move |this, _, _, cx| {
                this.trim_choice = None;
                this.upload(path.clone(), cx);
                cx.notify();
            }
        })))
        .child(div().flex().justify_end().child(button("tc-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
            this.trim_choice = None;
            cx.notify();
        }))));
    Some(
        div()
            .id("trim-choice-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(rgba(0x0a0a0b99))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.trim_choice = None;
                cx.notify();
            }))
            .child(card)
            .into_any_element(),
    )
}

pub fn floating_select(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    if this.popout.is_some() || this.library.clips.is_empty() {
        return None;
    }
    let top = this.filters_top.get()?;
    let view_top = f32::from(this.scroll.handle.bounds().origin.y);
    // The row's bottom on screen, against the top of the scrolling area.
    if top + f32::from(this.scroll.handle.offset().y) + 36. >= view_top {
        this.groups_ui.bar_shown(super::groups::Bar::Page);
        return None;
    }
    this.groups_ui.bar_shown(super::groups::Bar::Floating);
    let vw = f32::from(window.viewport_size().width);
    let inner: AnyElement = if this.select_mode {
        div()
            .id("float-select-bar")
            .w(px((vw - 2. * PAGE_PAD - 40.).min(820.).max(360.)))
            .px(px(16.))
            .py(px(10.))
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .occlude()
            .child(select_bar(this, super::groups::Bar::Floating, cx))
            .into_any_element()
    } else {
        div()
            .id("float-select")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(42.))
            .px(px(18.))
            .rounded(px(99.))
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::BOLD)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(BORDER)))
            .child(icon("check-circle", 16., rgb(TEXT)))
            .child("Select")
            .on_click(cx.listener(|this, _, _, cx| start_select(this, cx)))
            .into_any_element()
    };
    Some(div().absolute().left_0().right_0().bottom(px(24.)).flex().justify_center().child(inner).into_any_element())
}

/// The Games dropdown's tallest height (search box + a list that scrolls past this).
const GAMES_PANEL_H: f32 = 330.;

// --- Game chips fading as they're picked ---

/// How long a games-filter chip takes to light up or go dark.
const CHIP_FADE: std::time::Duration = std::time::Duration::from_millis(180);

thread_local! {
    /// Per chip (its id): whether it's picked, and when that last changed.
    static CHIP_FX: std::cell::RefCell<std::collections::HashMap<String, (bool, std::time::Instant)>> = std::cell::RefCell::new(Default::default());
}

/// How lit a chip is (0 off, 1 picked), fading after it changes.
fn chip_lit(id: &str, on: bool) -> f32 {
    CHIP_FX.with(|m| {
        let mut m = m.borrow_mut();
        let t = match m.get(id) {
            // Changed since last drawn: start fading now (none the first time).
            Some((was, _)) if *was != on => {
                m.insert(id.to_string(), (on, std::time::Instant::now()));
                0.
            }
            Some((_, at)) => (at.elapsed().as_secs_f32() / CHIP_FADE.as_secs_f32()).min(1.),
            None => {
                m.insert(id.to_string(), (on, std::time::Instant::now() - CHIP_FADE));
                1.
            }
        };
        let e = if super::settings_page::animating() { 1. - (1. - t).powi(3) } else { 1. };
        if on { e } else { 1. - e }
    })
}

/// True while a chip is still fading (keep drawing).
fn chips_fading(animate: bool) -> bool {
    animate && CHIP_FX.with(|m| m.borrow().values().any(|(_, at)| at.elapsed() < CHIP_FADE + std::time::Duration::from_millis(20)))
}

/// "All games", one game's name, two names, or "3 games".
fn games_label(games: &[String]) -> String {
    match games {
        [] => "All games".into(),
        [g] => g.clone(),
        [a, b] => format!("{a}, {b}"),
        _ => format!("{} games", games.len()),
    }
}

/// The Games dropdown: a search box, "All games", and each game with its clip
/// count. Clicking games picks or unpicks them (several at once); "All games"
/// clears them.
fn games_panel(this: &mut AppView, cx: &mut Context<AppView>) -> Stateful<Div> {
    let query = this.games_search.read(cx).text().trim().to_lowercase();
    let total = this.library.clips.len();
    let favs = this.library.clips.iter().filter(|c| c.favorite).count();
    let external = this.library.clips.iter().filter(|c| this.library.is_external(c)).count();
    let current = this.filter_games.clone();
    let pick = |id: SharedString, label: String, n: usize, on: bool| {
        // Lit gradually after being picked or unpicked.
        let lit = chip_lit(&id, on);
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(14.))
            .rounded(px(99.))
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .cursor_pointer()
            .border_1()
            .border_color(rgb(mix(BORDER_2, ACCENT, lit)))
            .bg(rgb(mix(PANEL_2, super::theme::blend(super::theme::resolve(PANEL), super::theme::resolve(ACCENT), 0.12), lit)))
            .when(!on && lit == 0., |d| d.hover(|s| s.bg(rgb(BORDER))))
            .child(label)
            .child(div().text_color(rgb(MUTED)).font_weight(gpui::FontWeight::MEDIUM).child(n.to_string()))
    };
    let mut chips = div().flex().flex_wrap().gap(px(8.));
    if query.is_empty() || "all games".contains(&query) {
        chips = chips.child(pick("gp-all".into(), "All games".into(), total, current.is_empty()).on_click(cx.listener(|this, _, _, cx| {
            this.filter_games.clear();
            this.games_open = false;
            cx.notify();
        })));
    }
    let mut any = false;
    for (g, n) in this.library.games() {
        if !query.is_empty() && !g.to_lowercase().contains(&query) {
            continue;
        }
        any = true;
        let on = current.contains(&g);
        let g2 = g.clone();
        chips = chips.child(pick(SharedString::from(format!("gp-{g}")), g, n, on).on_click(cx.listener(move |this, _, _, cx| {
            // Stays open, so more games can be picked.
            let picked = match this.filter_games.iter().position(|x| x == &g2) {
                Some(i) => {
                    this.filter_games.remove(i);
                    false
                }
                None => {
                    this.filter_games.push(g2.clone());
                    true
                }
            };
            // Start its fade now, so the page keeps drawing until it's done.
            CHIP_FX.with(|m| m.borrow_mut().insert(format!("gp-{g2}"), (picked, std::time::Instant::now())));
            cx.notify();
        })));
    }
    if !any && !query.is_empty() {
        chips = chips.child(muted("No game matches."));
    }
    div()
        .id("games-panel")
        .w(px(460.))
        .p(px(12.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.))
        // The search box, with the Favourites filter beside it, and External
        // when folders have been added.
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(field(this.games_search.clone()).flex_1().min_w(px(0.)))
                .child(chip("g-fav", format!("Favourites {favs}"), this.favorites_only).flex_none().h(px(38.)).on_click(cx.listener(|this, _, _, cx| {
                    this.favorites_only = !this.favorites_only;
                    cx.notify();
                })))
                .when(!this.settings.storage.folders.is_empty() || this.external_only, |d| {
                    d.child(
                        chip("g-ext", format!("External {external}"), this.external_only)
                            .flex_none()
                            .h(px(38.))
                            .tooltip(|_, cx| cx.new(|_| Tip("Clips in the folders added in Settings, Clips".into())).into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.external_only = !this.external_only;
                                cx.notify();
                            })),
                    )
                }),
        )
        .child(div().id("games-list").max_h(px(GAMES_PANEL_H - 74.)).overflow_y_scroll().child(chips))
}

/// Side padding of the Clips page.
const PAGE_PAD: f32 = 28.;
/// Space between grid tiles and rows.
const GRID_GAP: f32 = 14.;
/// A grid tile's narrowest width. Wider windows get more columns, not
/// bigger tiles, so more clips show at once.
const TILE_MIN_W: f32 = 180.;
/// The same for the "Large" grid size.
const TILE_MIN_W_LARGE: f32 = 260.;

/// The clip grid for a page `width` wide: as many 16:9 tiles per row as fit
/// at TILE_MIN_W (or TILE_MIN_W_LARGE) or wider, stretched to fill the row.
#[derive(Clone, Copy)]
struct GridShape {
    cols: usize,
    /// A tile's picture (16:9), and the whole tile with its title and
    /// details under it.
    thumb_h: f32,
    row_h: f32,
}

/// The title and details under a grid tile's picture.
/// Set heights (not the font's line height), so nothing is cut off and
/// the rename box (26 px) fits in the title's row.
const TILE_TEXT_H: f32 = 52.;

impl GridShape {
    fn fit(width: f32, large: bool) -> Self {
        let (min_w, min_cols) = if large { (TILE_MIN_W_LARGE, 2) } else { (TILE_MIN_W, 3) };
        let cols = (((width + GRID_GAP) / (min_w + GRID_GAP)).floor() as usize).max(min_cols);
        let tile_w = (width - (cols - 1) as f32 * GRID_GAP) / cols as f32;
        let thumb_h = tile_w * 9. / 16.;
        GridShape { cols, thumb_h, row_h: thumb_h + TILE_TEXT_H }
    }
}

/// Every clip as a 16:9 picture, `shape.cols` to a row, under a heading for
/// the month it was clipped in (like Medal) when sorted by date; click an
/// older one to open it in the popout.
/// A tile's Medal mark: the upload's progress while it runs, a link icon
/// once the clip has a share link. None otherwise.
fn upload_mark(this: &AppView, c: &Clip) -> Option<Div> {
    match this.upload_state(&c.path) {
        Some(u) if !u.done && u.error.is_none() => {
            let p = u.progress.load(std::sync::atomic::Ordering::Relaxed);
            let label = if u.trimming { "Trimming" } else { "Uploading" };
            Some(tile_badge(format!("{label} {}%", p / 10)).text_color(rgb(ACCENT)))
        }
        Some(u) if u.error.is_some() => Some(tile_badge(if u.trimming { "Trim failed" } else { "Upload failed" }).text_color(rgb(RED))),
        _ => c.medal_id.is_some().then(|| tile_badge("On Medal").text_color(rgb(BLUE))),
    }
}

/// A label on a grid tile's picture: the length, "On Medal".
fn tile_badge(text: impl Into<SharedString>) -> Div {
    div().px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgba(0x0a0a0bbf)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(text.into())
}

/// "Marathon · Today · 84 MB"
/// "Marathon · Today · 84 MB" under a grid tile. Resting the mouse on the
/// day shows the full date and time it was clipped.
fn tile_meta(c: &Clip) -> Div {
    let (y, m, d) = local_date(c.created);
    let now = crate::paths::unix_now();
    let day = if (y, m, d) == local_date(now) {
        "Today".to_string()
    } else if (y, m, d) == local_date(now - 86_400) {
        "Yesterday".to_string()
    } else {
        short_date(c.created)
    };
    let size = (c.size_bytes > 0).then(|| {
        let mb = c.size_bytes as f64 / 1e6;
        if mb >= 1000. { format!("{:.1} GB", mb / 1000.) } else { format!("{mb:.0} MB") }
    });
    let when = full_date_time(c.created);
    let dot = || div().flex_none().child(" · ");
    div()
        .flex()
        .min_w(px(0.))
        .overflow_hidden()
        .when(!c.game.is_empty(), |d| d.child(div().min_w(px(0.)).flex_shrink().truncate().child(c.game.clone())).child(dot()))
        .child(
            div()
                .id(SharedString::from(format!("st-date-{}", c.path.display())))
                .flex_none()
                .child(day)
                .when(!when.is_empty(), |d| d.tooltip(move |_, cx| cx.new(|_| super::LateTip::new(when.clone())).into())),
        )
        .children(size.map(|s| div().flex_none().flex().child(dot()).child(s)))
}

fn strip(this: &mut AppView, shown: &[Clip], shape: GridShape, hero: Option<&std::path::Path>, open: Option<&std::path::Path>, cx: &mut Context<AppView>) -> AnyElement {
    if shown.is_empty() {
        if this.library.clips.is_empty() {
            return muted("No clips yet.").into_any_element();
        }
        // A group with nothing in it yet (and no other filter on).
        let empty_group = this.filter_group.as_ref().and_then(|g| this.library.group(g)).filter(|g| this.library.group_count(&g.id) == 0).map(|g| g.name.clone());
        let only_group = this.filter_games.is_empty() && !this.favorites_only && !this.external_only && this.search.read(cx).text().is_empty();
        if let Some(name) = empty_group.filter(|_| only_group) {
            return muted(format!("No clips in {name} yet. Drag clips onto its chip, or add them from a clip's menu.")).into_any_element();
        }
        return div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(muted("No clips match."))
            .child(button("clear-filters", "Clear filters").on_click(cx.listener(|this, _, _, cx| {
                this.filter_games.clear();
                this.favorites_only = false;
                this.external_only = false;
                super::groups::clear_filter(this);
                this.search.update(cx, |i, cx| i.clear(cx));
                cx.notify();
            })))
            .into_any_element();
    }
    let (cols, row_h, thumb_h) = (shape.cols, shape.row_h, shape.thumb_h);
    const HEAD_H: f32 = 34.;
    const GAP: f32 = GRID_GAP;
    enum Item {
        Month(String, usize, (i32, u32)),
        Row(std::ops::Range<usize>),
    }
    // Sorted by date: a heading each time the month changes, then its rows.
    // Sorted by size: just rows.
    let by_date = Sort::of(this).by_date();
    let shown_all = shown;
    let mut items: Vec<Item> = Vec::new();
    let mut i = 0;
    while i < shown.len() {
        let (y, m, _) = local_date(shown[i].created);
        let mut j = i;
        while j < shown.len() && (!by_date || { let (y2, m2, _) = local_date(shown[j].created); (y2, m2) == (y, m) }) {
            j += 1;
        }
        if by_date {
            items.push(Item::Month(month_label(y, m), j - i, (y, m)));
        }
        let mut k = i;
        while k < j {
            let end = (k + cols).min(j);
            items.push(Item::Row(k..end));
            k = end;
        }
        i = j;
    }
    let heights: Vec<f32> = items.iter().map(|it| if matches!(it, Item::Month(..)) { HEAD_H } else { row_h }).collect();
    this.clips_ui.rows = items.iter().filter_map(|it| if let Item::Row(r) = it { Some(r.clone()) } else { None }).collect();
    // The keys moved the ring: scroll just enough to show its clip.
    if std::mem::take(&mut this.clips_ui.reveal) {
        let at = this.clips_ui.focus.as_ref().and_then(|f| shown.iter().position(|c| &c.path == f));
        let item = at.and_then(|i| items.iter().position(|it| matches!(it, Item::Row(r) if r.contains(&i))));
        if let (Some(item), Some(top)) = (item, this.scroll.grid_top.get()) {
            let y: f32 = heights[..item].iter().sum::<f32>() + item as f32 * GAP;
            let view = this.scroll.handle.bounds();
            let (vt, vh) = (f32::from(view.origin.y), f32::from(view.size.height));
            // The scroll position that puts the row at the top of the view.
            let row_top = top + y - vt;
            let (pos, margin) = (this.scroll.pos(), 24.);
            if row_top - margin < pos {
                this.scroll.set_pos(row_top - margin);
                cx.notify();
            } else if row_top + row_h + margin > pos + vh {
                this.scroll.set_pos(row_top + row_h + margin - vh);
                cx.notify();
            }
        }
    }
    // Only the items on screen (and a little either side) are built; the rest
    // are empty space of the same height. Hundreds of tiles otherwise make
    // every scroll frame slow. Until the grid's place is known: the first few.
    let visible = this.scroll.visible_items(&heights, GAP).unwrap_or(0..items.len().min(10));
    let space = |r: std::ops::Range<usize>| {
        let n = r.len();
        let h: f32 = heights[r].iter().sum::<f32>() + n.saturating_sub(1) as f32 * GAP;
        div().flex_none().h(px(h))
    };
    // While a box may be drawn: where every tile is (on screen or not), in
    // page coordinates, so the box picks tiles scrolled out of view too.
    if this.clips_ui.drag_start.is_some() || this.clips_ui.carry.is_some() {
        if let (Some(top), Some((gx, gw))) = (this.scroll.grid_top.get(), this.clips_ui.grid_x.get()) {
            let tile_w = (gw - (cols - 1) as f32 * GAP) / cols as f32;
            let mut cells = Vec::with_capacity(shown.len());
            let mut y = top;
            for (it, h) in items.iter().zip(&heights) {
                if let Item::Row(r) = it {
                    for (k, c) in shown[r.clone()].iter().enumerate() {
                        cells.push((c.path.clone(), [gx + k as f32 * (tile_w + GAP), y, tile_w, row_h]));
                    }
                }
                y += h + GAP;
            }
            this.clips_ui.cells = cells;
        }
    }
    // Remember where the grid sits on the page (in page coordinates, so scrolling doesn't change it).
    let (top_cell, handle) = (this.scroll.grid_top.clone(), this.scroll.handle.clone());
    let x_cell = this.clips_ui.grid_x.clone();
    let mut col = div()
        .id("clip-grid")
        .relative()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .child(canvas(move |b, _, _| top_cell.set(Some(f32::from(b.origin.y) - f32::from(handle.offset().y))), |_, _, _, _| {}).absolute().top_0().left_0().size(px(1.)))
        .child(canvas(move |b, _, _| x_cell.set(Some((f32::from(b.origin.x), f32::from(b.size.width)))), |_, _, _, _| {}).absolute().top_0().left_0().right_0().h(px(1.)))
        // Press and drag anywhere on the grid to draw a box that picks clips.
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
            drag_down(this, e);
            cx.notify();
        }))
        // The month's "Select" hides again once the mouse leaves the grid.
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if !*hovered && this.clips_ui.hover_month.take().is_some() {
                cx.notify();
            }
        }));
    if visible.start > 0 {
        col = col.child(space(0..visible.start));
    }
    for item in items.iter().skip(visible.start).take(visible.end - visible.start) {
        let range = match item {
            Item::Month(label, n, month) => {
                let month = *month;
                col = col.child(
                    div()
                        .id(SharedString::from(format!("month-{}-{}", month.0, month.1)))
                        .flex_none()
                        .h(px(HEAD_H))
                        .flex()
                        .items_end()
                        .children(month_select(this, month, *n, shown_all, cx))
                        .child(div().text_size(px(18.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(label.clone()))
                        .child(div().ml(px(10.)).pb(px(2.)).text_size(px(13.)).text_color(rgb(MUTED)).child(if *n == 1 { "1 clip".to_string() } else { format!("{n} clips") }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.clips_ui.hover_month != Some(month) {
                                this.clips_ui.hover_month = Some(month);
                                cx.notify();
                            }
                        })),
                );
                continue;
            }
            Item::Row(r) => r.clone(),
        };
        let row = &shown[range];
        let mut r = div().flex().gap(px(14.));
        let selecting = this.select_mode;
        for c in row {
            let ringed = this.clips_ui.ring && this.clips_ui.focus.as_ref() == Some(&c.path);
            let mark = upload_mark(this, c);
            let picked = selecting && this.picked.contains(&c.path);
            let is_sel = if selecting { picked } else { open == Some(c.path.as_path()) || hero == Some(c.path.as_path()) };
            let path = c.path.clone();
            let path_r = c.path.clone();
            let id = SharedString::from(format!("st-{}", c.path.display()));
            let fav_star = (!selecting).then(|| tile_star(c, cx));
            let lifted = this.clips_ui.carry.as_ref().is_some_and(|k| k.lifted.is_some() && k.paths.contains(&c.path));
            let path_c = c.path.clone();
            let thumb = div()
                .relative()
                // Pressed here and moved: the clip is carried (to a group chip).
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| carry_down(this, path_c.clone(), e)))
                // Carried away: only a faint copy stays behind.
                .when(lifted, |d| d.opacity(0.35))
                .w_full()
                .h(px(thumb_h))
                .flex_none()
                .rounded(px(12.))
                .overflow_hidden()
                .child(cover(c, 12., cx))
                // Hovered for a moment: the clip plays here, muted.
                .children(this.hover_preview.as_ref().filter(|h| h.path == c.path).and_then(|h| h.image.clone()).map(|i| {
                    div().absolute().top_0().left_0().right_0().bottom_0().child(img(i).size_full().rounded(px(12.)).object_fit(ObjectFit::Contain))
                }))
                // Picked: dimmed a little, so the tick and the outline stand out.
                .when(picked, |d| d.child(div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(12.)).bg(rgba(0xff5a3c22))))
                // Bottom left: the length. Bottom right: on Medal (or uploading).
                .when(!c.screenshot && c.duration > 0.0, |d| d.child(tile_badge(duration(c.play_length())).absolute().left(px(8.)).bottom(px(8.))))
                .children(mark.map(|m| m.absolute().right(px(8.)).bottom(px(8.))))
                .when(selecting, |d| d.child(pick_mark(picked)))
                .children(fav_star)
                // The outline: picked or open, the keys' ring, else on hover.
                .child(if is_sel {
                    accent_ring(12.)
                } else if ringed {
                    div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(12.)).border_2().border_color(rgb(TEXT))
                } else {
                    accent_ring(12.).invisible().group_hover("tile", |s| s.visible())
                });
            let details = div()
                .w_full()
                .h(px(TILE_TEXT_H))
                .flex_none()
                .pt(px(6.))
                .px(px(2.))
                .flex()
                .flex_col()
                .child(div().h(px(26.)).flex_none().flex().items_center().min_w(px(0.)).line_height(px(18.)).child(rename_label(this, c, RenameSpot::Tile, 13., cx)).children(super::groups::dots(this, c)))
                .child(div().h(px(16.)).flex_none().line_height(px(16.)).text_size(px(11.)).text_color(rgb(MUTED)).child(tile_meta(c)));
            r = r.child(
                div()
                    .id(id)
                    .group("tile")
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(row_h))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .child(thumb)
                    .child(details)
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                        // The click that ends a drawn box isn't also a click on this clip.
                        if std::mem::take(&mut this.clips_ui.swallow_click) {
                            return;
                        }
                        // The keys go on from here; the ring shows once they're used.
                        this.clips_ui.focus = Some(path.clone());
                        this.clips_ui.ring = false;
                        // Ctrl-click picks clips one by one, like File Explorer.
                        if e.modifiers().control && !this.select_mode {
                            close_popout(this);
                            close_menus(this);
                            this.select_mode = true;
                            this.picked.clear();
                        }
                        if this.select_mode {
                            if !this.picked.remove(&path) {
                                this.picked.insert(path.clone());
                            }
                            cx.notify();
                        } else {
                            open_clip(this, path.clone(), window, cx)
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| open_context_menu(this, path_r.clone(), e.position, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.clips_ui.press_on_item = true))
                    .on_hover(cx.listener({
                        let path = c.path.clone();
                        let video = !c.screenshot;
                        let month = by_date.then(|| { let (y, m, _) = local_date(c.created); (y, m) });
                        move |this, hovered: &bool, window, cx| {
                            if *hovered && month.is_some() && this.clips_ui.hover_month != month {
                                this.clips_ui.hover_month = month;
                                cx.notify();
                            }
                            // No previews start while a box is being drawn over the tiles.
                            if this.clips_ui.dragging || this.clips_ui.carry.is_some() {
                                return;
                            }
                            if *hovered && video && this.settings.clips.autoplay_hover && !super::perf_mode() {
                                hover_start(this, path.clone(), cx);
                            } else if this.hover_preview.as_ref().map(|h| h.path == path).unwrap_or(false) {
                                hover_stop(this, window);
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        // Keep a short row's tiles the same width as the others.
        for _ in row.len()..cols {
            r = r.child(div().flex_1().min_w(px(0.)));
        }
        col = col.child(r.h(px(row_h)).flex_none());
    }
    if visible.end < items.len() {
        col = col.child(space(visible.end..items.len()));
    }
    col.into_any_element()
}

/// One line of the editor's quick clip picker: a month heading or a clip.
enum Quick {
    Month(String, usize),
    Clip(usize),
}

/// The quick picker's lines: the Clips page's clips (same filter and order),
/// under the same month headings. Screenshots are left out.
fn quick_items(this: &AppView, cx: &gpui::App) -> (Vec<Clip>, Vec<Quick>) {
    let shown: Vec<Clip> = shown_clips(this, cx).into_iter().filter(|c| !c.screenshot).cloned().collect();
    let by_date = Sort::of(this).by_date();
    let mut items = Vec::new();
    let mut i = 0;
    while i < shown.len() {
        let (y, m, _) = local_date(shown[i].created);
        let mut j = i;
        while j < shown.len() && (!by_date || { let (y2, m2, _) = local_date(shown[j].created); (y2, m2) == (y, m) }) {
            j += 1;
        }
        if by_date {
            items.push(Quick::Month(month_label(y, m), j - i));
        }
        items.extend((i..j).map(Quick::Clip));
        i = j;
    }
    (shown, items)
}

const QUICK_ROW_H: f32 = 58.;
const QUICK_LIST_H: f32 = 440.;
const QUICK_MIN_THUMB: f32 = 28.;

/// The picker's scroll bar thumb (height, top) on a track `track_h` tall,
/// for a list `content_h` tall shown `view_h` at a time, scrolled `pos`.
fn quick_thumb(track_h: f32, content_h: f32, view_h: f32, pos: f32) -> (f32, f32) {
    let h = (track_h * view_h / content_h).clamp(QUICK_MIN_THUMB.min(track_h), track_h);
    let max = (content_h - view_h).max(1.0);
    (h, (track_h - h) * (pos / max).clamp(0.0, 1.0))
}

/// Scrolls the picker so the thumb's grab point is at `y`.
fn quick_drag_to(this: &AppView, y: Pixels, grab: f32, content_h: f32, view_h: f32) {
    let Some(b) = this.quick_track.get() else { return };
    let track_h = f32::from(b.size.height);
    let (h, _) = quick_thumb(track_h, content_h, view_h, 0.0);
    let f = ((f32::from(y - b.origin.y) - grab) / (track_h - h).max(1.0)).clamp(0.0, 1.0);
    let pos = f * (content_h - view_h).max(0.0);
    this.quick_scroll.0.borrow().base_handle.set_offset(gpui::point(px(0.), px(-pos)));
}

/// The editor's quick clip picker: a "Clips" button beside Close that drops
/// down the Clips page's list, grouped by month, to jump straight to a clip.
pub fn quick_picker(this: &mut AppView, current: &std::path::Path, cx: &mut Context<AppView>) -> AnyElement {
    let open = this.quick_open;
    let current_path = current.to_path_buf();
    let btn = button("quick-clips", "")
        .child(div().flex().items_center().gap(px(6.)).child("Clips").child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(SOFT))))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.quick_open && this.just_closed_menu() {
                return;
            }
            this.quick_open = !this.quick_open;
            if this.quick_open {
                // Open with the clip being edited in view.
                let (shown, items) = quick_items(this, cx);
                if let Some(ix) = items.iter().position(|it| matches!(it, Quick::Clip(k) if shown[*k].path == current_path)) {
                    this.quick_scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
                }
            }
            cx.notify();
        }));
    let mut holder = div().relative().child(btn);
    if open {
        let (shown, items) = quick_items(this, cx);
        let mut on: Vec<String> = Vec::new();
        if !this.filter_games.is_empty() || !(this.favorites_only || this.external_only) {
            on.push(games_label(&this.filter_games));
        }
        on.extend([(this.favorites_only, "Favourites"), (this.external_only, "External")].iter().filter(|(on, _)| *on).map(|(_, n)| n.to_string()));
        let filter = on.join(" · ");
        let current = current.to_path_buf();
        let list = gpui::uniform_list(
            "quick-list",
            items.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (shown, items) = quick_items(this, cx);
                range
                    .filter_map(|ix| items.get(ix).map(|it| (ix, it)))
                    .map(|(ix, it)| match it {
                        Quick::Month(label, n) => div()
                            .id(ix)
                            .h(px(QUICK_ROW_H))
                            .px(px(6.))
                            .pb(px(6.))
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).child(label.clone()))
                            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(format!("{n} clip{}", if *n == 1 { "" } else { "s" })))
                            .into_any_element(),
                        Quick::Clip(k) => {
                            let c = &shown[*k];
                            let on = c.path == current;
                            let path = c.path.clone();
                            div()
                                .id(ix)
                                .w_full()
                                .h(px(QUICK_ROW_H))
                                .px(px(6.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .cursor_pointer()
                                .when(on, |d| d.bg(rgba(0xff5a3c1f)))
                                .when(!on, |d| d.hover(|s| s.bg(rgb(PANEL_2))))
                                .child(div().w(px(80.)).h(px(45.)).flex_none().relative().child(cover(c, 6., cx)).when(on, |d| {
                                    d.child(div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(6.)).border_2().border_color(rgb(ACCENT)))
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(c.display_title()))
                                        .child(div().text_size(px(12.)).text_color(rgb(MUTED)).truncate().child(format!(
                                            "{}{} · {}",
                                            if c.game.is_empty() { String::new() } else { format!("{} · ", c.game) },
                                            short_date(c.created),
                                            duration(c.play_length())
                                        ))),
                                )
                                .when(c.favorite, |d| d.child(icon("star-filled", 14., rgb(ACCENT))))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // The picker stays open (to try several clips) until clicked out of.
                                    super::editor::switch_clip(this, path.clone(), window, cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(this.quick_scroll.clone())
        .size_full();
        // The list and, when it doesn't all fit, a scroll bar like the Clips page's.
        let content_h = items.len() as f32 * QUICK_ROW_H;
        let view_h = content_h.min(QUICK_LIST_H);
        let mut list_box = div().relative().w_full().h(px(view_h)).child(list);
        if content_h > view_h + 1.0 {
            let pos = -f32::from(this.quick_scroll.0.borrow().base_handle.offset().y);
            let track = this.quick_track.clone();
            let (h, top) = this.quick_track.get().map(|b| quick_thumb(f32::from(b.size.height), content_h, view_h, pos)).unwrap_or((QUICK_MIN_THUMB, 0.0));
            let dragging = this.quick_drag.is_some();
            list_box = list_box.pr(px(14.)).child(
                div()
                    .id("quick-track")
                    .absolute()
                    .top(px(2.))
                    .bottom(px(2.))
                    .right(px(0.))
                    .w(px(10.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(rgba(0xf4f1ec0a))
                    .hover(|st| st.bg(rgba(0xf4f1ec14)))
                    .child(canvas(move |b, _, _| track.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                    .child(div().absolute().left(px(2.)).right(px(2.)).top(px(top)).h(px(h)).rounded(px(3.)).bg(rgba(if dragging { 0xf4f1ecaa } else { 0xf4f1ec55 })))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let Some(b) = this.quick_track.get() else { return };
                        let pos = -f32::from(this.quick_scroll.0.borrow().base_handle.offset().y);
                        let (h, top) = quick_thumb(f32::from(b.size.height), content_h, view_h, pos);
                        let at = f32::from(e.position.y - b.origin.y);
                        // On the thumb: grab it where it was clicked. On the track: jump so the thumb centres there.
                        let grab = if at >= top && at <= top + h { at - top } else { h / 2.0 };
                        this.quick_drag = Some(grab);
                        quick_drag_to(this, e.position.y, grab, content_h, view_h);
                        cx.notify();
                    })),
            );
        }
        let panel = div()
            .id("quick-panel")
            .w(px(400.))
            .p(px(10.))
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().px(px(6.)).text_size(px(12.)).text_color(rgb(MUTED)).child(format!("{filter} · {} clip{}", shown.len(), if shown.len() == 1 { "" } else { "s" })))
            .child(if items.is_empty() { muted("No clips here.").into_any_element() } else { list_box.into_any_element() })
            .occlude()
            // Dragging the scroll bar keeps working when the mouse slides off it.
            .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                let Some(grab) = this.quick_drag else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.quick_drag = None;
                } else {
                    quick_drag_to(this, e.position.y, grab, content_h, view_h);
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.quick_drag.take().is_some() {
                    cx.notify();
                }
            }))
            // Redraw the scroll bar as the wheel scrolls the list.
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.quick_open = false;
                this.closed_menu();
                cx.notify();
            }));
        holder = holder.child(div().absolute().right_0().top(px(44.)).child(deferred(panel).with_priority(1)));
    }
    holder.into_any_element()
}

/// The round tick on a tile in select mode.
fn pick_mark(picked: bool) -> AnyElement {
    div()
        .absolute()
        .left(px(6.))
        .top(px(6.))
        .size(px(24.))
        .rounded(px(99.))
        .flex()
        .items_center()
        .justify_center()
        .border_2()
        .when(picked, |d| d.bg(rgb(ACCENT)).border_color(rgb(ACCENT)).child(icon("check", 14., rgb(ON_ACCENT))))
        .when(!picked, |d| d.bg(rgba(0x0a0a0b99)).border_color(rgba(0xf4f1ecd0)))
        .into_any_element()
}

/// Leaves select mode (Done, Esc).
pub fn end_select(this: &mut AppView) {
    this.select_mode = false;
    this.picked.clear();
    super::groups::close_pick(this);
}

/// The bar shown instead of the filters while picking clips: how many are
/// picked, and what to do with them.
fn select_bar(this: &mut AppView, bar: super::groups::Bar, cx: &mut Context<AppView>) -> AnyElement {
    let n = this.picked.len();
    let shown: Vec<std::path::PathBuf> = shown_clips(this, cx).into_iter().map(|c| c.path.clone()).collect();
    let all_picked = !shown.is_empty() && shown.iter().all(|p| this.picked.contains(p));
    let all_fav = n > 0 && this.library.clips.iter().filter(|c| this.picked.contains(&c.path)).all(|c| c.favorite);
    let label = |t: String| div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).child(t);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(label(match n {
            0 => "Pick clips".to_string(),
            1 => "1 clip selected".to_string(),
            n => format!("{n} clips selected"),
        }))
        .child(muted(if n == 0 { "Click clips to pick them".to_string() } else { String::new() }))
        .child(div().flex_1())
        .child(button("sel-all", if all_picked { "Select none" } else { "Select all" }).on_click(cx.listener(move |this, _, _, cx| {
            if all_picked {
                this.picked.clear();
            } else {
                this.picked.extend(shown.iter().cloned());
            }
            cx.notify();
        })))
        .when(n > 0, |d| {
            d.child(button("sel-fav", if all_fav { "Unfavourite" } else { "Favourite" }).on_click(cx.listener(move |this, _, _, cx| {
                let picked = this.picked.clone();
                for c in this.library.clips.iter_mut().filter(|c| picked.contains(&c.path)) {
                    c.favorite = !all_fav;
                }
                this.library.save();
                cx.notify();
            })))
            .child(danger("sel-del", format!("Delete {n}")).on_click(cx.listener(move |this, _, window, cx| delete_picked(this, window, cx))))
        })
        .when(n > 0, |d| d.child(super::groups::select_button(this, bar, cx)))
        .child(primary("sel-done", "Done").on_click(cx.listener(|this, _, _, cx| {
            end_select(this);
            cx.notify();
        })))
        .into_any_element()
}

/// Deletes the picked clips (like deleting one).
fn delete_picked(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let picked: Vec<std::path::PathBuf> = this.picked.drain().collect();
    delete_clips(this, picked, window, cx);
    if this.library.clips.is_empty() {
        end_select(this);
    }
}

/// Deletes clips with Undo on the notice: they leave the library now, and
/// their files go to the Recycle Bin when the notice goes.
fn delete_clips(this: &mut AppView, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<AppView>) {
    // A clip open in the player holds its file: close it first.
    if this.editor.as_ref().map(|e| paths.contains(&e.clip.path)).unwrap_or(false) {
        if let Some(mut ed) = this.editor.take() {
            ed.pause();
            if let Some(img) = ed.take_image() {
                let _ = window.drop_image(img);
            }
        }
    }
    if this.popout.as_ref().map(|p| paths.contains(p)).unwrap_or(false) {
        this.popout = None;
    }
    // The ring moves to the clip after the deleted one.
    if let Some(f) = this.clips_ui.focus.clone().filter(|f| paths.contains(f)) {
        let order: Vec<PathBuf> = shown_clips(this, cx).into_iter().map(|c| c.path.clone()).collect();
        let at = order.iter().position(|p| p == &f).unwrap_or(0);
        this.clips_ui.focus = order[at..].iter().chain(order[..at].iter().rev()).find(|p| !paths.contains(p)).cloned();
    }
    // A notice with Undo still up: that delete goes ahead now.
    this.finish_deletes(cx);
    let n = this.library.stage_delete(&paths);
    if n > 0 {
        this.notify_undo(if n == 1 { "Clip deleted".to_string() } else { format!("{n} clips deleted") }, cx);
    }
}

/// Keys on the Clips page while no clip is open over it. Arrows move the
/// focus ring, Enter opens the clip (or picks it while selecting), F
/// favourites it, Delete deletes it (or the picked clips), Esc hides the
/// ring. Ctrl+F goes to the search, Ctrl+A picks every clip shown, Ctrl+Z
/// brings back clips just deleted. Returns true if the key was used.
pub fn handle_key(this: &mut AppView, key: &str, ctrl: bool, typing: bool, window: &mut Window, cx: &mut Context<AppView>) -> bool {
    if ctrl && key == "f" {
        this.search.read(cx).focus_handle(cx).focus(window);
        cx.notify();
        return true;
    }
    if typing {
        return false;
    }
    let focus = this.clips_ui.focus.clone().filter(|p| this.library.clips.iter().any(|c| &c.path == p));
    match key {
        "z" if ctrl => {
            if this.library.staged.is_empty() {
                return false;
            }
            this.undo_delete(cx);
        }
        "a" if ctrl => {
            if !this.select_mode {
                start_select(this, cx);
            }
            let shown: Vec<PathBuf> = shown_clips(this, cx).into_iter().map(|c| c.path.clone()).collect();
            this.picked.extend(shown);
        }
        "left" | "right" | "up" | "down" => move_focus(this, key, cx),
        "enter" | "space" if focus.is_some() => {
            let p = focus.unwrap();
            if this.select_mode {
                if !this.picked.remove(&p) {
                    this.picked.insert(p);
                }
            } else if key == "enter" {
                open_clip(this, p, window, cx);
            } else {
                return false;
            }
        }
        "f" if !ctrl && focus.is_some() => toggle_favorite(this, focus.as_deref().unwrap()),
        "delete" => {
            let paths: Vec<PathBuf> = if this.select_mode && !this.picked.is_empty() {
                this.picked.drain().collect()
            } else if let Some(p) = focus {
                vec![p]
            } else {
                return false;
            };
            delete_clips(this, paths, window, cx);
        }
        "escape" if this.clips_ui.ring => this.clips_ui.ring = false,
        _ => return false,
    }
    cx.notify();
    true
}

/// Moves the focus ring one clip with an arrow key, across the grid as it's
/// laid out (month headings start new rows). The first key shows the ring.
fn move_focus(this: &mut AppView, key: &str, cx: &mut Context<AppView>) {
    let order: Vec<PathBuf> = shown_clips(this, cx).into_iter().map(|c| c.path.clone()).collect();
    if order.is_empty() {
        return;
    }
    let ui = &mut this.clips_ui;
    let at = ui.focus.as_ref().and_then(|f| order.iter().position(|p| p == f));
    let next = match at {
        Some(i) if ui.ring => {
            let row = ui.rows.iter().position(|r| r.contains(&i));
            let col = row.map(|r| i - ui.rows[r].start).unwrap_or(0);
            let in_row = |r: &std::ops::Range<usize>| (r.start + col).min(r.end - 1);
            match key {
                "left" => i.saturating_sub(1),
                "right" => (i + 1).min(order.len() - 1),
                "up" => row.and_then(|r| r.checked_sub(1)).and_then(|r| ui.rows.get(r)).map(in_row).unwrap_or(i),
                _ => row.and_then(|r| ui.rows.get(r + 1)).map(in_row).unwrap_or(i),
            }
        }
        // Hidden ring (the last clip clicked): it shows where it is.
        Some(i) => i,
        None => 0,
    };
    ui.focus = order.get(next).cloned();
    ui.ring = true;
    ui.reveal = true;
}

/// Where a clip's rename box shows.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum RenameSpot {
    /// Under the big clip, or in the popout (with Save and Cancel).
    #[default]
    Big,
    /// In place of the title on a grid tile.
    Tile,
    /// In place of the title in the "Recent" list.
    Recent,
}

/// The Clips grid's quick-management state.
#[derive(Default)]
pub struct ClipsUi {
    /// Drag-to-select: where the left button went down on the grid, in page
    /// coordinates (window y + scroll), so the box's start stays put as the
    /// page scrolls under it.
    drag_start: Option<(f32, f32)>,
    /// The mouse now, in window coordinates.
    drag_now: (f32, f32),
    /// Moved far enough to be a box, not a click.
    dragging: bool,
    /// Ctrl or Shift held: the box adds to these clips instead of replacing them.
    drag_base: std::collections::HashSet<PathBuf>,
    /// The grid's tiles while a box may be drawn: path and (x, y, w, h), y in page coordinates.
    cells: Vec<(PathBuf, [f32; 4])>,
    /// The grid's left edge and width on screen.
    grid_x: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    /// A box just ended: the click that ends it doesn't also open or pick a clip.
    swallow_click: bool,
    /// The press was on a clip (not empty grid).
    press_on_item: bool,
    /// The month (year, month) the mouse is on in the grid: its "Select" shows.
    hover_month: Option<(i32, u32)>,
    /// Each month heading's select circle: shown or not, since when, and a
    /// count of the changes (so its animation starts over each time).
    month_pick: std::cell::RefCell<std::collections::HashMap<(i32, u32), (bool, std::time::Instant, u32)>>,
    pub rename_spot: RenameSpot,
    /// The clip the keys act on: the last one clicked or moved to.
    focus: Option<PathBuf>,
    /// The focus ring shows (the keys moved it; a click hides it).
    ring: bool,
    /// Scroll the focused clip into view on the next draw.
    reveal: bool,
    /// The grid's rows as last drawn, as ranges of the shown clips.
    rows: Vec<std::ops::Range<usize>>,
    /// Clips pressed by their picture: carried once the mouse moves.
    carry: Option<Carry>,
    /// Carried clips just dropped, landing.
    landing: Option<Landing>,
}

/// Clips carried by their picture, to drop on a group chip.
struct Carry {
    /// Where the press was, in window coordinates.
    from: (f32, f32),
    /// The mouse now, in window coordinates.
    now: (f32, f32),
    /// The pressed clip first, then the other picked ones.
    paths: Vec<PathBuf>,
    /// The pictures' places in the grid when lifted (window coordinates).
    origins: Vec<[f32; 4]>,
    /// Moved far enough to be carried: since when (the lift plays then).
    lifted: Option<std::time::Instant>,
}

/// Dropped clips' pictures, flying into a chip or back to their places.
struct Landing {
    paths: Vec<PathBuf>,
    from: Vec<[f32; 4]>,
    to: Vec<[f32; 4]>,
    /// Into a chip: they shrink and fade as they go. Back: they fade at the end.
    into_chip: bool,
    at: std::time::Instant,
}

/// How far the mouse moves before a press on the grid becomes a box.
const DRAG_START: f32 = 6.;
/// Within this many px of the page's top or bottom edge, a box scrolls the page.
const DRAG_EDGE: f32 = 48.;

/// The left button went down on the grid: maybe the start of a box.
fn drag_down(this: &mut AppView, e: &MouseDownEvent) {
    // A press on a clip's picture carries it instead.
    if this.clips_ui.carry.is_some() {
        return;
    }
    let pos = this.scroll.pos();
    let ui = &mut this.clips_ui;
    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
    ui.drag_start = Some((x, y + pos));
    ui.drag_now = (x, y);
    ui.dragging = false;
    ui.swallow_click = false;
    let adding = e.modifiers.control || e.modifiers.shift;
    ui.drag_base = if adding && this.select_mode { this.picked.clone() } else { Default::default() };
}

/// The mouse moved with the box being drawn: pick every tile it touches.
fn drag_move(this: &mut AppView, at: Point<Pixels>, cx: &mut Context<AppView>) {
    let Some((sx, sy)) = this.clips_ui.drag_start else { return };
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    this.clips_ui.drag_now = (x, y);
    if !this.clips_ui.dragging {
        let pos = this.scroll.pos();
        if (x - sx).abs().max((y + pos - sy).abs()) < DRAG_START {
            return;
        }
        this.clips_ui.dragging = true;
        // A box starts picking clips, like File Explorer.
        if !this.select_mode {
            close_popout(this);
            close_menus(this);
            this.select_mode = true;
            this.picked.clear();
        }
        this.rename = None;
        if let Some(h) = this.hover_preview.take() {
            drop(h);
        }
    }
    drag_pick(this);
    cx.notify();
}

/// Picks the tiles under the box (plus the ones held with Ctrl/Shift).
fn drag_pick(this: &mut AppView) {
    let ui = &this.clips_ui;
    let Some((sx, sy)) = ui.drag_start else { return };
    if !ui.dragging {
        return;
    }
    let pos = this.scroll.pos();
    let (nx, ny) = (ui.drag_now.0, ui.drag_now.1 + pos);
    let (l, r, t, b) = (sx.min(nx), sx.max(nx), sy.min(ny), sy.max(ny));
    let mut picked = ui.drag_base.clone();
    for (p, [x, y, w, h]) in &ui.cells {
        if x + w >= l && *x <= r && y + h >= t && *y <= b {
            picked.insert(p.clone());
        }
    }
    this.picked = picked;
}

/// The button came up: the box (if any) is done.
fn drag_up(this: &mut AppView, cx: &mut Context<AppView>) {
    if this.clips_ui.drag_start.take().is_none() {
        return;
    }
    let on_item = std::mem::take(&mut this.clips_ui.press_on_item);
    if std::mem::take(&mut this.clips_ui.dragging) {
        this.clips_ui.swallow_click = true;
        this.clips_ui.cells.clear();
        cx.notify();
    } else if !on_item && this.select_mode {
        // A click on empty space between the clips: unpick them all, like
        // File Explorer.
        end_select(this);
        cx.notify();
    }
}

/// A carried picture's size, and how many are stacked under the mouse.
const CARRY_W: f32 = 168.;
const CARRY_H: f32 = CARRY_W * 9. / 16.;
const CARRY_STACK: usize = 3;
const LIFT_TIME: std::time::Duration = std::time::Duration::from_millis(220);
const LAND_TIME: std::time::Duration = std::time::Duration::from_millis(280);

/// The left button went down on a clip's picture. Picked with others: they
/// all go. Ctrl or Shift: picking, not carrying.
fn carry_down(this: &mut AppView, path: PathBuf, e: &MouseDownEvent) {
    if e.modifiers.control || e.modifiers.shift || this.rename.is_some() {
        return;
    }
    let mut paths = vec![path.clone()];
    if this.select_mode && this.picked.contains(&path) {
        let mut others: Vec<&Clip> = this.library.clips.iter().filter(|c| c.path != path && this.picked.contains(&c.path)).collect();
        others.sort_by(|a, b| b.created.cmp(&a.created));
        paths.extend(others.into_iter().map(|c| c.path.clone()));
    }
    let at = (f32::from(e.position.x), f32::from(e.position.y));
    let ui = &mut this.clips_ui;
    ui.carry = Some(Carry { from: at, now: at, paths, origins: Vec::new(), lifted: None });
    // Not a box as well (whichever press was handled first).
    ui.drag_start = None;
    ui.dragging = false;
    ui.swallow_click = false;
}

/// Where the stacked pictures are with the mouse at `at`: the top one hangs
/// just below and right of it, so the chip under the mouse stays in view.
fn stack_rects(n: usize, at: (f32, f32)) -> Vec<[f32; 4]> {
    (0..n.min(CARRY_STACK)).map(|i| [at.0 + 14. + 6. * i as f32, at.1 + 12. + 6. * i as f32, CARRY_W, CARRY_H]).collect()
}

/// The mouse moved with clips pressed: carry them, and light up the chip under it.
fn carry_move(this: &mut AppView, at: Point<Pixels>, cx: &mut Context<AppView>) {
    let pos = this.scroll.pos();
    let Some(carry) = this.clips_ui.carry.as_mut() else { return };
    carry.now = (f32::from(at.x), f32::from(at.y));
    if carry.lifted.is_none() {
        if (carry.now.0 - carry.from.0).abs().max((carry.now.1 - carry.from.1).abs()) < DRAG_START {
            return;
        }
        carry.lifted = Some(std::time::Instant::now());
        // Each picture lifts from where it is in the grid (or the press, if it's scrolled away).
        let cells = &this.clips_ui.cells;
        let (fx, fy) = carry.from;
        carry.origins = carry
            .paths
            .iter()
            .take(CARRY_STACK)
            .map(|p| match cells.iter().find(|(q, _)| q == p) {
                Some((_, [x, y, w, _])) => [*x, y - pos, *w, w * 9. / 16.],
                None => [fx - CARRY_W / 2., fy - CARRY_H / 2., CARRY_W, CARRY_H],
            })
            .collect();
        this.rename = None;
        this.hover_preview = None;
        close_menus(this);
    }
    super::groups::set_hover(this, super::groups::target_at(this, at));
    cx.notify();
}

/// The button came up: dropped on a chip, the clips join it; anywhere
/// else, they go back.
fn carry_up(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(carry) = this.clips_ui.carry.take() else { return };
    this.clips_ui.cells.clear();
    if carry.lifted.is_none() {
        // A click: the tile handles it.
        return;
    }
    // The click that ends a carry doesn't also open or pick a clip.
    this.clips_ui.swallow_click = true;
    let at = gpui::point(px(carry.now.0), px(carry.now.1));
    let target = super::groups::target_at(this, at);
    super::groups::set_hover(this, None);
    let from = stack_rects(carry.paths.len(), carry.now);
    let into = target.as_ref().and_then(|t| super::groups::target_middle(this, t));
    if super::settings_page::animating() {
        let to = match into {
            Some((x, y)) => from.iter().map(|_| [x - 8., y - 4.5, 16., 9.]).collect(),
            None => carry.origins.clone(),
        };
        this.clips_ui.landing = Some(Landing { paths: carry.paths.iter().take(CARRY_STACK).cloned().collect(), from, to, into_chip: into.is_some(), at: std::time::Instant::now() });
    }
    if let Some(t) = target {
        super::groups::drop_on(this, t, carry.paths, window, cx);
    }
    cx.notify();
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rect(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t), lerp(a[3], b[3], t)]
}

/// One carried picture at `r` (window coordinates).
fn carried_pic(c: &Clip, r: [f32; 4], opacity: f32, cx: &mut Context<AppView>) -> Div {
    let radius = (r[2] / 14.).clamp(3., 10.);
    div()
        .absolute()
        .left(px(r[0]))
        .top(px(r[1]))
        .w(px(r[2]))
        .h(px(r[3]))
        .rounded(px(radius))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .opacity(opacity)
        .child(cover(c, radius, cx))
}

/// Carrying clips: the mouse is watched anywhere in the window, the page
/// scrolls near its top or bottom (up to the chips), and their pictures
/// follow the mouse. Then, once dropped, they land.
fn carry_overlay(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    use super::settings_page::animating;
    let ease = |t: f32| 1. - (1. - t).powi(3);
    let mut layer = div();
    let mut drawn = false;
    // Landing, after a drop.
    if let Some(l) = this.clips_ui.landing.as_ref() {
        let t = l.at.elapsed().as_secs_f32() / LAND_TIME.as_secs_f32();
        if t >= 1. || !animating() {
            this.clips_ui.landing = None;
        } else {
            let e = ease(t);
            let opacity = if l.into_chip { 1. - e * e } else { (1. - (t - 0.7).max(0.) / 0.3).clamp(0., 1.) };
            let clips: Vec<Clip> = l.paths.iter().filter_map(|p| this.library.clips.iter().find(|c| &c.path == p).cloned()).collect();
            let rects: Vec<[f32; 4]> = l.from.iter().zip(&l.to).map(|(a, b)| lerp_rect(*a, *b, e)).collect();
            for (c, r) in clips.iter().zip(rects).rev() {
                layer = layer.child(carried_pic(c, r, opacity, cx));
            }
            drawn = true;
            window.request_animation_frame();
        }
    }
    let carry = this.clips_ui.carry.as_ref();
    let grabbing = carry.is_some_and(|c| c.lifted.is_some());
    let watcher = carry.map(|_| {
        let entity = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if grabbing {
                    window.set_window_cursor_style(gpui::CursorStyle::ClosedHand);
                }
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            carry_move(this, ev.position, cx);
                        } else {
                            carry_up(this, window, cx);
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                        e.update(cx, |this, cx| carry_up(this, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    });
    if let Some(Carry { now, paths, origins, lifted: Some(at), .. }) = carry {
        // Near the page's top or bottom: scroll that way, faster the closer it is.
        let view = this.scroll.handle.bounds();
        let (vt, vb) = (f32::from(view.origin.y), f32::from(view.origin.y + view.size.height));
        let y = now.1;
        let step = if y < vt + DRAG_EDGE { -(vt + DRAG_EDGE - y).min(DRAG_EDGE * 2.) * 0.4 } else if y > vb - DRAG_EDGE { (y - (vb - DRAG_EDGE)).min(DRAG_EDGE * 2.) * 0.4 } else { 0. };
        if step != 0. {
            this.scroll.set_pos(this.scroll.pos() + step);
            window.request_animation_frame();
        }
        // Lifting: each picture rises from its place in the grid to the mouse.
        let t = if animating() { (at.elapsed().as_secs_f32() / LIFT_TIME.as_secs_f32()).min(1.) } else { 1. };
        if t < 1. {
            window.request_animation_frame();
        }
        let e = ease(t);
        let stack = stack_rects(paths.len(), *now);
        let clips: Vec<Clip> = paths.iter().take(CARRY_STACK).filter_map(|p| this.library.clips.iter().find(|c| &c.path == p).cloned()).collect();
        let n = paths.len();
        // Back to front: the pressed clip is on top.
        for (i, c) in clips.iter().enumerate().rev() {
            let r = match origins.get(i) {
                Some(o) => lerp_rect(*o, stack[i], e),
                None => stack[i],
            };
            layer = layer.child(carried_pic(c, r, 1., cx));
        }
        // How many are carried.
        if n > 1 {
            let top = stack[0];
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(top[0] + top[2] - 14.))
                    .top(px(top[1] - 10.))
                    .min_w(px(24.))
                    .h(px(24.))
                    .px(px(7.))
                    .rounded(px(99.))
                    .bg(rgb(ACCENT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(0x000000))
                    .opacity(e)
                    .child(n.to_string()),
            );
        }
        drawn = true;
    }
    if watcher.is_none() && !drawn {
        return None;
    }
    let size = window.viewport_size();
    Some(
        div()
            .children(watcher)
            .when(drawn, |d| d.child(deferred(anchored().position(gpui::point(px(0.), px(0.))).child(layer.relative().w(size.width).h(size.height))).with_priority(2)))
            .into_any_element(),
    )
}

/// While a box is drawn: the box itself, mouse tracking anywhere in the
/// window (the grid's own events stop at its edges), and scrolling when the
/// mouse is near the top or bottom of the page.
fn drag_overlay(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    this.clips_ui.drag_start?;
    let view = this.scroll.handle.bounds();
    let (vt, vb) = (f32::from(view.origin.y), f32::from(view.origin.y + view.size.height));
    let entity = cx.entity();
    let watcher = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase != gpui::DispatchPhase::Capture {
                    return;
                }
                e.update(cx, |this, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        drag_move(this, ev.position, cx);
                    } else {
                        drag_up(this, cx);
                    }
                });
            });
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                    e.update(cx, |this, cx| drag_up(this, cx));
                }
            });
        },
    )
    .absolute()
    .size_full();
    let ui = &this.clips_ui;
    if !ui.dragging {
        return Some(watcher.into_any_element());
    }
    // Near an edge: scroll that way, faster the closer the mouse is to it.
    let y = ui.drag_now.1;
    let step = if y < vt + DRAG_EDGE { -(vt + DRAG_EDGE - y).min(DRAG_EDGE * 2.) * 0.4 } else if y > vb - DRAG_EDGE { (y - (vb - DRAG_EDGE)).min(DRAG_EDGE * 2.) * 0.4 } else { 0. };
    if step != 0. {
        let before = this.scroll.pos();
        this.scroll.set_pos(before + step);
        if this.scroll.pos() != before {
            drag_pick(this);
        }
        window.request_animation_frame();
    }
    let ui = &this.clips_ui;
    let (sx, sy) = ui.drag_start?;
    let pos = this.scroll.pos();
    let (nx, ny) = ui.drag_now;
    let sy = sy - pos;
    // The box, kept inside the page's visible part.
    let (l, r) = (sx.min(nx), sx.max(nx));
    let (t, b) = (sy.min(ny).max(vt), sy.max(ny).min(vb));
    let rect = div()
        .w(px(r - l))
        .h(px((b - t).max(0.)))
        .rounded(px(4.))
        .bg(rgba(0xff5a3c24))
        .border_1()
        .border_color(rgba(0xff5a3cc0));
    Some(
        div()
            .child(watcher)
            .child(deferred(anchored().position(gpui::point(px(l), px(t))).child(rect)).with_priority(2))
            .into_any_element(),
    )
}

/// Picks every clip in a month (or unpicks them when they're all picked).
fn toggle_month(this: &mut AppView, month: (i32, u32), cx: &mut Context<AppView>) {
    let paths: Vec<PathBuf> = shown_clips(this, cx).into_iter().filter(|c| { let (y, m, _) = local_date(c.created); (y, m) == month }).map(|c| c.path.clone()).collect();
    if !this.select_mode {
        close_popout(this);
        close_menus(this);
        this.select_mode = true;
        this.picked.clear();
    }
    if paths.iter().all(|p| this.picked.contains(p)) {
        for p in &paths {
            this.picked.remove(p);
        }
    } else {
        this.picked.extend(paths);
    }
    cx.notify();
}

/// The month heading's select circle: its size, and the room it takes left
/// of the month's name (circle and space).
const MONTH_PICK: f32 = 22.;
const MONTH_PICK_ROOM: f32 = 32.;

/// A month heading's select circle, left of the month's name: it pops in
/// while the mouse is on that month (or while picking clips), pushing the
/// name to the right, and picks the whole month. It shrinks away the same
/// way, the name sliding back.
fn month_select(this: &AppView, month: (i32, u32), n: usize, shown: &[Clip], cx: &mut Context<AppView>) -> Option<AnyElement> {
    use gpui::{Animation, AnimationExt};
    let visible = this.select_mode || this.clips_ui.hover_month == Some(month);
    let time = std::time::Duration::from_millis(if super::perf_mode() { 1 } else if visible { 280 } else { 200 });
    // When it last appeared or went away (nothing yet: it has never shown).
    let turn = {
        let mut seen = this.clips_ui.month_pick.borrow_mut();
        if visible || seen.contains_key(&month) {
            let now = std::time::Instant::now();
            let s = seen.entry(month).or_insert((visible, now, 0));
            if s.0 != visible {
                *s = (visible, now, s.2 + 1);
            }
            Some((s.1, s.2))
        } else {
            None
        }
    };
    let (since, turn) = turn?;
    if !visible && since.elapsed() >= time {
        return None;
    }
    let all = n > 0 && shown.iter().filter(|c| { let (y, m, _) = local_date(c.created); (y, m) == month }).all(|c| this.picked.contains(&c.path));
    let circle = div()
        .id(SharedString::from(format!("month-sel-{}-{}", month.0, month.1)))
        .size_full()
        .rounded(px(99.))
        .flex()
        .items_center()
        .justify_center()
        .border_2()
        .cursor_pointer()
        .when(all, |d| d.bg(rgb(ACCENT)).border_color(rgb(ACCENT)).child(icon("check", 13., rgb(ON_ACCENT))))
        .when(!all, |d| d.bg(rgba(0x0a0a0b99)).border_color(rgba(0xf4f1ecb0)).hover(|s| s.border_color(rgb(TEXT)).bg(rgb(SURFACE))))
        .tooltip(move |_, cx| cx.new(|_| Tip(if all { "Unpick this month".into() } else { "Pick this whole month".into() })).into())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| toggle_month(this, month, cx)));
    // The circle grows past its size and settles back (ease-out-back: a
    // little pop) while its slot opens, sliding the month's name right.
    // Hiding runs the other way: the circle shrinks as the slot closes.
    let anim = || Animation::new(time);
    let key = format!("{}-{}-{turn}", month.0, month.1);
    let pop = div().flex_none().flex().items_center().justify_center().child(circle).with_animation(SharedString::from(format!("month-pop-{key}")), anim(), move |d, t| {
        let (c1, c3) = (1.70158_f32, 2.70158_f32);
        let s = if visible { (1. + c3 * (t - 1.).powi(3) + c1 * (t - 1.).powi(2)).max(0.) } else { 1. - t * t };
        d.size(px(MONTH_PICK * s))
    });
    let slot = div().flex_none().h(px(26.)).w(px(MONTH_PICK_ROOM)).flex().items_center().child(div().size(px(MONTH_PICK)).flex_none().flex().items_center().justify_center().child(pop));
    Some(
        slot.with_animation(SharedString::from(format!("month-open-{key}")), anim(), move |d, t| {
            let open = if visible { 1. - (1. - t).powi(3) } else { (1. - t).powi(3) };
            d.w(px(MONTH_PICK_ROOM * open)).opacity(open)
        })
        .into_any_element(),
    )
}

/// Opens a box to type a clip's new name, at `spot`, with the old name
/// selected so typing replaces it. Enter or clicking elsewhere keeps it; Esc doesn't.
pub fn begin_rename(this: &mut AppView, path: PathBuf, spot: RenameSpot, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(name) = this.library.clips.iter().find(|c| c.path == path).map(|c| c.display_title().to_string()) else { return };
    let input = cx.new(|cx| {
        let mut t = TextInput::new(cx, "Clip title", &name);
        t.select_everything(cx);
        t
    });
    input.read(cx).focus_handle(cx).focus(window);
    cx.subscribe_in(&input, window, |this, _, _: &crate::text_input::Submitted, window, cx| commit_rename(this, window, cx)).detach();
    this.rename = Some((path, input));
    this.clips_ui.rename_spot = spot;
    cx.notify();
}

/// Keeps the typed name (empty = back to the automatic one) and closes the box.
fn commit_rename(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some((path, input)) = this.rename.take() else { return };
    let text = input.read(cx).text().trim().to_string();
    let old = this.library.clips.iter().find(|c| c.path == path).map(|c| c.display_title().to_string());
    if old.as_deref() != Some(text.as_str()) {
        this.rename_clip(path, text, cx);
    }
    this.focus.focus(window);
    cx.notify();
}

/// A clip's name in the grid or the "Recent" list: hovering shows a pencil,
/// clicking turns it into a box to type the new name. While renaming there,
/// the box itself.
fn rename_label(this: &AppView, c: &Clip, spot: RenameSpot, text_size: f32, cx: &mut Context<AppView>) -> AnyElement {
    let key = c.path.display().to_string();
    let prefix = if spot == RenameSpot::Tile { "t" } else { "r" };
    if let Some((_, input)) = this.rename.as_ref().filter(|(p, _)| p == &c.path && this.clips_ui.rename_spot == spot) {
        return div()
            .id(SharedString::from(format!("ren-{prefix}-{key}")))
            .flex_1()
            .min_w(px(0.))
            .h(px(26.))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_size(px(text_size))
            .child(input.clone())
            // Typing and selecting text here doesn't open the clip or draw a box.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| commit_rename(this, window, cx)))
            .into_any_element();
    }
    let path = c.path.clone();
    let group = SharedString::from(format!("name-{prefix}"));
    div()
        .id(SharedString::from(format!("name-{prefix}-{key}")))
        .group(group.clone())
        .relative()
        .flex()
        .items_center()
        .min_w(px(0.))
        .max_w_full()
        // Room on the right for the pencil, which is out of the text's way
        // (see the big clip's title).
        .pl(px(3.))
        .pr(px(text_size + 7.))
        .mx(px(-3.))
        .rounded(px(4.))
        .cursor_text()
        .hover(|s| s.bg(rgba(0xf4f1ec1f)))
        .child(div().min_w(px(0.)).text_size(px(text_size)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(c.display_title()))
        .child(div().absolute().right(px(3.)).top_0().bottom_0().flex().items_center().invisible().group_hover(group, |s| s.visible()).child(icon("pencil", text_size, rgb(SOFT))))
        .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
            // While picking clips (or Ctrl-clicking), the click picks the clip instead.
            if this.select_mode || e.modifiers().control || this.clips_ui.swallow_click {
                return;
            }
            cx.stop_propagation();
            begin_rename(this, path.clone(), spot, window, cx);
        }))
        .into_any_element()
}

/// A muted preview of a clip, playing in its tile while the mouse is on it.
pub struct HoverPreview {
    pub path: PathBuf,
    /// The newest decoded frame, and a count that goes up with each one.
    latest: std::sync::Arc<parking_lot::Mutex<Option<crate::media::Frame>>>,
    seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    shown_seq: u64,
    /// The frame on screen.
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// LUMA_PERF: frames shown since `perf_t`.
    perf_n: u32,
    perf_t: std::time::Instant,
}

impl Drop for HoverPreview {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How long the mouse rests on a tile before its preview starts (so moving
/// across the grid doesn't start a preview on every tile it passes).
const HOVER_DELAY: std::time::Duration = std::time::Duration::from_millis(350);

/// The mouse came onto a tile: after a short pause, play its preview.
fn hover_start(this: &mut AppView, path: PathBuf, cx: &mut Context<AppView>) {
    if this.hover_preview.as_ref().map(|h| h.path == path).unwrap_or(false) {
        return;
    }
    // Replaces any other preview (dropping it stops its decoder).
    this.hover_preview = Some(start_preview(path, 480, HOVER_DELAY, cx));
}

/// A muted, looping preview of a clip, decoded at most `max_w` wide, that
/// starts after `delay` (unless it's dropped first).
fn start_preview(path: PathBuf, max_w: u32, delay: std::time::Duration, cx: &mut Context<AppView>) -> HoverPreview {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let latest = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let seq = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    if perf_log() {
        crate::paths::log(format!("perf preview: start {}", path.display()));
    }
    let preview = HoverPreview { path: path.clone(), latest: latest.clone(), seq: seq.clone(), shown_seq: 0, image: None, stop: stop.clone(), perf_n: 0, perf_t: std::time::Instant::now() };
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // The decoder nudges this loop once per new picture, and the page
        // redraws then (not with every refresh of the monitor). It ends when
        // the decoder stops (the preview was dropped, or the clip can't be read).
        let (wake, woken) = async_channel::bounded::<()>(1);
        {
            let (path, latest, seq, stop) = (path.clone(), latest.clone(), seq.clone(), stop.clone());
            std::thread::spawn(move || preview_decoder(path, max_w, latest, seq, stop, wake));
        }
        while woken.recv().await.is_ok() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
    preview
}

/// LUMA_PERF is set (read once).
fn perf_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUMA_PERF").is_some())
}

/// The big clip plays by itself, muted and looping, while Luma's window is
/// the focused one, nothing is open over the page and it isn't scrolled out
/// of view; it stops otherwise (and starts over when it's back).
fn hero_autoplay(this: &mut AppView, hero: Option<&Clip>, window: &mut Window, cx: &mut Context<AppView>) {
    // The big clip sits 24 px below the top of the page; it's out of view
    // once the page has scrolled past its bottom edge.
    let in_view = -f32::from(this.scroll.handle.offset().y) < 24. + this.hero_h;
    let want = hero
        .filter(|c| this.settings.clips.autoplay_big && !super::perf_mode() && !c.screenshot && in_view && window.is_window_active() && this.popout.is_none() && (this.rename.is_none() || this.clips_ui.rename_spot != RenameSpot::Big))
        .map(|c| c.path.clone());
    if this.hero_preview.as_ref().map(|h| &h.path) == want.as_ref() {
        return;
    }
    hero_stop(this, window);
    if let Some(path) = want {
        this.hero_preview = Some(start_preview(path, 1280, std::time::Duration::from_millis(250), cx));
    }
}

/// Stops the big clip's preview and frees its picture.
pub fn hero_stop(this: &mut AppView, window: &mut Window) {
    if let Some(mut h) = this.hero_preview.take() {
        if let Some(img) = h.image.take() {
            let _ = window.drop_image(img);
        }
    }
}

/// The mouse left the tile: stop its preview and free its picture.
fn hover_stop(this: &mut AppView, window: &mut Window) {
    if let Some(mut h) = this.hover_preview.take() {
        if perf_log() {
            crate::paths::log("perf preview: stop");
        }
        if let Some(img) = h.image.take() {
            let _ = window.drop_image(img);
        }
    }
}

/// Turns the preview's newest decoded frame into the picture on screen, and
/// keeps the page redrawing with the monitor while the preview plays.
fn show_preview_frame(this: &mut AppView, window: &mut Window) {
    if let Some(h) = this.hover_preview.as_mut() {
        advance_preview(h, window);
    }
    if let Some(h) = this.hero_preview.as_mut() {
        advance_preview(h, window);
    }
}

fn advance_preview(h: &mut HoverPreview, window: &mut Window) {
    if h.stop.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let seq = h.seq.load(std::sync::atomic::Ordering::Relaxed);
    if seq == h.shown_seq {
        return;
    }
    h.shown_seq = seq;
    let Some(f) = h.latest.lock().take() else { return };
    // The frame's pixels go straight into the picture (no extra copy).
    let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) else { return };
    let img = std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(buf)]));
    if let Some(old) = h.image.replace(img) {
        let _ = window.drop_image(old);
    }
    if perf_log() {
        h.perf_n += 1;
        if h.perf_t.elapsed() >= std::time::Duration::from_secs(2) {
            crate::paths::log(format!("perf preview: {:.0} frames/s shown", h.perf_n as f64 / h.perf_t.elapsed().as_secs_f64()));
            (h.perf_n, h.perf_t) = (0, std::time::Instant::now());
        }
    }
}

/// Decodes a clip small (fine for a tile) and hands out frames in real time,
/// from the start, looping, until stopped. No sound.
fn preview_decoder(
    path: PathBuf,
    max_w: u32,
    latest: std::sync::Arc<parking_lot::Mutex<Option<crate::media::Frame>>>,
    seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    wake: async_channel::Sender<()>,
) {
    use std::sync::atomic::Ordering;
    let Ok(reader) = crate::media::FrameReader::open_scaled(&path, max_w) else { return };
    // Up to 60 pictures a second, like normal playback.
    let gap = 1.0 / 60.0;
    'replay: while !stop.load(Ordering::Relaxed) {
        if reader.seek(0.0).is_err() {
            return;
        }
        let started = std::time::Instant::now();
        let mut next_show = f64::MIN;
        let mut first: Option<f64> = None;
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            match reader.next_from(next_show) {
                Ok(Some(f)) if f.bgra.is_empty() => {}
                Ok(Some(f)) => {
                    let t0 = *first.get_or_insert(f.time);
                    let due = f.time - t0;
                    let now = started.elapsed().as_secs_f64();
                    if due > now {
                        std::thread::sleep(std::time::Duration::from_secs_f64((due - now).min(0.5)));
                    }
                    // Skip copying frames closer together than `gap` (next_from keeps 0.02 s early).
                    next_show = f.time + gap + 0.02 - 0.005;
                    *latest.lock() = Some(f);
                    seq.fetch_add(1, Ordering::Relaxed);
                    // (Full: a redraw is already on its way, and it takes the newest picture.)
                    let _ = wake.try_send(());
                }
                // The end: start over (unless nothing could be read at all).
                _ if first.is_none() => return,
                _ => continue 'replay,
            }
        }
    }
}
