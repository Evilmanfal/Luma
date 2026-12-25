//! "Get started": shown over Luma the first time it's opened on a PC. A few
//! steps with the settings that matter most, the same controls as in
//! Settings. Every step can be skipped; Settings → App opens it again.

use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, Window};

use super::icons::icon;
use super::settings_page::{self as page, HotkeyField};
use super::theme::*;
use super::{AppView, Page};
use crate::settings::PRESETS;

/// Each step's icon (LOGO: Luma's mark), title and what it's for.
const STEPS: &[(&str, &str, &str)] = &[
    (LOGO, "Welcome to Luma", "Press your hotkey while you play, and Luma saves what just happened."),
    ("film", "How good should clips look?", "Higher looks sharper, but makes bigger files and asks more of your PC."),
    ("volume", "What should clips sound like?", "Game sound and your mic are kept apart, so you can change each one later."),
    ("folder", "On this PC", "Where clips go, and how Luma starts."),
    ("check-circle", "You're ready", "Open a game and Luma starts recording on its own."),
];

/// In STEPS: Luma's mark in place of an icon. It follows the theme, so on the
/// first step it shows the one picked straight away.
const LOGO: &str = "logo";

/// Whether Luma has never run on this PC. (It saves its clip list every time
/// it starts, so an update is never taken for a first start.)
pub fn first_start() -> bool {
    let dir = crate::paths::data_dir();
    !dir.join("settings.json").exists() && !dir.join("library.json").exists()
}

/// Done with it, at the end or by skipping: not shown again.
fn close(this: &mut AppView, skipped: bool, cx: &mut Context<AppView>) {
    this.welcome = None;
    this.settings_menu = None;
    this.cancel_rebind();
    this.settings.app.welcomed = true;
    this.save_settings(cx);
    if skipped {
        this.notify("You can change everything in Settings", true, cx);
    }
}

fn go(this: &mut AppView, step: usize, cx: &mut Context<AppView>) {
    this.welcome = Some(step);
    this.settings_menu = None;
    this.custom_edit = None;
    this.cancel_rebind();
    cx.notify();
}

/// What a preset is good for.
fn preset_name(key: &str) -> (&'static str, &'static str) {
    match key {
        "low" => ("Low", "For older PCs"),
        "medium" => ("Medium", "Smaller files"),
        "high" => ("High", "Right for most PCs"),
        _ => ("Ultra", "For strong PCs"),
    }
}

/// "30 seconds", "2 minutes", "90 seconds".
fn length(s: u32) -> String {
    match s {
        60 => "minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

fn body(this: &mut AppView, step: usize, cx: &mut Context<AppView>) -> Div {
    let list = div().flex().flex_col();
    match step {
        0 => list
            .child(page::hotkey_row(this, "Clip hotkey", "Works while you're in a game", HotkeyField::SaveClip, this.settings.hotkeys.save_clip, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("Clip length"))
                    .child(page::clip_length(this, cx)),
            )
            .child(page::setting_row("Theme", "You can change it any time in Settings").child(page::theme_cards(this, "welcome-theme", cx))),
        1 => {
            let now = this.settings.recording.preset.clone();
            let mut rows = list.gap(px(12.));
            for pair in PRESETS.chunks(2) {
                let mut row = div().flex().gap(px(12.));
                for (key, h, fps, mbps) in pair {
                    let (name, good_for) = preset_name(key);
                    let spec = format!("{good_for} · {} · {fps} fps", page::res_label(*h));
                    row = row.child(page::preset_card(format!("welcome-{key}"), name.into(), spec, now == *key).on_click(cx.listener(move |this, _, _, cx| {
                        let r = &mut this.settings.recording;
                        (r.preset, r.height, r.fps, r.bitrate_mbps) = (key.to_string(), *h, *fps, *mbps);
                        this.save_settings(cx);
                    })));
                }
                rows = rows.child(row);
            }
            rows
        }
        2 => {
            use crate::capture::audio::{devices, AudioSource};
            let a = this.settings.audio.clone();
            list.child(page::switch("welcome-chat", "Record friends on Discord", "Off: only the game's own sound, no Discord, music or browser", !a.game_audio_only, cx, |t| {
                t.settings.audio.game_audio_only = !t.settings.audio.game_audio_only
            }))
            .child(page::switch("welcome-mic", "Record my microphone", "", a.microphone, cx, |t| t.settings.audio.microphone = !t.settings.audio.microphone))
            .when(a.microphone, |d| {
                d.child(page::setting_row("Microphone", "").child(page::device_dropdown(this, "welcome-micdev", &a.mic_device, devices(AudioSource::Mic), cx, |t, v| t.settings.audio.mic_device = v)))
            })
            .child(page::setting_row("Headphones or speakers", "The ones you hear the game on").child(page::device_dropdown(this, "welcome-out", &a.output_device, devices(AudioSource::System), cx, |t, v| {
                t.settings.audio.output_device = v
            })))
        }
        3 => list
            .child(
                page::setting_row("Clips folder", &this.settings.storage.clips_dir.clone())
                    .child(page::button("welcome-dir", "Change").on_click(cx.listener(|_, _, _, cx| page::pick_clips_dir(cx)))),
            )
            .child(page::switch("welcome-start", "Start with Windows", "Waits in the tray, ready when you open a game", this.settings.app.launch_automatically, cx, |t| {
                t.settings.app.launch_automatically = !t.settings.app.launch_automatically
            })),
        _ => {
            let length = length(this.settings.recording.clip_seconds);
            let row = |mark: &'static str| div().flex().items_center().gap(px(14.)).py(px(14.)).border_t_1().border_color(rgb(LINE)).text_size(px(14.)).child(icon(mark, 18., rgb(ACCENT)));
            let key = this.settings.hotkeys.save_clip;
            list.child(if key.vk == 0 {
                row("camera").child("You have no clip hotkey yet. Set one in Settings, Hotkeys.")
            } else {
                row("camera").child(div().flex().items_center().gap(px(8.)).child("Press").child(page::keycaps(key)).child(format!("to save the last {length}")))
            })
            .child(row("film").child("Your clips show up on the Clips page, ready to trim and share"))
            .child(
                row("users").child(div().flex_1().child("Have a Medal account? Sign in to share clips with a link")).child(page::button("welcome-medal", "Sign in").on_click(cx.listener(|this, _, _, cx| {
                    close(this, false, cx);
                    this.page = Page::Medal;
                    this.medal.on_open(cx);
                    cx.notify();
                }))),
            )
        }
    }
}

pub fn render(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let step = this.welcome?.min(STEPS.len() - 1);
    let last = step + 1 == STEPS.len();
    let (mark, title, text) = STEPS[step];
    let body = body(this, step, cx);
    let dots = STEPS.iter().enumerate().fold(div().flex().items_center().gap(px(6.)), |d, (i, _)| {
        d.child(div().h(px(6.)).w(px(if i == step { 20. } else { 6. })).rounded(px(3.)).bg(rgb(if i == step { ACCENT } else { BORDER_2 })))
    });
    let buttons = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().flex().when(!last, |d| d.child(page::button("welcome-skip", "Skip").on_click(cx.listener(|this, _, _, cx| close(this, true, cx))))))
        .child(dots)
        .child(
            div()
                .flex_1()
                .flex()
                .justify_end()
                .gap(px(8.))
                .when(step > 0, |d| d.child(page::button("welcome-back", "Back").on_click(cx.listener(move |this, _, _, cx| go(this, step - 1, cx)))))
                .child(page::primary("welcome-next", if last { "Done" } else { "Next" }).on_click(cx.listener(move |this, _, _, cx| if last { close(this, false, cx) } else { go(this, step + 1, cx) }))),
        );
    let card = div()
        .w(px(680.))
        .h(px(480.).min(window.viewport_size().height - px(80.)))
        .flex()
        .flex_col()
        .p(px(28.))
        .rounded(px(radius::XL))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .child(if mark == LOGO {
                    let slot = div().size(px(48.)).flex_none();
                    match super::mark_picture(window, 48.) {
                        Some(picture) => slot.child(gpui::img(picture).size_full()),
                        None => slot,
                    }
                } else {
                    div().size(px(48.)).flex_none().rounded(px(14.)).bg(rgba(0xf4f1ec10)).flex().items_center().justify_center().child(icon(mark, 22., rgb(ACCENT)))
                })
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(4.)).child(div().text_size(px(20.)).font_weight(FontWeight::EXTRA_BOLD).child(title)).child(muted(text))),
        )
        .child(div().id(("welcome-body", step)).flex_1().min_h(px(0.)).mt(px(22.)).overflow_y_scroll().child(page::drop_in(body, &format!("welcome-{step}"))))
        .child(div().pt(px(18.)).child(buttons));
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x000000a8))
            // Nothing behind it can be clicked meanwhile.
            .occlude()
            .child(card)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn lengths() {
        assert_eq!([30, 60, 90, 300].map(super::length), ["30 seconds", "minute", "90 seconds", "5 minutes"]);
    }
}
