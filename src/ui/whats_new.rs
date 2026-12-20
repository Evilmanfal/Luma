//! What's new. After Luma updates, a sheet shows what changed in the new
//! version, once. Settings → App → What's new lists every release's notes.
//!
//! The notes are release-notes/v*.md, built into luma.exe by build.rs: the
//! same files the GitHub releases are made from, without the install text
//! release.ps1 adds there. A line is a change, with a title, its text and an
//! icon (`- **Groups:** Sort clips... <!-- layers -->`; GitHub hides the
//! icon's comment), or, without a title, a small note under the changes.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString, Window};

use super::icons::icon;
use super::settings_page::animating;
use super::theme::*;
use super::AppView;

include!(concat!(env!("OUT_DIR"), "/release_notes.rs"));

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One release's notes, read from its file.
#[derive(Debug, Default, PartialEq)]
pub struct Notes {
    /// Changes with a title: (title, text, icon).
    pub changes: Vec<(String, String, &'static str)>,
    /// Lines without a title: fixes and smaller changes.
    pub also: Vec<String>,
}

/// Reads a notes file: one change a line starting "- " (a line indented
/// under it carries on its text).
pub fn parse(md: &str) -> Notes {
    let mut lines: Vec<String> = Vec::new();
    for line in md.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            lines.push(rest.trim().to_string());
        } else if !t.is_empty() && line.starts_with([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                last.push(' ');
                last.push_str(t);
            }
        }
    }
    let mut notes = Notes::default();
    for mut t in lines {
        // The icon, in a comment at the end.
        let mut name = None;
        if let (Some(i), true) = (t.rfind("<!--"), t.ends_with("-->")) {
            name = Some(t[i + 4..t.len() - 3].trim().to_string());
            t = t[..i].trim_end().to_string();
        }
        let t = t.replace('`', "");
        let titled = t.strip_prefix("**").and_then(|rest| rest.find("**").map(|end| (&rest[..end], &rest[end + 2..])));
        match titled {
            Some((title, text)) => {
                let title = title.trim().trim_end_matches(':').trim().to_string();
                let text = text.trim_start_matches(':').trim().replace("**", "");
                notes.changes.push((title, text, icon_for(name.as_deref().unwrap_or(""))));
            }
            None => notes.also.push(t.replace("**", "")),
        }
    }
    notes
}

/// An icon Luma has, by the name a notes file gives it.
fn icon_for(name: &str) -> &'static str {
    match name {
        "ring" => "ring",
        "palette" => "palette",
        "layers" => "layers",
        "keyboard" => "keyboard",
        "film" => "film",
        "star" => "star",
        "folder" => "folder",
        "bell" => "bell",
        "users" => "users",
        "trophy" => "trophy",
        "crosshair" => "crosshair",
        "tag" => "tag",
        "upload" => "upload",
        "search" => "search",
        "camera" => "camera",
        "volume" => "volume",
        "snowflake" => "snowflake",
        "blossom" => "blossom",
        "captions" => "captions",
        _ => "sparkle",
    }
}

/// A release's notes file, by version.
fn notes_for(version: &str) -> Option<&'static str> {
    NOTES.iter().find(|(v, _)| *v == version).map(|(_, text)| *text)
}

/// Whether the build `now` shows `version`'s notes. Notes for the next release
/// are often written before it's out, and a build can have them already.
fn is_out(version: &str, now: &str) -> bool {
    match (crate::updater::parse_version(version), crate::updater::parse_version(now)) {
        (Some(v), Some(now)) => v <= now,
        _ => true,
    }
}

/// "1.0.0" as "1.0"; other versions as they are.
fn shown(version: &str) -> String {
    match version.strip_suffix(".0") {
        Some(short) if version.matches('.').count() == 2 => short.to_string(),
        _ => version.to_string(),
    }
}

/// Whether this version's sheet shows at start: Luma was updated to it
/// (`seen` is an older version, or none was noted but Luma ran here before
/// this version noted them), and it has notes. A new install shows nothing.
pub fn should_show(seen: &str, now: &str, ran_before: bool) -> bool {
    let (Some(now_v), true) = (crate::updater::parse_version(now), notes_for(now).is_some()) else { return false };
    match crate::updater::parse_version(seen) {
        Some(seen_v) => seen_v < now_v,
        None => ran_before,
    }
}

/// The sheet: open or not, and when that last changed.
#[derive(Default)]
pub struct Sheet {
    open: bool,
    at: Option<Instant>,
}

const OPEN_TIME: Duration = Duration::from_millis(260);
const CLOSE_TIME: Duration = Duration::from_millis(140);
/// Each change starts this long after the one before.
const STAGGER: Duration = Duration::from_millis(45);
const PANEL_W: f32 = 560.;
const LOGO: f32 = 56.;

impl Sheet {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set(&mut self, open: bool) {
        if self.open != open {
            self.open = open;
            self.at = animating().then(Instant::now);
        }
    }
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// The What's new sheet over the page, when it's open (or closing).
pub fn sheet(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let (open, at) = (this.whats_new.open, this.whats_new.at);
    let since = at.map(|a| a.elapsed());
    if !open && since.is_none_or(|s| s >= CLOSE_TIME) {
        return None;
    }
    let notes = parse(notes_for(VERSION)?);
    // No titled changes (notes written before titles): each line is a change.
    let plain = notes.changes.is_empty();
    let n = notes.changes.len() + 1;
    if since.is_some_and(|s| s < if open { OPEN_TIME + STAGGER * n as u32 } else { CLOSE_TIME }) {
        window.request_animation_frame();
    }
    // 0 to 1: how far in (or, closing, how far still in).
    let fade = |delay: Duration| -> f32 {
        match since {
            None => 1.,
            Some(s) if open => ease_out((s.saturating_sub(delay).as_secs_f32() / OPEN_TIME.as_secs_f32()).min(1.)),
            Some(s) => 1. - ease_out((s.as_secs_f32() / CLOSE_TIME.as_secs_f32()).min(1.)),
        }
    };
    let whole = fade(Duration::ZERO);
    let part = |i: usize| if open { fade(STAGGER * (i as u32 + 1)) } else { whole };
    let vh = f32::from(window.viewport_size().height);

    let head = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .children(super::mark_picture(window, LOGO).map(|p| gpui::img(p).size(px(LOGO)).flex_none()))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(ACCENT_HOVER)).child("What's new"))
                .child(div().text_size(px(28.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(format!("Luma {}", shown(VERSION)))),
        )
        .child(icon_button("whats-new-close", "x", 32.).on_click(cx.listener(|this, _, _, cx| {
            this.whats_new.set(false);
            cx.notify();
        })));

    let mut list = div().flex().flex_col().gap(px(18.));
    for (i, (title, text, ic)) in notes.changes.into_iter().enumerate() {
        let t = part(i);
        list = list.child(
            div()
                .flex()
                .gap(px(14.))
                .opacity(t)
                .mt(px(6. * (1. - t)))
                .child(div().size(px(40.)).flex_none().rounded(px(10.)).bg(rgb(PANEL_2)).flex().items_center().justify_center().child(icon(ic, 20., rgb(ACCENT_HOVER))))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(title))
                        .child(div().text_size(px(14.)).line_height(px(20.)).text_color(rgb(SOFT)).child(text)),
                ),
        );
    }
    let also = (!notes.also.is_empty()).then(|| {
        let t = part(n - 1);
        let lines = div().flex().flex_col().opacity(t);
        if plain {
            lines.gap(px(10.)).children(notes.also.into_iter().map(|line| bullet(line, 15.)))
        } else {
            lines.pt(px(16.)).border_t_1().border_color(rgb(LINE)).gap(px(6.)).children(notes.also.into_iter().map(|line| div().text_size(px(13.)).line_height(px(19.)).text_color(rgb(MUTED)).child(line)))
        }
    });
    let foot = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .id("whats-new-earlier")
                .py(px(10.))
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(SOFT))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(TEXT)).underline())
                .child("Earlier updates")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.whats_new.set(false);
                    this.whats_new_history = Some(VERSION);
                    super::settings_page::show_setting(this, super::settings_page::Section::App, HISTORY);
                    cx.notify();
                })),
        )
        .child(primary("whats-new-ok", "Got it").on_click(cx.listener(|this, _, _, cx| {
            this.whats_new.set(false);
            cx.notify();
        })));

    let panel = div()
        .id("whats-new")
        .w(px(PANEL_W))
        .max_h(px((vh - 96.).max(240.)))
        .overflow_y_scroll()
        .p(px(28.))
        .rounded(px(16.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .occlude()
        .mt(px(16. * (1. - whole)))
        .flex()
        .flex_col()
        .gap(px(24.))
        .child(head)
        .when(!plain, |d| d.child(list))
        .children(also)
        .child(foot)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
    Some(
        div()
            .id(SharedString::from("whats-new-scrim"))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0a0a0bc8))
            .opacity(whole)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.whats_new.set(false);
                cx.notify();
            }))
            .child(panel)
            .into_any_element(),
    )
}

/// One line of notes with a dot before it, at `size` px.
fn bullet(line: String, size: f32) -> gpui::Div {
    let lh = (size * 1.43).round();
    div()
        .flex()
        .gap(px(10.))
        .text_size(px(size))
        .line_height(px(lh))
        .text_color(rgb(SOFT))
        .child(div().mt(px((lh - 4.) / 2.)).size(px(4.)).flex_none().rounded(px(99.)).bg(rgb(MUTED)))
        .child(div().flex_1().min_w(px(0.)).child(line))
}

/// The heading of the list of updates in Settings → App.
pub const HISTORY: &str = "What's new";

/// Settings → App → What's new: every release with notes up to this version, newest first, one
/// open at a time (this version's, to start with).
pub fn history(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let mut list = div().flex().flex_col().gap(px(10.)).max_w(px(720.));
    for (version, text) in NOTES.iter().filter(|(v, _)| is_out(v, VERSION)) {
        let open = this.whats_new_history == Some(*version);
        let notes = parse(text);
        let head = div()
            .id(SharedString::from(format!("notes-{version}")))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(52.))
            .px(px(16.))
            .cursor_pointer()
            .child(div().flex_1().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(format!("Luma {}", shown(version))))
            .when(*version == VERSION, |d| {
                d.child(div().px(px(10.)).py(px(3.)).rounded(px(99.)).bg(rgba(ACCENT << 8 | 0x24)).text_size(px(12.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(ACCENT_HOVER)).child("This version"))
            })
            .child(icon(if open { "chevron-up" } else { "chevron-down" }, 16., rgb(MUTED)))
            .on_click(cx.listener({
                let version: &'static str = version;
                move |this, _, _, cx| {
                    this.whats_new_history = if this.whats_new_history == Some(version) { None } else { Some(version) };
                    cx.notify();
                }
            }));
        let body = open.then(|| {
            let lines = notes.changes.into_iter().map(|(title, text, _)| format!("{title}: {text}")).chain(notes.also);
            div().px(px(16.)).pb(px(16.)).flex().flex_col().gap(px(8.)).children(lines.map(|line| bullet(line, 14.)))
        });
        list = list.child(div().rounded(px(12.)).border_1().border_color(rgb(BORDER)).bg(rgb(PANEL)).child(head).children(body));
    }
    list.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_notes() {
        let n = parse("- **Groups:** Sort `clips`. <!-- layers -->\n- **Plain** text, no icon\n  carried on\n- Fixed: a **crash**.\n\nNot a line.");
        assert_eq!(n.changes, vec![("Groups".into(), "Sort clips.".into(), "layers"), ("Plain".into(), "text, no icon carried on".into(), "sparkle")]);
        assert_eq!(n.also, vec!["Fixed: a crash.".to_string()]);
    }

    #[test]
    fn every_release_has_notes() {
        assert!(!NOTES.is_empty());
        for (v, text) in NOTES {
            let n = parse(text);
            assert!(!n.changes.is_empty() || !n.also.is_empty(), "{v} has no lines");
        }
        // Newest first.
        let versions: Vec<_> = NOTES.iter().map(|(v, _)| crate::updater::parse_version(v).unwrap()).collect();
        assert!(versions.windows(2).all(|w| w[0] > w[1]));
    }

    #[test]
    fn hides_notes_for_later_versions() {
        assert!(is_out("1.0.0", "1.0.0"));
        assert!(is_out("0.2.22", "1.0.0"));
        assert!(!is_out("1.0.1", "1.0.0"));
        assert!(!is_out("1.0.10", "1.0.9"));
    }

    #[test]
    fn shows_once_after_an_update() {
        let now = NOTES[0].0;
        let older = NOTES.get(1).map(|(v, _)| *v).unwrap_or("0.0.1");
        assert!(should_show(older, now, true));
        assert!(should_show("", now, true), "updated from a version that noted none");
        assert!(!should_show("", now, false), "a new install");
        assert!(!should_show(now, now, true), "already shown");
        assert!(!should_show(now, "99.0.0", true), "a version without notes");
        assert_eq!(shown("1.0.0"), "1.0");
        assert_eq!(shown("0.2.22"), "0.2.22");
    }
}
