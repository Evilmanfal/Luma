//! The row over the grid: the games and view menus, storage, and saving a trim.

use super::*;

/// Game filter pills (with counts) and quiet folder actions.
pub(super) fn filters(this: &mut AppView, viewport_h: f32, cx: &mut Context<AppView>) -> AnyElement {
    if this.select_mode {
        return select_bar(this, crate::ui::groups::Bar::Page, cx);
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
    let games_btn = games_pill("games-filter", label, open, lit)
        .on_click(cx.listener(|this, _, window, cx| {
            if !this.games_open && this.just_closed_menu("games") {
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
                this.closed_menu("games");
                cx.notify();
            }))
        } else {
            panel.child(fading_out())
        };
        games = games.child(games_drop(panel, shown, this.games_btn.get(), viewport_h));
    }
    let row = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(games)
        .child(view_dropdown(this, viewport_h, cx));
    let quiet = |id: &'static str, ic: &'static str, label: &'static str| {
        let scenic = has_scenic_bg();
        let fg = if scenic { SOFT } else { MUTED };
        crate::ui::settings_page::press(div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .px(px(10.))
            .rounded(px(8.))
            .when(scenic, |d| d.bg(rgba((PANEL << 8) | 0xb8)).border_1().border_color(rgba((BORDER << 8) | 0xc8)))
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(fg))
            .cursor_pointer()
            .hover(move |s| s.text_color(rgb(TEXT)).bg(rgb(if scenic { PANEL_2 } else { SURFACE })))
            .child(icon(ic, 15., rgb(fg)))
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
            .when(has_scenic_bg(), |d| d.h(px(32.)).rounded(px(8.)).bg(rgba((PANEL << 8) | 0xb8)).border_1().border_color(rgba((BORDER << 8) | 0xc8)))
            .text_size(px(12.))
            .text_color(rgb(if has_scenic_bg() { SOFT } else { MUTED }))
            .child(format!("{} of {} GB", crate::library::human_size(used), st.limit_gb))
            .child(div().w(px(W)).h(px(4.)).rounded(px(2.)).bg(rgb(SURFACE)).child(div().h_full().w(px(W * full)).rounded(px(2.)).bg(rgb(if full >= 0.9 { RED } else { ACCENT }))))
            .tooltip(|_, cx| cx.new(|_| Tip("Past this, the oldest clips go to the Recycle Bin (never favourites)".into())).into())
            .into_any_element(),
    )
}

/// Starts picking clips (Select).
pub(super) fn start_select(this: &mut AppView, cx: &mut Context<AppView>) {
    close_popout(this);
    close_menus(this);
    this.view_open = false;
    this.games_open = false;
    this.select_mode = true;
    this.picked.clear();
    cx.notify();
}

/// How long the panel beside the big clip takes to fold away or come back.
const PANEL_SLIDE_TIME: std::time::Duration = std::time::Duration::from_millis(320);

/// How far out that panel is (0 folded away, 1 out), and whether it's moving.
pub(super) fn panel_slide(out: bool, animate: bool) -> (f32, bool) {
    thread_local! {
        /// Whether it was out, how far out it set off from, and when.
        static STATE: std::cell::Cell<Option<(bool, f32, Option<std::time::Instant>)>> = const { std::cell::Cell::new(None) };
    }
    let end = if out { 1. } else { 0. };
    let (was, from, at) = STATE.get().unwrap_or((out, end, None));
    let t = at.map_or(1., |at| (at.elapsed().as_secs_f32() / PANEL_SLIDE_TIME.as_secs_f32()).min(1.));
    let goal = if was { 1. } else { 0. };
    let now = if t < 1. { from + (goal - from) * (1. - (1. - t).powi(3)) } else { goal };
    if was != out {
        // Turned round halfway: it goes on from where it is.
        STATE.set(Some((out, now, animate.then(std::time::Instant::now))));
        return if animate { (now, true) } else { (end, false) };
    }
    STATE.set(Some((was, from, at)));
    (now, t < 1.)
}

/// Folds the panel with "Recent" beside the big clip away, or back (remembered).
pub(super) fn set_recent_hidden(this: &mut AppView, hidden: bool, cx: &mut Context<AppView>) {
    close_menus(this);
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
pub(in crate::ui) fn menu_fx_note(key: &'static str, open: bool, animate: bool) -> bool {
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
pub(in crate::ui) fn menu_fx(key: &'static str) -> (bool, f32) {
    MENU_FX.with(|m| {
        let (open, at) = m.borrow().get(key).copied().unwrap_or((false, None));
        let t = at.map(|at| (at.elapsed().as_secs_f32() / MENU_FX_TIME.as_secs_f32()).min(1.)).unwrap_or(1.);
        (open, 1. - (1. - t).powi(3))
    })
}

/// A menu `shown` of the way in: faded, and a little above its place.
pub(in crate::ui) fn menu_drop(panel: Stateful<Div>, shown: f32) -> Stateful<Div> {
    panel.opacity(shown).mt(px(-8. * (1. - shown)))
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
            if !this.view_open && this.just_closed_menu("view") {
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
                this.closed_menu("view");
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
        this.groups_ui.bar_shown(crate::ui::groups::Bar::Page);
        return None;
    }
    this.groups_ui.bar_shown(crate::ui::groups::Bar::Floating);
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
            .child(select_bar(this, crate::ui::groups::Bar::Floating, cx))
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
        let e = if crate::ui::settings_page::animating() { 1. - (1. - t).powi(3) } else { 1. };
        if on { e } else { 1. - e }
    })
}

/// True while a chip is still fading (keep drawing).
pub(in crate::ui) fn chips_fading(animate: bool) -> bool {
    animate && CHIP_FX.with(|m| m.borrow().values().any(|(_, at)| at.elapsed() < CHIP_FADE + std::time::Duration::from_millis(20)))
}

/// "All games", one game's name, two names, or "3 games".
pub(in crate::ui) fn games_label(games: &[String]) -> String {
    match games {
        [] => "All games".into(),
        [g] => g.clone(),
        [a, b] => format!("{a}, {b}"),
        _ => format!("{} games", games.len()),
    }
}

// --- The Games filter's parts, shared by the Clips and Medal pages ---

/// The Games button, `lit` of the way from dark to white.
pub(in crate::ui) fn games_pill(id: &'static str, label: String, open: bool, lit: f32) -> Stateful<Div> {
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
        .bg(rgb(mix(SURFACE, TEXT, lit)))
        .border_color(rgb(mix(BORDER, TEXT, lit)))
        .text_color(rgb(mix(TEXT, BG, lit)))
        .when(lit == 0., |d| d.hover(|s| s.bg(rgb(PANEL_2))))
        .child(label)
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(mix(MUTED, BG, lit))))
}

/// Puts the Games dropdown below its button, like Medal; above it when
/// there's no room below.
pub(in crate::ui) fn games_drop(panel: Stateful<Div>, shown: f32, button: Option<gpui::Bounds<Pixels>>, viewport_h: f32) -> Div {
    let room_below = button.map(|b| viewport_h - f32::from(b.origin.y + b.size.height)).unwrap_or(f32::MAX);
    let holder = div().absolute().left_0();
    let holder = if room_below < GAMES_PANEL_H + 16.0 { holder.bottom(px(44.)) } else { holder.top(px(44.)) };
    holder.child(deferred(menu_drop(panel, shown)).with_priority(1))
}

/// Over a menu that's fading out: it can't be clicked any more.
pub(in crate::ui) fn fading_out() -> Div {
    div().absolute().top_0().left_0().size_full().occlude()
}

/// The Games dropdown's box.
pub(in crate::ui) fn games_shell(id: &'static str) -> Stateful<Div> {
    div().id(id).w(px(460.)).p(px(12.)).rounded(px(14.)).bg(rgb(PANEL)).border_1().border_color(rgb(BORDER_2)).shadow_lg().flex().flex_col().gap(px(12.))
}

/// The games in the dropdown, scrolling when there are many.
pub(in crate::ui) fn games_list(id: &'static str, chips: Div) -> Stateful<Div> {
    div().id(id).max_h(px(GAMES_PANEL_H - 74.)).overflow_y_scroll().child(chips)
}

/// A game in the dropdown, with its clip count when it's known.
pub(in crate::ui) fn game_chip(id: SharedString, label: String, n: Option<usize>, on: bool) -> Stateful<Div> {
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
        .bg(rgb(mix(PANEL_2, crate::ui::theme::blend(crate::ui::theme::resolve(PANEL), crate::ui::theme::resolve(ACCENT), 0.12), lit)))
        .when(!on && lit == 0., |d| d.hover(|s| s.bg(rgb(BORDER))))
        .child(label)
        .children(n.map(|n| div().text_color(rgb(MUTED)).font_weight(gpui::FontWeight::MEDIUM).child(n.to_string())))
}

/// Picks or unpicks a game. Its chip (`prefix` and the game's name) starts
/// fading now, so the page keeps drawing until it's done.
pub(in crate::ui) fn toggle_game(games: &mut Vec<String>, game: &str, prefix: &str) {
    let picked = match games.iter().position(|x| x == game) {
        Some(i) => {
            games.remove(i);
            false
        }
        None => {
            games.push(game.to_string());
            true
        }
    };
    CHIP_FX.with(|m| m.borrow_mut().insert(format!("{prefix}{game}"), (picked, std::time::Instant::now())));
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
    let mut chips = div().flex().flex_wrap().gap(px(8.));
    if query.is_empty() || "all games".contains(&query) {
        chips = chips.child(game_chip("gp-all".into(), "All games".into(), Some(total), current.is_empty()).on_click(cx.listener(|this, _, _, cx| {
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
        chips = chips.child(game_chip(SharedString::from(format!("gp-{g}")), g, Some(n), on).on_click(cx.listener(move |this, _, _, cx| {
            // Stays open, so more games can be picked.
            toggle_game(&mut this.filter_games, &g2, "gp-");
            cx.notify();
        })));
    }
    if !any && !query.is_empty() {
        chips = chips.child(muted("No game matches."));
    }
    games_shell("games-panel")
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
        .child(games_list("games-list", chips))
}
