//! The custom theme's colours and the picker for them.

use super::*;

/// The colour picker open under one role of the custom theme.
#[derive(Clone)]
pub struct ColorPick {
    pub(super) role: usize,
    /// Hue, saturation and brightness, 0 to 1.
    pub(super) h: f32,
    pub(super) s: f32,
    pub(super) v: f32,
    pub(super) hex: gpui::Entity<TextInput>,
    /// The square or the hue bar is being dragged.
    drag: Option<PickPart>,
}

#[derive(Clone, Copy, PartialEq)]
enum PickPart {
    Square = 0,
    Hue = 1,
}

thread_local! {
    /// Where the square and the hue bar were drawn.
    static PICK_BOUNDS: RefCell<[Option<gpui::Bounds<Pixels>>; 2]> = const { RefCell::new([None, None]) };
}

/// The picker's square and hue bar size.
const PICK_W: f32 = 260.;
const PICK_H: f32 = 160.;

/// A colour as it is (not swapped for the theme's, like `rgb`).
fn raw(c: u32) -> gpui::Rgba {
    gpui::rgb(c)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h6 = (h.rem_euclid(1.)) * 6.;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1. - s), v * (1. - s * f), v * (1. - s * (1. - f)));
    let (r, g, b) = match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let ch = |x: f32| (x * 255.).round().clamp(0., 255.) as u32;
    ch(r) << 16 | ch(g) << 8 | ch(b)
}

fn rgb_to_hsv(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((c >> 16) & 0xff) as f32 / 255., ((c >> 8) & 0xff) as f32 / 255., (c & 0xff) as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0. {
        0.
    } else if max == r {
        ((g - b) / d).rem_euclid(6.) / 6.
    } else if max == g {
        ((b - r) / d + 2.) / 6.
    } else {
        ((r - g) / d + 4.) / 6.
    };
    (h, if max == 0. { 0. } else { d / max }, max)
}

/// "#1a2b3c", "1A2B3C" or "#abc" → 0x1a2b3c.
fn parse_hex(text: &str) -> Option<u32> {
    let t = text.trim().trim_start_matches('#');
    let t = if t.len() == 3 { t.chars().flat_map(|c| [c, c]).collect::<String>() } else { t.to_string() };
    if t.len() != 6 {
        return None;
    }
    u32::from_str_radix(&t, 16).ok()
}

/// The custom theme's part of Look: a way in from another theme, or the
/// editor when Custom is picked.
pub(super) fn custom_theme(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    if this.settings.app.theme != crate::ui::theme::CUSTOM_KEY {
        // Start a custom theme from the one in use.
        return div().child(setting_row("Make your own", "Start from this theme's colours and change any of them").child(button("custom-make", "Customize").on_click(cx.listener(|this, _, _, cx| {
            let current = this.settings.app.theme.clone();
            if let Some(t) = crate::ui::theme::find(&current) {
                this.settings.app.custom_theme = t.colors();
            }
            this.settings.app.theme = crate::ui::theme::CUSTOM_KEY.to_string();
            this.color_pick = None;
            // Just made: open, ready to change.
            this.custom_theme_open = true;
            this.save_settings(cx);
        }))));
    }
    note_pick_closed(this);
    let colors = this.settings.app.custom_theme;
    // One row that folds the editor away: a strip of the 15 colours, and a
    // chevron. Click it to show or hide the colours.
    let open_all = this.custom_theme_open;
    let mut strip = div().flex().rounded(px(6.)).overflow_hidden().border_1().border_color(rgba(0xf4f1ec26));
    for c in colors {
        strip = strip.child(div().w(px(10.)).h(px(18.)).bg(raw(c)));
    }
    // The fold's last click, while it's still moving: (opening, click number).
    let moving = FOLD.with(|f| f.get()).filter(|f| ANIMATE.get() && f.2.elapsed() < Duration::from_millis(FOLD_MS + 60)).map(|f| (f.0, f.1));
    // The arrow points down when folded and turns to point up when open.
    let arrow = crate::ui::icons::icon("chevron-down", 14., rgb(MUTED));
    let arrow: AnyElement = match moving {
        Some((opening, n)) => arrow
            .with_animation(SharedString::from(format!("fold-arrow-{n}")), anim(FOLD_MS), move |a, t| {
                let p = if opening { ease_out(t) } else { 1. - ease_out(t) };
                a.with_transformation(gpui::Transformation::rotate(gpui::radians(p * std::f32::consts::PI)))
            })
            .into_any_element(),
        None if open_all => arrow.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::PI))).into_any_element(),
        None => arrow.into_any_element(),
    };
    let fold = setting_row("Colours", if open_all { "Pick any colour to change it; the whole app follows as you go" } else { "Your theme's 15 colours: click to change them" })
        .id("custom-fold")
        .cursor_pointer()
        .child(div().flex().items_center().gap(px(10.)).child(strip).child(arrow))
        .on_click(cx.listener(|this, _, _, cx| {
            this.custom_theme_open = !this.custom_theme_open;
            let opening = this.custom_theme_open;
            FOLD.with(|f| {
                let n = f.get().map(|f| f.1 + 1).unwrap_or(0);
                f.set(Some((opening, n, Instant::now())));
            });
            if !opening && this.color_pick.take().is_some() {
                this.save_settings(cx);
            }
            cx.notify();
        }));
    // Folded (and not still folding shut): just the row.
    if !open_all && !matches!(moving, Some((false, _))) {
        return div().child(fold);
    }
    let mut opts: Vec<(String, String)> = vec![("Pick a theme".to_string(), String::new())];
    opts.extend(crate::ui::theme::THEMES.iter().map(|t| (t.name.to_string(), t.key.to_string())));
    let mut block = div().flex().flex_col().child(setting_row("Start from", "Copy a theme's colours, then change any of them").child(dropdown(this, "custom-from", &String::new(), opts, cx, |t, key| {
        if let Some(th) = crate::ui::theme::THEMES.iter().find(|th| th.key == key) {
            t.settings.app.custom_theme = th.colors();
            t.color_pick = None;
        }
    })));
    for (k, (label, hint, _)) in crate::ui::theme::ROLES.iter().enumerate() {
        let c = colors[k];
        let open = this.color_pick.as_ref().is_some_and(|p| p.role == k);
        let swatch = div()
            .id(SharedString::from(format!("swatch-{k}")))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .pl(px(6.))
            .pr(px(12.))
            .rounded(px(10.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(if open { ACCENT } else { BORDER }))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(MUTED)))
            .child(div().size(px(24.)).rounded(px(6.)).bg(raw(c)).border_1().border_color(rgba(0xf4f1ec26)))
            .child(div().w(px(64.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(format!("#{c:06X}")))
            .on_click(cx.listener(move |this, _, window, cx| toggle_pick(this, k, window, cx)));
        block = block.child(setting_row(*label, hint).child(swatch));
        // Just closed: drawn once more, shrinking shut and fading out.
        let closing = PICK_CLOSING.with(|c| c.borrow().clone()).filter(|c| ANIMATE.get() && c.0.role == k && c.2.elapsed() < Duration::from_millis(PICK_OPEN_MS + 60));
        if let (false, Some((ghost, n, _))) = (open, closing) {
            let live = std::mem::replace(&mut this.color_pick, Some(ghost));
            let panel = picker(this, cx);
            this.color_pick = live;
            // A plain wrapper is what shrinks: the panel's own padding and
            // margins couldn't shrink below themselves, which left a gap.
            block = block.child(
                div()
                    .overflow_hidden()
                    .child(panel)
                    .with_animation(SharedString::from(format!("pick-close-{n}")), anim(PICK_OPEN_MS), |d, t| {
                        let p = 1. - ease_out(t);
                        d.max_h(px(PICK_REAL_H.get() * p)).opacity(p)
                    }),
            );
        }
        if open {
            let panel = picker(this, cx);
            // Just opened: it grows open under its colour and fades in.
            let opened = PICK_OPENED.with(|p| p.get()).filter(|p| ANIMATE.get() && p.0 == k && p.2.elapsed() < Duration::from_millis(PICK_OPEN_MS + 60));
            block = block.child(match opened {
                Some((_, n, _)) => div()
                    .overflow_hidden()
                    .child(panel)
                    .with_animation(SharedString::from(format!("pick-open-{n}")), anim(PICK_OPEN_MS), |d, t| {
                        // Open: no limit at all, so nothing is clipped or moves after.
                        if t >= 1. {
                            return d;
                        }
                        let e = ease_out(t);
                        d.max_h(px(PICK_REAL_H.get() * e)).opacity(e)
                    })
                    .into_any_element(),
                None => panel.into_any_element(),
            });
        }
    }
    // Opening or shutting: the colours slide (their height grows or shrinks,
    // clipped) and fade.
    let editor: AnyElement = match moving {
        Some((opening, n)) => block
            .overflow_hidden()
            .with_animation(SharedString::from(format!("fold-body-{n}")), anim(FOLD_MS), move |d, t| {
                let p = if opening { ease_out(t) } else { 1. - ease_out(t) };
                d.max_h(px(FOLD_MAX_H * p)).opacity(p)
            })
            .into_any_element(),
        None => block.into_any_element(),
    };
    div().flex().flex_col().child(fold).child(editor)
}

/// How long a colour's picker takes to open or close.
const PICK_OPEN_MS: u64 = 220;

thread_local! {
    /// The open picker's height with its margins, as last drawn (measured,
    /// so the slide moves all the way and ends exactly at it); a close guess
    /// before then.
    static PICK_REAL_H: Cell<f32> = const { Cell::new(244.) };
    /// The colour picker last opened: its colour, open number, when.
    static PICK_OPENED: Cell<Option<(usize, u32, Instant)>> = const { Cell::new(None) };
    /// The picker drawn last frame, to notice when it closes.
    static PICK_SHOWN: RefCell<Option<ColorPick>> = const { RefCell::new(None) };
    /// A picker that just closed: as it was, close number, when.
    static PICK_CLOSING: RefCell<Option<(ColorPick, u32, Instant)>> = const { RefCell::new(None) };
}

/// Notices a picker closing since the last frame (however it closed: its
/// colour clicked again, Done, Enter, another colour, Start from), so it's
/// drawn shrinking shut.
fn note_pick_closed(this: &AppView) {
    let now = this.color_pick.clone();
    let before = PICK_SHOWN.with(|p| p.replace(now.clone()));
    if let Some(before) = before {
        if now.as_ref().map(|p| p.role) != Some(before.role) {
            PICK_CLOSING.with(|c| {
                let n = c.borrow().as_ref().map(|c| c.1 + 1).unwrap_or(0);
                *c.borrow_mut() = Some((before, n, Instant::now()));
            });
        }
    }
}

/// How long the custom theme's colours take to fold open or shut, and a
/// height taller than they ever are (what the slide grows to).
const FOLD_MS: u64 = 280;
const FOLD_MAX_H: f32 = 1500.;

thread_local! {
    /// The custom theme's fold: opening or not, click number, when.
    static FOLD: Cell<Option<(bool, u32, Instant)>> = const { Cell::new(None) };
}

/// Opens the picker for role `k` (or closes it, if it's open).
fn toggle_pick(this: &mut AppView, k: usize, window: &mut Window, cx: &mut Context<AppView>) {
    let was = this.color_pick.take();
    if was.is_some() {
        this.save_settings(cx);
    }
    if was.is_some_and(|p| p.role == k) {
        cx.notify();
        return;
    }
    let c = this.settings.app.custom_theme[k];
    let (h, s, v) = rgb_to_hsv(c);
    let hex = cx.new(|cx| TextInput::new(cx, "#RRGGBB", &format!("#{c:06X}")).select_on_focus());
    // Typing a hex code: the colour changes as soon as it's a whole one.
    cx.subscribe_in(&hex, window, move |this, input, _: &Changed, _, cx| {
        // A kit's code typed as the background colour puts that kit on.
        if k == 0 {
            if let Some(kit) = crate::ui::theme::kit_for(input.read(cx).text()) {
                this.settings.app.theme = kit.key.to_string();
                this.color_pick = None;
                this.save_settings(cx);
                this.notify(format!("Unlocked: {}", kit.name), true, cx);
                return;
            }
        }
        let Some(c) = parse_hex(input.read(cx).text()) else { return };
        if let Some(p) = this.color_pick.as_mut().filter(|p| p.role == k) {
            let (h, s, v) = rgb_to_hsv(c);
            // Keep the hue of greys and black (they have none of their own).
            if s > 0. && v > 0. {
                p.h = h;
            }
            p.s = s;
            p.v = v;
        }
        this.settings.app.custom_theme[k] = c;
        this.save_settings(cx);
    })
    .detach();
    cx.subscribe_in(&hex, window, |this, _, _: &Submitted, _, cx| {
        this.color_pick = None;
        this.save_settings(cx);
    })
    .detach();
    this.color_pick = Some(ColorPick { role: k, h, s, v, hex, drag: None });
    PICK_OPENED.with(|p| {
        let n = p.get().map(|p| p.1 + 1).unwrap_or(0);
        p.set(Some((k, n, Instant::now())));
    });
    cx.notify();
}

/// A picker point dragged to `pos`: the colour there, everywhere at once.
fn pick_at(this: &mut AppView, pos: gpui::Point<Pixels>, cx: &mut Context<AppView>) {
    let Some(p) = this.color_pick.as_mut() else { return };
    let Some(part) = p.drag else { return };
    let Some(b) = PICK_BOUNDS.with(|r| r.borrow()[part as usize]) else { return };
    let fx = (f32::from(pos.x - b.origin.x) / f32::from(b.size.width).max(1.)).clamp(0., 1.);
    let fy = (f32::from(pos.y - b.origin.y) / f32::from(b.size.height).max(1.)).clamp(0., 1.);
    match part {
        PickPart::Square => {
            p.s = fx;
            p.v = 1. - fy;
        }
        PickPart::Hue => p.h = fx.min(0.9999),
    }
    let c = hsv_to_rgb(p.h, p.s, p.v);
    let (k, hex) = (p.role, p.hex.clone());
    this.settings.app.custom_theme[k] = c;
    hex.update(cx, |i, cx| i.set_text(&format!("#{c:06X}"), cx));
    cx.notify();
}

/// The colour picker: the square (saturation across, brightness up), the
/// hue bar, and beside them the colour, its hex code and the buttons.
pub(super) fn picker(this: &mut AppView, cx: &mut Context<AppView>) -> Div {
    let Some(p) = this.color_pick.as_ref() else { return div() };
    let (h, s, v, k) = (p.h, p.s, p.v, p.role);
    let color = hsv_to_rgb(h, s, v);
    let hex = p.hex.clone();
    let dragging = p.drag.is_some();
    let measure = |part: PickPart| {
        canvas(move |b, _, _| PICK_BOUNDS.with(|r| r.borrow_mut()[part as usize] = Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    };
    let start = |part: PickPart| {
        cx.listener(move |this: &mut AppView, e: &MouseDownEvent, _, cx| {
            if let Some(p) = this.color_pick.as_mut() {
                p.drag = Some(part);
            }
            pick_at(this, e.position, cx);
        })
    };
    let knob = |c: u32| div().absolute().size(px(14.)).rounded(px(99.)).border_2().border_color(raw(0xffffff)).bg(raw(c)).shadow_md();
    let square = div()
        .id("pick-square")
        .relative()
        .w(px(PICK_W))
        .h(px(PICK_H))
        .rounded(px(8.))
        .bg(raw(hsv_to_rgb(h, 1., 1.)))
        .cursor_pointer()
        .child(div().absolute().top_0().left_0().size_full().rounded(px(8.)).bg(gpui::linear_gradient(90., gpui::linear_color_stop(gpui::rgba(0xffffffff), 0.), gpui::linear_color_stop(gpui::rgba(0xffffff00), 1.))))
        .child(div().absolute().top_0().left_0().size_full().rounded(px(8.)).bg(gpui::linear_gradient(180., gpui::linear_color_stop(gpui::rgba(0x00000000), 0.), gpui::linear_color_stop(gpui::rgba(0x000000ff), 1.))))
        .child(knob(color).left(px(s * PICK_W - 7.)).top(px((1. - v) * PICK_H - 7.)))
        .child(measure(PickPart::Square))
        .on_mouse_down(MouseButton::Left, start(PickPart::Square));
    // The hue bar: six gradients (red, yellow, green, cyan, blue, magenta, red).
    let mut bar = div().id("pick-hue").relative().flex().w(px(PICK_W)).h(px(14.)).cursor_pointer();
    for i in 0..6 {
        let (a, b) = (hsv_to_rgb(i as f32 / 6., 1., 1.), hsv_to_rgb((i + 1) as f32 / 6. - 0.0001, 1., 1.));
        bar = bar.child(
            div()
                .flex_1()
                .h_full()
                .when(i == 0, |d| d.rounded_l(px(7.)))
                .when(i == 5, |d| d.rounded_r(px(7.)))
                .bg(gpui::linear_gradient(90., gpui::linear_color_stop(raw(a), 0.), gpui::linear_color_stop(raw(b), 1.))),
        );
    }
    let bar = bar
        .child(knob(hsv_to_rgb(h, 1., 1.)).top(px(0.)).left(px(h * PICK_W - 7.)))
        .child(measure(PickPart::Hue))
        .on_mouse_down(MouseButton::Left, start(PickPart::Hue));
    // While dragging: follow the mouse anywhere in the window, until it's let go.
    let entity = cx.entity();
    let watcher = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if !dragging {
                return;
            }
            let e = entity.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase != gpui::DispatchPhase::Capture {
                    return;
                }
                e.update(cx, |this, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        pick_at(this, ev.position, cx);
                    } else if let Some(p) = this.color_pick.as_mut() {
                        p.drag = None;
                        this.save_settings(cx);
                    }
                });
            });
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                    e.update(cx, |this, cx| {
                        if let Some(p) = this.color_pick.as_mut() {
                            if p.drag.take().is_some() {
                                this.save_settings(cx);
                            }
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .size_full();
    let luma = crate::ui::theme::ROLES[k].2;
    div()
        .relative()
        .flex()
        .gap(px(20.))
        .p(px(16.))
        .mt(px(4.))
        .mb(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(BORDER))
        .child(watcher)
        // Its real height (plus its margins), for the open and close slide.
        .child(canvas(|b, _, _| PICK_REAL_H.set(f32::from(b.size.height) + 14.), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .child(div().flex().flex_col().gap(px(12.)).child(square).child(bar))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .w(px(170.))
                .child(div().h(px(56.)).rounded(px(10.)).bg(raw(color)).border_1().border_color(rgba(0xf4f1ec26)))
                .child({
                    // A click on the box's padding puts the cursor in it too.
                    // Stopping the click here keeps the window from taking the
                    // focus back.
                    let h = hex.clone();
                    field(hex).cursor_text().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let focus = h.read(cx).focus_handle(cx);
                        if !focus.is_focused(window) {
                            focus.focus(window);
                            h.update(cx, |i, cx| i.select_everything(cx));
                        }
                        window.prevent_default();
                    })
                })
                .child(button("pick-luma", "Luma's colour").on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.app.custom_theme[k] = luma;
                    if let Some(p) = this.color_pick.as_mut() {
                        let (h, s, v) = rgb_to_hsv(luma);
                        (p.h, p.s, p.v) = (h, s, v);
                        let hex = p.hex.clone();
                        hex.update(cx, |i, cx| i.set_text(&format!("#{luma:06X}"), cx));
                    }
                    this.save_settings(cx);
                })))
                .child(primary("pick-done", "Done").on_click(cx.listener(|this, _, _, cx| {
                    this.color_pick = None;
                    this.save_settings(cx);
                }))),
        )
}
