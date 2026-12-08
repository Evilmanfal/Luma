//! The tray popover: what Luma is recording, the two actions people reach
//! for (save a clip, pause the replay buffer), this session's clips, and
//! Open Luma / Quit. It's a small window of its own that closes when it
//! loses focus.

use std::path::PathBuf;
use std::time::Instant;

use super::theme::{rgb, rgba};
use gpui::{div, prelude::*, px, size, App, Bounds, Context, Entity, FontWeight, SharedString, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions};

use super::theme::*;
use super::AppView;
use crate::hotkeys::Action;
use crate::settings::Codec;

const W: f32 = 300.;
/// Most clips listed under "This session".
const MAX_ROWS: usize = 3;
const ROW_H: f32 = 38.;

pub struct TrayMenu {
    app: Entity<AppView>,
    /// Clip rows, fixed when it opens (the window's height depends on it).
    rows: usize,
    _subs: Vec<gpui::Subscription>,
}

/// A clip in "This session".
struct Row {
    path: PathBuf,
    label: String,
    length: String,
    bookmark: bool,
}

fn session_clips(app: &AppView) -> Vec<Row> {
    let mut list: Vec<&crate::library::Clip> =
        app.library.clips.iter().filter(|c| !c.screenshot && c.source.is_empty() && c.created >= app.session_start).collect();
    list.sort_by(|a, b| b.created.cmp(&a.created));
    list.into_iter()
        .take(MAX_ROWS)
        .map(|c| Row {
            path: c.path.clone(),
            label: if !c.title.is_empty() {
                c.title.clone()
            } else if let Some((_, e)) = c.events.last() {
                e.clone()
            } else {
                c.game.clone()
            },
            length: duration(c.duration),
            bookmark: c.trigger == "bookmark",
        })
        .collect()
}

/// The window's height for `rows` clips (each part below has a fixed height).
fn height(rows: usize) -> f32 {
    let session = if rows > 0 { 8. + 26. + ROW_H * rows as f32 + 12. } else { 0. };
    // Padding, status, gap, buttons, gap, session, footer, padding, plus 1px
    // top and bottom that Windows' border covers.
    1. + 14. + 36. + 12. + 40. + 12. + session + 43. + 14. + 1.
}

/// Opens the popover by the tray icon.
pub fn open(app: Entity<AppView>, cx: &mut App) -> Option<WindowHandle<TrayMenu>> {
    let rows = session_clips(app.read(cx)).len();
    let h_px = height(rows);
    let r = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(W), px(h_px)), cx))),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            // Shown once it's in place (see `place_popover`).
            show: false,
            focus: true,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| {
                let mut subs = vec![cx.observe(&app, |_, _, cx| cx.notify())];
                // Clicking anywhere else closes it.
                subs.push(cx.observe_window_activation(window, |this: &mut TrayMenu, window, cx| {
                    if !window.is_window_active() {
                        this.close(window, cx);
                    }
                }));
                // The recording time ticks while it's open.
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                })
                .detach();
                if let Some(h) = crate::tray::hwnd_of(window) {
                    // GPUI holds back the size of a window opened hidden until it is
                    // activated, so set it here, in physical pixels.
                    let s = window.scale_factor();
                    crate::tray::place_popover(h, (W * s).round() as i32, (h_px * s).round() as i32);
                }
                TrayMenu { app, rows, _subs: subs }
            })
        },
    );
    match r {
        Ok(h) => Some(h),
        Err(e) => {
            crate::paths::log(format!("couldn't open the tray popover: {e:#}"));
            None
        }
    }
}

impl TrayMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |a, _| {
            a.tray_menu = None;
            a.tray_menu_closed = Some(Instant::now());
        });
        window.remove_window();
    }

    /// Runs `f` on the app, then closes.
    fn act(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut AppView, &mut Context<AppView>)) {
        self.app.update(cx, f);
        self.close(window, cx);
    }
}

fn status(app: &AppView) -> (bool, String, String) {
    let rec = app.recorder.is_recording();
    let game = app.game_name();
    let what = if game.is_empty() { "desktop".to_string() } else { game };
    let title = match (rec, app.recorder.session_running()) {
        (true, Some(d)) => format!("Recording {what} · {}", hms(d.as_secs())),
        (true, None) => format!("Buffering {what}"),
        (false, _) if app.paused => "Buffer paused".into(),
        (false, _) => "Not recording".into(),
    };
    let r = &app.settings.recording;
    let res = if r.height == 0 { "Source".to_string() } else { format!("{}p{}", r.height, r.fps) };
    let codec = match r.codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
        Codec::Av1 => "AV1",
    };
    (rec, title, format!("{} · {res} · {codec}", duration(app.clip_len() as f64)))
}

/// A full-width row button.
fn row(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .w_full()
        .h(px(ROW_H))
        .px(px(10.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL_2)))
}

impl Render for TrayMenu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let (rec, title, detail) = status(app);
        let clips: Vec<Row> = session_clips(app).into_iter().take(self.rows).collect();

        let dot = div().flex_none().size(px(8.)).rounded(px(999.));
        let dot = if rec { dot.bg(rgb(ACCENT)).border_4().border_color(rgba(0xff5a3c2e)).size(px(16.)) } else { dot.bg(rgb(MUTED)) };
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .child(div().flex().flex_none().w(px(16.)).justify_center().child(dot))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::EXTRA_BOLD).truncate().child(title))
                    .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(detail)),
            );

        let save = primary("tm-save", "Save clip").flex_1().h(px(40.)).text_size(px(13.));
        let save = if rec { save.on_click(cx.listener(|this, _, window, cx| this.act(window, cx, |a, cx| a.save_clip("hotkey", a.clip_len(), cx)))) } else { save.opacity(0.4).cursor_default() };
        let pause = button("tm-pause", if rec { "Pause buffer" } else { "Resume buffer" })
            .flex_1()
            .h(px(40.))
            .text_size(px(13.))
            .on_click(cx.listener(|this, _, window, cx| this.act(window, cx, |a, cx| a.on_action(Action::ToggleRecording, cx))));
        let actions = div().flex().gap(px(8.)).child(save).child(pause);

        let mut session = div();
        if !clips.is_empty() {
            let mut list = div().flex().flex_col().border_t_1().border_color(rgb(LINE)).pt(px(8.)).child(
                div().h(px(26.)).px(px(10.)).child(caps("THIS SESSION")),
            );
            for (i, c) in clips.into_iter().enumerate() {
                let path = c.path.clone();
                list = list.child(
                    row(("tm-clip", i))
                        .child(div().flex_none().size(px(6.)).rounded(px(999.)).bg(rgb(if c.bookmark { GOLD } else { ACCENT })))
                        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(c.label)))
                        .child(div().flex_none().text_size(px(11.)).font_weight(FontWeight::NORMAL).text_color(rgb(MUTED)).child(c.length))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let path = path.clone();
                            this.act(window, cx, move |a, cx| {
                                a.open_editor(path, cx);
                                a.show_window(cx);
                            })
                        })),
                );
            }
            session = list;
        }

        let footer = div()
            .flex()
            .items_center()
            .border_t_1()
            .border_color(rgb(LINE))
            .pt(px(4.))
            .h(px(43.))
            .child(
                row("tm-open")
                    .flex_1()
                    .text_color(rgb(SOFT))
                    .child("Open Luma")
                    .on_click(cx.listener(|this, _, window, cx| this.act(window, cx, |a, cx| a.show_window(cx)))),
            )
            .child(
                row("tm-quit")
                    .w_auto()
                    .text_size(px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(MUTED))
                    .child("Quit")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.act(window, cx, |a, cx| {
                            a.recorder.stop();
                            a.finish_deletes(cx);
                            cx.quit();
                        })
                    })),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(14.))
            .px(px(14.))
            .pb(px(14.))
            // Square and borderless: Windows rounds the window and draws its
            // border (see `tray::place_popover`).
            .bg(rgb(PANEL))
            .font_family(FONT)
            .text_color(rgb(TEXT))
            .child(head)
            .child(actions)
            .when(self.rows > 0, |d| d.child(session))
            .child(footer)
    }
}
