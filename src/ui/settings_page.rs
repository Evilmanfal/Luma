//! Settings, laid out like Medal's: a section list on the left and the
//! section's settings on the right. Only Medal's own settings are here,
//! minus Premium/billing, Medal Cloud, quests, the Discord bot, ads and
//! café/shared-PC modes.

use gpui::{canvas, deferred, div, FontWeight, prelude::*, px, AnyElement, Context, Div, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Window};

use super::theme::*;
use super::AppView;
use crate::settings::{AutoUpload, CaptureMode, Codec, Hotkey, PRESETS};
use crate::text_input::{Changed, Submitted, TextInput};
use gpui::{Animation, AnimationExt};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

// --- Animations (Settings → App → Animations) ---
//
// GPUI has no CSS transitions, so a control "pulses" when it's pressed: its
// key is noted with the time, and while that's recent the next frames draw
// it animated (a switch's knob slides, a picked option grows in, a button
// flashes). Each press gets a new animation id, so pressing again restarts it.

thread_local! {
    static PULSES: RefCell<HashMap<String, (u32, Instant)>> = RefCell::new(HashMap::new());
    static ANIMATE: Cell<bool> = const { Cell::new(true) };
}

// --- Search (the box above the section list) ---
//
// Every setting is found by building each section's page without drawing it,
// with `setting_row`, `line`, `group` and `subhead` noting their labels as
// they go: the list is always the settings as they are, never a copy that
// falls behind. Picking a result opens its section, scrolls to it and
// flashes it.

/// A setting (or a heading) search can find.
#[derive(Clone)]
pub struct Found {
    section: Section,
    label: String,
    hint: String,
    /// The heading it's under ("" at the top of the page).
    group: String,
    /// A heading itself, not a setting.
    heading: bool,
}

thread_local! {
    /// While the pages are built for the list: the section, the heading
    /// being filled, and what's been found.
    static HARVEST: RefCell<Option<(Section, String, Vec<Found>)>> = const { RefCell::new(None) };
    /// Every setting, built when a search starts (dropped when the box empties).
    static INDEX: RefCell<Option<Vec<Found>>> = const { RefCell::new(None) };
    /// The setting just picked from the results: (label, when), to scroll to
    /// and flash it; and whether it's been scrolled to.
    static FIND: RefCell<Option<(String, Instant, bool)>> = const { RefCell::new(None) };
    /// Where the picked setting was drawn (window y), once it has been.
    static FIND_AT: Cell<Option<f32>> = const { Cell::new(None) };
    /// The settings body's scroll position, to bring the picked one into view.
    static BODY_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
}

thread_local! {
    /// While searching, the page shows the top result: (the section that was
    /// open before the search, the result shown now as (section, label)).
    /// Emptying the box without picking goes back to that section.
    static PREVIEW: RefCell<Option<(Section, Option<(Section, String)>)>> = const { RefCell::new(None) };
}

/// The setting shown as the top result while typing, if any.
fn previewed() -> Option<String> {
    PREVIEW.with(|p| p.borrow().as_ref().and_then(|(_, shown)| shown.as_ref().map(|(_, l)| l.clone())))
}

/// How long a picked setting stays lit.
const FIND_FLASH: Duration = Duration::from_millis(1800);

fn note_found(label: &str, hint: &str, heading: bool) {
    HARVEST.with(|h| {
        if let Some((section, group, found)) = h.borrow_mut().as_mut() {
            let label = label.trim();
            if label.is_empty() || found.iter().any(|f| f.label == label) {
                return;
            }
            if heading {
                *group = label.to_string();
            }
            found.push(Found { section: *section, label: label.to_string(), hint: hint.to_string(), group: if heading { String::new() } else { group.clone() }, heading });
        }
    })
}

/// A row or heading labelled `label`: lit up, with its place noted, when
/// it's the one just picked from the search.
fn find_mark(el: Div, label: &str) -> Div {
    let place = || canvas(|b, _, _| FIND_AT.set(Some(f32::from(b.origin.y))), |_, _, _, _| {}).absolute().top_0().left_0().size(px(1.));
    // The top result while typing: lit for as long as it's the top one.
    if previewed().as_deref() == Some(label) {
        let glow = div().absolute().top(px(2.)).bottom(px(2.)).left(px(-12.)).right(px(-12.)).rounded(px(10.)).bg(rgb(ACCENT));
        let glow: AnyElement = if ANIMATE.get() {
            glow.with_animation(SharedString::from(format!("preview-{label}")), anim(200), |d, t| d.opacity(0.16 * ease_out(t))).into_any_element()
        } else {
            glow.opacity(0.16).into_any_element()
        };
        return el.relative().child(glow).child(place());
    }
    let picked = FIND.with(|f| f.borrow().as_ref().filter(|(l, at, _)| l == label && at.elapsed() < FIND_FLASH).map(|(_, at, _)| *at));
    let Some(at) = picked else { return el };
    let glow = div().absolute().top(px(2.)).bottom(px(2.)).left(px(-12.)).right(px(-12.)).rounded(px(10.)).bg(rgb(ACCENT));
    let glow = glow.with_animation(SharedString::from(format!("find-{label}-{:?}", at)), Animation::new(FIND_FLASH), |d, t| d.opacity(0.22 * (1. - t * t)));
    el.relative()
        .child(glow)
        .child(canvas(|b, _, _| FIND_AT.set(Some(f32::from(b.origin.y))), |_, _, _, _| {}).absolute().top_0().left_0().size(px(1.)))
}

/// The page of a section, as `render` draws it (and as search builds it).
fn section_body(this: &mut AppView, sec: Section, wide: bool, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let parts = |first: AnyElement, rest: Vec<(&str, AnyElement)>| {
        let mut d = div().max_w(px(760.)).child(first);
        for (name, el) in rest {
            d = d.child(subhead(name)).child(el);
        }
        d.into_any_element()
    };
    match sec {
        Section::Recorder => recorder(this, wide, cx),
        Section::Hotkeys => parts(hotkeys(this, cx), vec![]),
        Section::Audio => parts(audio(this, cx), vec![]),
        Section::AutoClip => {
            let a = auto_clipping(this, cx);
            let v = voice(this, cx);
            note_found("Voice clipping", "", true);
            parts(a, vec![("Voice clipping", v)])
        }
        Section::Games => parts(game_settings(this, cx), vec![]),
        Section::Storage => parts(storage(this, cx), vec![]),
        Section::ClipsPage => parts(clips_page(this, cx), vec![]),
        Section::Alerts => {
            let o = overlay(this, cx);
            note_found("Sound alerts", "", true);
            parts(o, vec![("Sound alerts", sound_alerts(this, cx))])
        }
        Section::Medal => {
            let a = account(this, cx);
            note_found("Sharing", "", true);
            let u = uploads(this, cx);
            note_found("Medal app on this PC", "", true);
            let m = page("").child(medal_app_group(this, cx)).into_any_element();
            note_found("Notifications", "", true);
            parts(a, vec![("Sharing", u), ("Medal app on this PC", m), ("Notifications", notifications(this, cx))])
        }
        Section::App => {
            let w = windows_settings(this, window, cx);
            note_found(super::whats_new::HISTORY, "", true);
            let notes = super::whats_new::history(this, cx);
            note_found("Troubleshooting", "", true);
            parts(w, vec![(super::whats_new::HISTORY, notes), ("Troubleshooting", advanced(this, cx))])
        }
        Section::Reports => parts(super::report_page::page(this, cx), vec![]),
    }
}

/// Builds the list of every setting (once per search).
fn build_index(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    if INDEX.with(|i| i.borrow().is_some()) {
        return;
    }
    let mut all = Vec::new();
    for (sec, name, _) in SECTIONS {
        HARVEST.with(|h| *h.borrow_mut() = Some((*sec, String::new(), Vec::new())));
        // The section itself is a result too ("Audio" opens Audio).
        note_found(name, "", true);
        let _ = section_body(this, *sec, true, window, cx);
        if let Some((_, _, found)) = HARVEST.with(|h| h.borrow_mut().take()) {
            all.extend(found);
        }
    }
    INDEX.with(|i| *i.borrow_mut() = Some(all));
}

/// The section called `name` ("Clips").
pub fn section_called(name: &str) -> Option<Section> {
    SECTIONS.iter().find(|(_, l, _)| l.eq_ignore_ascii_case(name)).map(|(s, _, _)| *s)
}

fn section_name(sec: Section) -> &'static str {
    SECTIONS.iter().find(|(s, _, _)| *s == sec).map(|(_, l, _)| *l).unwrap_or("")
}

/// How well `f` matches `q` (lowercase), or `None` when a word of it is
/// nowhere in its label, note, heading or section.
fn match_score(f: &Found, q: &str) -> Option<i32> {
    let label = f.label.to_lowercase();
    let hint = f.hint.to_lowercase();
    let place = format!("{} {}", f.group, section_name(f.section)).to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.is_empty() || !words.iter().all(|w| label.contains(w) || hint.contains(w) || place.contains(w)) {
        return None;
    }
    let starts_word = |text: &str, w: &str| text.split(|c: char| !c.is_alphanumeric()).any(|t| t.starts_with(w));
    let mut score = if label == q {
        1000
    } else if label.starts_with(q) {
        700
    } else if starts_word(&label, q) {
        500
    } else if label.contains(q) {
        350
    } else {
        0
    };
    for w in &words {
        score += if starts_word(&label, w) {
            60
        } else if label.contains(w) {
            40
        } else if starts_word(&hint, w) {
            15
        } else if hint.contains(w) {
            10
        } else {
            3
        };
    }
    // Shorter labels are closer matches; headings rank just under their settings.
    score -= (label.len() as i32) / 8;
    if f.heading {
        score -= 5;
    }
    Some(score)
}

/// The best matches for `query`, best first.
fn search_results(query: &str) -> Vec<Found> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(i32, Found)> = INDEX.with(|i| i.borrow().iter().flatten().filter_map(|f| match_score(f, &q).map(|s| (s, f.clone()))).collect());
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    hits.into_iter().take(8).map(|(_, f)| f).collect()
}

/// Opens Settings at `label` in `sec`, scrolled to it and lit for a moment.
pub(super) fn show_setting(this: &mut AppView, sec: Section, label: &str) {
    this.page = super::Page::Settings;
    this.settings_section = sec;
    this.settings_menu = None;
    FIND.with(|x| *x.borrow_mut() = Some((label.to_string(), Instant::now(), false)));
    FIND_AT.set(None);
}

/// Opens the section of `f`, scrolls to it and flashes it.
fn open_found(this: &mut AppView, f: &Found, window: &mut Window, cx: &mut Context<AppView>) {
    this.settings_section = f.section;
    this.settings_menu = None;
    if f.section == Section::Medal {
        this.medal.load_connections(cx);
    }
    // A section's own name just opens it, at the top.
    let whole_section = f.heading && f.label == section_name(f.section);
    FIND.with(|x| *x.borrow_mut() = (!whole_section).then(|| (f.label.clone(), Instant::now(), false)));
    FIND_AT.set(None);
    // Picked: the page stays here when the box empties.
    PREVIEW.with(|p| *p.borrow_mut() = None);
    this.settings_search.update(cx, |i, cx| i.clear(cx));
    window.focus(&this.focus);
    cx.notify();
}

thread_local! {
    /// Enter was pressed in the search box: open the top result on the next draw.
    static OPEN_TOP: Cell<bool> = const { Cell::new(false) };
}

/// Enter in the settings search box: the top result.
pub fn search_submitted() {
    OPEN_TOP.set(true);
}

/// The search box, and while it has text the results in place of the
/// section list (the best one first, marked).
fn search_nav(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> (AnyElement, Option<AnyElement>) {
    let query = this.settings_search.read(cx).text().to_string();
    let boxed = div()
        .px(px(4.))
        .pb(px(14.))
        .child(
            // Like `field`, with the magnifier in front.
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(38.))
                .px(px(12.))
                .rounded(px(10.))
                .bg(rgb(SURFACE))
                .border_1()
                .border_color(rgb(BORDER))
                .child(div().flex_none().child(super::icons::icon("search", 15., rgb(MUTED))))
                .child(div().flex_1().min_w(px(0.)).child(this.settings_search.clone())),
        )
        .into_any_element();
    if query.trim().is_empty() {
        INDEX.with(|i| *i.borrow_mut() = None);
        // Emptied without picking a result: back to where the search began.
        if let Some((before, _)) = PREVIEW.with(|p| p.borrow_mut().take()) {
            this.settings_section = before;
            FIND.with(|f| *f.borrow_mut() = None);
            BODY_SCROLL.with(|h| h.set_offset(gpui::Point::default()));
        }
        return (boxed, None);
    }
    build_index(this, window, cx);
    let results = search_results(&query);
    if OPEN_TOP.replace(false) {
        if let Some(f) = results.first().cloned() {
            open_found(this, &f, window, cx);
            return (boxed, None);
        }
    }
    // The page follows the top result as you type (nothing matching: it stays put).
    let before = PREVIEW.with(|p| p.borrow().as_ref().map(|x| x.0)).unwrap_or(this.settings_section);
    let shown = PREVIEW.with(|p| p.borrow().as_ref().and_then(|x| x.1.clone()));
    if let Some(top) = results.first() {
        let now = Some((top.section, top.label.clone()));
        if now != shown {
            this.settings_section = top.section;
            this.settings_menu = None;
            if top.section == Section::Medal && shown.as_ref().map(|s| s.0) != Some(Section::Medal) {
                this.medal.load_connections(cx);
            }
            let whole_section = top.heading && top.label == section_name(top.section);
            // Scrolled to on the next frames (once drawn); a section's own name shows its top.
            FIND.with(|f| *f.borrow_mut() = (!whole_section).then(|| (top.label.clone(), Instant::now(), false)));
            FIND_AT.set(None);
            if whole_section {
                BODY_SCROLL.with(|h| h.set_offset(gpui::Point::default()));
            }
            PREVIEW.with(|p| *p.borrow_mut() = Some((before, now)));
        }
    } else if shown.is_none() {
        PREVIEW.with(|p| *p.borrow_mut() = Some((before, None)));
    }
    let mut list = div().flex().flex_col().gap(px(2.));
    if results.is_empty() {
        list = list.child(div().px(px(12.)).py(px(8.)).child(muted("No settings match".to_string())));
    }
    for (i, f) in results.into_iter().enumerate() {
        let top = i == 0;
        let place = if f.heading && f.label == section_name(f.section) {
            "Section".to_string()
        } else if f.group.is_empty() || f.group == section_name(f.section) {
            section_name(f.section).to_string()
        } else {
            format!("{} · {}", section_name(f.section), f.group)
        };
        let row = div()
            .id(SharedString::from(format!("find-{i}")))
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .cursor_pointer()
            .when(top, |d| d.bg(rgb(PANEL_2)))
            .hover(|s| s.bg(rgb(SURFACE)))
            .active(|s| s.bg(rgb(BORDER)))
            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(f.label.clone()))
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(place))
            .on_click(cx.listener(move |this, _, window, cx| open_found(this, &f, window, cx)));
        if top {
            list = list.child(div().px(px(12.)).pb(px(4.)).child(caps("TOP RESULT".to_string())));
            list = list.child(row);
            list = list.child(div().h(px(10.)));
        } else {
            list = list.child(row);
        }
    }
    (boxed, Some(list.into_any_element()))
}

fn pulse(key: &str) {
    if !ANIMATE.get() {
        return;
    }
    PULSES.with(|p| {
        let mut p = p.borrow_mut();
        let n = p.get(key).map(|e| e.0 + 1).unwrap_or(0);
        p.insert(key.to_string(), (n, Instant::now()));
    });
}

/// The press number while `key` was pressed in the last moment (so it's drawn animated).
fn pulsing(key: &str) -> Option<u32> {
    if !ANIMATE.get() {
        return None;
    }
    PULSES.with(|p| p.borrow().get(key).filter(|e| e.1.elapsed() < Duration::from_millis(700)).map(|e| e.0))
}

/// Whether animations are on (Settings → App → Animations, and not Performance mode).
pub(super) fn animating() -> bool {
    ANIMATE.get()
}

/// Turns the animations on or off everywhere (Settings → App → Animations).
pub(super) fn set_animate(on: bool) {
    ANIMATE.set(on);
}

/// A button that flashes when clicked and dims while held.
pub(super) fn press(el: gpui::Stateful<Div>, key: &str, radius: f32) -> gpui::Stateful<Div> {
    let k = key.to_string();
    el.relative().active(|s| s.opacity(0.85)).children(flash(key, radius, TEXT)).on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&k))
}

/// A menu or list that drops into place (fades in, sliding down a little).
pub(super) fn drop_in<E: IntoElement + Styled + 'static>(el: E, key: &str) -> AnyElement {
    if !ANIMATE.get() {
        return el.into_any_element();
    }
    el.with_animation(SharedString::from(format!("drop-{key}")), anim(170), |d, t| {
        let e = ease_out(t);
        d.opacity(e).mt(px(-8. * (1. - e)))
    })
    .into_any_element()
}

fn anim(ms: u64) -> Animation {
    Animation::new(Duration::from_millis(ms))
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// A colour between `a` and `b`.
pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (a, b) = (super::theme::resolve(a), super::theme::resolve(b));
    let ch = |s: u32| {
        let (x, y) = ((a >> s) & 0xff, (b >> s) & 0xff);
        ((x as f32 + (y as f32 - x as f32) * t).round() as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// A quick light flash over a pressed control.
fn flash(key: &str, radius: f32, color: u32) -> Option<AnyElement> {
    pulsing(key).map(|n| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .rounded(px(radius))
            .bg(rgb(color))
            .with_animation(SharedString::from(format!("flash-{key}-{n}")), anim(340), |d, t| d.opacity(0.3 * (1. - ease_out(t))))
            .into_any_element()
    })
}

/// Settings' buttons: the theme's, with a press flash (and a darker look while held).
pub(super) fn button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    super::theme::button(id, label).relative().active(|s| s.opacity(0.8)).children(flash(&key, 10., TEXT)).on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&key))
}

pub(super) fn primary(id: impl Into<SharedString>, label: impl Into<SharedString>) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    super::theme::primary(id, label).relative().active(|s| s.opacity(0.85)).children(flash(&key, 10., TEXT)).on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&key))
}

fn danger(id: impl Into<SharedString>, label: impl Into<SharedString>) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    super::theme::danger(id, label).relative().active(|s| s.opacity(0.8)).children(flash(&key, 10., RED)).on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&key))
}

fn chip(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    super::theme::chip(id, label, on).relative().active(|s| s.opacity(0.8)).children(flash(&key, 999., if on { ACCENT } else { TEXT })).on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&key))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Recorder,
    Audio,
    Hotkeys,
    AutoClip,
    Games,
    Storage,
    ClipsPage,
    Alerts,
    Medal,
    App,
    Reports,
}

/// The sidebar: each section, and the small label above the first of each group.
const SECTIONS: &[(Section, &str, &str)] = &[
    (Section::Recorder, "Recording", "Capture"),
    (Section::Audio, "Audio", ""),
    (Section::Hotkeys, "Hotkeys", ""),
    (Section::AutoClip, "Auto-clip", "Clipping"),
    (Section::Games, "Games", ""),
    (Section::Storage, "Storage", "Library"),
    (Section::ClipsPage, "Clips", ""),
    (Section::Alerts, "Alerts and overlay", "General"),
    (Section::Medal, "Medal", ""),
    (Section::App, "App", ""),
    (Section::Reports, "Bug Reports & Logs", ""),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HotkeyField {
    SaveClip,
    Bookmark,
    Screenshot,
    ToggleSession,
    ToggleRecording,
    Teach,
    PushToTalk,
}

/// A part of a settings page (its title is the section's, shown above).
fn page(hint: &str) -> Div {
    div().flex().flex_col().gap(px(4.)).when(!hint.is_empty(), |d| d.child(div().pb(px(10.)).child(muted(hint.to_string()))))
}

/// A heading between the parts of a page that holds more than one.
fn subhead(text: &str) -> Div {
    find_mark(div().pt(px(20.)).pb(px(10.)).child(section(text.to_string())), text)
}

pub(super) fn group(name: &str) -> Div {
    note_found(name, "", true);
    div().flex().flex_col().mb(px(28.)).when(!name.is_empty(), |d| d.child(find_mark(div().pb(px(12.)).child(section(name.to_string())), name)))
}

/// A settings line like the Recording tab's: label (and a short note under
/// it) on the left, the control on the right, a rule above. Shadows the
/// theme's card-style row.
pub(super) fn setting_row(label: impl Into<SharedString>, hint: &str) -> Div {
    let label: SharedString = label.into();
    note_found(&label, hint, false);
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .py(px(14.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            div()
                .flex_1()
                .min_w(px(200.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(label.clone()))
                .when(!hint.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(hint.to_string()))),
        );
    find_mark(row, &label)
}

/// A note inside a group, on its own line like the others.
fn note(text: impl Into<SharedString>) -> Div {
    div().py(px(12.)).border_t_1().border_color(rgb(LINE)).text_size(px(13.)).text_color(rgb(MUTED)).child(text.into())
}

/// A summary card for the right-hand column, like Recording's "What this means".
fn side_card(label: &str, big: impl Into<SharedString>, sub: impl Into<SharedString>, rows: Vec<(String, String)>) -> Div {
    let mut list = div().flex().flex_col().gap(px(10.));
    for (k, v) in rows {
        list = list.child(
            div()
                .flex()
                .justify_between()
                .gap(px(12.))
                .text_size(px(13.))
                .child(div().text_color(rgb(MUTED)).child(k))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_right().child(v)),
        );
    }
    let sub: SharedString = sub.into();
    div()
        .flex_none()
        .w(px(300.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(20.))
        .rounded(px(16.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .child(caps(label.to_uppercase()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(32.)).font_weight(FontWeight::EXTRA_BOLD).child(big.into()))
                .when(!sub.is_empty(), |d| d.child(muted(sub))),
        )
        .child(list)
}

fn on_off(b: bool) -> String {
    if b { "On".into() } else { "Off".into() }
}

/// A row of chips; `pick` gets the chosen value.
fn choices<T: Copy + PartialEq + 'static>(id: &str, current: T, options: &[(&str, T)], cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, T) + Clone + 'static) -> Div {
    let mut row = slide_box(id, &picked_key(id, current, options));
    for (label, value) in options {
        let v = *value;
        let pick = pick.clone();
        row = row.child(seg(SharedString::from(format!("{id}-{label}")), label.to_string(), current == v).on_click(cx.listener(move |this, _, _, cx| {
            pick(this, v);
            this.save_settings(cx);
        })));
    }
    row
}

/// What a typed custom value may be.
#[derive(Clone, Copy)]
struct CustomRange {
    min: u32,
    max: u32,
    /// Shown after the box ("seconds", "fps"...).
    unit: &'static str,
    /// How the chosen value reads on the Custom chip.
    show: fn(u32) -> String,
}

/// Preset chips plus "Custom": click it to type any value (Enter or
/// clicking away keeps it, Esc cancels).
fn choices_custom(this: &AppView, id: &'static str, current: u32, options: &[(&str, u32)], range: CustomRange, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, u32) + Clone + 'static) -> Div {
    let mut row = choices(id, current, options, cx, pick.clone()).items_center();
    let is_custom = !options.iter().any(|(_, v)| *v == current);
    let editing = this.custom_edit.as_ref().filter(|(k, _)| k == id).map(|(_, i)| i.clone());
    match editing {
        Some(input) => row = row.child(custom_seg(id, input, range, cx, pick.clone())),
        None => {
            let label = if is_custom { format!("Custom · {}", (range.show)(current)) } else { "Custom".to_string() };
            row = row.child(seg(SharedString::from(format!("{id}-custom")), label, is_custom).on_click(cx.listener(move |this, _, window, cx| start_custom(this, id, range, pick.clone(), window, cx))));
        }
    }
    row
}

/// Opens the box for typing a custom value.
fn start_custom(this: &mut AppView, id: &'static str, range: CustomRange, pick: impl Fn(&mut AppView, u32) + Clone + 'static, window: &mut Window, cx: &mut Context<AppView>) {
    // Empty, with the current value as the faint placeholder: what you type
    // replaces it, even after clicking into the box.
    let now = (range.show)(this_value(this, id));
    let input = cx.new(|cx| TextInput::new(cx, &now, ""));
    input.read(cx).focus_handle(cx).focus(window);
    cx.subscribe_in(&input, window, move |this, _, _: &Submitted, window, cx| commit_custom(this, id, range, &pick, window, cx)).detach();
    this.custom_edit = Some((id.to_string(), input));
    cx.notify();
}

/// The Custom option while its value is being typed: a box in its place in
/// the segmented control, outlined in orange. Enter or a click elsewhere keeps it.
fn custom_seg(id: &'static str, input: gpui::Entity<TextInput>, range: CustomRange, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, u32) + 'static) -> AnyElement {
    let el = div()
        .id(SharedString::from(format!("{id}-custom-edit")))
        .flex_1()
        .flex()
        .items_center()
        .h(px(36.))
        .px(px(10.))
        .rounded(px(8.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_color(rgb(ACCENT))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_text()
        .child(div().flex_1().min_w(px(50.)).child(input))
        .on_mouse_down_out(cx.listener(move |this, _, window, cx| commit_custom(this, id, range, &pick, window, cx)));
    if ANIMATE.get() {
        el.with_animation(SharedString::from(format!("{id}-custom-in")), anim(200), |d, t| d.opacity(0.3 + 0.7 * ease_out(t))).into_any_element()
    } else {
        el.into_any_element()
    }
}

/// The box for a custom value while it's being typed.
#[allow(dead_code)]
fn custom_box(id: &'static str, input: gpui::Entity<TextInput>, range: CustomRange, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, u32) + 'static) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{id}-custom-edit")))
        .flex()
        .items_center()
        .gap(px(6.))
        .child(field(input).w(px(86.)).h(px(32.)).border_color(rgb(ACCENT)))
        .child(muted(range.unit))
        .on_mouse_down_out(cx.listener(move |this, _, window, cx| commit_custom(this, id, range, &pick, window, cx)))
}

/// The current value of a setting that has a Custom box.
fn this_value(this: &AppView, id: &str) -> u32 {
    let r = &this.settings.recording;
    match id {
        "len" => r.clip_seconds,
        "fps" => r.fps,
        "br" => r.bitrate_mbps,
        _ => 0,
    }
}

fn commit_custom(this: &mut AppView, id: &str, range: CustomRange, pick: &impl Fn(&mut AppView, u32), window: &mut Window, cx: &mut Context<AppView>) {
    let Some((key, input)) = this.custom_edit.take() else { return };
    if key != id {
        this.custom_edit = Some((key, input));
        return;
    }
    let text = input.read(cx).text().trim().to_ascii_lowercase();
    // Clip lengths may be typed as "90", "2:30" or "3m".
    let parsed = if let Some((m, s)) = text.split_once(':') {
        m.trim().parse::<u32>().ok().zip(s.trim().parse::<u32>().ok()).map(|(m, s)| m * 60 + s)
    } else if let Some(m) = text.strip_suffix("min").or_else(|| text.strip_suffix('m')) {
        m.trim().parse::<f32>().ok().map(|m| (m * 60.0).round() as u32)
    } else {
        text.trim_end_matches(|c: char| c.is_alphabetic() || c == ' ').parse::<f32>().ok().map(|v| v.round() as u32)
    };
    if let Some(v) = parsed {
        pick(this, v.clamp(range.min, range.max));
        this.save_settings(cx);
    }
    this.focus.focus(window);
    cx.notify();
}

/// A switch bound to a setting.
pub(super) fn switch(id: &str, label: &str, hint: &str, on: bool, cx: &mut Context<AppView>, flip: impl Fn(&mut AppView) + 'static) -> impl IntoElement {
    let key = id.to_string();
    setting_row(label.to_string(), hint).child(knob_for(id, on)).id(SharedString::from(id.to_string())).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
        // (On the line between two rows, both would get it.)
        cx.stop_propagation();
        pulse(&key);
        flip(this);
        this.save_settings(cx);
    }))
}

impl AppView {
    fn start_rebind(&mut self, field: HotkeyField, cx: &mut Context<Self>) {
        self.rebinding = Some(field);
        let rx = self.hotkeys.capture_next();
        cx.spawn(async move |this, cx| {
            if let Ok(key) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    // Escape clears the hotkey.
                    let key = if key.vk == 0x1B { Hotkey::NONE } else { key };
                    let h = &mut this.settings.hotkeys;
                    match field {
                        HotkeyField::SaveClip => h.save_clip = key,
                        HotkeyField::Bookmark => h.bookmark = key,
                        HotkeyField::Screenshot => h.screenshot = key,
                        HotkeyField::ToggleSession => h.toggle_session = key,
                        HotkeyField::ToggleRecording => h.toggle_recording = key,
                        HotkeyField::Teach => h.teach = key,
                        HotkeyField::PushToTalk => {
                            this.settings.audio.push_to_talk_vk = key.vk;
                            this.settings.audio.push_to_talk = key.vk != 0;
                        }
                    }
                    this.rebinding = None;
                    this.save_settings(cx);
                });
            }
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn hotkey_row(this: &AppView, label: &str, hint: &str, field: HotkeyField, key: Hotkey, cx: &mut Context<AppView>) -> Div {
    let waiting = this.rebinding == Some(field);
    setting_row(label.to_string(), hint).child(
        div().flex().items_center().gap(px(12.)).child(if waiting {
            let prompt = div().text_size(px(13.)).text_color(rgb(ACCENT)).child("Press a key… (Esc clears)");
            if ANIMATE.get() {
                prompt.with_animation(SharedString::from(format!("hk-wait-{field:?}")), Animation::new(Duration::from_millis(1200)).repeat(), |d, t| d.opacity(0.55 + 0.45 * (t * std::f32::consts::TAU).cos().abs())).into_any_element()
            } else {
                prompt.into_any_element()
            }
        } else {
            keycaps(key).into_any_element()
        }).child(
            button(SharedString::from(format!("hk-{field:?}")), if waiting { "Cancel" } else { "Change" })
                .on_click(cx.listener(move |this, _, _, cx| this.start_rebind(field, cx))),
        ),
    )
}

fn level_bar(v: u32) -> Div {
    div().w(px(110.)).h(px(6.)).rounded(px(3.)).bg(rgb(PANEL_2)).child(div().h_full().rounded(px(3.)).bg(rgb(ACCENT)).w(px(110.0 * (v as f32 / 1000.0).min(1.0))))
}

/// Below this window width the right-hand summary column is dropped, so the
/// settings themselves keep room (about 560 px) instead of getting squeezed.
const SIDE_MIN_WINDOW_W: f32 = 1200.;

pub fn render(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    ANIMATE.set(this.settings.app.animate());
    // (Searching builds every page once; what that leaves behind is cleared here.)
    let (search_box, results) = search_nav(this, window, cx);
    SLID.with(|s| s.borrow_mut().clear());
    let current = this.settings_section;
    // The section list stays put; it only scrolls by itself in a window too short for it.
    let mut nav = div().id("settings-nav").w(px(220.)).flex_none().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(2.)).py(px(24.)).pr(px(14.)).border_r_1().border_color(rgb(LINE)).child(search_box);
    let searching = results.is_some();
    nav = nav.children(results);
    for (sec, label, group_label) in SECTIONS.iter().filter(|_| !searching) {
        let sec = *sec;
        let active = current == sec;
        if !group_label.is_empty() {
            let first = SECTIONS.first().map(|s| s.0) == Some(sec);
            nav = nav.child(div().px(px(12.)).pt(px(if first { 0. } else { 14. })).pb(px(4.)).child(caps(group_label.to_uppercase())));
        }
        let item =
            div()
                .id(SharedString::from(format!("sec-{sec:?}")))
                .flex()
                .items_center()
                .h(px(38.))
                .px(px(12.))
                .rounded(px(10.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(active, |d| d.bg(rgb(PANEL_2)).text_color(rgb(TEXT)))
                .when(!active, |d| d.text_color(rgb(SOFT)).hover(|s| s.bg(rgb(SURFACE))))
                .child(label.to_string())
                .active(|s| s.bg(rgb(BORDER)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_section = sec;
                    this.settings_menu = None;
                    if sec == Section::Medal {
                        this.medal.load_connections(cx);
                    }
                    cx.notify();
                }));
        nav = nav.child(if active && ANIMATE.get() {
            item.with_animation(SharedString::from(format!("sec-on-{sec:?}")), anim(240), |d, t| d.bg(rgb(mix(BG, PANEL_2, ease_out(t))))).into_any_element()
        } else {
            item.into_any_element()
        });
    }
    let title_text = section_name(current);
    let wide = f32::from(window.viewport_size().width) >= SIDE_MIN_WINDOW_W;
    let side = if wide { side_for(this, current) } else { None };
    let body = section_body(this, current, wide, window, cx);
    // A setting picked from the search: once it's been drawn, scroll it to a
    // little below the top of the page (and keep drawing while it's lit).
    let finding = FIND.with(|f| f.borrow().as_ref().map(|(_, at, done)| (at.elapsed() < FIND_FLASH, *done)));
    if let Some((lit, done)) = finding {
        if !done {
            if let Some(y) = FIND_AT.get() {
                let handle = BODY_SCROLL.with(|h| h.clone());
                let top = f32::from(handle.bounds().origin.y);
                let mut off = handle.offset();
                off.y = (off.y - px(y - top - 90.)).min(px(0.));
                handle.set_offset(off);
                FIND.with(|f| if let Some(x) = f.borrow_mut().as_mut() { x.2 = true });
            }
        }
        if lit {
            window.request_animation_frame();
        } else {
            FIND.with(|f| *f.borrow_mut() = None);
        }
    }
    div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .px(px(28.))
        .child(nav)
        .child(
            // An id per section, so each one opens at its top.
            div()
                .id(SharedString::from(format!("settings-body-{current:?}")))
                .track_scroll(&BODY_SCROLL.with(|h| h.clone()))
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .overflow_y_scroll()
                .pl(px(40.))
                .py(px(24.))
                .child(div().pb(px(24.)).text_size(px(30.)).font_weight(FontWeight::EXTRA_BOLD).child(title_text.to_string()))
                .child({
                    let content = match side {
                        Some(side) => div().flex().items_start().gap(px(40.)).child(div().flex_1().min_w(px(0.)).max_w(px(760.)).child(body)).child(side),
                        None => div().child(body),
                    };
                    if ANIMATE.get() {
                        content
                            .with_animation(SharedString::from(format!("sec-in-{current:?}")), anim(260), |d, t| {
                                let e = ease_out(t);
                                d.opacity(e).mt(px(12. * (1. - e)))
                            })
                            .into_any_element()
                    } else {
                        content.into_any_element()
                    }
                })
                .child(div().flex_none().h(px(24.))),
        )
        .into_any_element()
}

/// The summary card beside a tab (Recording draws its own).
fn side_for(this: &AppView, sec: Section) -> Option<Div> {
    let s = &this.settings;
    Some(match sec {
        Section::Recorder | Section::Reports => return None,
        Section::Audio => {
            let a = &s.audio;
            let tracks = if a.separate_tracks && a.microphone && a.system_audio { 2 } else if a.system_audio || a.microphone { 1 } else { 0 };
            side_card(
                "What gets recorded",
                match tracks { 0 => "No sound".to_string(), 1 => "1 track".to_string(), n => format!("{n} tracks") },
                if tracks == 2 { "game and mic, each on its own" } else if tracks == 1 { "everything mixed together" } else { "clips will be silent" },
                vec![
                    ("Game & system".into(), if !a.system_audio { "Off".into() } else if a.game_audio_only { "Game only".into() } else { "On".into() }),
                    ("Microphone".into(), if !a.microphone { "Off".into() } else if a.push_to_talk { "Push to talk".into() } else { "On".into() }),
                    ("Noise suppression".into(), on_off(a.noise_suppression)),
                    ("Noise gate".into(), if a.noise_gate { format!("{} dB", a.noise_gate_db as i32) } else { "Off".into() }),
                ],
            )
        }
        Section::Hotkeys => {
            let h = &s.hotkeys;
            let set = [h.save_clip, h.bookmark, h.screenshot, h.toggle_session, h.toggle_recording, h.teach].iter().filter(|k| k.vk != 0).count();
            side_card("Your keys", format!("{set} of 6"), "hotkeys set", vec![("Save clip".into(), h.save_clip.label()), ("Saves the last".into(), clip_len_label(this.clip_len())), ("Push to talk".into(), if s.audio.push_to_talk { "On".into() } else { "Off".into() })])
        }
        Section::AutoClip => {
            let ac = &s.autoclip;
            let mut what: Vec<&str> = Vec::new();
            for (on, n) in [(ac.kills, "kills"), (ac.deaths, "deaths"), (ac.assists, "assists"), (ac.round_wins, "round wins"), (ac.objectives, "objectives")] {
                if on {
                    what.push(n);
                }
            }
            let game = this.game.as_ref().map(|g| g.name.clone());
            side_card(
                "What gets clipped",
                if ac.enabled { format!("{}s", ac.before_secs + ac.after_secs) } else { "Off".into() },
                if ac.enabled { format!("{}s before, {}s after each moment", ac.before_secs, ac.after_secs) } else { "auto-clipping is turned off".into() },
                vec![
                    ("Moments".into(), if what.is_empty() { "None".into() } else { what.join(", ") }),
                    ("Read from the screen".into(), on_off(ac.screen_detection)),
                    ("Voice clipping".into(), on_off(s.voice.enabled)),
                    (game.clone().unwrap_or_else(|| "Current game".into()), match &game {
                        Some(g) => format!("{} examples", crate::events::vision::template_count(g)),
                        None => "No game open".into(),
                    }),
                ],
            )
        }
        Section::Games => {
            let names = games_listed(this);
            let rec = names.iter().filter(|n| s.game(n).record).count();
            let ac = names.iter().filter(|n| s.game(n).autoclip).count();
            side_card("Your games", names.len().to_string(), if names.len() == 1 { "game on this PC" } else { "games on this PC" }, vec![
                ("Recorded".into(), rec.to_string()),
                ("Auto-clipped".into(), ac.to_string()),
                ("Added by you".into(), s.custom_games.len().to_string()),
                ("Unknown games".into(), if s.recording.record_unknown_games { "Recorded".into() } else { "Skipped".into() }),
            ])
        }
        Section::Storage => {
            let st = &s.storage;
            let free = crate::system::free_space(&st.clips_dir).map(crate::library::human_size).unwrap_or_else(|| "?".into());
            side_card("Your clips", crate::library::human_size(this.library.total_bytes()), format!("{} clips", this.library.clips.len()), vec![
                ("Free on this drive".into(), free),
                ("Limit".into(), if st.limit_gb == 0 { "None".into() } else { format!("{} GB", st.limit_gb) }),
                ("Free up space".into(), if st.auto_delete { "Automatically".into() } else { "Off".into() }),
            ])
        }
        Section::ClipsPage => {
            let c = &s.clips;
            side_card("Clips page", if c.hide_top { "Grid only".to_string() } else { "Big clip".to_string() }, "at the top of the page", vec![
                ("Big clip plays".into(), on_off(c.autoplay_big)),
                ("Play on hover".into(), on_off(c.autoplay_hover)),
                ("Sort".into(), match c.sort.as_str() { "oldest" => "Oldest first".into(), "largest" => "Largest first".into(), _ => "Newest first".into() }),
            ])
        }
        Section::Alerts => {
            let ov = &s.overlay;
            side_card("Notices", if ov.window_overlay { ov.corner.replace('-', " ") } else { "Off".into() }, "where clip notices show", vec![
                ("Sounds".into(), if s.sounds.enabled { format!("{}%", s.sounds.volume) } else { "Off".into() }),
                ("Keys in clips".into(), on_off(ov.input_overlay)),
                ("In-game overlay".into(), on_off(ov.injected_overlay)),
            ])
        }
        Section::Medal => {
            let u = &s.upload;
            let name = this.medal.user.as_ref().map(|u| if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() });
            let shown = if s.app.streamer_mode && name.is_some() { "Signed in".to_string() } else { name.unwrap_or_else(|| "Not signed in".into()) };
            side_card("Medal", shown, if this.medal.signed_in() { "your Medal account" } else { "sign in on the Medal page" }, vec![
                ("Share links".into(), match u.auto_upload { AutoUpload::Off => "When I ask".into(), AutoUpload::All => "Every clip".into(), AutoUpload::AutoClipsOnly => "Auto-clips".into() }),
                ("New links are".into(), match u.privacy.as_str() { "public" => "On profile".into(), "private" => "Private".into(), _ => "Link only".into() }),
                ("Clips shared with Medal app".into(), on_off(s.storage.add_to_medal)),
            ])
        }
        Section::App => {
            let a = &s.app;
            side_card("This copy", format!("v{}", env!("CARGO_PKG_VERSION")), "Luma", vec![
                ("Updates".into(), if a.auto_update { "Automatic".into() } else { "Manual".into() }),
                ("Starts with Windows".into(), on_off(a.launch_automatically)),
                ("Streamer mode".into(), on_off(a.streamer_mode)),
                ("Administrator".into(), if crate::system::is_elevated() { "Yes".into() } else { "No".into() }),
            ])
        }
    })
}

/// One option in a segmented control.
fn seg(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    let slid = on && SLID.with(|s| s.borrow().contains(&key));
    let k2 = key.clone();
    div()
        .id(id)
        .relative()
        // Its place, for the sliding highlight.
        .child(canvas(move |b, _, _| SEG_RECTS.with(|r| { r.borrow_mut().insert(k2, (f32::from(b.origin.x), f32::from(b.size.width))); }), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px(px(12.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(on && !slid, |d| d.bg(rgb(TEXT)))
        .when(on, |d| d.text_color(rgb(ON_ACCENT)))
        .when(!on, |d| d.text_color(rgb(SOFT)).hover(|s| s.bg(rgb(PANEL_2))).active(|s| s.bg(rgb(BORDER))))
        .child(div().relative().child(label.into()))
}

#[allow(dead_code)]
fn seg_box() -> Div {
    div().flex().gap(px(4.)).p(px(4.)).rounded(px(12.)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER))
}

// --- The sliding highlight of segmented controls ---
//
// Each option notes where it was drawn (SEG_RECTS) and each control where it
// is (BOX_X). The control draws one white box behind its options at the
// picked one; when the pick changes, that box slides from the old option to
// the new one. Until the places are known (the first frame), the picked
// option paints its own white background instead.

thread_local! {
    static SEG_RECTS: RefCell<HashMap<String, (f32, f32)>> = RefCell::new(HashMap::new());
    static BOX_X: RefCell<HashMap<String, f32>> = RefCell::new(HashMap::new());
    /// Per control: the picked option, its slide number, where the slide started and where it ends.
    static SLIDES: RefCell<HashMap<String, (String, u32, (f32, f32), (f32, f32))>> = RefCell::new(HashMap::new());
    /// Options whose highlight a control is drawing this frame.
    static SLID: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
}

/// The key of the picked option ("{id}-{label}"), or the control's Custom option.
fn picked_key<T: PartialEq>(id: &str, current: T, options: &[(&str, T)]) -> String {
    options.iter().find(|(_, v)| *v == current).map(|(l, _)| format!("{id}-{l}")).unwrap_or_else(|| format!("{id}-custom"))
}

/// A segmented control's box with the sliding white highlight behind `picked`.
fn slide_box(id: &str, picked: &str) -> Div {
    let box_key = id.to_string();
    let bk = box_key.clone();
    let mut d = div()
        .relative()
        .flex()
        .gap(px(4.))
        .p(px(4.))
        .rounded(px(12.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .child(canvas(move |b, _, _| BOX_X.with(|r| { r.borrow_mut().insert(bk, f32::from(b.origin.x)); }), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
    let bx = BOX_X.with(|r| r.borrow().get(&box_key).copied());
    let seg = SEG_RECTS.with(|r| r.borrow().get(picked).copied());
    let (Some(bx), Some((sx, sw))) = (bx, seg) else { return d };
    // The box's own 1 px border: positions inside are from its padding edge.
    let target = (sx - bx - 1., sw);
    let (n, from) = SLIDES.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.entry(box_key.clone()).or_insert_with(|| (picked.to_string(), 0, target, target));
        if e.0 != picked {
            // Picked another option: slide from where the highlight was.
            *e = (picked.to_string(), e.1 + 1, e.3, target);
        } else {
            e.3 = target;
        }
        (e.1, e.2)
    });
    SLID.with(|s| s.borrow_mut().insert(picked.to_string()));
    let hl = div().absolute().top(px(4.)).bottom(px(4.)).rounded(px(8.)).bg(rgb(TEXT));
    let moving = n > 0 && ANIMATE.get() && from != target;
    d = if moving {
        d.child(hl.with_animation(SharedString::from(format!("slide-{box_key}-{n}")), anim(260), move |h, t| {
            let e = ease_out(t);
            h.left(px(from.0 + (target.0 - from.0) * e)).w(px(from.1 + (target.1 - from.1) * e))
        }))
    } else {
        d.child(hl.left(px(target.0)).w(px(target.1)))
    };
    d
}

/// A segmented control; `pick` gets the chosen value.
fn segmented<T: Copy + PartialEq + 'static>(id: &str, current: T, options: &[(&str, T)], cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, T) + Clone + 'static) -> Div {
    let mut row = slide_box(id, &picked_key(id, current, options));
    for (label, value) in options {
        let v = *value;
        let pick = pick.clone();
        row = row.child(seg(SharedString::from(format!("{id}-{label}")), label.to_string(), current == v).on_click(cx.listener(move |this, _, _, cx| {
            pick(this, v);
            this.save_settings(cx);
        })));
    }
    row
}

/// An on/off switch whose knob slides across when `key` was just pressed.
fn knob_for(key: &str, on: bool) -> Div {
    let (track, dot) = if on { (ACCENT, ON_ACCENT) } else { (BORDER_2, MUTED) };
    let (was_track, was_dot) = if on { (BORDER_2, MUTED) } else { (ACCENT, ON_ACCENT) };
    let (from, to) = if on { (3., 19.) } else { (19., 3.) };
    let base = div().relative().w(px(38.)).h(px(22.)).flex_none().rounded(px(999.)).bg(rgb(track));
    let thumb = div().absolute().top(px(3.)).size(px(16.)).rounded(px(999.));
    match if key.is_empty() { None } else { pulsing(key) } {
        Some(n) => base
            .child(div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(999.)).with_animation(SharedString::from(format!("knob-bg-{key}-{n}-{on}")), anim(220), move |d, t| d.bg(rgb(mix(was_track, track, ease_out(t))))))
            .child(thumb.with_animation(SharedString::from(format!("knob-{key}-{n}-{on}")), anim(220), move |d, t| {
                let e = ease_out(t);
                d.left(px(from + (to - from) * e)).bg(rgb(mix(was_dot, dot, e)))
            })),
        None => base.child(thumb.left(px(to)).bg(rgb(dot))),
    }
}

/// A settings line: label on the left, control on the right, a rule above.
fn line(label: &str, control: impl IntoElement) -> Div {
    note_found(label, "", false);
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .py(px(14.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(div().flex_1().min_w(px(200.)).text_size(px(14.)).font_weight(FontWeight::BOLD).child(label.to_string()))
        .child(control);
    find_mark(row, label)
}

/// A line with an on/off switch; clicking anywhere on it flips the setting.
fn line_switch(id: &str, label: &str, on: bool, cx: &mut Context<AppView>, flip: impl Fn(&mut AppView) + 'static) -> impl IntoElement {
    let key = id.to_string();
    line(label, knob_for(id, on)).id(SharedString::from(id.to_string())).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
        // (On the line between two rows, both would get it.)
        cx.stop_propagation();
        pulse(&key);
        flip(this);
        this.save_settings(cx);
    }))
}

// --- The custom theme (Settings → App → Look) ---
//
// Every colour role of a theme (see theme::ROLES) has a swatch; clicking one
// opens a picker under it: a saturation/brightness square, a hue bar and a
// hex box. The whole app takes the colour as it changes (it's saved when the
// mouse is let go, on a valid hex code, and when the picker closes).

/// The colour picker open under one role of the custom theme.
#[derive(Clone)]
pub struct ColorPick {
    role: usize,
    /// Hue, saturation and brightness, 0 to 1.
    h: f32,
    s: f32,
    v: f32,
    hex: gpui::Entity<TextInput>,
    /// The square or the hue bar is being dragged.
    drag: Option<PickPart>,
}

#[derive(Clone, Copy, PartialEq)]
enum PickPart {
    Square = 0,
    Hue = 1,
}

thread_local! {
    /// Where the square and the hue bar were drawn.
    static PICK_BOUNDS: RefCell<[Option<gpui::Bounds<Pixels>>; 2]> = const { RefCell::new([None, None]) };
}

/// The picker's square and hue bar size.
const PICK_W: f32 = 260.;
const PICK_H: f32 = 160.;

/// A colour as it is (not swapped for the theme's, like `rgb`).
fn raw(c: u32) -> gpui::Rgba {
    gpui::rgb(c)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h6 = (h.rem_euclid(1.)) * 6.;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1. - s), v * (1. - s * f), v * (1. - s * (1. - f)));
    let (r, g, b) = match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let ch = |x: f32| (x * 255.).round().clamp(0., 255.) as u32;
    ch(r) << 16 | ch(g) << 8 | ch(b)
}

fn rgb_to_hsv(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((c >> 16) & 0xff) as f32 / 255., ((c >> 8) & 0xff) as f32 / 255., (c & 0xff) as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0. {
        0.
    } else if max == r {
        ((g - b) / d).rem_euclid(6.) / 6.
    } else if max == g {
        ((b - r) / d + 2.) / 6.
    } else {
        ((r - g) / d + 4.) / 6.
    };
    (h, if max == 0. { 0. } else { d / max }, max)
}

/// "#1a2b3c", "1A2B3C" or "#abc" → 0x1a2b3c.
fn parse_hex(text: &str) -> Option<u32> {
    let t = text.trim().trim_start_matches('#');
    let t = if t.len() == 3 { t.chars().flat_map(|c| [c, c]).collect::<String>() } else { t.to_string() };
    if t.len() != 6 {
        return None;
    }
    u32::from_str_radix(&t, 16).ok()
}

/// The custom theme's part of Look: a way in from another theme, or the
/// editor when Custom is picked.
fn custom_theme(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    if this.settings.app.theme != super::theme::CUSTOM_KEY {
        // Start a custom theme from the one in use.
        return div().child(setting_row("Make your own", "Start from this theme's colours and change any of them").child(button("custom-make", "Customize").on_click(cx.listener(|this, _, _, cx| {
            let current = this.settings.app.theme.clone();
            if let Some(t) = super::theme::find(&current) {
                this.settings.app.custom_theme = t.colors();
            }
            this.settings.app.theme = super::theme::CUSTOM_KEY.to_string();
            this.color_pick = None;
            // Just made: open, ready to change.
            this.custom_theme_open = true;
            this.save_settings(cx);
        }))));
    }
    note_pick_closed(this);
    let colors = this.settings.app.custom_theme;
    // One row that folds the editor away: a strip of the 15 colours, and a
    // chevron. Click it to show or hide the colours.
    let open_all = this.custom_theme_open;
    let mut strip = div().flex().rounded(px(6.)).overflow_hidden().border_1().border_color(rgba(0xf4f1ec26));
    for c in colors {
        strip = strip.child(div().w(px(10.)).h(px(18.)).bg(raw(c)));
    }
    // The fold's last click, while it's still moving: (opening, click number).
    let moving = FOLD.with(|f| f.get()).filter(|f| ANIMATE.get() && f.2.elapsed() < Duration::from_millis(FOLD_MS + 60)).map(|f| (f.0, f.1));
    // The arrow points down when folded and turns to point up when open.
    let arrow = super::icons::icon("chevron-down", 14., rgb(MUTED));
    let arrow: AnyElement = match moving {
        Some((opening, n)) => arrow
            .with_animation(SharedString::from(format!("fold-arrow-{n}")), anim(FOLD_MS), move |a, t| {
                let p = if opening { ease_out(t) } else { 1. - ease_out(t) };
                a.with_transformation(gpui::Transformation::rotate(gpui::radians(p * std::f32::consts::PI)))
            })
            .into_any_element(),
        None if open_all => arrow.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::PI))).into_any_element(),
        None => arrow.into_any_element(),
    };
    let fold = setting_row("Colours", if open_all { "Pick any colour to change it; the whole app follows as you go" } else { "Your theme's 15 colours: click to change them" })
        .id("custom-fold")
        .cursor_pointer()
        .child(div().flex().items_center().gap(px(10.)).child(strip).child(arrow))
        .on_click(cx.listener(|this, _, _, cx| {
            this.custom_theme_open = !this.custom_theme_open;
            let opening = this.custom_theme_open;
            FOLD.with(|f| {
                let n = f.get().map(|f| f.1 + 1).unwrap_or(0);
                f.set(Some((opening, n, Instant::now())));
            });
            if !opening && this.color_pick.take().is_some() {
                this.save_settings(cx);
            }
            cx.notify();
        }));
    // Folded (and not still folding shut): just the row.
    if !open_all && !matches!(moving, Some((false, _))) {
        return div().child(fold);
    }
    let mut opts: Vec<(String, String)> = vec![("Pick a theme".to_string(), String::new())];
    opts.extend(super::theme::THEMES.iter().map(|t| (t.name.to_string(), t.key.to_string())));
    let mut block = div().flex().flex_col().child(setting_row("Start from", "Copy a theme's colours, then change any of them").child(dropdown(this, "custom-from", &String::new(), opts, cx, |t, key| {
        if let Some(th) = super::theme::THEMES.iter().find(|th| th.key == key) {
            t.settings.app.custom_theme = th.colors();
            t.color_pick = None;
        }
    })));
    for (k, (label, hint, _)) in super::theme::ROLES.iter().enumerate() {
        let c = colors[k];
        let open = this.color_pick.as_ref().is_some_and(|p| p.role == k);
        let swatch = div()
            .id(SharedString::from(format!("swatch-{k}")))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .pl(px(6.))
            .pr(px(12.))
            .rounded(px(10.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(if open { ACCENT } else { BORDER }))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(MUTED)))
            .child(div().size(px(24.)).rounded(px(6.)).bg(raw(c)).border_1().border_color(rgba(0xf4f1ec26)))
            .child(div().w(px(64.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("#{c:06X}")))
            .on_click(cx.listener(move |this, _, window, cx| toggle_pick(this, k, window, cx)));
        block = block.child(setting_row(*label, hint).child(swatch));
        // Just closed: drawn once more, shrinking shut and fading out.
        let closing = PICK_CLOSING.with(|c| c.borrow().clone()).filter(|c| ANIMATE.get() && c.0.role == k && c.2.elapsed() < Duration::from_millis(PICK_OPEN_MS + 60));
        if let (false, Some((ghost, n, _))) = (open, closing) {
            let live = std::mem::replace(&mut this.color_pick, Some(ghost));
            let panel = picker(this, cx);
            this.color_pick = live;
            // A plain wrapper is what shrinks: the panel's own padding and
            // margins couldn't shrink below themselves, which left a gap.
            block = block.child(
                div()
                    .overflow_hidden()
                    .child(panel)
                    .with_animation(SharedString::from(format!("pick-close-{n}")), anim(PICK_OPEN_MS), |d, t| {
                        let p = 1. - ease_out(t);
                        d.max_h(px(PICK_REAL_H.get() * p)).opacity(p)
                    }),
            );
        }
        if open {
            let panel = picker(this, cx);
            // Just opened: it grows open under its colour and fades in.
            let opened = PICK_OPENED.with(|p| p.get()).filter(|p| ANIMATE.get() && p.0 == k && p.2.elapsed() < Duration::from_millis(PICK_OPEN_MS + 60));
            block = block.child(match opened {
                Some((_, n, _)) => div()
                    .overflow_hidden()
                    .child(panel)
                    .with_animation(SharedString::from(format!("pick-open-{n}")), anim(PICK_OPEN_MS), |d, t| {
                        // Open: no limit at all, so nothing is clipped or moves after.
                        if t >= 1. {
                            return d;
                        }
                        let e = ease_out(t);
                        d.max_h(px(PICK_REAL_H.get() * e)).opacity(e)
                    })
                    .into_any_element(),
                None => panel.into_any_element(),
            });
        }
    }
    // Opening or shutting: the colours slide (their height grows or shrinks,
    // clipped) and fade.
    let editor: AnyElement = match moving {
        Some((opening, n)) => block
            .overflow_hidden()
            .with_animation(SharedString::from(format!("fold-body-{n}")), anim(FOLD_MS), move |d, t| {
                let p = if opening { ease_out(t) } else { 1. - ease_out(t) };
                d.max_h(px(FOLD_MAX_H * p)).opacity(p)
            })
            .into_any_element(),
        None => block.into_any_element(),
    };
    div().flex().flex_col().child(fold).child(editor)
}

/// How long a colour's picker takes to open or close.
const PICK_OPEN_MS: u64 = 220;

thread_local! {
    /// The open picker's height with its margins, as last drawn (measured,
    /// so the slide moves all the way and ends exactly at it); a close guess
    /// before then.
    static PICK_REAL_H: Cell<f32> = const { Cell::new(244.) };
    /// The colour picker last opened: its colour, open number, when.
    static PICK_OPENED: Cell<Option<(usize, u32, Instant)>> = const { Cell::new(None) };
    /// The picker drawn last frame, to notice when it closes.
    static PICK_SHOWN: RefCell<Option<ColorPick>> = const { RefCell::new(None) };
    /// A picker that just closed: as it was, close number, when.
    static PICK_CLOSING: RefCell<Option<(ColorPick, u32, Instant)>> = const { RefCell::new(None) };
}

/// Notices a picker closing since the last frame (however it closed: its
/// colour clicked again, Done, Enter, another colour, Start from), so it's
/// drawn shrinking shut.
fn note_pick_closed(this: &AppView) {
    let now = this.color_pick.clone();
    let before = PICK_SHOWN.with(|p| p.replace(now.clone()));
    if let Some(before) = before {
        if now.as_ref().map(|p| p.role) != Some(before.role) {
            PICK_CLOSING.with(|c| {
                let n = c.borrow().as_ref().map(|c| c.1 + 1).unwrap_or(0);
                *c.borrow_mut() = Some((before, n, Instant::now()));
            });
        }
    }
}

/// How long the custom theme's colours take to fold open or shut, and a
/// height taller than they ever are (what the slide grows to).
const FOLD_MS: u64 = 280;
const FOLD_MAX_H: f32 = 1500.;

thread_local! {
    /// The custom theme's fold: opening or not, click number, when.
    static FOLD: Cell<Option<(bool, u32, Instant)>> = const { Cell::new(None) };
}

/// Opens the picker for role `k` (or closes it, if it's open).
fn toggle_pick(this: &mut AppView, k: usize, window: &mut Window, cx: &mut Context<AppView>) {
    let was = this.color_pick.take();
    if was.is_some() {
        this.save_settings(cx);
    }
    if was.is_some_and(|p| p.role == k) {
        cx.notify();
        return;
    }
    let c = this.settings.app.custom_theme[k];
    let (h, s, v) = rgb_to_hsv(c);
    let hex = cx.new(|cx| TextInput::new(cx, "#RRGGBB", &format!("#{c:06X}")).select_on_focus());
    // Typing a hex code: the colour changes as soon as it's a whole one.
    cx.subscribe_in(&hex, window, move |this, input, _: &Changed, _, cx| {
        // A kit's code typed as the background colour puts that kit on.
        if k == 0 {
            if let Some(kit) = super::theme::kit_for(input.read(cx).text()) {
                this.settings.app.theme = kit.key.to_string();
                this.color_pick = None;
                this.save_settings(cx);
                this.notify(format!("Unlocked: {}", kit.name), true, cx);
                return;
            }
        }
        let Some(c) = parse_hex(input.read(cx).text()) else { return };
        if let Some(p) = this.color_pick.as_mut().filter(|p| p.role == k) {
            let (h, s, v) = rgb_to_hsv(c);
            // Keep the hue of greys and black (they have none of their own).
            if s > 0. && v > 0. {
                p.h = h;
            }
            p.s = s;
            p.v = v;
        }
        this.settings.app.custom_theme[k] = c;
        this.save_settings(cx);
    })
    .detach();
    cx.subscribe_in(&hex, window, |this, _, _: &Submitted, _, cx| {
        this.color_pick = None;
        this.save_settings(cx);
    })
    .detach();
    this.color_pick = Some(ColorPick { role: k, h, s, v, hex, drag: None });
    PICK_OPENED.with(|p| {
        let n = p.get().map(|p| p.1 + 1).unwrap_or(0);
        p.set(Some((k, n, Instant::now())));
    });
    cx.notify();
}

/// A picker point dragged to `pos`: the colour there, everywhere at once.
fn pick_at(this: &mut AppView, pos: gpui::Point<Pixels>, cx: &mut Context<AppView>) {
    let Some(p) = this.color_pick.as_mut() else { return };
    let Some(part) = p.drag else { return };
    let Some(b) = PICK_BOUNDS.with(|r| r.borrow()[part as usize]) else { return };
    let fx = (f32::from(pos.x - b.origin.x) / f32::from(b.size.width).max(1.)).clamp(0., 1.);
    let fy = (f32::from(pos.y - b.origin.y) / f32::from(b.size.height).max(1.)).clamp(0., 1.);
    match part {
        PickPart::Square => {
            p.s = fx;
            p.v = 1. - fy;
        }
        PickPart::Hue => p.h = fx.min(0.9999),
    }
    let c = hsv_to_rgb(p.h, p.s, p.v);
    let (k, hex) = (p.role, p.hex.clone());
    this.settings.app.custom_theme[k] = c;
    hex.update(cx, |i, cx| i.set_text(&format!("#{c:06X}"), cx));
    cx.notify();
}

/// The colour picker: the square (saturation across, brightness up), the
/// hue bar, and beside them the colour, its hex code and the buttons.
fn picker(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    let Some(p) = this.color_pick.as_ref() else { return div() };
    let (h, s, v, k) = (p.h, p.s, p.v, p.role);
    let color = hsv_to_rgb(h, s, v);
    let hex = p.hex.clone();
    let dragging = p.drag.is_some();
    let measure = |part: PickPart| {
        canvas(move |b, _, _| PICK_BOUNDS.with(|r| r.borrow_mut()[part as usize] = Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    };
    let start = |part: PickPart| {
        cx.listener(move |this: &mut AppView, e: &MouseDownEvent, _, cx| {
            if let Some(p) = this.color_pick.as_mut() {
                p.drag = Some(part);
            }
            pick_at(this, e.position, cx);
        })
    };
    let knob = |c: u32| div().absolute().size(px(14.)).rounded(px(99.)).border_2().border_color(raw(0xffffff)).bg(raw(c)).shadow_md();
    let square = div()
        .id("pick-square")
        .relative()
        .w(px(PICK_W))
        .h(px(PICK_H))
        .rounded(px(8.))
        .bg(raw(hsv_to_rgb(h, 1., 1.)))
        .cursor_pointer()
        .child(div().absolute().top_0().left_0().size_full().rounded(px(8.)).bg(gpui::linear_gradient(90., gpui::linear_color_stop(gpui::rgba(0xffffffff), 0.), gpui::linear_color_stop(gpui::rgba(0xffffff00), 1.))))
        .child(div().absolute().top_0().left_0().size_full().rounded(px(8.)).bg(gpui::linear_gradient(180., gpui::linear_color_stop(gpui::rgba(0x00000000), 0.), gpui::linear_color_stop(gpui::rgba(0x000000ff), 1.))))
        .child(knob(color).left(px(s * PICK_W - 7.)).top(px((1. - v) * PICK_H - 7.)))
        .child(measure(PickPart::Square))
        .on_mouse_down(MouseButton::Left, start(PickPart::Square));
    // The hue bar: six gradients (red, yellow, green, cyan, blue, magenta, red).
    let mut bar = div().id("pick-hue").relative().flex().w(px(PICK_W)).h(px(14.)).cursor_pointer();
    for i in 0..6 {
        let (a, b) = (hsv_to_rgb(i as f32 / 6., 1., 1.), hsv_to_rgb((i + 1) as f32 / 6. - 0.0001, 1., 1.));
        bar = bar.child(
            div()
                .flex_1()
                .h_full()
                .when(i == 0, |d| d.rounded_l(px(7.)))
                .when(i == 5, |d| d.rounded_r(px(7.)))
                .bg(gpui::linear_gradient(90., gpui::linear_color_stop(raw(a), 0.), gpui::linear_color_stop(raw(b), 1.))),
        );
    }
    let bar = bar
        .child(knob(hsv_to_rgb(h, 1., 1.)).top(px(0.)).left(px(h * PICK_W - 7.)))
        .child(measure(PickPart::Hue))
        .on_mouse_down(MouseButton::Left, start(PickPart::Hue));
    // While dragging: follow the mouse anywhere in the window, until it's let go.
    let entity = cx.entity();
    let watcher = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if !dragging {
                return;
            }
            let e = entity.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase != gpui::DispatchPhase::Capture {
                    return;
                }
                e.update(cx, |this, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        pick_at(this, ev.position, cx);
                    } else if let Some(p) = this.color_pick.as_mut() {
                        p.drag = None;
                        this.save_settings(cx);
                    }
                });
            });
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                    e.update(cx, |this, cx| {
                        if let Some(p) = this.color_pick.as_mut() {
                            if p.drag.take().is_some() {
                                this.save_settings(cx);
                            }
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .size_full();
    let luma = super::theme::ROLES[k].2;
    div()
        .relative()
        .flex()
        .gap(px(20.))
        .p(px(16.))
        .mt(px(4.))
        .mb(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .child(watcher)
        // Its real height (plus its margins), for the open and close slide.
        .child(canvas(|b, _, _| PICK_REAL_H.set(f32::from(b.size.height) + 14.), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .child(div().flex().flex_col().gap(px(12.)).child(square).child(bar))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .w(px(170.))
                .child(div().h(px(56.)).rounded(px(10.)).bg(raw(color)).border_1().border_color(rgba(0xf4f1ec26)))
                .child({
                    // A click on the box's padding puts the cursor in it too.
                    // Stopping the click here keeps the window from taking the
                    // focus back.
                    let h = hex.clone();
                    field(hex).cursor_text().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let focus = h.read(cx).focus_handle(cx);
                        if !focus.is_focused(window) {
                            focus.focus(window);
                            h.update(cx, |i, cx| i.select_everything(cx));
                        }
                        window.prevent_default();
                    })
                })
                .child(button("pick-luma", "Luma's colour").on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.app.custom_theme[k] = luma;
                    if let Some(p) = this.color_pick.as_mut() {
                        let (h, s, v) = rgb_to_hsv(luma);
                        (p.h, p.s, p.v) = (h, s, v);
                        let hex = p.hex.clone();
                        hex.update(cx, |i, cx| i.set_text(&format!("#{luma:06X}"), cx));
                    }
                    this.save_settings(cx);
                })))
                .child(primary("pick-done", "Done").on_click(cx.listener(|this, _, _, cx| {
                    this.color_pick = None;
                    this.save_settings(cx);
                }))),
        )
}

/// Settings → App → Theme.
fn theme_dropdown(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let mut opts: Vec<(String, String)> = super::theme::THEMES.iter().map(|t| (t.name.to_string(), t.key.to_string())).collect();
    opts.push(("Custom".to_string(), super::theme::CUSTOM_KEY.to_string()));
    // A kit is only listed while it's on: it's found, not picked.
    if let Some(kit) = super::theme::KITS.iter().find(|t| t.key == this.settings.app.theme) {
        opts.push((kit.name.to_string(), kit.key.to_string()));
    }
    dropdown(this, "theme", &this.settings.app.theme.clone(), opts, cx, |t, v| {
        t.settings.app.theme = v;
    })
}

thread_local! {
    /// Room under each dropdown's button (by id), from the last frame.
    static DROP_ROOM: RefCell<HashMap<&'static str, f32>> = RefCell::new(HashMap::new());
}

/// A button that opens a list to pick from. `id` names it in `settings_menu`.
fn dropdown<T: Clone + PartialEq + 'static>(this: &AppView, id: &'static str, current: &T, options: Vec<(String, T)>, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, T) + Clone + 'static) -> Div {
    let open = this.settings_menu == Some(id);
    let label = options.iter().find(|(_, v)| v == current).map(|(l, _)| l.clone()).unwrap_or_default();
    let button = div()
        .id(SharedString::from(format!("{id}-btn")))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(10.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(if open { MUTED } else { BORDER }))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(MUTED)))
        .relative()
        .children(flash(&format!("{id}-btn"), 10., TEXT))
        .on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&format!("{id}-btn")))
        .child(label)
        .child(super::icons::icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(MUTED)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.settings_menu != Some(id) && this.just_closed_menu() {
                return;
            }
            this.settings_menu = if this.settings_menu == Some(id) { None } else { Some(id) };
            cx.notify();
        }));
    // How much room is under the button, to open the list upwards when it wouldn't fit.
    let mut holder = div()
        .relative()
        .child(canvas(move |b, window, _| {
            let below = f32::from(window.viewport_size().height) - f32::from(b.origin.y + b.size.height);
            DROP_ROOM.with(|r| { r.borrow_mut().insert(id, below); });
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .child(button);
    // Past ten options the list scrolls.
    let list_h = options.len().min(10) as f32 * 34. + 10.;
    let upwards = DROP_ROOM.with(|r| r.borrow().get(id).is_some_and(|&below| below < list_h + 48.));
    if open {
        let mut list = div()
            .id(SharedString::from(format!("{id}-list")))
            .flex()
            .flex_col()
            .min_w(px(240.))
            .max_h(px(list_h))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(10.))
            .bg(rgb(PANEL_2))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings_menu = None;
                this.closed_menu();
                cx.notify();
            }));
        for (i, (label, value)) in options.into_iter().enumerate() {
            let on = &value == current;
            let pick = pick.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("{id}-opt-{i}")))
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if on { TEXT } else { SOFT }))
                    .when(on, |d| d.bg(rgb(BORDER)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BORDER)).text_color(rgb(TEXT)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_menu = None;
                        pick(this, value.clone());
                        this.save_settings(cx);
                    })),
            );
        }
        let list: AnyElement = if ANIMATE.get() {
            list.with_animation(SharedString::from(format!("{id}-list-in")), anim(170), |d, t| {
                let e = ease_out(t);
                d.opacity(e).mt(px(-8. * (1. - e)))
            })
            .into_any_element()
        } else {
            list.into_any_element()
        };
        let place = div().absolute().right_0();
        let place = if upwards { place.bottom(px(40.)) } else { place.top(px(40.)) };
        holder = holder.child(place.child(deferred(list).with_priority(1)));
    }
    holder
}

/// "1440p" / "4K" / "Source".
pub(super) fn res_label(h: u32) -> String {
    match h {
        0 => "Source".into(),
        2160 => "4K".into(),
        h => format!("{h}p"),
    }
}

const LENGTHS: &[(&str, u32)] = &[("30 s", 30), ("1 min", 60), ("2 min", 120), ("5 min", 300)];
const LEN_RANGE: CustomRange = CustomRange { min: 5, max: 1200, unit: "seconds", show: clip_len_label };

/// Clip length: a segmented control with a Custom option that opens a box.
pub(super) fn clip_length(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let current = this.settings.recording.clip_seconds;
    let pick = |t: &mut AppView, v: u32| t.settings.recording.clip_seconds = v;
    let mut row = segmented("len", current, LENGTHS, cx, pick);
    let is_custom = !LENGTHS.iter().any(|(_, v)| *v == current);
    let editing = this.custom_edit.as_ref().filter(|(k, _)| k == "len").map(|(_, i)| i.clone());
    let label = if is_custom { format!("Custom · {}", clip_len_label(current)) } else { "Custom".into() };
    row = match editing {
        Some(input) => row.child(custom_seg("len", input, LEN_RANGE, cx, pick)),
        None => row.child(seg("len-custom", label, is_custom).on_click(cx.listener(move |this, _, window, cx| start_custom(this, "len", LEN_RANGE, pick, window, cx)))),
    };
    div().flex().flex_col().gap(px(8.)).child(row.max_w(px(560.)))
        .when(this.custom_edit.as_ref().map(|(k, _)| k == "len").unwrap_or(false), |d| d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("Type a length like 90, 1:30 or 3m, then press Enter")))
}

/// A quality preset as a card.
pub(super) fn preset_card(id: impl Into<SharedString>, name: String, spec: String, on: bool) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let key = id.to_string();
    let k2 = key.clone();
    div()
        .id(id)
        .relative()
        .children(flash(&key, 14., if on { ACCENT } else { TEXT }))
        .on_mouse_down(MouseButton::Left, move |_, _, _| pulse(&k2))
        .flex()
        .flex_col()
        .gap(px(6.))
        .flex_grow()
        .flex_basis(px(150.))
        // Narrower than its text when room is short (the details wrap), so
        // four presets never run past the column into the cards beside it.
        .flex_shrink()
        .min_w(px(0.))
        .p(px(16.))
        .rounded(px(14.))
        .border_1()
        .cursor_pointer()
        .when(on, |d| d.border_color(rgb(ACCENT)).bg(rgb(0x1a1412)))
        .when(!on, |d| d.border_color(rgb(BORDER)).bg(rgb(PANEL)).hover(|s| s.border_color(rgb(0x3a3a40))))
        .child(div().text_size(px(15.)).font_weight(FontWeight::EXTRA_BOLD).child(name))
        .child(div().text_size(px(12.)).text_color(rgb(SOFT)).child(spec))
}

fn quality(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let r = this.settings.recording.clone();
    // Two fixed rows (the presets, then Custom): a wrapping row was measured
    // as one line, so the page came out shorter than drawn and its last
    // section couldn't be scrolled to in a big window.
    let mut grid = div().flex().gap(px(12.)).min_w(px(0.));
    for (name, h, fps, br) in PRESETS {
        let title = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
        let spec = format!("{} · {fps} fps · {br} Mbps", res_label(*h));
        grid = grid.child(preset_card(SharedString::from(format!("preset-{name}")), title, spec, r.preset == *name).on_click(cx.listener(move |this, _, _, cx| {
            let r = &mut this.settings.recording;
            r.preset = name.to_string();
            r.height = *h;
            r.fps = *fps;
            r.bitrate_mbps = *br;
            this.save_settings(cx);
        })));
    }
    let custom_on = r.preset == "custom";
    let custom_spec = if custom_on { format!("{} · {} fps · {} Mbps", res_label(r.height), r.fps, r.bitrate_mbps) } else { "Your own".into() };
    let custom_card = preset_card("preset-custom", "Custom".into(), custom_spec, custom_on).on_click(cx.listener(|this, _, _, cx| {
        this.settings.recording.preset = "custom".into();
        this.save_settings(cx);
    }));
    let mut out = div().flex().flex_col().gap(px(12.)).child(grid).child(div().flex().child(custom_card));
    if custom_on {
        out = out.child(
            group("")
                .child(setting_row("Resolution", "").child(choices(
                    "res",
                    r.height,
                    &[("720p", 720), ("1080p", 1080), ("1440p", 1440), ("4K", 2160), ("Source", 0)],
                    cx,
                    |t, v| t.settings.recording.height = v,
                )))
                .child(setting_row("Frame rate", "").child(choices_custom(
                    this,
                    "fps",
                    r.fps,
                    &[("30", 30), ("60", 60), ("144", 144), ("240", 240)],
                    CustomRange { min: 15, max: 240, unit: "fps", show: |v| format!("{v} fps") },
                    cx,
                    |t, v| t.settings.recording.fps = v,
                )))
                .child(setting_row("Bitrate", "").child(choices(
                    "br",
                    r.bitrate_mbps,
                    &[("15", 15), ("25", 25), ("50", 50), ("75", 75), ("100 Mbps", 100)],
                    cx,
                    |t, v| t.settings.recording.bitrate_mbps = v,
                ))),
        );
    }
    out
}

/// Key caps for a hotkey ("Alt", "F10").
pub(super) fn keycaps(k: Hotkey) -> Div {
    let mut d = div().flex().gap(px(6.));
    if k.vk == 0 {
        return d.child(div().text_size(px(13.)).text_color(rgb(MUTED)).child("Not set"));
    }
    for part in k.label().split(" + ") {
        d = d.child(
            div()
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(8.))
                .rounded(px(7.))
                .bg(rgb(PANEL_2))
                .border_1()
                .border_b_2()
                .border_color(rgb(BORDER_2))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(part.to_string()),
        );
    }
    d
}

/// The main hotkeys at a glance, with a way to the Hotkeys section.
fn hotkeys_card(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let hk = &this.settings.hotkeys;
    let mut d = div()
        .flex()
        .flex_col()
        .px(px(18.))
        .py(px(6.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(px(12.))
                .child(section("Hotkeys"))
                .child(
                    div()
                        .id("hk-edit-all")
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(ACCENT_HOVER))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .child("Edit all")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_section = Section::Hotkeys;
                            cx.notify();
                        })),
                ),
        );
    for (label, key) in [("Save clip", hk.save_clip), ("Bookmark", hk.bookmark), ("Screenshot", hk.screenshot), ("Start / stop full recording", hk.toggle_session)] {
        d = d.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(10.))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(div().flex_1().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(keycaps(key)),
        );
    }
    d
}

/// "What this means": the clip length and what the settings add up to.
fn summary(this: &AppView) -> Div {
    let r = &this.settings.recording;
    let len = this.clip_len();
    let bytes_per_sec = r.bitrate_mbps as u64 * 1_000_000 / 8;
    let codec = match r.codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
    };
    let kv = |k: &str, v: String| {
        div()
            .flex()
            .justify_between()
            .gap(px(12.))
            .text_size(px(13.))
            .child(div().text_color(rgb(MUTED)).child(k.to_string()))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(v))
    };
    div()
        .flex_none()
        .w(px(300.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(20.))
        .rounded(px(16.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .child(caps("WHAT THIS MEANS"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(32.)).font_weight(FontWeight::EXTRA_BOLD).child(clip_len_label(len)))
                .child(muted("kept in the replay buffer")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(kv("Output", format!("{} · {} fps", res_label(r.height), r.fps)))
                .child(kv("Codec", codec.to_string()))
                .child(kv("Per saved clip", format!("≈ {}", crate::library::human_size(bytes_per_sec * len as u64))))
                .child(kv("Buffer memory", format!("≈ {}", crate::library::human_size(bytes_per_sec * (len as u64 + 25))))),
        )
}

/// `wide`: the window has room for the summary and hotkeys beside the settings.
fn recorder(this: &mut AppView, wide: bool, cx: &mut Context<AppView>) -> AnyElement {
    let r = this.settings.recording.clone();
    let mut gpus: Vec<(String, String)> = vec![("Automatic".into(), String::new())];
    gpus.extend(crate::capture::d3d::adapters().into_iter().map(|g| (g.clone(), g)));
let block = |name: &str, el: Div| div().flex().flex_col().gap(px(12.)).child(section(name.to_string())).child(el);
    let hevc_missing = r.codec == Codec::Hevc && !crate::media::hevc_supported();
    let encoder = div()
        .flex()
        .flex_col()
        .child(line_switch("rec-on", "Recording enabled", r.enabled, cx, |t| t.settings.recording.enabled = !t.settings.recording.enabled))
        .child(line("Graphics card", dropdown(this, "gpu", &r.gpu, gpus, cx, |t, v| t.settings.recording.gpu = v)))
        .child(line("Codec", segmented("codec", r.codec, &[("H.264", Codec::H264), ("HEVC", Codec::Hevc), ("AV1", Codec::Av1)], cx, |t, v| t.settings.recording.codec = v).w(px(260.))))
        .when(hevc_missing, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mb(px(14.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(rgba(0xf5a62322))
                    .child(div().flex_1().text_size(px(12.)).child("This PC can't play HEVC clips yet."))
                    .child(primary("hevc-get-settings", "Get free HEVC support").on_click(|_, _, _| crate::win::shell_open(crate::media::HEVC_STORE_LINK))),
            )
        })
        .child(line(
            "Aspect ratio",
            segmented(
                "aspect",
                match r.aspect.as_str() {
                    "16:9" => "16:9",
                    "4:3" => "4:3",
                    "21:9" => "21:9",
                    _ => "original",
                },
                &[("Original", "original"), ("16:9", "16:9"), ("4:3", "4:3"), ("21:9", "21:9")],
                cx,
                |t, v| t.settings.recording.aspect = v.to_string(),
            )
            .w(px(300.)),
        ))
        .child(line_switch("vfr", "Variable frame rate", r.vfr, cx, |t| t.settings.recording.vfr = !t.settings.recording.vfr));
    // What gets recorded: the game's window or its monitor, the cursor, and the desktop when no game is open.
    let capture = div()
        .flex()
        .flex_col()
        .child(line(
            "Record",
            segmented("capture", r.capture, &[("Game window", CaptureMode::GameWindow), ("Whole monitor", CaptureMode::Monitor)], cx, |t, v| t.settings.recording.capture = v).w(px(260.)),
        ))
        .child(line_switch("cursor", "Show cursor", r.record_cursor, cx, |t| t.settings.recording.record_cursor = !t.settings.recording.record_cursor))
        .child(line_switch("desktop", "Record the desktop when no game is open", r.record_desktop, cx, |t| t.settings.recording.record_desktop = !t.settings.recording.record_desktop))
        .child(line("Monitor", monitor_dropdown(this, cx)));
    let main = div()
        .flex()
        .flex_col()
        .gap(px(28.))
        .flex_1()
        .min_w(px(0.))
        .max_w(px(760.))
        .child(block("Clip length", clip_length(this, cx)))
        .child(block("Quality", quality(this, cx)))
        .child(block("Encoder", encoder))
        .child(block("Capture", capture));
    // The summary, with the hotkeys under it (dropped in narrow windows, like
    // the other sections' side cards, so the settings aren't cut off).
    if !wide {
        return main.into_any_element();
    }
    let side = div().flex_none().flex().flex_col().gap(px(20.)).w(px(300.)).child(summary(this)).child(hotkeys_card(this, cx));
    div().flex().items_start().gap(px(40.)).child(main).child(side).into_any_element()
}

/// Which monitor to record when no game is open, as a dropdown.
fn monitor_dropdown(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let mut opts: Vec<(String, String)> = vec![("Main monitor".into(), String::new())];
    for (i, (_, name, desc)) in crate::capture::d3d::monitors().into_iter().enumerate() {
        opts.push((format!("Monitor {} · {desc}", i + 1), name));
    }
    dropdown(this, "monitor", &this.settings.recording.monitor.clone(), opts, cx, |t, v| t.settings.recording.monitor = v)
}

#[allow(dead_code)]
fn monitor_choices(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let r = &this.settings.recording;
    let mons = crate::capture::d3d::monitors();
    let mut mon_row = div().flex().flex_wrap().justify_end().gap(px(6.));
    mon_row = mon_row.child(chip("mon-main", "Main monitor", r.monitor.is_empty()).on_click(cx.listener(|this, _, _, cx| {
        this.settings.recording.monitor.clear();
        this.save_settings(cx);
    })));
    for (i, (_, name, desc)) in mons.into_iter().enumerate() {
        let on = r.monitor == name;
        mon_row = mon_row.child(chip(SharedString::from(format!("mon-{i}")), format!("Monitor {} · {desc}", i + 1), on).on_click(cx.listener(move |this, _, _, cx| {
            this.settings.recording.monitor = name.clone();
            this.save_settings(cx);
        })));
    }
    mon_row
}

/// A recording with no time limit, beside the replay buffer: what it is, and start / stop.
#[allow(dead_code)]
fn full_recording(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let running = this.recorder.session_running();
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(div().flex_1().min_w(px(0.)).child(muted(format!(
            "Records everything until you stop it, alongside the replay buffer. Start or stop it with {} or from the status menu at the top.",
            this.settings.hotkeys.toggle_session.label()
        ))))
        .child(
            button("sess-btn", match running {
                Some(d) => format!("Stop recording ({})", duration(d.as_secs_f64())),
                None => "Start full recording".to_string(),
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_session(cx))),
        )
}

fn hotkeys(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let hk = this.settings.hotkeys.clone();
    page("")
        .child(
            group("")
                .child(hotkey_row(this, "Clip", &format!("Saves the last {} seconds", this.clip_len()), HotkeyField::SaveClip, hk.save_clip, cx))
                .child(hotkey_row(this, "Bookmark", &format!("Saves a clip that also includes the next {} seconds", this.settings.autoclip.after_secs), HotkeyField::Bookmark, hk.bookmark, cx))
                .child(hotkey_row(this, "Screenshot", "", HotkeyField::Screenshot, hk.screenshot, cx))
                .child(hotkey_row(this, "Start / stop full recording", "A recording with no time limit", HotkeyField::ToggleSession, hk.toggle_session, cx))
                .child(hotkey_row(this, "Turn recording on / off", "Pauses the replay buffer", HotkeyField::ToggleRecording, hk.toggle_recording, cx))
                .child(hotkey_row(this, "Teach auto-clip", "Press while a kill notice is on screen (see Auto-clipping)", HotkeyField::Teach, hk.teach, cx)),
        )
        .child(group("In Luma").child(setting_row("Keyboard shortcuts", "Or press ? anywhere in Luma").child(button("show-shortcuts", "Show").on_click(cx.listener(|this, _, _, cx| {
            this.shortcuts.set(true);
            cx.notify();
        })))))
        .into_any_element()
}

/// A device picker as a dropdown, "Windows default" first.
pub(super) fn device_dropdown(this: &AppView, id: &'static str, current: &str, devices: Vec<(String, String)>, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, String) + Clone + 'static) -> Div {
    let mut opts: Vec<(String, String)> = vec![("Windows default".into(), String::new())];
    opts.extend(devices.into_iter().map(|(id, name)| (name, id)));
    dropdown(this, id, &current.to_string(), opts, cx, pick)
}

#[allow(dead_code)]
fn device_choices(id: &str, current: &str, devices: Vec<(String, String)>, cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, String) + Clone + 'static) -> Div {
    let mut row = div().flex().flex_col().items_end().gap(px(4.));
    let p = pick.clone();
    row = row.child(chip(SharedString::from(format!("{id}-default")), "Windows default", current.is_empty()).on_click(cx.listener(move |this, _, _, cx| {
        p(this, String::new());
        this.save_settings(cx);
    })));
    for (i, (dev_id, name)) in devices.into_iter().enumerate() {
        let on = current == dev_id;
        let p = pick.clone();
        row = row.child(chip(SharedString::from(format!("{id}-{i}")), name, on).on_click(cx.listener(move |this, _, _, cx| {
            p(this, dev_id.clone());
            this.save_settings(cx);
        })));
    }
    row
}

fn audio(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    use crate::capture::audio::{devices, AudioSource};
    let a = this.settings.audio.clone();
    let sys_level = this.recorder.system.level.load(std::sync::atomic::Ordering::Relaxed);
    let mic_level = this.recorder.mic.level.load(std::sync::atomic::Ordering::Relaxed);
    page("")
        // Dragging a volume slider: follow the mouse anywhere on the page; save on release.
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let Some(k) = this.vol_drag else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                this.vol_drag = None;
                this.save_settings(cx);
                return;
            }
            set_volume_at(this, k, e.position.x);
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.vol_drag.take().is_some() {
                this.save_settings(cx);
            }
        }))
        .child(
            group("Game & system sound")
                .child(switch("sys", "Record game & system sound", "", a.system_audio, cx, |t| t.settings.audio.system_audio = !t.settings.audio.system_audio))
                .child(switch("gameonly", "Game audio only", "Record only the game's sound — no Discord, music or browser. Uses the game's own audio stream (Windows 10 2004 or newer)", a.game_audio_only, cx, |t| {
                    t.settings.audio.game_audio_only = !t.settings.audio.game_audio_only
                }))
                .when(!a.game_audio_only, |d| {
                    d.child(switch("chat-elsewhere", "Voice chat on another output", "Also records Discord when it plays somewhere else than the output below, like a headset's own Chat channel", a.chat_elsewhere, cx, |t| {
                        t.settings.audio.chat_elsewhere = !t.settings.audio.chat_elsewhere
                    }))
                })
                .child(setting_row("Output device", "Which speakers/headphones to record").child(device_dropdown(this, "out", &a.output_device, devices(AudioSource::System), cx, |t, v| t.settings.audio.output_device = v)))
                .child(setting_row("Volume", "").child(div().flex().items_center().gap(px(10.)).child(level_bar(sys_level)).child(volume_slider(this, 0, a.system_volume, cx)))),
        )
        .child(
            group("Microphone")
                .child(switch("mic", "Record microphone", "", a.microphone, cx, |t| t.settings.audio.microphone = !t.settings.audio.microphone))
                .child(setting_row("Microphone device", "").child(device_dropdown(this, "micdev", &a.mic_device, devices(AudioSource::Mic), cx, |t, v| t.settings.audio.mic_device = v)))
                .child(setting_row("Mic volume", "").child(div().flex().items_center().gap(px(10.)).child(level_bar(mic_level)).child(volume_slider(this, 1, a.mic_volume, cx))))
                .child(switch("mono", "Mono microphone", "Fixes a mic that's only heard on one side", a.mono_mic, cx, |t| t.settings.audio.mono_mic = !t.settings.audio.mono_mic))
                .child(switch("ns", "Noise suppression", "Removes background noise like fans and keyboards (RNNoise)", a.noise_suppression, cx, |t| t.settings.audio.noise_suppression = !t.settings.audio.noise_suppression))
                .child(switch("gate", "Noise gate", "Mutes the mic when you're not talking", a.noise_gate, cx, |t| t.settings.audio.noise_gate = !t.settings.audio.noise_gate))
                .when(a.noise_gate, |d| {
                    d.child(setting_row("Gate threshold", "Lower = opens for quieter sounds").child(choices(
                        "gatedb",
                        a.noise_gate_db as i32,
                        &[("-60 dB", -60), ("-50 dB", -50), ("-45 dB", -45), ("-40 dB", -40), ("-35 dB", -35), ("-30 dB", -30)],
                        cx,
                        |t, v| t.settings.audio.noise_gate_db = v as f32,
                    )))
                })
                .child(switch("ptt-on", "Push to talk", "Only record the mic while a key is held", a.push_to_talk, cx, |t| t.settings.audio.push_to_talk = !t.settings.audio.push_to_talk))
                .when(a.push_to_talk, |d| d.child(hotkey_row(this, "Push-to-talk key", "", HotkeyField::PushToTalk, Hotkey { mods: 0, vk: a.push_to_talk_vk }, cx))),
        )
        .child(
            group("Tracks")
                .child(switch("tracks", "Separate audio tracks", "Also keeps the game sound and mic apart, so you can change each one in the editor. Other apps play the two mixed, on or off", a.separate_tracks, cx, |t| {
                    t.settings.audio.separate_tracks = !t.settings.audio.separate_tracks
                })),
        )
        .into_any_element()
}

fn sound_alerts(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let s = this.settings.sounds.clone();
    let mut g = group("")
        .child(switch("snd-on", "Sound alerts", "Play sounds for the things below", s.enabled, cx, |t| t.settings.sounds.enabled = !t.settings.sounds.enabled))
        .child(setting_row("Volume", "").child(choices("sndvol", s.volume, &[("25%", 25), ("50%", 50), ("60%", 60), ("75%", 75), ("100%", 100)], cx, |t, v| t.settings.sounds.volume = v)));
    if s.enabled {
        g = g
            .child(switch("snd-clip", "Clip saved", "", s.clip_saved, cx, |t| t.settings.sounds.clip_saved = !t.settings.sounds.clip_saved))
            .child(switch("snd-bm", "Bookmark", "", s.bookmark, cx, |t| t.settings.sounds.bookmark = !t.settings.sounds.bookmark))
            .child(switch("snd-auto", "Auto-clip", "", s.auto_clip, cx, |t| t.settings.sounds.auto_clip = !t.settings.sounds.auto_clip))
            .child(switch("snd-sess", "Full recording start / stop", "", s.session_toggle, cx, |t| t.settings.sounds.session_toggle = !t.settings.sounds.session_toggle))
            .child(switch("snd-shot", "Screenshot", "", s.screenshot, cx, |t| t.settings.sounds.screenshot = !t.settings.sounds.screenshot))
            .child(switch("snd-disk", "Disk almost full", "", s.disk_full, cx, |t| t.settings.sounds.disk_full = !t.settings.sounds.disk_full))
            .child(switch("snd-notes", "Messages & notifications", "", s.notifications, cx, |t| t.settings.sounds.notifications = !t.settings.sounds.notifications));
    }
    let custom = group("Custom clip sound").child(note("A .wav file to play instead of the built-in \"clip saved\" sound. Leave empty for the built-in one.")).child(
        div()
            .flex()
            .gap(px(6.))
            .pt(px(6.))
            .child(field(this.sound_input.clone()).flex_1())
            .child(button("snd-use", "Use").on_click(cx.listener(|this, _, _, cx| {
                let p = this.sound_input.read(cx).text().trim().trim_matches('"').to_string();
                if !p.is_empty() && !std::path::Path::new(&p).exists() {
                    this.notify("That file doesn't exist", false, cx);
                    return;
                }
                this.settings.sounds.custom_sound = p;
                this.save_settings(cx);
                crate::sounds::play(crate::sounds::Alert::ClipSaved, &this.settings.sounds);
            })))
            .child(button("snd-test", "Test").on_click(cx.listener(|this, _, _, _| crate::sounds::play(crate::sounds::Alert::ClipSaved, &this.settings.sounds)))),
    );
    page("").child(g).child(custom).into_any_element()
}

fn auto_clipping(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let ac = this.settings.autoclip.clone();
    let game = this.game.as_ref().map(|g| g.name.clone());
    let taught = game.as_deref().map(crate::events::vision::template_count).unwrap_or(0);
    page("")
        .child(
            group("")
                .child(switch("ac-on", "Auto-clipping", "", ac.enabled, cx, |t| t.settings.autoclip.enabled = !t.settings.autoclip.enabled))
                .child(switch("ac-kills", "Kills", "", ac.kills, cx, |t| t.settings.autoclip.kills = !t.settings.autoclip.kills))
                .child(switch("ac-multi", "Only multi-kills", "Skip single kills", ac.multi_kills_only, cx, |t| t.settings.autoclip.multi_kills_only = !t.settings.autoclip.multi_kills_only))
                .child(switch("ac-assists", "Assists", "League of Legends", ac.assists, cx, |t| t.settings.autoclip.assists = !t.settings.autoclip.assists))
                .child(switch("ac-deaths", "Deaths", "", ac.deaths, cx, |t| t.settings.autoclip.deaths = !t.settings.autoclip.deaths))
                .child(switch("ac-rounds", "Round wins", "Counter-Strike 2", ac.round_wins, cx, |t| t.settings.autoclip.round_wins = !t.settings.autoclip.round_wins))
                .child(switch("ac-obj", "Objectives", "Dragons, Barons, turrets, inhibitors", ac.objectives, cx, |t| t.settings.autoclip.objectives = !t.settings.autoclip.objectives))
                .child(switch("ac-title", "Title clips from events", "Name auto-clips after what happened, like \"Triple kill\"", ac.title_from_events, cx, |t| {
                    t.settings.autoclip.title_from_events = !t.settings.autoclip.title_from_events
                }))
                .child(setting_row("Seconds before", "").child(choices("acb", ac.before_secs, &[("5", 5), ("10", 10), ("15", 15), ("20", 20), ("30", 30)], cx, |t, v| t.settings.autoclip.before_secs = v)))
                .child(setting_row("Seconds after", "").child(choices("aca", ac.after_secs, &[("2", 2), ("5", 5), ("8", 8), ("10", 10)], cx, |t, v| t.settings.autoclip.after_secs = v))),
        )
        .child(
            group("Screen detection (Valorant, Fortnite, Apex, Overwatch)")
                .child(switch("ac-screen", "Read kills from the screen", "Only looks at what Luma already records; nothing touches the game", ac.screen_detection, cx, |t| {
                    t.settings.autoclip.screen_detection = !t.settings.autoclip.screen_detection
                }))
                .child(note(format!(
                    "Teach it once per game: in a match, press {} right when a kill notice is on screen; 3–5 examples work well. {}",
                    this.settings.hotkeys.teach.label(),
                    match &game {
                        Some(g) => format!("{g}: {taught} example(s) learned."),
                        None => "Start a game to see its examples.".into(),
                    }
                )))
                .children(game.filter(|_| taught > 0).map(|g| {
                    div().pt(px(6.)).child(danger("clear-teach", format!("Forget {g} examples")).on_click(cx.listener(move |this, _, _, cx| {
                        crate::events::vision::clear_templates(&g);
                        this.notify("Examples cleared", true, cx);
                    })))
                })),
        )
        .into_any_element()
}

/// Adds (or renames) a game you picked, recorded and auto-clipped by default.
fn add_custom_game(this: &mut AppView, exe: String, name: String, cx: &mut Context<AppView>) {
    let mut name = name;
    if let Some(g) = crate::games::GAMES.iter().find(|g| g.exes.contains(&exe.as_str())) {
        // A game Luma knows but didn't find on this PC: listed from now on.
        if crate::launchers::on_this_pc().0.is_some_and(|l| l.iter().any(|n| n == g.name)) {
            this.notify(format!("{} is already in the list", g.name), true, cx);
            return;
        }
        name = g.name.to_string();
    }
    this.settings.custom_games.retain(|(e, _)| e != &exe);
    this.settings.custom_games.push((exe, name.clone()));
    let gs = this.settings.game_settings.entry(name.clone()).or_default();
    gs.record = true;
    gs.autoclip = true;
    this.save_settings(cx);
    this.notify(format!("Added {name}"), true, cx);
}

/// Saves new clips to `dir` from now on, and adds the clips already in it
/// to the library. Clips in the old folder stay where they are.
fn set_clips_dir(this: &mut AppView, dir: String, cx: &mut Context<AppView>) {
    if dir.is_empty() || std::fs::create_dir_all(&dir).is_err() {
        this.notify("Can't use that folder", false, cx);
        return;
    }
    this.clips_dir_input.update(cx, |input, cx| input.set_text(&dir, cx));
    this.settings.storage.clips_dir = dir.clone();
    this.library.rescan(std::path::Path::new(&dir));
    this.library.save();
    this.save_settings(cx);
    this.notify("Clip folder changed", true, cx);
}

/// Opens Windows' folder picker and saves clips to the folder picked.
pub(super) fn pick_clips_dir(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Use folder".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(dir) = paths.into_iter().next() else { return };
        let _ = this.update(cx, |this, cx| set_clips_dir(this, dir.to_string_lossy().into_owned(), cx));
    })
    .detach();
}

/// Settings → App → Look: your own picture for the icon in the top left.
fn app_icon_row(window: &Window, cx: &mut Context<AppView>) -> Div {
    use super::app_icon;
    let hint = format!("Your own picture in the top left: a square PNG or JPG, at least {0}×{0} pixels (up to {1}×{1}) so it stays sharp", app_icon::MIN_SIDE, app_icon::MAX_SIDE);
    let current = app_icon::picture((26. * window.scale_factor()).round() as u32);
    let mut right = div().flex().items_center().gap(px(8.));
    if let Some(picture) = current.clone() {
        right = right.child(div().size(px(26.)).flex_none().child(gpui::img(picture).size_full()));
    }
    right = right.child(button("app-icon-pick", "Choose…").on_click(cx.listener(|_, _, _, cx| pick_app_icon(cx))));
    if current.is_some() {
        right = right.child(button("app-icon-reset", "Reset").on_click(cx.listener(|this, _, _, cx| {
            app_icon::clear();
            this.notify("Luma's own icon is back", true, cx);
        })));
    }
    setting_row("App icon", &hint).child(right)
}

/// Opens Windows' file picker for a PNG or JPG to use as Luma's icon.
fn pick_app_icon(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use as icon".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        // Checking and copying a big picture takes a moment: not on the UI thread.
        let result = cx.background_executor().spawn(async move { super::app_icon::set_from(&path) }).await;
        let _ = this.update(cx, |this, cx| match result {
            Ok(()) => this.notify("Icon changed", true, cx),
            Err(e) => this.notify(e, false, cx),
        });
    })
    .detach();
}

/// Opens Windows' file picker for the game's .exe and adds it.
fn pick_game_exe(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Add game".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        let _ = this.update(cx, |this, cx| {
            let is_exe = path.extension().map(|e| e.eq_ignore_ascii_case("exe")).unwrap_or(false);
            let Some(file) = path.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()).filter(|_| is_exe) else {
                this.notify("That isn't a program: pick the game's .exe", false, cx);
                return;
            };
            let name = crate::games::name_for_exe(&path);
            add_custom_game(this, file, name, cx);
        });
    })
    .detach();
}

/// The games found on this PC (`None` until the first look is done). Looks
/// again in the background when that's a minute old.
fn games_on_this_pc(cx: &mut Context<AppView>) -> Option<std::sync::Arc<Vec<String>>> {
    thread_local!(static LOOKING: Cell<bool> = const { Cell::new(false) });
    let (found, old) = crate::launchers::on_this_pc();
    if old && !LOOKING.replace(true) {
        super::spawn_job(cx, || Ok(crate::launchers::scan_this_pc()), |_, _, _| LOOKING.set(false));
    }
    found
}

/// The games the Games section lists, only ones on this PC: the installed
/// ones found, the one running now (it may be somewhere the scan doesn't
/// look), and those added by hand.
fn games_listed(this: &AppView) -> Vec<String> {
    let mut names: Vec<String> = crate::launchers::on_this_pc().0.map(|l| l.to_vec()).unwrap_or_default();
    names.extend(this.game.iter().map(|g| g.name.clone()));
    names.extend(this.settings.custom_games.iter().map(|(_, n)| n.clone()));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

fn game_settings(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let looking = games_on_this_pc(cx).is_none();
    let names = games_listed(this);
    let unknown = this.settings.recording.record_unknown_games;
    let others = group("").child(switch("rec-unknown", "Record games Luma doesn't know", "Also record any full-screen program that isn't a browser, video player or the like", unknown, cx, |t| {
        t.settings.recording.record_unknown_games = !t.settings.recording.record_unknown_games
    }));
    let mut list = group("Your games");
    if names.is_empty() {
        list = list.child(note(if looking { "Looking for games on this PC…" } else { "No games found on this PC yet. Install one, or add it above." }));
    }
    for name in names {
        let gs = this.settings.game(&name);
        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
        // Games you added: which exe, and a way to take them off the list.
        let custom_exe = this.settings.custom_games.iter().find(|(_, n)| n == &name).map(|(e, _)| e.clone());
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(10.))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .child(name.clone())
                        .children(custom_exe.clone().map(|e| div().text_size(px(12.)).text_color(rgb(MUTED)).child(e))),
                )
                .child(chip(SharedString::from(format!("gs-rec-{name}")), "Record", gs.record).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.game_settings.entry(n1.clone()).or_default().record = !gs.record;
                    this.save_settings(cx);
                })))
                .child(chip(SharedString::from(format!("gs-ac-{name}")), "Auto-clip", gs.autoclip).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.game_settings.entry(n2.clone()).or_default().autoclip = !gs.autoclip;
                    this.save_settings(cx);
                })))
                .child(
                    chip(SharedString::from(format!("gs-len-{name}")), if gs.clip_seconds == 0 { "Default length".to_string() } else { format!("{}s clips", gs.clip_seconds) }, gs.clip_seconds != 0).on_click(cx.listener(
                        move |this, _, _, cx| {
                            // Cycles default → 15 → 30 → 60 → 120 → default.
                            let e = this.settings.game_settings.entry(n3.clone()).or_default();
                            e.clip_seconds = match e.clip_seconds {
                                0 => 15,
                                15 => 30,
                                30 => 60,
                                60 => 120,
                                _ => 0,
                            };
                            this.save_settings(cx);
                        },
                    )),
                )
                // A slot the same width on every row, so the toggles line up.
                .child(div().w(px(84.)).flex().justify_end().when_some(custom_exe, |d, exe| {
                    d.child(button(SharedString::from(format!("gs-rm-{name}")), "Remove").on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.custom_games.retain(|(e, _)| e != &exe);
                        this.save_settings(cx);
                    })))
                })),
        );
    }
    let add = group("Add a game")
        .child(note("For games Luma doesn't find by itself: pick the game's .exe (or type its name from Task Manager → Details). It's added to the list below, where recording and auto-clipping can be turned on or off."))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .pt(px(6.))
                .child(primary("game-pick", "Choose the game's .exe…").on_click(cx.listener(|_, _, _, cx| pick_game_exe(cx))))
                .child(field(this.custom_game_input.clone()).w(px(220.)))
                .child(button("game-add", "Add").on_click(cx.listener(|this, _, _, cx| {
                    let exe = this.custom_game_input.read(cx).text().trim().to_ascii_lowercase();
                    if !exe.ends_with(".exe") {
                        this.notify("Type the exe name, like mygame.exe", false, cx);
                        return;
                    }
                    let name = exe.trim_end_matches(".exe").to_string();
                    add_custom_game(this, exe, name, cx);
                    this.custom_game_input.update(cx, |i, cx| i.clear(cx));
                }))),
        );
    page("").child(others).child(add).child(list).into_any_element()
}

fn overlay(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let ov = this.settings.overlay.clone();
    let g = group("")
        .child(switch("ov-window", "Show overlay", "Notices like \"Clip saved\" over your game. Never takes focus; works in borderless and windowed games", ov.window_overlay, cx, |t| {
            t.settings.overlay.window_overlay = !t.settings.overlay.window_overlay
        }))
        .child(switch("ov-start", "Show when recording starts", "", ov.show_recording_start, cx, |t| t.settings.overlay.show_recording_start = !t.settings.overlay.show_recording_start))
        .child(switch("ov-mic", "Warn when your mic isn't recorded", "When it's unplugged or turned off while recording, or silent since the start, like when it's muted", ov.mic_warning, cx, |t| {
            t.settings.overlay.mic_warning = !t.settings.overlay.mic_warning
        }))
        .child(setting_row("Position", "").child(choices(
            "corner",
            crate::overlay::corner_index(&ov.corner),
            &[("Top left", 0), ("Top right", 1), ("Bottom left", 2), ("Bottom right", 3)],
            cx,
            |t, v| t.settings.overlay.corner = ["top-left", "top-right", "bottom-left", "bottom-right"][v as usize].into(),
        )))
        .child(div().pt(px(6.)).child(button("ov-test", "Show a test notice").on_click(cx.listener(|this, _, _, _| {
            this.overlay.clip("Clip saved", "This is how notices look", "0:30");
        }))));
    let mut inj = group("In-game overlay").child(switch(
        "ov-inject",
        "Draw inside the game (DirectX 11)",
        "Also works in exclusive fullscreen. Only for the games you tick below, never for games with anti-cheat",
        ov.injected_overlay,
        cx,
        |t| t.settings.overlay.injected_overlay = !t.settings.overlay.injected_overlay,
    ));
    if ov.injected_overlay {
        let mut row = div().flex().flex_wrap().gap(px(6.)).pt(px(6.));
        for gm in crate::games::GAMES.iter().filter(|g| !g.anti_cheat) {
            for exe in gm.exes {
                let on = ov.inject_allow.iter().any(|a| a == exe);
                let exe_s = exe.to_string();
                row = row.child(chip(SharedString::from(format!("inj-{exe}")), gm.name.to_string(), on).on_click(cx.listener(move |this, _, _, cx| {
                    let list = &mut this.settings.overlay.inject_allow;
                    if let Some(i) = list.iter().position(|a| a == &exe_s) {
                        list.remove(i);
                    } else {
                        list.push(exe_s.clone());
                    }
                    this.save_settings(cx);
                })));
            }
        }
        inj = inj.child(row).child(muted("Games with anti-cheat (Valorant, League, CS2, Fortnite, Apex…) can't be picked; they always use the regular overlay."));
        if let Some(n) = &this.inject_note {
            inj = inj.child(muted(n.clone()));
        }
    }
    let mut kbm = group("Keyboard & mouse overlay").child(switch(
        "ov-kbm",
        "Show my keys and clicks in clips",
        "Draws the keys and mouse buttons you press into your recordings, like Medal. Safe with anti-cheat",
        ov.input_overlay,
        cx,
        |t| t.settings.overlay.input_overlay = !t.settings.overlay.input_overlay,
    ));
    if ov.input_overlay {
        kbm = kbm.child(setting_row("Position", "Corner of the video").child(choices(
            "kbm-corner",
            crate::overlay::corner_index(&ov.input_corner),
            &[("Top left", 0), ("Top right", 1), ("Bottom left", 2), ("Bottom right", 3)],
            cx,
            |t, v| t.settings.overlay.input_corner = ["top-left", "top-right", "bottom-left", "bottom-right"][v as usize].into(),
        )));
    }
    page("").child(g).child(kbm).child(inj).into_any_element()
}

fn storage(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let st = this.settings.storage.clone();
    let free = crate::system::free_space(&st.clips_dir).map(crate::library::human_size).unwrap_or_else(|| "?".into());
    page("")
        .child(
            group("Clip folder")
                .child(note(format!("{} clips using {} · {} free on this drive", this.library.clips.len(), crate::library::human_size(this.library.total_bytes()), free)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .pt(px(6.))
                        // Streamer mode hides the path (it can show your Windows user name).
                        .child(if this.settings.app.streamer_mode {
                            div().flex_1().flex().items_center().child(muted("Folder hidden by streamer mode")).into_any_element()
                        } else {
                            field(this.clips_dir_input.clone()).flex_1().into_any_element()
                        })
                        .when(!this.settings.app.streamer_mode, |d| {
                            d.child(button("dir-save", "Use").on_click(cx.listener(|this, _, _, cx| {
                                let d = this.clips_dir_input.read(cx).text().trim().to_string();
                                set_clips_dir(this, d, cx);
                            })))
                        })
                        // Not in streamer mode: Windows' folder picker shows the path.
                        .when(!this.settings.app.streamer_mode, |d| d.child(button("dir-browse", "Browse").on_click(cx.listener(|_, _, _, cx| pick_clips_dir(cx)))))
                        .child(button("dir-open", "Open").on_click(cx.listener(|this, _, _, _| {
                            let _ = std::fs::create_dir_all(&this.settings.storage.clips_dir);
                            crate::win::shell_open(&this.settings.storage.clips_dir);
                        }))),
                ),
        )
        .child(
            group("Storage limit")
                .child(setting_row("Space for clips", "").child(choices(
                    "limit",
                    st.limit_gb,
                    &[("No limit", 0), ("25 GB", 25), ("50 GB", 50), ("100 GB", 100), ("250 GB", 250), ("500 GB", 500)],
                    cx,
                    |t, v| t.settings.storage.limit_gb = v,
                )))
                .child(switch("autodel", "Free up space automatically", "When over the limit, move the oldest clips to the Recycle Bin. Favorites are never removed", st.auto_delete, cx, |t| {
                    t.settings.storage.auto_delete = !t.settings.storage.auto_delete
                }))
                .child(switch("onlylong", "Only remove full-length recordings", "", st.only_delete_long, cx, |t| t.settings.storage.only_delete_long = !t.settings.storage.only_delete_long)),
        )
        .child(
            group("File names").child(note("Use {game}, {date}, {time} and {event}. Example: {game} {event} {date}")).child(
                div().flex().gap(px(6.)).pt(px(6.)).child(field(this.file_name_input.clone()).flex_1()).child(button("fname", "Save").on_click(cx.listener(|this, _, _, cx| {
                    this.settings.storage.file_name = this.file_name_input.read(cx).text().trim().to_string();
                    this.save_settings(cx);
                    let example = crate::capture::session::file_name(&this.settings.storage.file_name, "VALORANT", "Ace");
                    this.notify(format!("Example: {example}.mp4"), true, cx);
                }))),
            ),
        )
        .into_any_element()
}

fn uploads(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let u = this.settings.upload.clone();
    page(if this.medal.signed_in() { "" } else { "Sign in on the Medal page to upload." })
        .child(
            group("")
                .child(setting_row("Make a Medal share link", "Uploads the clip to Medal so it has a medal.tv link you can send. Goes slower while you're in a game").child(choices(
                    "autoup",
                    u.auto_upload,
                    &[("Only when I ask", AutoUpload::Off), ("For every clip", AutoUpload::All), ("For auto-clips", AutoUpload::AutoClipsOnly)],
                    cx,
                    |t, v| t.settings.upload.auto_upload = v,
                )))
                .child(setting_row("New links are", "Link only: just people you send it to can watch. You can post any clip to your profile later").child(choices(
                    "priv",
                    match u.privacy.as_str() {
                        "public" => "public",
                        "private" => "private",
                        _ => "unlisted",
                    },
                    &[("Link only", "unlisted"), ("On my profile", "public"), ("Private", "private")],
                    cx,
                    |t, v| t.settings.upload.privacy = v.to_string(),
                )))
                .child(setting_row("Who can comment", "").child(choices(
                    "comm",
                    match u.comments.as_str() {
                        "followers-only" => "followers-only",
                        "following-only" => "following-only",
                        "closed" => "closed",
                        _ => "open",
                    },
                    &[("Everyone", "open"), ("Followers", "followers-only"), ("People I follow", "following-only"), ("No one", "closed")],
                    cx,
                    |t, v| t.settings.upload.comments = v.to_string(),
                )))
                .child(switch("copylink", "Copy the share link when it's ready", "", u.auto_copy_links, cx, |t| t.settings.upload.auto_copy_links = !t.settings.upload.auto_copy_links)),
        )
        .child(
            group("Account privacy").child(note("Profile privacy, blocked users and sessions are managed on medal.tv.")).child(
                div().pt(px(6.)).child(button("privacy-web", "Open privacy settings on medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv/settings/privacy-and-security")))),
            ),
        )
        .into_any_element()
}

fn account(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let streamer = this.settings.app.streamer_mode;
    let signed_in = this.medal.signed_in();
    let mut g = group("");
    if signed_in {
        let (name, handle) = this
            .medal
            .user
            .as_ref()
            .map(|u| (if u.display_name.is_empty() { u.name.clone() } else { u.display_name.clone() }, u.name.clone()))
            .unwrap_or_default();
        let hint = if streamer { "Hidden by streamer mode".to_string() } else { format!("@{handle}") };
        g = g.child(
            setting_row(if streamer { "Signed in".to_string() } else { name }, &hint).child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button("acct-web", "Manage on medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv/settings/my-account"))))
                    .child(danger("acct-out", "Sign out").on_click(cx.listener(|this, _, _, cx| {
                        let client = this.medal.client.clone();
                        std::thread::spawn(move || {
                            let mut c = crate::medal::Client::snapshot(&client);
                            c.logout();
                            client.lock().session = None;
                        });
                        this.medal.user = None;
                        this.notify("Signed out of Medal", true, cx);
                    }))),
            ),
        );
    } else {
        g = g.child(setting_row("Not signed in", "Sign in on the Medal page").child(button("acct-go", "Go to Medal").on_click(cx.listener(|this, _, _, cx| {
            this.page = super::Page::Medal;
            cx.notify();
        }))));
    }
    let mut conns = group("Connected accounts").child(note("Accounts linked to your Medal profile (Discord, Steam, Riot, Xbox…). Linking a new one is done on medal.tv."));
    match this.medal.connections() {
        Some(list) if !list.is_empty() => {
            for c in list {
                conns = conns.child(div().flex().items_center().gap(px(10.)).py(px(3.)).child(div().w(px(120.)).text_size(px(13.)).child(c.0.clone())).child(muted(if streamer { "•••".into() } else { c.1.clone() })));
            }
        }
        Some(_) => conns = conns.child(muted("No connected accounts.")),
        None if signed_in => conns = conns.child(muted("Loading…")),
        None => {}
    }
    conns = conns.child(div().pt(px(6.)).child(button("conn-web", "Manage connections on medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv/settings/connected-accounts")))));
    page("").child(g).child(conns).into_any_element()
}

fn notifications(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let a = this.settings.app.clone();
    page("")
        .child(
            group("")
                .child(switch("popups", "Notification pop-ups", "Show a Windows notification for new Medal likes, comments, follows and messages", a.notification_popups, cx, |t| {
                    t.settings.app.notification_popups = !t.settings.app.notification_popups
                })),
        )
        .child(
            group("Email & push").child(note("Which emails and phone notifications Medal sends you is set on medal.tv.")).child(
                div().pt(px(6.)).child(button("notes-web", "Open notification settings on medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv/settings/notification-preferences")))),
            ),
        )
        .into_any_element()
}

/// The added folders: each with what's in it, and adding and removing them.
fn folders(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    // Streamer mode hides paths (they can show your Windows user name).
    let hidden = this.settings.app.streamer_mode;
    let mut list = group("Folders");
    list = list.child(
        setting_row("Show clips from other folders", "Videos and screenshots in these folders, and the folders inside them, show on the Clips page. Files stay where they are: Luma never moves them or deletes them to free up space")
            .when(!hidden, |d| d.child(primary("folder-add", "Add folder…").on_click(cx.listener(|_, _, _, cx| pick_folders(cx))))),
    );
    for (i, dir) in this.settings.storage.folders.clone().into_iter().enumerate() {
        let root = std::path::Path::new(&dir);
        let (mut videos, mut shots) = (0, 0);
        for c in this.library.clips.iter().filter(|c| c.source == crate::folders::SOURCE && crate::folders::inside(&c.path, root)) {
            if c.screenshot { shots += 1 } else { videos += 1 }
        }
        let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        // Files that aren't shown from here: Luma has them from elsewhere.
        let seen = this.folders_seen.get(&dir).copied();
        let already = seen.map(|(_, files)| files.saturating_sub(videos + shots)).unwrap_or(0);
        let (state, color) = match seen {
            Some((false, _)) => ("Can't be read right now. Its clips come back when the folder does".to_string(), RED),
            None if videos + shots == 0 => ("Looking…".to_string(), MUTED),
            _ if videos + shots + already == 0 => ("No videos or screenshots here yet".to_string(), MUTED),
            _ => {
                let mut parts: Vec<String> = [(videos, "video"), (shots, "screenshot")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| count(*n, w)).collect();
                if already > 0 {
                    parts.push(format!("{already} already in Luma, shown once"));
                }
                (parts.join(", "), MUTED)
            }
        };
        let (open, remove) = (dir.clone(), dir.clone());
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(10.))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(div().flex_none().child(super::icons::icon("folder", 16., rgb(MUTED))))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().text_size(px(13.)).truncate().child(if hidden { format!("Folder {}", i + 1) } else { dir.clone() }))
                        .child(div().text_size(px(12.)).text_color(rgb(color)).child(state)),
                )
                .when(!hidden, |d| d.child(button(SharedString::from(format!("folder-open-{i}")), "Open").on_click(cx.listener(move |_, _, _, _| { crate::win::shell_open(&open); }))))
                .child(button(SharedString::from(format!("folder-rm-{i}")), "Remove").on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.storage.folders.retain(|d| d != &remove);
                    this.save_settings(cx);
                    this.folders_changed(cx);
                    this.notify("Folder removed from Luma. Its files are still where they were", true, cx);
                }))),
        );
    }
    if hidden {
        return list.child(note("Adding folders is off in streamer mode, so paths don't show"));
    }
    list
}

/// Adds folders to the Clips page, saying why when one can't be.
fn add_folders(this: &mut AppView, dirs: Vec<String>, cx: &mut Context<AppView>) {
    let mut added = 0;
    for dir in dirs {
        let clips_dir = std::path::PathBuf::from(this.settings.clips_dir());
        if let Some(why) = crate::folders::refuse(&dir, &this.settings.storage.folders, &clips_dir) {
            this.notify(why, false, cx);
            continue;
        }
        // Folders inside the new one are part of it now.
        this.settings.storage.folders.retain(|d| !crate::folders::inside(std::path::Path::new(d), std::path::Path::new(&dir)));
        this.settings.storage.folders.push(dir);
        added += 1;
    }
    if added > 0 {
        this.save_settings(cx);
        this.folders_changed(cx);
    }
}

fn pick_folders(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: true, prompt: Some("Add folder".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let _ = this.update(cx, |this, cx| add_folders(this, paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect(), cx));
    })
    .detach();
}

fn clips_page(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let c = this.settings.clips.clone();
    page("")
        .child(folders(this, cx))
        .child(
            group("Layout")
                .child(switch("show-top", "Show the big clip and recent clips", "Off: the page starts with the filters and the grid, with more room for clips", !c.hide_top, cx, |t| t.settings.clips.hide_top = !t.settings.clips.hide_top)),
        )
        .child(
            group("Autoplay")
                .child(switch("autoplay-big", "Play the big clip by itself", "The clip at the top of the Clips page plays, muted, while Luma is in front", c.autoplay_big, cx, |t| t.settings.clips.autoplay_big = !t.settings.clips.autoplay_big))
                .child(switch("autoplay-hover", "Play clips on hover", "A clip in the grid plays, muted, while the mouse rests on it", c.autoplay_hover, cx, |t| t.settings.clips.autoplay_hover = !t.settings.clips.autoplay_hover)),
        )
        .into_any_element()
}

fn windows_settings(this: &mut AppView, window: &Window, cx: &mut Context<AppView>) -> AnyElement {
    let a = this.settings.app.clone();
    let elevated = crate::system::is_elevated();
    page("")
        .child(
            group("Startup and window")
                .child(switch("autolaunch", "Launch automatically", "Start Luma when Windows starts", a.launch_automatically, cx, |t| t.settings.app.launch_automatically = !t.settings.app.launch_automatically))
                .child(switch("startmin", "Start minimized", "Start in the tray instead of opening the window", a.start_minimized, cx, |t| t.settings.app.start_minimized = !t.settings.app.start_minimized))
                .child(switch("quitclose", "Quit on close", "Off: closing the window keeps Luma recording in the tray", a.quit_on_close, cx, |t| t.settings.app.quit_on_close = !t.settings.app.quit_on_close))
                .child(switch("autofocus", "Auto focus", "Bring Luma to the front when your game closes", a.auto_focus, cx, |t| t.settings.app.auto_focus = !t.settings.app.auto_focus)),
        )
        .child(
            group("Privacy")
                .child(switch("streamer", "Streamer mode", "Hide your name, email and folder paths on screen", a.streamer_mode, cx, |t| t.settings.app.streamer_mode = !t.settings.app.streamer_mode))
                .child(switch(
                    "discord",
                    "Discord Rich Presence",
                    "Your Discord status shows the game you're clipping, how long you've played and how many clips you saved",
                    a.discord_presence,
                    cx,
                    |t| t.settings.app.discord_presence = !t.settings.app.discord_presence,
                )),
        )
        .child(group("Look").child(setting_row("Theme", "Luma's colours, or one of the most popular VS Code themes").child(theme_dropdown(this, cx))).child(custom_theme(this, cx)).child(app_icon_row(window, cx)).child(switch(
            "animations",
            "Animations",
            if a.performance_mode { "Off while Performance mode is on" } else { "Switches slide, menus fade and drop open, buttons flash, clips slide in and out, and themes fade over" },
            a.animate(),
            cx,
            |t| {
                if !t.settings.app.performance_mode {
                    t.settings.app.animations = !t.settings.app.animations;
                }
            },
        )))
        .child(
            group("Performance")
                .child(switch(
                    "perfmode",
                    "Performance mode",
                    "A lighter Luma: turns off smooth scrolling, animations, clips playing by themselves, live sound meters, and the Medal coin's wings, spinning and GPU drawing",
                    a.performance_mode,
                    cx,
                    |t| t.settings.app.performance_mode = !t.settings.app.performance_mode,
                ))
                .child(switch(
                    "smoothscroll",
                    "Smooth scrolling",
                    if a.performance_mode { "Off while Performance mode is on" } else { "The mouse wheel glides instead of jumping" },
                    a.smooth_scrolling && !a.performance_mode,
                    cx,
                    |t| {
                        if !t.settings.app.performance_mode {
                            t.settings.app.smooth_scrolling = !t.settings.app.smooth_scrolling;
                        }
                    },
                ))
                .child(switch("gamemode", "Disable Windows Game Mode", "Game Mode can make recordings stutter on some PCs", a.disable_game_mode, cx, |t| {
                    t.settings.app.disable_game_mode = !t.settings.app.disable_game_mode;
                    if !t.settings.app.disable_game_mode {
                        crate::system::set_game_mode(true);
                    }
                }))
                .child(switch(
                    "admin",
                    "Always run as administrator",
                    if elevated { "Running as administrator now" } else { "Needed to record games that run as administrator. Windows asks each time Luma starts" },
                    a.run_as_admin,
                    cx,
                    |t| t.settings.app.run_as_admin = !t.settings.app.run_as_admin,
                )),
        )
        .child(updates_group(this, cx))
        .into_any_element()
}

/// Luma's own updates: automatic or not, the version, and check / restart.
fn updates_group(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    use super::UpdateState;
    let on = this.settings.app.auto_update;
    let ver = |v: (u32, u32, u32)| crate::updater::version_string(v);
    let status = match &this.update {
        UpdateState::Idle => String::new(),
        UpdateState::Checking => "Checking…".into(),
        UpdateState::UpToDate => "You have the newest version".into(),
        UpdateState::Downloading(v, p) => format!("Downloading {}… {}%", ver(*v), p.load(std::sync::atomic::Ordering::Relaxed) / 10),
        UpdateState::Ready(v) => format!("Luma {} is downloaded and checked: restart to install it", ver(*v)),
        UpdateState::Failed(e) => format!("Last check failed: {e}"),
    };
    let ready = matches!(this.update, UpdateState::Ready(_));
    let label = format!("Luma {}", env!("CARGO_PKG_VERSION"));
    group("Updates")
        .child(switch("autoupdate", "Update automatically", "New versions install when Luma restarts", on, cx, |t| {
            t.settings.app.auto_update = !t.settings.app.auto_update
        }))
        .child(
            setting_row(label, &status).child(if ready {
                primary("upd-restart", "Restart to update").on_click(cx.listener(|this, _, _, cx| this.restart_to_update(cx)))
            } else {
                button("upd-check", "Check for updates").on_click(cx.listener(|this, _, _, cx| this.check_for_update(true, cx)))
            }),
        )
}

fn voice(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let v = this.settings.voice.clone();
    let mut g = group("")
        .child(switch("voice-on", "Voice clipping", "Say the phrase out loud to save a clip. Uses Windows' offline speech recognition; nothing leaves your PC", v.enabled, cx, |t| t.settings.voice.enabled = !t.settings.voice.enabled))
        .child(note(format!("Phrase: \"{}\" (\"clip that\" also works)", v.phrase)))
        .child(div().flex().gap(px(6.)).pt(px(6.)).child(field(this.phrase_input.clone()).flex_1()).child(button("phrase-save", "Save phrase").on_click(cx.listener(|this, _, _, cx| {
            let p = this.phrase_input.read(cx).text().trim().to_string();
            if p.split_whitespace().count() < 2 {
                this.notify("Use at least two words so it doesn't trigger by accident", false, cx);
                return;
            }
            this.settings.voice.phrase = p;
            this.save_settings(cx);
        }))));
    if v.enabled {
        g = g.child(match &this.voice_error {
            Some(e) => muted(format!("Not listening: {e}. Check Windows Settings → Privacy → Microphone (desktop apps) and that English speech recognition is installed.")).text_color(rgb(RED)),
            None => muted("Listening.").text_color(rgb(ACCENT)),
        });
    }
    page("").child(g).into_any_element()
}

fn advanced(_this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    page("")
        .child(
            group("")
                .child(setting_row("Get started", "The first steps from when Luma was new").child(button("welcome-again", "Show again").on_click(cx.listener(|this, _, _, cx| {
                    this.welcome = Some(0);
                    cx.notify();
                }))))
                .child(setting_row("App data folder", "Settings, clip list, thumbnails").child(button("datadir", "Open folder").on_click(cx.listener(|_, _, _, _| {
                    crate::win::shell_open(&crate::paths::data_dir().to_string_lossy());
                }))))
                .child(setting_row("Thumbnail cache", "Thumbnails are rebuilt when needed").child(button("thumbs", "Clear").on_click(cx.listener(|this, _, _, cx| {
                    let _ = std::fs::remove_dir_all(crate::paths::thumbs_dir());
                    let _ = std::fs::remove_dir_all(crate::paths::cache_dir());
                    this.notify("Cache cleared", true, cx);
                }))))
                .child(setting_row("Reset settings", "Every setting back to default (clips are kept)").child(danger("reset", "Reset").on_click(cx.listener(|this, _, _, cx| {
                    crate::settings::reset();
                    this.settings = crate::settings::Settings::default();
                    this.save_settings(cx);
                    this.notify("Settings reset", true, cx);
                })))),
        )
        .child(muted(format!("Luma v{} · data in {}", env!("CARGO_PKG_VERSION"), crate::paths::data_dir().display())))
        .into_any_element()
}

/// Sharing clips with the Medal app installed on this PC.
fn medal_app_group(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    let st = this.settings.storage.clone();
    if !crate::medal_local::installed() {
        return group("Medal app on this PC").child(muted("The Medal app isn't installed here, so there's nothing to share with."));
    }
    let from_medal = this.library.clips.iter().filter(|c| c.source == "medal").count();
    group("Medal app on this PC")
        .child(switch("show-medal", "Show Medal's clips in Luma", &format!("Clips you recorded with Medal appear in your library ({from_medal} now). Their files stay in Medal's folder"), st.show_medal_clips, cx, |t| {
            t.settings.storage.show_medal_clips = !t.settings.storage.show_medal_clips
        }))
        .child(switch("add-medal", "Show Luma's clips in Medal", "Luma adds its clips to Medal's library like Medal's own Import (no copies). Restart Medal to see new ones", st.add_to_medal, cx, |t| {
            t.settings.storage.add_to_medal = !t.settings.storage.add_to_medal
        }))
        .child(
            div().pt(px(6.)).child(button("medal-undo", "Remove Luma's clips from Medal").on_click(cx.listener(|this, _, _, cx| {
                this.settings.storage.add_to_medal = false;
                this.save_settings(cx);
                super::spawn_job(cx, crate::medal_local::remove_luma_clips, |this, r, cx| match r {
                    Ok(n) => {
                        // Not deleted in Medal: they may be added again later.
                        for c in this.library.clips.iter_mut() {
                            c.in_medal = None;
                        }
                        this.library.save();
                        this.notify(format!("Removed {n} Luma clip(s) from Medal's library (the files are kept)"), true, cx)
                    }
                    Err(e) => this.notify(format!("Couldn't change Medal's library: {e:#}"), false, cx),
                });
            }))),
        )
}

/// "150" -> "2:30", "45" -> "45s", "120" -> "2 min".
fn clip_len_label(v: u32) -> String {
    match (v / 60, v % 60) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m}:{s:02}"),
    }
}

/// Settings volume sliders go up to 200 %, like the editor's.
const MAX_VOLUME: f32 = 2.0;

fn volume_mut(this: &mut AppView, k: usize) -> &mut f32 {
    if k == 0 {
        &mut this.settings.audio.system_volume
    } else {
        &mut this.settings.audio.mic_volume
    }
}

fn set_volume_at(this: &mut AppView, k: usize, x: Pixels) {
    let Some(b) = this.vol_bounds[k].get() else { return };
    let f = ((x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
    let mut v = (f * MAX_VOLUME * 100.0).round() / 100.0;
    // A little pull towards 100 %.
    if (v - 1.0).abs() < 0.04 {
        v = 1.0;
    }
    *volume_mut(this, k) = v;
    // Heard right away while recording; written to disk when the drag ends.
    this.recorder.apply_live(&this.settings.audio);
}

/// Mute button, slider (mark at 100 %) and percentage, the same as the editor's tracks.
fn volume_slider(this: &AppView, k: usize, v: f32, cx: &mut Context<AppView>) -> Div {
    let frac = (v / MAX_VOLUME).clamp(0.0, 1.0);
    let muted = v <= 0.001;
    let bounds = this.vol_bounds[k].clone();
    let slider = div()
        .id(SharedString::from(format!("set-vol-{k}")))
        .relative()
        .w(px(240.))
        .h(px(24.))
        .flex_none()
        .cursor_pointer()
        .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
        .child(div().absolute().left_0().right_0().top(px(9.)).h(px(6.)).rounded(px(3.)).bg(rgb(BORDER_2)))
        .child(div().absolute().left_0().top(px(9.)).h(px(6.)).rounded(px(3.)).w(gpui::relative(frac)).bg(rgb(if muted { MUTED } else { ACCENT })))
        .child(div().absolute().left(gpui::relative(1.0 / MAX_VOLUME)).top(px(5.)).h(px(14.)).w(px(2.)).ml(px(-1.)).bg(rgba(0xf4f1ec55)))
        .child(div().absolute().left(gpui::relative(frac)).top(px(4.)).ml(px(-8.)).size(px(16.)).rounded(px(99.)).bg(rgb(TEXT)).border_2().border_color(rgb(BG)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            this.vol_drag = Some(k);
            set_volume_at(this, k, e.position.x);
            cx.notify();
        }));
    let mute_btn = div()
        .id(SharedString::from(format!("set-mute-{k}")))
        .size(px(32.))
        .flex_none()
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BORDER)))
        .child(super::icons::icon(if muted { "mute" } else { "volume" }, 18., rgb(if muted { MUTED } else { TEXT })))
        .on_click(cx.listener(move |this, _, _, cx| {
            let v = volume_mut(this, k);
            *v = if *v > 0.001 { 0.0 } else { 1.0 };
            this.save_settings(cx);
        }));
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(mute_btn)
        .child(slider)
        .child(div().w(px(48.)).text_size(px(13.)).text_color(rgb(if muted { MUTED } else { SOFT })).child(if muted { "Muted".to_string() } else { format!("{:.0}%", v * 100.0) }))
}

/// The dropdown under the top bar's status pill: pause the replay buffer,
/// the quality, and the two volumes over their live sound levels.
pub fn recording_menu(this: &AppView, cx: &mut Context<AppView>) -> gpui::Stateful<Div> {
    let a = &this.settings.audio;
    let r = &this.settings.recording;
    let paused = this.is_paused();
    let rule = || div().flex_none().h(px(1.)).bg(rgb(LINE));
    // Every button in the menu looks the same: full width, icon and label.
    let menu_button = |id: &'static str, glyph: &'static str, label: SharedString| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(38.))
            .px(px(12.))
            .rounded(px(10.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(PANEL_2)).border_color(rgb(MUTED)))
            .child(super::icons::icon(glyph, 15., rgb(TEXT)))
            .child(div().flex_1().child(label))
            .relative()
            .active(|s| s.opacity(0.85))
            .children(flash(id, 10., TEXT))
            .on_mouse_down(MouseButton::Left, move |_, _, _| pulse(id))
    };

    let pause = menu_button("rec-pause", if paused { "play" } else { "pause" }, (if paused { "Resume buffer" } else { "Pause buffer" }).into())
        .on_click(cx.listener(move |this, _, _, cx| this.set_paused(!paused, cx)));
    // A full-length recording, beside the buffer: start, or stop with how long it ran.
    let session = this.recorder.session_running();
    let full_label: SharedString = match session {
        Some(d) => format!("Stop ({})", duration(d.as_secs_f64())).into(),
        None => "Full recording".into(),
    };
    let full = menu_button("rec-full", if session.is_some() { "stop" } else { "rec" }, full_label)
        .when(session.is_some(), |d| d.border_color(rgb(ACCENT)))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_session(cx)));
    let buttons = div().flex().gap(px(8.)).child(pause.flex_1()).child(full.flex_1());

    // Quality: a dropdown of the presets; Custom opens the Recording settings.
    let open = this.settings_menu == Some("rec-quality");
    let name = |p: &str| format!("{}{}", p[..1].to_uppercase(), &p[1..]);
    let spec = format!("{} · {} fps · {} Mbps", res_label(r.height), r.fps, r.bitrate_mbps);
    let current = if r.preset == "custom" { "Custom".to_string() } else { name(&r.preset) };
    let mut quality = div().flex().flex_col().gap(px(4.)).child(
        menu_button("rec-quality", "film", "Quality".into())
            .child(div().text_color(rgb(SOFT)).font_weight(FontWeight::MEDIUM).child(format!("{current} · {spec}")))
            .child(super::icons::icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(MUTED)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_menu = if this.settings_menu == Some("rec-quality") { None } else { Some("rec-quality") };
                cx.notify();
            })),
    );
    if open {
        let option = |id: SharedString, label: String, detail: String, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(12.))
                .rounded(px(8.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(PANEL_2)))
                .hover(|s| s.bg(rgb(BORDER)))
                .child(div().w(px(16.)).flex_none().children(on.then(|| super::icons::icon("check", 14., rgb(ACCENT)))))
                .child(div().flex_1().child(label))
                .child(div().text_color(rgb(MUTED)).font_weight(FontWeight::MEDIUM).child(detail))
        };
        let mut list = div().flex().flex_col().gap(px(4.));
        for (p, h, fps, br) in PRESETS {
            list = list.child(option(SharedString::from(format!("rec-q-{p}")), name(p), format!("{} · {fps} fps · {br} Mbps", res_label(*h)), r.preset == *p).on_click(cx.listener(move |this, _, _, cx| {
                let r = &mut this.settings.recording;
                r.preset = p.to_string();
                r.height = *h;
                r.fps = *fps;
                r.bitrate_mbps = *br;
                this.settings_menu = None;
                this.save_settings(cx);
            })));
        }
        list = list.child(option("rec-q-custom".into(), "Custom".into(), "In settings".into(), r.preset == "custom").on_click(cx.listener(|this, _, _, cx| {
            open_settings(this, Section::Recorder);
            cx.notify();
        })));
        quality = quality.child(drop_in(list, "rec-quality"));
    }

    let mic_level = this.recorder.mic.level.load(std::sync::atomic::Ordering::Relaxed);
    let sys_level = this.recorder.system.level.load(std::sync::atomic::Ordering::Relaxed);

    div()
        .id("rec-menu")
        .w(px(380.))
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        // Dragging a volume slider: follow the mouse; save on release.
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let Some(k) = this.vol_drag else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                this.vol_drag = None;
                this.save_settings(cx);
                return;
            }
            set_volume_at(this, k, e.position.x);
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.vol_drag.take().is_some() {
                this.save_settings(cx);
            }
        }))
        .child(buttons)
        .child(quality)
        .child(rule())
        .child(caps("SOUND"))
        .child(level_slider(this, 1, "Mic", a.mic_volume, mic_level, a.microphone, cx))
        .child(level_slider(this, 0, "Game", a.system_volume, sys_level, a.system_audio, cx))
        .child(menu_button("rec-advanced", "search", "Advanced settings".into()).on_click(cx.listener(|this, _, _, cx| {
            open_settings(this, Section::Audio);
            cx.notify();
        })))
}

/// Closes the status pill's menu and opens a settings section.
fn open_settings(this: &mut AppView, section: Section) {
    this.rec_menu = false;
    this.settings_menu = None;
    this.settings_section = section;
    this.page = super::Page::Settings;
}

/// A volume slider with the source's live sound level moving behind it: a
/// mute button, the name, the slider and the volume. `on` is whether that
/// source is recorded at all.
fn level_slider(this: &AppView, k: usize, label: &'static str, v: f32, level: u32, on: bool, cx: &mut Context<AppView>) -> Div {
    let frac = (v / MAX_VOLUME).clamp(0.0, 1.0);
    let muted = v <= 0.001 || !on;
    // The level as heard: the louder the volume, the further it reaches.
    let live = if muted { 0.0 } else { (level as f32 / 1000.0).min(1.0) * frac };
    let bounds = this.vol_bounds[k].clone();
    let track = div()
        .id(SharedString::from(format!("rec-vol-{k}")))
        .relative()
        .flex_1()
        .h(px(28.))
        .cursor_pointer()
        .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().right_0().bottom_0())
        // The track, the live level over it, then the volume.
        .child(div().absolute().left_0().right_0().top(px(10.)).h(px(8.)).rounded(px(4.)).bg(rgb(BORDER_2)))
        .child(div().absolute().left_0().top(px(10.)).h(px(8.)).rounded(px(4.)).w(gpui::relative(live)).bg(rgba(0x3ccf8ecc)))
        .child(div().absolute().left_0().top(px(13.)).h(px(2.)).rounded(px(1.)).w(gpui::relative(frac)).bg(rgb(if muted { MUTED } else { ACCENT })))
        .child(div().absolute().left(gpui::relative(frac)).top(px(6.)).ml(px(-8.)).size(px(16.)).rounded(px(99.)).bg(rgb(TEXT)).border_2().border_color(rgb(PANEL)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            this.vol_drag = Some(k);
            set_volume_at(this, k, e.position.x);
            cx.notify();
        }));
    let mute = div()
        .id(SharedString::from(format!("rec-mute-{k}")))
        .size(px(28.))
        .flex_none()
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(BORDER)))
        .child(super::icons::icon(if muted { "mute" } else { "volume" }, 16., rgb(if muted { MUTED } else { TEXT })))
        .on_click(cx.listener(move |this, _, _, cx| {
            let v = volume_mut(this, k);
            *v = if *v > 0.001 { 0.0 } else { 1.0 };
            this.save_settings(cx);
        }));
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(mute)
        .child(div().w(px(40.)).flex_none().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(label))
        .child(track)
        .child(div().w(px(44.)).flex_none().text_size(px(12.)).text_color(rgb(if muted { MUTED } else { SOFT })).child(if !on { "Off".to_string() } else if v <= 0.001 { "Muted".to_string() } else { format!("{:.0}%", v * 100.0) }))
}
