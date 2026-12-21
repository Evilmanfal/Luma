//! Shared UI kit primitives built on `theme` semantic tokens.
//! Keeps toolbars, badges, responsive summary banners, and timeline headers
//! visually consistent across Clips, Editor, Medal, and Settings.

use gpui::{div, prelude::*, px, Div, FontWeight, SharedString};

use super::theme::{self, radius, space, type_scale, ACCENT, BORDER, LINE, MUTED, PANEL, PANEL_2, SOFT, TEXT};

/// Grouped toolbar container used in the Editor and header bars.
pub fn toolbar_bar() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(space::MD))
        .px(px(space::MD))
        .py(px(space::SM))
        .rounded(px(radius::MD))
        .bg(theme::rgb(PANEL))
        .border_1()
        .border_color(theme::rgb(BORDER))
}

/// Subtle 1 px vertical divider between toolbar button groups.
pub fn toolbar_divider() -> Div {
    div().w(px(1.)).h(px(20.)).mx(px(space::XS)).bg(theme::rgb(BORDER))
}

/// Compact pill badge with automatic high-contrast foreground on accent fills.
pub fn badge(label: impl Into<SharedString>, hot: bool) -> Div {
    let base = div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(radius::SM))
        .text_size(px(type_scale::CAPTION))
        .font_weight(FontWeight::BOLD)
        .child(label.into());
    if hot {
        let fg = theme::on_color(theme::resolve(ACCENT));
        base.bg(theme::rgb(ACCENT)).text_color(gpui::rgb(fg))
    } else {
        base.bg(theme::rgb(PANEL_2)).border_1().border_color(theme::rgb(BORDER)).text_color(theme::rgb(SOFT))
    }
}

/// Responsive inline summary banner shown when the right-hand Settings column
/// collapses on narrower viewports (< 1200 px), keeping key stats visible.
pub fn inline_summary_strip(title: impl Into<SharedString>, detail: impl Into<SharedString>, pill: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(space::MD))
        .mb(px(space::LG))
        .px(px(space::LG))
        .py(px(space::MD))
        .rounded(px(radius::MD))
        .bg(theme::rgb(PANEL))
        .border_1()
        .border_color(theme::rgb(LINE))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(type_scale::BODY)).font_weight(FontWeight::BOLD).text_color(theme::rgb(TEXT)).child(title.into()))
                .child(div().text_size(px(type_scale::SM)).text_color(theme::rgb(MUTED)).child(detail.into())),
        )
        .child(badge(pill, true))
}

/// Compact track label used beside multi-lane timeline tracks in the Editor.
#[allow(dead_code)]
pub fn lane_label(text: impl Into<SharedString>) -> Div {
    div()
        .w(px(88.))
        .flex_none()
        .text_size(px(type_scale::CAPTION))
        .font_weight(FontWeight::BOLD)
        .text_color(theme::rgb(MUTED))
        .child(text.into())
}
