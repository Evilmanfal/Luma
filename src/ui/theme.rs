//! Colours and shared widgets — design direction "A · Theatre":
//! near-black background, warm off-white text, one orange-red accent,
//! soft 10 px corners and pill-shaped filters.

pub use gpui::{rgb, rgba};
use gpui::{div, prelude::*, px, Div, SharedString, Stateful};

/// The design's font, bundled in the exe (assets/fonts, SIL Open Font License).
pub const FONT: &str = "Inter Tight";

pub const BG: u32 = 0x0a0a0b;
/// Inputs and quiet surfaces.
pub const SURFACE: u32 = 0x141416;
/// Cards.
pub const PANEL: u32 = 0x121214;
/// Selected / hovered rows, the active tab, pills.
pub const PANEL_2: u32 = 0x1a1a1d;
/// Lines between areas.
pub const LINE: u32 = 0x1d1d20;
/// Input and card borders.
pub const BORDER: u32 = 0x242428;
/// Pill borders.
pub const BORDER_2: u32 = 0x2a2a2e;
pub const TEXT: u32 = 0xf4f1ec;
/// Secondary text (meta lines over pictures, inactive pills).
pub const SOFT: u32 = 0xcfcac3;
pub const MUTED: u32 = 0x8d8a86;
pub const ACCENT: u32 = 0xff5a3c;
pub const ACCENT_HOVER: u32 = 0xff7a60;
/// Text on the accent colour.
pub const ON_ACCENT: u32 = 0x0a0a0b;
pub const RED: u32 = 0xff5a5a;
pub const GOLD: u32 = 0xf2c14e;
pub const BLUE: u32 = 0x7cc4ff;
/// Kept for older call sites.
pub const SIDEBAR: u32 = BG;

pub fn card() -> Div {
    div().bg(rgb(PANEL)).rounded(px(14.)).border_1().border_color(rgb(LINE)).p(px(20.))
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().text_size(px(26.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(text.into())
}

pub fn section(text: impl Into<SharedString>) -> Div {
    div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(text.into())
}

/// Small grey caps label ("RECORDING", "AUDIO TRACKS").
pub fn caps(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(MUTED)).child(text.into())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).text_color(rgb(MUTED)).child(text.into())
}

/// Quiet button: soft fill, no border.
pub fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(10.))
        .bg(rgba(0xf4f1ec18))
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xf4f1ec28)))
        .child(label.into())
}

/// Accent button (the main action on a screen).
pub fn primary(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(16.))
        .rounded(px(10.))
        .bg(rgb(ACCENT))
        .text_color(rgb(ON_ACCENT))
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::BOLD)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(ACCENT_HOVER)))
        .child(label.into())
}

pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label).text_color(rgb(RED))
}

/// Square icon button on a translucent fill (over pictures or the page).
pub fn icon_button(id: impl Into<gpui::ElementId>, name: &'static str, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(10.))
        .bg(rgba(0xf4f1ec24))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xf4f1ec3a)))
        .child(super::icons::icon(name, (size * 0.41).round(), rgb(TEXT)))
}

/// A filter pill; the selected one is solid off-white.
pub fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .flex()
        .items_center()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(999.))
        .border_1()
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label.into());
    if on {
        d.bg(rgb(TEXT)).border_color(rgb(TEXT)).text_color(rgb(ON_ACCENT))
    } else {
        d.border_color(rgb(BORDER_2)).text_color(rgb(SOFT)).hover(|s| s.border_color(rgb(MUTED)).text_color(rgb(TEXT)))
    }
}

/// An on/off switch with a label and a hint underneath.
pub fn toggle_row(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, hint: &str, on: bool) -> Stateful<Div> {
    let knob = div()
        .w(px(38.))
        .h(px(22.))
        .flex_none()
        .rounded(px(999.))
        .bg(rgb(if on { ACCENT } else { BORDER_2 }))
        .flex()
        .items_center()
        .px(px(3.))
        .when(on, |d| d.justify_end())
        .child(div().size(px(16.)).rounded(px(999.)).bg(rgb(if on { ON_ACCENT } else { MUTED })));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(14.))
        .py(px(8.))
        .cursor_pointer()
        .child(knob)
        .child(
            // Takes the row's width and wraps long hints inside the card
            // (without min_w(0) it grew to fit the hint on one line).
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(label.into()))
                .when(!hint.is_empty(), |d| d.child(muted(hint.to_string()))),
        )
}

/// A row with a label on the left and controls on the right.
pub fn setting_row(label: impl Into<SharedString>, hint: &str) -> Div {
    div().flex().items_center().justify_between().gap(px(16.)).py(px(8.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w(px(0.))
            .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(label.into()))
            .when(!hint.is_empty(), |d| d.child(muted(hint.to_string()))),
    )
}

/// A text input box.
pub fn field(input: impl IntoElement) -> Div {
    div().flex().items_center().h(px(38.)).px(px(12.)).rounded(px(10.)).bg(rgb(SURFACE)).border_1().border_color(rgb(BORDER)).child(input)
}

/// A unix time as a local calendar date (year, month 1-12, day), daylight
/// saving included (Windows does the conversion).
pub fn local_date(unix: i64) -> (i32, u32, u32) {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ((unix.max(0) + 11_644_473_600) as u64) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return (1970, 1, 1);
        }
    }
    (local.wYear as i32, local.wMonth as u32, local.wDay as u32)
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "November 2026".
pub fn month_label(year: i32, month: u32) -> String {
    format!("{} {year}", MONTHS[(month.clamp(1, 12) - 1) as usize])
}

/// "Nov 13", or "Nov 13, 2025" when it isn't this year.
pub fn short_date(unix: i64) -> String {
    let (y, m, d) = local_date(unix);
    let this_year = local_date(crate::paths::unix_now()).0;
    let mon = &MONTHS[(m.clamp(1, 12) - 1) as usize][..3];
    if y == this_year { format!("{mon} {d}") } else { format!("{mon} {d}, {y}") }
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
            d if d < 60 => "1 month ago".into(),
            d if d < 365 => format!("{} months ago", d / 30),
            d if d < 730 => "1 year ago".into(),
            d => format!("{} years ago", d / 365),
        },
    }
}

pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A spot in a clip as minutes:seconds (the player's "0:07 / 0:30"). Whole
/// seconds, rounded down, so the time ticks over like a clock.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A time in a recording: "4:05", or "1:12:08" past an hour.
pub fn hms(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

pub fn count(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}
