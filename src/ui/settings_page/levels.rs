//! The recording menu in the top bar, and the volume sliders.

use super::*;

/// Settings volume sliders go up to 200 %, like the editor's.
const MAX_VOLUME: f32 = 2.0;

fn volume_mut(this: &mut AppView, k: usize) -> &mut f32 {
    if k == 0 {
        &mut this.settings.audio.system_volume
    } else {
        &mut this.settings.audio.mic_volume
    }
}

pub(super) fn set_volume_at(this: &mut AppView, k: usize, x: Pixels) {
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
pub(super) fn volume_slider(this: &AppView, k: usize, v: f32, cx: &mut Context<AppView>) -> Div {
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
        .child(crate::ui::icons::icon(if muted { "mute" } else { "volume" }, 18., rgb(if muted { MUTED } else { TEXT })))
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

/// The dropdown under the top bar's recorder: save a clip, pause the replay buffer,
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
            .child(crate::ui::icons::icon(glyph, 15., rgb(TEXT)))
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
    let name = |p: &str| {
        let mut c = p.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    let spec = format!("{} · {} fps · {} Mbps", res_label(r.height), r.fps, r.bitrate_mbps);
    let current = if r.preset == "custom" { "Custom".to_string() } else { name(&r.preset) };
    let mut quality = div().flex().flex_col().gap(px(4.)).child(
        menu_button("rec-quality", "film", "Quality".into())
            .child(div().text_color(rgb(SOFT)).font_weight(FontWeight::MEDIUM).child(format!("{current} · {spec}")))
            .child(crate::ui::icons::icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(MUTED)))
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
                .child(div().w(px(16.)).flex_none().children(on.then(|| crate::ui::icons::icon("check", 14., rgb(ACCENT)))))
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

    // What it's opened for most: keep the last moments. With recording off,
    // there's nothing to keep until it's on.
    let rec = this.recorder.is_recording();
    let key = &this.settings.hotkeys.save_clip;
    let save = if this.settings.recording.enabled {
        primary("rec-save", format!("Save last {}", crate::ui::span_label(this.clip_len())))
            .when(key.vk != 0, |d| {
                d.child(div().flex().items_center().h(px(20.)).px(px(6.)).rounded(px(5.)).bg(rgba(0x0a0a0b2e)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).child(key.label()))
            })
            // Dimmed while nothing is recording (it would only say so).
            .when(!rec, |d| d.opacity(0.45))
            .on_click(cx.listener(|this, _, _, cx| {
                this.rec_menu = false;
                this.settings_menu = None;
                this.save_clip("hotkey", this.clip_len(), cx);
                cx.notify();
            }))
    } else {
        primary("rec-turn-on", "Turn on recording").on_click(cx.listener(|this, _, _, cx| {
            this.settings.recording.enabled = true;
            this.save_settings(cx);
        }))
    };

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
        .child(save)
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
    this.cancel_rebind();
    this.page = crate::ui::Page::Settings;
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
        .child(crate::ui::icons::icon(if muted { "mute" } else { "volume" }, 16., rgb(if muted { MUTED } else { TEXT })))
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
