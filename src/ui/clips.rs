//! The Clips page, "Theatre" layout: the newest clip big at the top with its
//! actions, tonight's clips beside it, and game filters with a strip of every
//! clip underneath. An older clip opens in a popout over the page.

use std::path::PathBuf;

use gpui::{anchored, canvas, deferred, div, img, prelude::*, px, AnyElement, Context, Div, Focusable, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, SharedString, Stateful, Window};

use super::icons::icon;
use super::images;
use super::theme::*;
use super::settings_page::mix;
use super::{AppView, Tip};
use crate::library::Clip;
use crate::text_input::TextInput;

mod drag;
mod filters;
mod popout;
mod preview;
mod quick;
mod tags;
use drag::*;
pub use filters::*;
pub use popout::*;
pub use preview::*;
pub use quick::*;
use tags::*;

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

/// A clip's name as the page shows it. One that was never named has a file
/// name for a title ("Marathon 2026-12-21 02-07-20"), which says the game and
/// day over again: that reads "Clip at 2:07 AM" ("Kill at…") instead.
pub fn shown_title(c: &Clip) -> String {
    let name = c.file_name();
    if !c.title.is_empty() || !stamped(&name) {
        return c.display_title();
    }
    // (The name's own time: a copied file's date is when it was copied.)
    let time = &name[name.len() - 8..];
    let hour: u32 = time[..2].parse().unwrap_or(0);
    let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    format!("{} at {h12}:{} {}", tag_of(c).0, &time[3..5], if hour < 12 { "AM" } else { "PM" })
}

/// Whether a file name ends in the date and time Luma gives its own clips.
fn stamped(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 19 && b[b.len() - 19..].iter().zip(b"0000-00-00 00-00-00").all(|(x, p)| if *p == b'0' { x.is_ascii_digit() } else { x == p })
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
        Some(p) => div().size_full().flex().rounded(px(radius)).bg(rgb(0x000000)).child(img(p).size_full().rounded(px(radius)).object_fit(ObjectFit::Contain)).into_any_element(),
        None => div().size_full().rounded(px(radius)).bg(rgb(PANEL_2)).into_any_element(),
    }
}

/// Same as `cover`, rounding only the top two corners so the picture sits flush
/// inside the top of a unified clip card.
fn cover_top(c: &Clip, radius: f32, cx: &mut Context<AppView>) -> AnyElement {
    let pic = match &c.thumb {
        Some(t) => images::small_copy(t, cx),
        None => images::clip_thumb(&c.path, c.screenshot, cx),
    };
    match pic {
        Some(p) => div()
            .size_full()
            .flex()
            .rounded_tl(px(radius))
            .rounded_tr(px(radius))
            .bg(rgb(0x000000))
            .child(img(p).size_full().rounded_tl(px(radius)).rounded_tr(px(radius)).object_fit(ObjectFit::Contain))
            .into_any_element(),
        None => div().size_full().rounded_tl(px(radius)).rounded_tr(px(radius)).bg(rgb(PANEL_2)).into_any_element(),
    }
}

/// The clips the Clips page shows (game filter, favourites, search), in the
/// order picked in the View dropdown.
fn shown_clips<'a>(this: &'a AppView, cx: &gpui::App) -> Vec<&'a Clip> {
    let idx = shown_places(this, cx);
    idx.iter().filter_map(|&i| this.library.clips.get(i)).collect()
}

/// Cached filtered/sorted indices into `library.clips`, invalidated whenever
/// the library version, clip count, query, filters, or sort order changes.
struct ShownCache {
    version: u64,
    clips_len: usize,
    query: String,
    filter_games: Vec<String>,
    favorites_only: bool,
    external_only: bool,
    filter_group: Option<String>,
    sort: Sort,
    indices: std::rc::Rc<Vec<usize>>,
}

/// The same, as places in the library's list: memoized on `ClipsUi` so
/// 60 FPS renders and editor playback don't re-filter/re-sort every frame.
fn shown_places(this: &AppView, cx: &gpui::App) -> std::rc::Rc<Vec<usize>> {
    let query = this.search.read(cx).text().to_lowercase();
    let sort = Sort::of(this);
    let version = this.library.version;
    let clips_len = this.library.clips.len();
    if let Some(c) = this.clips_ui.shown_cache.borrow().as_ref() {
        if c.version == version
            && c.clips_len == clips_len
            && c.query == query
            && c.filter_games == this.filter_games
            && c.favorites_only == this.favorites_only
            && c.external_only == this.external_only
            && c.filter_group == this.filter_group
            && c.sort == sort
        {
            return c.indices.clone();
        }
    }
    let mut list: Vec<(usize, &Clip)> = this
        .library
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| this.filter_games.is_empty() || this.filter_games.contains(&c.game))
        .filter(|(_, c)| !this.favorites_only || c.favorite)
        .filter(|(_, c)| !this.external_only || this.library.is_external(c))
        .filter(|(_, c)| this.filter_group.as_ref().is_none_or(|g| c.groups.contains(g)))
        .filter(|(_, c)| query.is_empty() || c.display_title().to_lowercase().contains(&query) || shown_title(c).to_lowercase().contains(&query) || c.game.to_lowercase().contains(&query))
        .collect();
    match sort {
        Sort::Newest => list.sort_by_key(|(_, c)| std::cmp::Reverse(c.created)),
        Sort::Oldest => list.sort_by_key(|(_, c)| c.created),
        Sort::Largest => list.sort_by_key(|(_, c)| std::cmp::Reverse(c.size_bytes)),
    }
    let indices: std::rc::Rc<Vec<usize>> = std::rc::Rc::new(list.into_iter().map(|(i, _)| i).collect());
    *this.clips_ui.shown_cache.borrow_mut() = Some(ShownCache {
        version,
        clips_len,
        query,
        filter_games: this.filter_games.clone(),
        favorites_only: this.favorites_only,
        external_only: this.external_only,
        filter_group: this.filter_group.clone(),
        sort,
        indices: indices.clone(),
    });
    indices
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
    let shown = shown_places(this, cx);

    // The page's content width, inside its side padding.
    let page_w = (f32::from(viewport.width) - 2. * PAGE_PAD).max(400.);
    let grid = GridShape::fit(page_w, this.settings.clips.large_grid);

    // The big clip gets 48% of the row and its details with "Recent" the
    // rest. It keeps a video's shape, unless that would leave no room for
    // "Recent" (a narrow window) or for the library (a low one).
    let hero_w = (page_w - HERO_GAP) * 0.48;
    let hero_h = (hero_w * 9. / 16.).min((viewport_h - super::HEADER_H) * 0.5).max(HERO_MIN_H);
    this.hero_h = hero_h;

    // "Recent" (the last three days) includes the big clip. The big clip is
    // the one last hovered in "Recent", else the newest (whatever the sort
    // order); other clips open in the popout. The panel "Recent" is in can be
    // folded away, and the big clip then takes its room.
    // Both can be turned off in Settings, leaving just the filters and the grid.
    let show_top = !this.settings.clips.hide_top;
    let show_recent = show_top && !this.settings.clips.hide_recent;
    // How far out the panel is (0 to 1), and whether it's still sliding.
    let (panel, sliding) = panel_slide(show_recent, this.settings.app.animate());
    let recent = if show_recent || (show_top && panel > 0.) { recent_clips(this) } else { Vec::new() };
    let menus_moving = menu_fx_note("games", this.games_open, this.settings.app.animate())
        | menu_fx_note("view", this.view_open, this.settings.app.animate())
        | menu_fx_note("more", this.more_open, this.settings.app.animate())
        | chips_fading(this.settings.app.animate());
    if menus_moving || sliding {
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
            .or_else(|| shown.iter().map(|&i| &this.library.clips[i]).reduce(|a, b| if b.created > a.created { b } else { a }).cloned())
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
                    .flex()
                    .h(px(hero_h))
                    .flex_none()
                    .child(featured(this, newest.as_ref(), 1. - panel, cx).when(newest.is_some(), |d| d.flex_none().flex_basis(px(hero_w + (page_w - hero_w) * (1. - panel)))))
                    // The panel keeps its width while the box around it, with
                    // the gap before it, narrows to nothing (or widens).
                    .children(newest.as_ref().filter(|_| panel > 0.).map(|c| {
                        let side_w = page_w - hero_w;
                        let list = beside(this, c, recent, open.as_deref(), cx);
                        div().flex_none().h_full().w(px(side_w * panel)).overflow_hidden().opacity(panel).child(div().w(px(side_w)).h_full().pl(px(HERO_GAP)).flex().child(list))
                    })),
            )
        })
        .child(filters_row)
        .child(groups_row)
        .child({
            let grid = strip(this, &shown, grid, open.as_deref(), cx);
            super::groups::grid_fade(this, grid)
        })
        .children(drag_overlay(this, window, cx))
        .children(carry_overlay(this, window, cx))
        .children(context_menu)
        .children(group_menu)
        .into_any_element()
}

/// Opens a clip in the popout: from the grid, the Recent list or the big
/// clip alike.
fn open_clip(this: &mut AppView, path: PathBuf, window: &mut Window, cx: &mut Context<AppView>) {
    close_menus(this);
    this.rename = None;
    show_in_popout(this, path, window, cx);
}

/// The newest clip's picture at the top of the page (or what to do while
/// there are no clips). Its details are beside it; with that panel folded
/// away (`alone`, 0 to 1), they're at its foot instead.
fn featured(this: &mut AppView, clip: Option<&Clip>, alone: f32, cx: &mut Context<AppView>) -> Stateful<Div> {
    let base = div().id("featured").flex_1().min_w(px(0.)).h_full().flex().relative().rounded(px(14.)).overflow_hidden().bg(rgb(SURFACE));
    let Some(c) = clip else {
        if !this.library.clips.is_empty() {
            let empty_group = this.filter_group.as_ref().and_then(|g| this.library.group(g)).filter(|g| this.library.group_count(&g.id) == 0).map(|g| g.name.clone());
            let only_group = this.filter_games.is_empty() && !this.favorites_only && !this.external_only && this.search.read(cx).text().is_empty();
            let (heading, hint, show_clear) = if let Some(name) = empty_group.filter(|_| only_group) {
                (format!("No clips in {name}"), "Drag clips onto its chip, or add them from a clip's menu.".to_string(), false)
            } else {
                ("No clips match".to_string(), "Try clearing a filter or searching for something else.".to_string(), true)
            };
            return base
                .flex()
                .flex_col()
                .justify_end()
                .p(px(28.))
                .gap(px(8.))
                .child(div().text_size(px(40.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(heading))
                .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(hint))
                .when(show_clear, |d| {
                    d.child(div().flex().pt(px(6.)).child(button("hero-clear-filters", "Clear filters").on_click(cx.listener(|this, _, _, cx| {
                        this.filter_games.clear();
                        this.favorites_only = false;
                        this.external_only = false;
                        super::groups::clear_filter(this);
                        this.search.update(cx, |i, cx| i.clear(cx));
                        cx.notify();
                    }))))
                });
        }
        let hint = format!(
            "Press {} in a game to save the last {} seconds. Clips go to {}.",
            this.settings.hotkeys.save_clip.label(),
            this.clip_len(),
            if this.settings.app.streamer_mode { "your clips folder".to_string() } else { this.settings.storage.clips_dir.clone() }
        );
        return base
            .flex_col()
            .justify_end()
            .p(px(28.))
            .gap(px(8.))
            .child(div().text_size(px(26.)).font_family(DISPLAY).font_weight(gpui::FontWeight::BOLD).child("No clips yet"))
            .child(div().text_size(px(14.)).text_color(rgb(SOFT)).child(hint));
    };
    let path = c.path.clone();
    let path_r = c.path.clone();
    // A sharp large picture (Medal's own for Medal clips); the small one shows until it's ready.
    let hero_pic = match &c.thumb {
        Some(t) => {
            images::touch(t, cx);
            Some(t.clone())
        }
        None => images::clip_hero(&c.path, c.screenshot, cx).or_else(|| images::clip_thumb(&c.path, c.screenshot, cx)),
    };
    // Playing by itself (muted) over the still picture, once its first frame is in.
    let playing = this.hero_preview.as_ref().filter(|h| h.path == c.path).and_then(|h| h.image.clone());
    let over = (alone > 0.).then(|| {
        let (info, actions) = clip_details(this, c, false, cx);
        let actions = with_more_menu(this, c, actions, cx);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .opacity(alone)
            // Darken the bottom so the text reads on any picture.
            .child(div().absolute().top_0().left_0().size_full().rounded(px(radius::LG)).bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgba(0x00000000), 0.35), gpui::linear_color_stop(rgba(0x000000d9), 1.0))))
            .child(
                div()
                    .absolute()
                    .left(px(space::XL))
                    .bottom(px(space::XL))
                    .w(px(560.))
                    .occlude()
                    .cursor_default()
                    .child(div().flex().child(info))
                    .child(div().flex().mt(px(space::MD)).child(actions)),
            )
            .child(
                div().absolute().top(px(space::MD)).right(px(space::MD)).occlude().child(
                    icon_button("recent-show", "sidebar", 36.)
                        .bg(rgba(0x0a0a0bb0))
                        .tooltip(|_, cx| cx.new(|_| Tip("Show recent clips".into())).into())
                        .on_click(cx.listener(|this, _, _, cx| set_recent_hidden(this, false, cx))),
                ),
            )
    });
    base.cursor_pointer()
        .children(hero_pic.map(|p| img(p).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover)))
        .children(playing.map(|i| div().absolute().top_0().left_0().right_0().bottom_0().flex().child(img(i).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover))))
        // Its length, fading out as the picture grows: the details take that corner.
        .when(!c.screenshot && c.duration > 0.0 && alone < 1., |d| {
            d.child(tile_badge(duration(c.play_length())).absolute().bottom(px(10.)).left(px(10.)).opacity(1. - alone))
        })
        .children(over)
        .on_click(cx.listener(move |this, _, window, cx| open_clip(this, path.clone(), window, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| open_context_menu(this, path_r.clone(), e.position, cx)))
}

/// The big clip's buttons, with the "…" menu under them while it's open.
fn with_more_menu(this: &mut AppView, c: &Clip, actions: Div, cx: &mut Context<AppView>) -> Div {
    // The "…" menu shows on the popout while it's open, else here.
    let (_, mt) = menu_fx("more");
    let more_shown = if this.more_open { mt } else { 1. - mt };
    let menu = (this.popout.is_none() && more_shown > 0.).then(|| {
        let menu = clip_menu(this, c, cx).occlude();
        let menu = if this.more_open { menu } else { menu.relative().child(div().absolute().top_0().left_0().size_full().occlude()) };
        div().absolute().right_0().top(px(44. - 8. * (1. - more_shown))).child(
            deferred(anchored().anchor(gpui::Corner::TopRight).snap_to_window_with_margin(px(8.)).child(menu.opacity(more_shown))).with_priority(1),
        )
    });
    div().relative().child(actions).children(menu)
}

/// Beside the big picture: its details and buttons, and under them "Recent".
/// The button in its corner folds it away.
fn beside(this: &mut AppView, c: &Clip, recent: Vec<Clip>, open: Option<&std::path::Path>, cx: &mut Context<AppView>) -> AnyElement {
    let (info, actions) = clip_details(this, c, false, cx);
    let actions = with_more_menu(this, c, actions, cx);
    div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .p(px(space::LG))
        .rounded(px(radius::LG))
        .bg(rgba((PANEL << 8) | 0xd6))
        .border_1()
        .border_color(rgb(BORDER))
        .relative()
        .child(div().flex_none().flex().pr(px(36.)).child(info))
        .child(div().flex_none().flex().mt(px(space::MD)).child(actions))
        .child(recent_list(this, recent, &c.path.clone(), open, cx))
        .child(
            div()
                .id("recent-hide")
                .absolute()
                .top(px(space::MD))
                .right(px(space::MD))
                .size(px(30.))
                .rounded(px(radius::MD))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL_2)))
                .child(icon("sidebar", 17., rgb(MUTED)))
                .tooltip(|_, cx| cx.new(|_| Tip("Hide recent clips".into())).into())
                .on_click(cx.listener(|this, _, _, cx| set_recent_hidden(this, true, cx))),
        )
        .into_any_element()
}

/// The orange ring around a clip that's open or picked.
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
            let title = shown_title(c);
            // The pencil sits in the row's right padding, out of the text's
            // way: the text is the row's only child, so it's measured
            // against the room there is and the "…" lands where it's cut.
            div()
                .id("big-title")
                .group("big-title")
                .relative()
                .flex()
                .items_center()
                .h(px(34.))
                .min_w(px(0.))
                .max_w_full()
                .pl(px(6.))
                .pr(px(38.))
                .mx(px(-6.))
                .rounded(px(6.))
                .cursor_text()
                .hover(|s| s.bg(rgba(0xf4f1ec1a)))
                .child(div().min_w(px(0.)).text_size(px(24.)).line_height(px(32.)).font_family(DISPLAY).font_weight(gpui::FontWeight::BOLD).truncate().child(title))
                .child(div().absolute().right(px(8.)).top(px(8.)).invisible().group_hover("big-title", |s| s.visible()).child(icon("pencil", 18., rgb(SOFT))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    close_menus(this);
                    begin_rename(this, path.clone(), RenameSpot::Big, window, cx);
                }))
                .into_any_element()
        }
    };

    // The trigger tag only when it says something ("Kill", "Screenshot"…), not a plain "Clip".
    let mut tags = div().flex().flex_none().gap(px(6.)).when(tag != "Clip", |d| d.child(super::kit::badge(tag, hot)));
    if c.favorite {
        tags = tags.child(super::kit::badge("", false).flex().items_center().child(icon("star-filled", 13., rgb(GOLD))));
    }
    if c.medal_id.is_some() {
        tags = tags.child(super::kit::badge("On Medal", false));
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
                .child(icon_button("f-link", "link", 38.).tooltip(|_, cx| cx.new(|_| Tip("Copy Medal share link".into())).into()).on_click(cx.listener(move |this, _, _, cx| {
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
                        .h(px(38.))
                        .px(px(14.))
                        .rounded(px(10.))
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::BOLD)
                        .cursor_pointer()
                        .when(public, |d| d.bg(rgba(0xff5a3c33)).text_color(rgb(TEXT)).border_1().border_color(rgb(ACCENT)))
                        .when(!public, |d| d.bg(rgb(PANEL_2)).text_color(rgb(TEXT)).hover(|s| s.bg(rgb(BORDER))))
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
        _ => labelled("f-up", "upload", "Share").tooltip(|_, cx| cx.new(|_| Tip("Get a Medal share link".into())).into()).on_click(cx.listener({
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
            .h(px(38.))
            .px(px(14.))
            .rounded(px(10.))
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::BOLD)
            .cursor_pointer()
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER_2))
            .hover(|s| s.bg(rgb(BORDER)))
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
        .when(in_popout && !c.screenshot, |d| d.child(super::editor::loop_button("f-loop", 38., this.settings.clips.loop_play, cx)))
        .child(
            primary("f-edit", if c.screenshot { "Open" } else { "Edit" })
                .h(px(38.))
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, _, _, cx| this.open_editor(path.clone(), cx)
                })),
        )
        .child(super::discord_copy::copy_button(this, &path, c.screenshot, in_popout, cx))
        .when(!c.screenshot, |d| d.child(upload_btn))
        .child(icon_button("f-more", "more", 38.).bg(rgba(0xf4f1ec00 | (0x24 + ((0x3a - 0x24) as f32 * more_lit(this)).round() as u32))).on_click(cx.listener(|this, _, _, cx| {
            this.more_open = !this.more_open;
            this.context_menu = None;
            this.confirm_unupload = None;
            cx.notify();
        })));

    let upload_error = upload.and_then(|(_, done, e)| if done { e } else { None });

    let info = div()
        .flex_1()
        .min_w(px(0.))
        // The labels sit beside the name: a line of their own would push
        // "Recent" out of the row.
        .child(div().flex().items_center().gap(px(12.)).child(div().min_w(px(0.)).child(title_el)).child(tags))
        .child(div().mt(px(2.)).text_size(px(13.)).text_color(rgb(SOFT)).truncate().child(meta_line(c)))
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
        .h(px(38.))
        .w(px(W))
        .flex_none()
        .rounded(px(INNER + 1.))
        .overflow_hidden()
        .bg(rgb(PANEL_2))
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

/// How lit the "…" button is (0 closed, 1 with its menu open), fading between.
fn more_lit(this: &AppView) -> f32 {
    let (_, t) = menu_fx("more");
    if this.more_open { t } else { 1. - t }
}

/// The "…" menu above its button, `shown` of the way in: faded, and a little
/// lower than its place. While fading out it can't be clicked.
fn more_holder(menu: Stateful<Div>, open: bool, shown: f32, right: f32) -> Div {
    let menu = if open { menu } else { menu.relative().child(div().absolute().top_0().left_0().size_full().occlude()) };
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
/// many as fit under the big clip's details.
fn recent_clips(this: &AppView) -> Vec<Clip> {
    let fits = (((this.hero_h - DETAILS_H) / RECENT_ROW_H).floor() as usize).min(6);
    let now = crate::paths::unix_now();
    let days = [local_date(now), local_date(now - 86_400), local_date(now - 2 * 86_400)];
    this.library.clips.iter().filter(|c| days.contains(&local_date(c.created))).take(fits).cloned().collect()
}

/// "Recent" beside the big clip, at the foot of the panel; hovering a clip
/// makes it the big one.
fn recent_list(this: &mut AppView, list: Vec<Clip>, hero: &std::path::Path, open: Option<&std::path::Path>, cx: &mut Context<AppView>) -> AnyElement {
    let foot = div().flex_1().min_h(px(0.)).overflow_hidden().flex().flex_col().justify_end();
    // One clip is the big one already.
    if list.len() < 2 {
        return foot.into_any_element();
    }
    let head = div().flex_none().h(px(26.)).mb(px(4.)).flex().items_center().child(caps("Recent"));
    let mut rows = div().flex_none().flex().flex_col();
    for c in list {
        let lit = open == Some(c.path.as_path()) || hero == c.path.as_path();
        let path = c.path.clone();
        let path_r = c.path.clone();
        rows = rows.child(
            div()
                .id(SharedString::from(format!("tn-{}", c.path.display())))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(space::MD))
                .h(px(RECENT_ROW_H))
                .px(px(6.))
                .rounded(px(radius::MD))
                .cursor_pointer()
                .when(lit, |d| d.bg(rgb(PANEL_2)))
                .when(!lit, |d| d.hover(|s| s.bg(rgb(SURFACE))))
                .child(div().flex().w(px(64.)).h(px(36.)).flex_none().child(cover(&c, 5., cx)))
                .child(div().flex_1().flex().min_w(px(0.)).child(rename_label(this, &c, RenameSpot::Recent, 13., cx)))
                .child(div().flex_none().text_size(px(type_scale::SM)).text_color(rgb(MUTED)).child(time_ago(c.created)))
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
    foot.child(head).child(rows).into_any_element()
}

/// The space between the big picture and its details, and the lowest the
/// row gets: the details and two recent clips have to fit.
const HERO_GAP: f32 = 24.;
const HERO_MIN_H: f32 = 306.;
/// About how tall the details, the buttons and "Recent"'s heading are.
const DETAILS_H: f32 = 210.;
const RECENT_ROW_H: f32 = 48.;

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

/// The title and details section at the bottom of a unified clip card.
/// Set heights (not the font's line height), so nothing is cut off and
/// the rename box (26 px) fits cleanly inside the padded card footer.
const TILE_TEXT_H: f32 = 60.;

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

fn strip(this: &mut AppView, shown: &[usize], shape: GridShape, open: Option<&std::path::Path>, cx: &mut Context<AppView>) -> AnyElement {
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
    let month_of = |this: &AppView, i: usize| -> (i32, u32) { let (y, m, _) = local_date(this.library.clips[shown[i]].created); (y, m) };
    let mut items: Vec<Item> = Vec::new();
    let mut i = 0;
    while i < shown.len() {
        let (y, m) = month_of(this, i);
        let mut j = i;
        while j < shown.len() && (!by_date || month_of(this, j) == (y, m)) {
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
        let at = this.clips_ui.focus.as_ref().and_then(|f| shown.iter().position(|&i| &this.library.clips[i].path == f));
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
                    for (k, &i) in shown[r.clone()].iter().enumerate() {
                        cells.push((this.library.clips[i].path.clone(), [gx + k as f32 * (tile_w + GAP), y, tile_w, row_h]));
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
                        .children(month_select(this, month, *n, shown, cx))
                        .child(div().text_size(px(18.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(label.clone()))
                        .child(div().ml(px(10.)).pb(px(2.)).text_size(px(13.)).text_color(rgb(if has_scenic_bg() { SOFT } else { MUTED })).child(if *n == 1 { "1 clip".to_string() } else { format!("{n} clips") }))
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
        let row: Vec<Clip> = shown[range].iter().map(|&i| this.library.clips[i].clone()).collect();
        let mut r = div().flex().gap(px(14.));
        let selecting = this.select_mode;
        for c in &row {
            let ringed = this.clips_ui.ring && this.clips_ui.focus.as_ref() == Some(&c.path);
            let mark = upload_mark(this, c);
            let picked = selecting && this.picked.contains(&c.path);
            let is_sel = if selecting { picked } else { open == Some(c.path.as_path()) };
            let path = c.path.clone();
            let path_r = c.path.clone();
            let id = SharedString::from(format!("st-{}", c.path.display()));
            let fav_star = (!selecting).then(|| tile_star(c, cx));
            let lifted = this.clips_ui.carry.as_ref().is_some_and(|k| k.lifted.is_some() && k.paths.contains(&c.path));
            let path_c = c.path.clone();
            let thumb = div()
                .relative()
                .flex()
                // Pressed here and moved: the clip is carried (to a group chip).
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| carry_down(this, path_c.clone(), e)))
                .w_full()
                .h(px(thumb_h))
                .flex_none()
                .rounded_tl(px(13.))
                .rounded_tr(px(13.))
                .overflow_hidden()
                .bg(rgb(SURFACE))
                .child(cover_top(c, 13., cx))
                // Hovered for a moment: the clip plays here, muted.
                .children(this.hover_preview.as_ref().filter(|h| h.path == c.path).and_then(|h| h.image.clone()).map(|i| {
                    div().absolute().top_0().left_0().right_0().bottom_0().flex().child(img(i).size_full().rounded_tl(px(13.)).rounded_tr(px(13.)).object_fit(ObjectFit::Contain))
                }))
                // Picked: dimmed a little, so the tick and the outline stand out.
                .when(picked, |d| d.child(div().absolute().top_0().left_0().right_0().bottom_0().rounded_tl(px(13.)).rounded_tr(px(13.)).bg(rgba(0xff5a3c22))))
                // Bottom left: the length. Bottom right: on Medal (or uploading).
                .when(!c.screenshot && c.duration > 0.0, |d| d.child(tile_badge(duration(c.play_length())).absolute().left(px(8.)).bottom(px(8.))))
                .children(mark.map(|m| m.absolute().right(px(8.)).bottom(px(8.))))
                .when(selecting, |d| d.child(pick_mark(picked)))
                .children(fav_star);
            let details = div()
                .w_full()
                .h(px(TILE_TEXT_H))
                .flex_none()
                .pt(px(8.))
                .pb(px(8.))
                .px(px(12.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().h(px(26.)).flex_none().flex().items_center().min_w(px(0.)).line_height(px(18.)).child(rename_label(this, c, RenameSpot::Tile, 13., cx)).children(super::groups::dots(this, c)))
                .child(div().h(px(16.)).flex_none().line_height(px(16.)).text_size(px(11.)).text_color(rgb(MUTED)).truncate().child(tile_meta(c)));
            r = r.child(
                div()
                    .id(id)
                    .group("tile")
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(row_h))
                    .rounded(px(14.))
                    .overflow_hidden()
                    .bg(rgba((PANEL << 8) | 0xdc))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .hover(|s| s.bg(rgba((PANEL_2 << 8) | 0xe6)))
                    // Carried away: only a faint copy stays behind.
                    .when(lifted, |d| d.opacity(0.35))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .child(thumb)
                    .child(details)
                    // The outline wraps the whole unified card: picked/open/hero, keyboard ring, or hover.
                    .child(if is_sel {
                        accent_ring(14.)
                    } else if ringed {
                        div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(14.)).border_2().border_color(rgb(TEXT))
                    } else {
                        accent_ring(14.).invisible().group_hover("tile", |s| s.visible())
                    })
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
                                hover_start(this, path.clone(), window, cx);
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
            super::editor::captions::forget(&mut ed, window);
            if let Some(img) = ed.take_image() {
                let _ = window.drop_image(img);
            }
        }
    }
    this.editor_parked.take_if(|r| paths.contains(&r.path));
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
    /// Memoized result of `shown_places`.
    shown_cache: std::cell::RefCell<Option<ShownCache>>,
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
fn month_select(this: &AppView, month: (i32, u32), n: usize, shown: &[usize], cx: &mut Context<AppView>) -> Option<AnyElement> {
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
    let all = n > 0 && shown.iter().map(|&i| &this.library.clips[i]).filter(|c| { let (y, m, _) = local_date(c.created); (y, m) == month }).all(|c| this.picked.contains(&c.path));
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
    let Some(name) = this.library.clips.iter().find(|c| c.path == path).map(shown_title) else { return };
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
    let old = this.library.clips.iter().find(|c| c.path == path).map(shown_title);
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
        .child(div().min_w(px(0.)).text_size(px(text_size)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(shown_title(c)))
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

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn unnamed_clips_read_as_a_time() {
        let clip = |name: &str, title: &str| Clip { path: name.into(), title: title.into(), trigger: "kill".into(), ..Default::default() };
        assert_eq!(shown_title(&clip("Marathon 2026-12-21 02-07-20.mp4", "")), "Kill at 2:07 AM");
        assert_eq!(shown_title(&clip("Marathon 2026-12-21 00-30-00.mp4", "")), "Kill at 12:30 AM");
        assert_eq!(shown_title(&clip("Marathon 2026-12-21 13-40-40.mp4", "")), "Kill at 1:40 PM");
        assert_eq!(shown_title(&clip("Marathon 2026-12-21 13-40-40.mp4", "Best one")), "Best one");
        assert_eq!(shown_title(&clip("My ace é.mp4", "")), "My ace é");
    }
}
