//! Settings, laid out like Medal's: a section list on the left and the
//! section's settings on the right. Only Medal's own settings are here,
//! minus Premium/billing, Medal Cloud, quests, the Discord bot, ads and
//! café/shared-PC modes.

use gpui::{canvas, div, prelude::*, px, AnyElement, Context, Div, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Window};

use super::theme::*;
use super::AppView;
use crate::settings::{AutoUpload, CaptureMode, Codec, Hotkey, PRESETS};
use crate::text_input::{Submitted, TextInput};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Recorder,
    Quality,
    ScreenRecording,
    Hotkeys,
    Audio,
    SoundAlerts,
    AutoClipping,
    GameSettings,
    Overlay,
    Storage,
    Uploads,
    Account,
    Notifications,
    Windows,
    Voice,
    Advanced,
    ClipsPage,
}

const SECTIONS: &[(&str, &[(Section, &str)])] = &[
    ("RECORDING", &[(Section::Recorder, "Recorder"), (Section::Quality, "Quality"), (Section::ScreenRecording, "Screen recording"), (Section::Hotkeys, "Capture hotkeys"), (Section::Audio, "Audio")]),
    ("CLIPPING", &[(Section::AutoClipping, "Auto-clipping"), (Section::GameSettings, "Custom game settings"), (Section::SoundAlerts, "Sound alerts"), (Section::Overlay, "Overlay"), (Section::Voice, "Voice clipping")]),
    ("LIBRARY", &[(Section::Storage, "PC storage"), (Section::ClipsPage, "Clips page"), (Section::Uploads, "Uploads & privacy")]),
    ("ACCOUNT", &[(Section::Account, "My account"), (Section::Notifications, "Notifications")]),
    ("APP", &[(Section::Windows, "Windows settings"), (Section::Advanced, "Advanced")]),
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

fn page(title_text: &str, hint: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().pb(px(2.)).child(title(title_text.to_string())))
        .when(!hint.is_empty(), |d| d.child(div().pb(px(10.)).child(muted(hint.to_string()))))
}

fn group(name: &str) -> Div {
    card().flex().flex_col().gap(px(2.)).mb(px(12.)).when(!name.is_empty(), |d| d.child(div().pb(px(6.)).child(caps(name.to_uppercase()))))
}

/// A row of chips; `pick` gets the chosen value.
fn choices<T: Copy + PartialEq + 'static>(id: &str, current: T, options: &[(&str, T)], cx: &mut Context<AppView>, pick: impl Fn(&mut AppView, T) + Clone + 'static) -> Div {
    let mut row = div().flex().flex_wrap().justify_end().gap(px(6.));
    for (label, value) in options {
        let v = *value;
        let pick = pick.clone();
        row = row.child(chip(SharedString::from(format!("{id}-{label}")), label.to_string(), current == v).on_click(cx.listener(move |this, _, _, cx| {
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
        Some(input) => {
            let pick2 = pick.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-custom-edit")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(field(input).w(px(86.)).h(px(32.)).border_color(rgb(ACCENT)))
                    .child(muted(range.unit))
                    .on_mouse_down_out(cx.listener(move |this, _, window, cx| commit_custom(this, id, range, &pick2, window, cx))),
            );
        }
        None => {
            let label = if is_custom { format!("Custom · {}", (range.show)(current)) } else { "Custom".to_string() };
            row = row.child(chip(SharedString::from(format!("{id}-custom")), label, is_custom).on_click(cx.listener(move |this, _, window, cx| {
                let start = this_value(this, id).to_string();
                let input = cx.new(|cx| {
                    let mut t = TextInput::new(cx, "", &start);
                    t.select_everything(cx);
                    t
                });
                input.read(cx).focus_handle(cx).focus(window);
                let pick = pick.clone();
                cx.subscribe_in(&input, window, move |this, _, _: &Submitted, window, cx| commit_custom(this, id, range, &pick, window, cx)).detach();
                this.custom_edit = Some((id.to_string(), input));
                cx.notify();
            })));
        }
    }
    row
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
fn switch(id: &str, label: &str, hint: &str, on: bool, cx: &mut Context<AppView>, flip: impl Fn(&mut AppView) + 'static) -> impl IntoElement {
    toggle_row(SharedString::from(id.to_string()), label.to_string(), hint, on).on_click(cx.listener(move |this, _, _, cx| {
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

fn hotkey_row(this: &AppView, label: &str, hint: &str, field: HotkeyField, key: Hotkey, cx: &mut Context<AppView>) -> Div {
    let waiting = this.rebinding == Some(field);
    setting_row(label.to_string(), hint).child(
        button(SharedString::from(format!("hk-{field:?}")), if waiting { "Press a key… (Esc clears)".to_string() } else { key.label() })
            .min_w(px(170.))
            .when(waiting, |d| d.border_color(rgb(ACCENT)).text_color(rgb(ACCENT)))
            .on_click(cx.listener(move |this, _, _, cx| this.start_rebind(field, cx))),
    )
}

fn level_bar(v: u32) -> Div {
    div().w(px(110.)).h(px(6.)).rounded(px(3.)).bg(rgb(PANEL_2)).child(div().h_full().rounded(px(3.)).bg(rgb(ACCENT)).w(px(110.0 * (v as f32 / 1000.0).min(1.0))))
}

pub fn render(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let current = this.settings_section;
    let mut nav = div().w(px(210.)).flex_none().flex().flex_col().gap(px(2.)).pr(px(16.));
    for (group_name, items) in SECTIONS {
        nav = nav.child(div().pt(px(12.)).pb(px(4.)).px(px(10.)).child(caps(group_name.to_string())));
        for (sec, label) in *items {
            let sec = *sec;
            let active = current == sec;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("sec-{sec:?}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(PANEL_2)).text_color(rgb(TEXT)))
                    .when(!active, |d| d.text_color(rgb(MUTED)).hover(|s| s.text_color(rgb(TEXT))))
                    .child(label.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_section = sec;
                        if sec == Section::Account {
                            this.medal.load_connections(cx);
                        }
                        cx.notify();
                    })),
            );
        }
    }
    let body: AnyElement = match current {
        Section::Recorder => recorder(this, cx),
        Section::Quality => quality(this, cx),
        Section::ScreenRecording => screen_recording(this, cx),
        Section::Hotkeys => hotkeys(this, cx),
        Section::Audio => audio(this, cx),
        Section::SoundAlerts => sound_alerts(this, cx),
        Section::AutoClipping => auto_clipping(this, cx),
        Section::GameSettings => game_settings(this, cx),
        Section::Overlay => overlay(this, cx),
        Section::Storage => storage(this, cx),
        Section::Uploads => uploads(this, cx),
        Section::Account => account(this, cx),
        Section::Notifications => notifications(this, cx),
        Section::Windows => windows_settings(this, cx),
        Section::Voice => voice(this, cx),
        Section::Advanced => advanced(this, cx),
        Section::ClipsPage => clips_page(this, cx),
    };
    div().px(px(28.)).py(px(24.)).flex().child(nav).child(div().flex_1().min_w(px(0.)).max_w(px(860.)).child(body)).into_any_element()
}

fn recorder(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let r = this.settings.recording.clone();
    let gpus = crate::capture::d3d::adapters();
    let mut gpu_opts: Vec<(String, String)> = vec![("Automatic".into(), String::new())];
    gpu_opts.extend(gpus.into_iter().map(|g| (g.clone(), g)));
    let mut gpu_row = div().flex().flex_wrap().justify_end().gap(px(6.));
    for (label, value) in gpu_opts {
        let on = r.gpu == value;
        gpu_row = gpu_row.child(chip(SharedString::from(format!("gpu-{label}")), label, on).on_click(cx.listener(move |this, _, _, cx| {
            this.settings.recording.gpu = value.clone();
            this.save_settings(cx);
        })));
    }
    let encoder = this.recorder.state().encoder;
    page("Recorder", "How Luma records your games.")
        .child(
            group("")
                .child(switch("rec-on", "Recording enabled", "Starts by itself when a game opens, and stops when it closes", r.enabled, cx, |t| t.settings.recording.enabled = !t.settings.recording.enabled))
                .child(switch("rec-unknown", "Record games Luma doesn't know", "Any full-screen program counts as a game, except browsers, video players, Discord and the like", r.record_unknown_games, cx, |t| {
                    t.settings.recording.record_unknown_games = !t.settings.recording.record_unknown_games
                }))
                .child(setting_row("What to record", "Just the game: only the game's window, even when other windows or pop-ups are on top or you alt-tab. Whole monitor: everything on the screen the game is on").child(choices(
                    "capture",
                    r.capture,
                    &[("Just the game", CaptureMode::GameWindow), ("Whole monitor", CaptureMode::Monitor)],
                    cx,
                    |t, v| t.settings.recording.capture = v,
                )))
                .child(switch("cursor", "Show cursor", "Include the mouse cursor in recordings", r.record_cursor, cx, |t| t.settings.recording.record_cursor = !t.settings.recording.record_cursor)),
        )
        .child(
            group("Encoder")
                .child(setting_row("Video codec", "H.264 plays everywhere. AV1 and HEVC are smaller at the same quality. HEVC clips need Microsoft's \"HEVC Video Extensions\" to play and edit in Luma and Windows").child(choices(
                    "codec",
                    r.codec,
                    &[("H.264", Codec::H264), ("HEVC", Codec::Hevc), ("AV1", Codec::Av1)],
                    cx,
                    |t, v| t.settings.recording.codec = v,
                )))
                .when(r.codec == Codec::Hevc && !crate::media::hevc_supported(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xf5a62322))
                            .child(div().flex_1().text_size(px(12.)).child("This PC can't play HEVC yet, so new clips won't play in Luma. Microsoft's HEVC add-on fixes that, and there's a free version."))
                            .child(primary("hevc-get-settings", "Get free HEVC support").on_click(|_, _, _| crate::win::shell_open(crate::media::HEVC_STORE_LINK))),
                    )
                })
                .child(setting_row("Graphics card", "Which GPU encodes the video").child(gpu_row))
                .child(switch("vfr", "Variable frame rate", "Skip frames where nothing changed. Smaller files; some editors prefer constant frame rate", r.vfr, cx, |t| t.settings.recording.vfr = !t.settings.recording.vfr))
                .child(muted(if encoder.is_empty() { "The encoder in use shows here once recording starts.".to_string() } else { format!("In use: {encoder}") })),
        )
        .into_any_element()
}

fn quality(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let r = this.settings.recording.clone();
    let mut presets = div().flex().flex_wrap().justify_end().gap(px(6.));
    for (name, h, fps, br) in PRESETS {
        let on = r.preset == *name;
        let label = format!("{}{} ({}p{})", name[..1].to_uppercase(), &name[1..], h, fps);
        presets = presets.child(chip(SharedString::from(format!("preset-{name}")), label, on).on_click(cx.listener(move |this, _, _, cx| {
            let r = &mut this.settings.recording;
            r.preset = name.to_string();
            r.height = *h;
            r.fps = *fps;
            r.bitrate_mbps = *br;
            this.save_settings(cx);
        })));
    }
    presets = presets.child(chip("preset-custom", "Custom", r.preset == "custom"));
    let custom = |t: &mut AppView| t.settings.recording.preset = "custom".into();
    page("Quality", "Higher settings look better but use more disk space and memory.")
        .child(
            group("")
                .child(setting_row("Preset", "").child(presets))
                .child(setting_row("Clip length", "How many seconds the clip hotkey saves").child(choices_custom(
                    this,
                    "len",
                    r.clip_seconds,
                    &[("15s", 15), ("30s", 30), ("60s", 60), ("2 min", 120)],
                    CustomRange { min: 5, max: 1200, unit: "seconds", show: clip_len_label },
                    cx,
                    |t, v| t.settings.recording.clip_seconds = v,
                )))
                .child(setting_row("Resolution", "").child(choices(
                    "res",
                    r.height,
                    &[("720p", 720), ("1080p", 1080), ("1440p", 1440), ("4K", 2160), ("Source", 0)],
                    cx,
                    move |t, v| {
                        custom(t);
                        t.settings.recording.height = v;
                    },
                )))
                .child(setting_row("Frame rate", "").child(choices_custom(
                    this,
                    "fps",
                    r.fps,
                    &[("30", 30), ("60", 60), ("144", 144), ("240", 240)],
                    CustomRange { min: 15, max: 240, unit: "fps", show: |v| format!("{v} fps") },
                    cx,
                    move |t, v| {
                        custom(t);
                        t.settings.recording.fps = v;
                    },
                )))
                .child(setting_row("Bitrate", "").child(choices(
                    "br",
                    r.bitrate_mbps,
                    &[("15", 15), ("25", 25), ("50", 50), ("75", 75), ("100 Mbps", 100)],
                    cx,
                    move |t, v| {
                        custom(t);
                        t.settings.recording.bitrate_mbps = v;
                    },
                )))
                .child(setting_row("Aspect ratio", "Fit recordings to a shape (black bars added). Useful for stretched resolutions").child(choices(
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
                ))),
        )
        .child(muted(format!(
            "About {} per minute of video, and about {} of memory for the replay buffer.",
            crate::library::human_size(r.bitrate_mbps as u64 * 1_000_000 / 8 * 60),
            crate::library::human_size(r.bitrate_mbps as u64 * 1_000_000 / 8 * (this.clip_len() as u64 + 25))
        )))
        .into_any_element()
}

fn screen_recording(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let r = this.settings.recording.clone();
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
    let running = this.recorder.session_running();
    page("Screen recording", "Record your desktop, and make full-length recordings with no time limit.")
        .child(
            group("")
                .child(switch("desktop", "Record the desktop", "Keep the replay buffer running even when no game is open", r.record_desktop, cx, |t| t.settings.recording.record_desktop = !t.settings.recording.record_desktop))
                .child(setting_row("Monitor", "Which screen to record when no game is open").child(mon_row)),
        )
        .child(
            group("Full-length recording")
                .child(muted(format!(
                    "Records everything until you stop it, alongside the replay buffer. Start/stop with {} or the button at the top.",
                    this.settings.hotkeys.toggle_session.label()
                )))
                .child(
                    div().pt(px(8.)).child(
                        primary("sess-btn", match running {
                            Some(d) => format!("Stop recording ({})", duration(d.as_secs_f64())),
                            None => "Start full recording".to_string(),
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_session(cx))),
                    ),
                ),
        )
        .into_any_element()
}

fn hotkeys(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let hk = this.settings.hotkeys.clone();
    page("Capture hotkeys", "Click a hotkey, then press the new key or mouse button. Esc clears it. Hotkeys work while a game is in focus.")
        .child(
            group("")
                .child(hotkey_row(this, "Clip", &format!("Saves the last {} seconds", this.clip_len()), HotkeyField::SaveClip, hk.save_clip, cx))
                .child(hotkey_row(this, "Bookmark", &format!("Saves a clip that also includes the next {} seconds", this.settings.autoclip.after_secs), HotkeyField::Bookmark, hk.bookmark, cx))
                .child(hotkey_row(this, "Screenshot", "", HotkeyField::Screenshot, hk.screenshot, cx))
                .child(hotkey_row(this, "Start / stop full recording", "A recording with no time limit", HotkeyField::ToggleSession, hk.toggle_session, cx))
                .child(hotkey_row(this, "Turn recording on / off", "Pauses the replay buffer", HotkeyField::ToggleRecording, hk.toggle_recording, cx))
                .child(hotkey_row(this, "Teach auto-clip", "Press while a kill notice is on screen (see Auto-clipping)", HotkeyField::Teach, hk.teach, cx)),
        )
        .into_any_element()
}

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
    page("Audio", "Game and microphone sound.")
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
                .child(setting_row("Output device", "Which speakers/headphones to record").child(device_choices("out", &a.output_device, devices(AudioSource::System), cx, |t, v| t.settings.audio.output_device = v)))
                .child(setting_row("Volume", "").child(div().flex().items_center().gap(px(10.)).child(level_bar(sys_level)).child(volume_slider(this, 0, a.system_volume, cx)))),
        )
        .child(
            group("Microphone")
                .child(switch("mic", "Record microphone", "", a.microphone, cx, |t| t.settings.audio.microphone = !t.settings.audio.microphone))
                .child(setting_row("Microphone device", "").child(device_choices("micdev", &a.mic_device, devices(AudioSource::Mic), cx, |t, v| t.settings.audio.mic_device = v)))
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
                .child(switch("tracks", "Separate audio tracks", "Game sound and mic as their own tracks, so you can change each one in the editor. Off: one mixed track (plays the same everywhere)", a.separate_tracks, cx, |t| {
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
    let custom = group("Custom clip sound").child(muted("A .wav file to play instead of the built-in \"clip saved\" sound. Leave empty for the built-in one.")).child(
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
    page("Sound alerts", "").child(g).child(custom).into_any_element()
}

fn auto_clipping(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let ac = this.settings.autoclip.clone();
    let game = this.game.as_ref().map(|g| g.name.clone());
    let taught = game.as_deref().map(crate::events::vision::template_count).unwrap_or(0);
    page("Auto-clipping", "Clip your best moments automatically. League of Legends, CS2 and Dota 2 use the game's own data; other games are read from the screen.")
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
                .child(muted(format!(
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
    if let Some(g) = crate::games::GAMES.iter().find(|g| g.exes.contains(&exe.as_str())) {
        this.notify(format!("Luma already knows {}", g.name), true, cx);
        return;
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
fn pick_clips_dir(cx: &mut Context<AppView>) {
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Use folder".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else { return };
        let Some(dir) = paths.into_iter().next() else { return };
        let _ = this.update(cx, |this, cx| set_clips_dir(this, dir.to_string_lossy().into_owned(), cx));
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

fn game_settings(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let mut names: Vec<String> = crate::games::GAMES.iter().map(|g| g.name.to_string()).collect();
    names.extend(this.settings.custom_games.iter().map(|(_, n)| n.clone()));
    names.sort();
    names.dedup();
    let mut list = group("");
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
                .py(px(4.))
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
        .child(muted("For games Luma doesn't find by itself: pick the game's .exe (or type its name from Task Manager → Details). It's added to the list below, where recording and auto-clipping can be turned on or off."))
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
    page("Custom game settings", "Turn recording and auto-clipping on or off per game, and give a game its own clip length.").child(add).child(list).into_any_element()
}

fn overlay(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let ov = this.settings.overlay.clone();
    let g = group("")
        .child(switch("ov-window", "Show overlay", "Notices like \"Clip saved\" over your game. Never takes focus; works in borderless and windowed games", ov.window_overlay, cx, |t| {
            t.settings.overlay.window_overlay = !t.settings.overlay.window_overlay
        }))
        .child(switch("ov-start", "Show when recording starts", "", ov.show_recording_start, cx, |t| t.settings.overlay.show_recording_start = !t.settings.overlay.show_recording_start))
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
    page("Overlay", "").child(g).child(kbm).child(inj).into_any_element()
}

fn storage(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let st = this.settings.storage.clone();
    let free = crate::system::free_space(&st.clips_dir).map(crate::library::human_size).unwrap_or_else(|| "?".into());
    page("PC storage", "")
        .child(
            group("Clip folder")
                .child(muted(format!("{} clips using {} · {} free on this drive", this.library.clips.len(), crate::library::human_size(this.library.total_bytes()), free)))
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
        .child(medal_app_group(this, cx))
        .child(
            group("File names").child(muted("Use {game}, {date}, {time} and {event}. Example: {game} {event} {date}")).child(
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
    page("Uploads & privacy", if this.medal.signed_in() { "" } else { "Sign in on the Medal page to upload." })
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
            group("Account privacy").child(muted("Profile privacy, blocked users and sessions are managed on medal.tv.")).child(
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
    g = g.child(switch("streamer", "Streamer mode", "Hide your name, email and folder paths on screen", streamer, cx, |t| t.settings.app.streamer_mode = !t.settings.app.streamer_mode));
    let mut conns = group("Connected accounts").child(muted("Accounts linked to your Medal profile (Discord, Steam, Riot, Xbox…). Linking a new one is done on medal.tv."));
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
    page("My account", "").child(g).child(conns).into_any_element()
}

fn notifications(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let a = this.settings.app.clone();
    page("Notifications", "")
        .child(
            group("")
                .child(switch("popups", "Notification pop-ups", "Show a Windows notification for new Medal likes, comments, follows and messages", a.notification_popups, cx, |t| {
                    t.settings.app.notification_popups = !t.settings.app.notification_popups
                }))
                .child(switch("notesound", "Notification sound", "", this.settings.sounds.notifications, cx, |t| t.settings.sounds.notifications = !t.settings.sounds.notifications)),
        )
        .child(
            group("Email & push").child(muted("Which emails and phone notifications Medal sends you is set on medal.tv.")).child(
                div().pt(px(6.)).child(button("notes-web", "Open notification settings on medal.tv").on_click(cx.listener(|_, _, _, _| crate::win::shell_open("https://medal.tv/settings/notification-preferences")))),
            ),
        )
        .into_any_element()
}

fn clips_page(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let c = this.settings.clips.clone();
    page("Clips page", "")
        .child(
            group("Autoplay")
                .child(switch("autoplay-big", "Play the big clip by itself", "The clip at the top of the Clips page plays, muted, while Luma is in front", c.autoplay_big, cx, |t| t.settings.clips.autoplay_big = !t.settings.clips.autoplay_big))
                .child(switch("autoplay-hover", "Play clips on hover", "A clip in the grid plays, muted, while the mouse rests on it", c.autoplay_hover, cx, |t| t.settings.clips.autoplay_hover = !t.settings.clips.autoplay_hover)),
        )
        .into_any_element()
}

fn windows_settings(this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let a = this.settings.app.clone();
    let elevated = crate::system::is_elevated();
    page("Windows settings", "")
        .child(
            group("")
                .child(switch("autolaunch", "Launch automatically", "Start Luma when Windows starts", a.launch_automatically, cx, |t| t.settings.app.launch_automatically = !t.settings.app.launch_automatically))
                .child(switch("startmin", "Start minimized", "Start in the tray instead of opening the window", a.start_minimized, cx, |t| t.settings.app.start_minimized = !t.settings.app.start_minimized))
                .child(switch("quitclose", "Quit on close", "Off: closing the window keeps Luma recording in the tray", a.quit_on_close, cx, |t| t.settings.app.quit_on_close = !t.settings.app.quit_on_close))
                .child(switch("autofocus", "Auto focus", "Bring Luma to the front when your game closes", a.auto_focus, cx, |t| t.settings.app.auto_focus = !t.settings.app.auto_focus))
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
        .child(muted(format!("Phrase: \"{}\" (\"clip that\" also works)", v.phrase)))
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
    page("Voice clipping", "Medal AI's \"clip that\", done on your PC.").child(g).into_any_element()
}

fn advanced(_this: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    page("Advanced", "")
        .child(
            group("")
                .child(setting_row("Logs", "What Luma did, for troubleshooting").child(button("logs", "Open log").on_click(cx.listener(|_, _, _, _| {
                    crate::win::shell_open(&crate::paths::data_dir().join("luma.log").to_string_lossy());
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
                    Ok(n) => this.notify(format!("Removed {n} Luma clip(s) from Medal's library (the files are kept)"), true, cx),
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
