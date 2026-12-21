//! The shortcut sheet: every key Luma answers to, one place. Press ? (or
//! Settings → Hotkeys → Keyboard shortcuts) to open it; ?, Esc or a click
//! outside closes it. The current page's keys come first. It fades in over
//! a dimmed page, each part a moment after the one before.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, AnyElement, Context, Div, SharedString, Window};

use super::icons::icon;
use super::settings_page::animating;
use super::theme::*;
use super::{AppView, Page};

/// The sheet: open or not, and when that last changed.
#[derive(Default)]
pub struct Sheet {
    open: bool,
    at: Option<Instant>,
}

const OPEN_TIME: Duration = Duration::from_millis(220);
const CLOSE_TIME: Duration = Duration::from_millis(140);
/// Each part starts this long after the one before.
const STAGGER: Duration = Duration::from_millis(40);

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

/// Whether a key press is "?" (Shift+/ on most keyboards).
pub fn is_question(key: &str, key_char: Option<&str>) -> bool {
    key == "?" || key_char == Some("?")
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// One key, drawn like a key on a keyboard. Arrows are drawn as arrows.
fn keycap(k: &str) -> AnyElement {
    let cap = div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.))
        .min_w(px(24.))
        .px(px(7.))
        .rounded(px(6.))
        .bg(rgb(PANEL_2))
        .border_1()
        .border_b_2()
        .border_color(rgb(BORDER_2))
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT));
    let arrow = match k {
        "Left" => Some("chevron-left"),
        "Right" => Some("chevron-right"),
        "Up" => Some("chevron-up"),
        "Down" => Some("chevron-down"),
        _ => None,
    };
    match arrow {
        Some(name) => cap.child(icon(name, 14., rgb(TEXT))).into_any_element(),
        None => cap.child(k.to_string()).into_any_element(),
    }
}

/// Parses a static shortcut spec like `"Shift+Left / Shift+Right"` into
/// alternatives (`" / "`), each a chord of trimmed keycap labels (`"+"`).
fn parse_static(keys: &str) -> Vec<Vec<String>> {
    keys.split(" / ")
        .map(|alt| alt.split('+').map(|k| k.trim().to_string()).collect())
        .collect()
}

/// A shortcut: its keycap alternatives (each a chord of keycaps) and what it does.
fn line(alts: &[Vec<String>], what: &str) -> Div {
    let mut caps = div().flex().items_center().gap(px(4.)).flex_none();
    for (i, chord) in alts.iter().enumerate() {
        if i > 0 {
            caps = caps.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("or"));
        }
        for (j, k) in chord.iter().enumerate() {
            if j > 0 {
                caps = caps.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("+"));
            }
            caps = caps.child(keycap(k));
        }
    }
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(5.))
        .child(div().text_size(px(13.)).text_color(rgb(SOFT)).child(what.to_string()))
        .child(caps)
}

/// The parts of the sheet: a title and its shortcuts. `page` picks which comes first.
fn parts(this: &AppView) -> Vec<(&'static str, Vec<(Vec<Vec<String>>, &'static str)>)> {
    let hk = &this.settings.hotkeys;
    let mut game: Vec<(Vec<Vec<String>>, &'static str)> = Vec::new();
    for (k, what) in [
        (hk.save_clip, "Save a clip"),
        (hk.bookmark, "Bookmark a moment"),
        (hk.screenshot, "Take a screenshot"),
        (hk.toggle_session, "Start or stop a full recording"),
        (hk.toggle_recording, "Turn recording on or off"),
    ] {
        let chord = k.parts();
        if !chord.is_empty() {
            game.push((vec![chord], what));
        }
    }
    let s = |k: &str, w: &'static str| (parse_static(k), w);
    let clips = vec![
        s("Left / Right / Up / Down", "Move between clips"),
        s("Enter", "Open the clip"),
        s("F", "Favourite"),
        s("Delete", "Delete"),
        s("Ctrl+A", "Select every clip shown"),
        s("Ctrl+Z", "Undo a delete"),
        s("Ctrl+F", "Search"),
        s("Esc", "Stop selecting"),
    ];
    let mouse = vec![
        s("Drag", "Draw a box to pick clips"),
        s("Drag a picture", "Drop clips on a group"),
        s("Ctrl+Click", "Pick clips one by one"),
        s("Right-click", "A clip's or group's menu"),
    ];
    let popout = vec![s("Space", "Play or pause"), s("Left / Right", "The clip before or after"), s("Esc", "Close")];
    let editor = vec![
        s("Space", "Play or pause"),
        s("Left / Right", "Back or forward 1 second"),
        s("Shift+Left / Shift+Right", "Back or forward 1 frame"),
        s("I", "Start the clip here"),
        s("O", "End the clip here"),
        s("Ctrl+Z", "Undo the last trim"),
        s("Esc", "Back to your clips"),
    ];
    let medal = vec![s("Alt+Left / Alt+Right", "Back or forward"), s("Esc", "Close the clip")];
    let mut all = vec![("Clips", clips), ("Clip popout", popout), ("Editor", editor), ("Medal", medal), ("Mouse", mouse)];
    // This page's keys first.
    let first = match this.page {
        Page::Editor => "Editor",
        Page::Medal => "Medal",
        _ if this.popout.is_some() => "Clip popout",
        _ => "Clips",
    };
    if let Some(i) = all.iter().position(|(t, _)| *t == first) {
        let p = all.remove(i);
        all.insert(0, p);
    }
    if !game.is_empty() {
        all.insert(1, ("In a game", game));
    }
    all.push(("Anywhere", vec![s("?", "Show or hide this list")]));
    all
}

/// The sheet over the page, while it's open or closing.
pub fn sheet(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let (open, at) = (this.shortcuts.open, this.shortcuts.at);
    let since = at.map(|a| a.elapsed());
    // Closed (and done closing): nothing.
    if !open && since.is_none_or(|s| s >= CLOSE_TIME) {
        return None;
    }
    let parts = parts(this);
    let n = parts.len();
    let whole = OPEN_TIME + STAGGER * n as u32;
    let moving = since.is_some_and(|s| s < if open { whole } else { CLOSE_TIME });
    if moving {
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
    let shown = fade(Duration::ZERO);
    let vh = f32::from(window.viewport_size().height);
    let mut cols = div().flex().flex_wrap().gap(px(28.));
    for (i, (title, lines)) in parts.into_iter().enumerate() {
        let t = if open { fade(STAGGER * (i as u32 + 1)) } else { shown };
        cols = cols.child(
            div()
                .w(px(330.))
                .flex()
                .flex_col()
                .opacity(t)
                .mt(px(8. * (1. - t)))
                .child(div().pb(px(6.)).text_size(px(12.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(MUTED)).child(title.to_uppercase()))
                .children(lines.into_iter().map(|(k, w)| line(&k, w))),
        );
    }
    let panel = div()
        .id("shortcuts")
        // Two 330 px columns side by side, inside the padding.
        .w(px(752.))
        .max_h(px((vh - 96.).max(240.)))
        .overflow_y_scroll()
        .p(px(28.))
        .rounded(px(18.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .occlude()
        // Fades with the dimmed page behind it, rising into place.
        .mt(px(16. * (1. - shown)))
        .flex()
        .flex_col()
        .gap(px(20.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child("Keyboard shortcuts"))
                .child(
                    icon_button("shortcuts-close", "x", 32.)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shortcuts.set(false);
                            cx.notify();
                        })),
                ),
        )
        .child(cols)
        // Clicks inside don't reach the dimmed page behind.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
    Some(
        div()
            .id(SharedString::from("shortcuts-scrim"))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0a0a0bb8))
            .opacity(shown)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.shortcuts.set(false);
                cx.notify();
            }))
            .child(panel)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::parse_static;
    use crate::settings::Hotkey;

    #[test]
    fn hotkey_parts_preserve_combos_and_symbols() {
        // Ctrl + F10 -> ["Ctrl", "F10"] (no padding)
        assert_eq!(Hotkey { mods: 2, vk: 0x79 }.parts(), vec!["Ctrl", "F10"]);
        // Num + -> ["Num +"] (not split on '+')
        assert_eq!(Hotkey { mods: 0, vk: 0x6B }.parts(), vec!["Num +"]);
        // Ctrl + Num + -> ["Ctrl", "Num +"]
        assert_eq!(Hotkey { mods: 2, vk: 0x6B }.parts(), vec!["Ctrl", "Num +"]);
        // Play / Pause -> ["Play / Pause"] (not split on " / ")
        assert_eq!(Hotkey { mods: 0, vk: 0xB3 }.parts(), vec!["Play / Pause"]);
        // Unbound -> empty
        assert!(Hotkey::NONE.parts().is_empty());
    }

    #[test]
    fn parse_static_splits_alts_and_trims() {
        assert_eq!(
            parse_static("Shift+Left / Shift+Right"),
            vec![vec!["Shift", "Left"], vec!["Shift", "Right"]]
        );
        assert_eq!(parse_static("Ctrl + F10"), vec![vec!["Ctrl", "F10"]]);
    }
}
