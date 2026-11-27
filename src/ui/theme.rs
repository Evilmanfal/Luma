//! Colors and small shared widgets.

pub use gpui::{rgb, rgba};
use gpui::{div, prelude::*, px, Div, SharedString, Stateful};

pub const BG: u32 = 0x141418;
pub const SIDEBAR: u32 = 0x101013;
pub const PANEL: u32 = 0x1e1e24;
pub const PANEL_2: u32 = 0x28282f;
pub const BORDER: u32 = 0x33333c;
pub const TEXT: u32 = 0xe9eaee;
pub const MUTED: u32 = 0x8b8d98;
pub const ACCENT: u32 = 0x37c8ab;
pub const RED: u32 = 0xe8605e;
pub const GOLD: u32 = 0xf2c14e;
pub const BLUE: u32 = 0x5b8cf5;

pub fn card() -> Div {
    div().bg(rgb(PANEL)).rounded(px(10.)).border_1().border_color(rgb(BORDER)).p(px(16.))
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().text_size(px(20.)).font_weight(gpui::FontWeight::BOLD).child(text.into())
}

pub fn section(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child(text.into())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(rgb(MUTED)).child(text.into())
}

pub fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL_2)))
        .child(label.into())
}

pub fn primary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .px(px(14.))
        .py(px(7.))
        .rounded(px(6.))
        .bg(rgb(ACCENT))
        .text_color(rgb(0x0c1a17))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::BOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x4fd8bc)))
        .child(label.into())
}

pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label).text_color(rgb(RED)).border_color(rgba(0xe8605e66))
}

/// A pill that's highlighted when `on`.
pub fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .rounded(px(999.))
        .text_size(px(12.))
        .cursor_pointer()
        .border_1()
        .child(label.into());
    if on {
        d.bg(rgba(0x37c8ab26)).border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
    } else {
        d.border_color(rgb(BORDER)).text_color(rgb(MUTED)).hover(|s| s.text_color(rgb(TEXT)))
    }
}

/// An on/off switch with a label and a hint underneath.
pub fn toggle_row(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, hint: &str, on: bool) -> Stateful<Div> {
    let knob = div()
        .w(px(34.))
        .h(px(20.))
        .flex_none()
        .rounded(px(999.))
        .bg(rgb(if on { ACCENT } else { PANEL_2 }))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { BORDER }))
        .flex()
        .items_center()
        .px(px(2.))
        .when(on, |d| d.justify_end())
        .child(div().size(px(14.)).rounded(px(999.)).bg(rgb(if on { 0x0c1a17 } else { MUTED })));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(6.))
        .cursor_pointer()
        .child(knob)
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().text_size(px(13.)).child(label.into()))
                .when(!hint.is_empty(), |d| d.child(muted(hint.to_string()))),
        )
}

/// A row with a label on the left and controls on the right.
pub fn setting_row(label: impl Into<SharedString>, hint: &str) -> Div {
    div().flex().items_center().justify_between().gap(px(16.)).py(px(6.)).child(
        div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(div().text_size(px(13.)).child(label.into()))
            .when(!hint.is_empty(), |d| d.child(muted(hint.to_string()))),
    )
}

/// A visible box around a text input.
pub fn field(input: impl IntoElement) -> Div {
    div().px(px(10.)).py(px(6.)).rounded(px(6.)).bg(rgb(PANEL_2)).border_1().border_color(rgb(BORDER)).child(input)
}

pub fn time_ago(unix: i64) -> String {
    let s = (crate::paths::unix_now() - unix).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => match s / 86400 {
            1 => "yesterday".into(),
            d if d < 30 => format!("{d} days ago"),
            d => format!("{} months ago", d / 30),
        },
    }
}

pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn duration_precise(secs: f64) -> String {
    let s = secs.max(0.0);
    format!("{}:{:05.2}", (s / 60.0).floor() as u64, s % 60.0)
}

pub fn count(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}
