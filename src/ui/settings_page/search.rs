//! Finding a setting: the box above the section list.

use super::*;

/// A setting (or a heading) search can find.
#[derive(Clone)]
pub struct Found {
    pub(super) section: Section,
    pub(super) label: String,
    pub(super) hint: String,
    /// The heading it's under ("" at the top of the page).
    pub(super) group: String,
    /// A heading itself, not a setting.
    pub(super) heading: bool,
}

thread_local! {
    /// While the pages are built for the list: the section, the heading
    /// being filled, and what's been found.
    static HARVEST: RefCell<Option<(Section, String, Vec<Found>)>> = const { RefCell::new(None) };
    /// Every setting, built when a search starts (dropped when the box empties).
    static INDEX: RefCell<Option<Vec<Found>>> = const { RefCell::new(None) };
    /// The setting just picked from the results: (label, when), to scroll to
    /// and flash it; and whether it's been scrolled to.
    pub(super) static FIND: RefCell<Option<(String, Instant, bool)>> = const { RefCell::new(None) };
    /// Where the picked setting was drawn (window y), once it has been.
    pub(super) static FIND_AT: Cell<Option<f32>> = const { Cell::new(None) };
    /// The settings body's scroll position, to bring the picked one into view.
    pub(super) static BODY_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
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
pub(super) const FIND_FLASH: Duration = Duration::from_millis(1800);

pub(super) fn note_found(label: &str, hint: &str, heading: bool) {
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
pub(super) fn find_mark(el: Div, label: &str) -> Div {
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
pub(super) fn section_body(this: &mut AppView, sec: Section, wide: bool, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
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
            note_found(crate::ui::whats_new::HISTORY, "", true);
            let notes = crate::ui::whats_new::history(this, cx);
            note_found("Troubleshooting", "", true);
            parts(w, vec![(crate::ui::whats_new::HISTORY, notes), ("Troubleshooting", advanced(this, cx))])
        }
        Section::Reports => parts(crate::ui::report_page::page(this, cx), vec![]),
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

pub(super) fn section_name(sec: Section) -> &'static str {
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
pub(in crate::ui) fn show_setting(this: &mut AppView, sec: Section, label: &str) {
    this.page = crate::ui::Page::Settings;
    this.settings_section = sec;
    this.settings_menu = None;
    this.cancel_rebind();
    FIND.with(|x| *x.borrow_mut() = Some((label.to_string(), Instant::now(), false)));
    FIND_AT.set(None);
}

/// Opens the section of `f`, scrolls to it and flashes it.
fn open_found(this: &mut AppView, f: &Found, window: &mut Window, cx: &mut Context<AppView>) {
    this.settings_section = f.section;
    this.settings_menu = None;
    this.cancel_rebind();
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
pub(super) fn search_nav(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> (AnyElement, Option<AnyElement>) {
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
                .child(div().flex_none().child(crate::ui::icons::icon("search", 15., rgb(MUTED))))
                .child(div().flex_1().min_w(px(0.)).child(this.settings_search.clone())),
        )
        .into_any_element();
    if query.trim().is_empty() {
        INDEX.with(|i| *i.borrow_mut() = None);
        // Emptied without picking a result: back to where the search began.
        if let Some((before, _)) = PREVIEW.with(|p| p.borrow_mut().take()) {
            this.settings_section = before;
            this.cancel_rebind();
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
            this.cancel_rebind();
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
