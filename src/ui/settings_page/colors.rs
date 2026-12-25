//! The custom theme's editor: a window over the page with a small Luma in
//! the colours on the left, and the colours to change on the right.

use super::*;
use crate::ui::theme::{self, radius, CUSTOM_KEY, ROLES, THEMES};
use gpui::relative;

/// The custom theme being edited. Luma itself keeps its theme until Save, so
/// the editor stays readable whatever the colours are.
pub struct ThemeEdit {
    /// The theme it started from (its saved key).
    from: String,
    /// In `ROLES` order.
    colors: [u32; 15],
    /// The colour being changed.
    role: usize,
    /// Its hue, saturation and brightness, 0 to 1.
    h: f32,
    s: f32,
    v: f32,
    hex: gpui::Entity<TextInput>,
    /// The square or the hue bar is being dragged.
    drag: Option<PickPart>,
    /// The page the preview is on.
    shown: Shown,
    /// And its Settings page's section.
    section: Section,
    /// The colours were replaced: the picker has to catch up.
    stale: bool,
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

/// The accent's place in ROLES: the first colour to change.
const ACCENT_ROLE: usize = 10;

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

/// The custom theme's row in Look: its colours, and the button to the editor.
pub(super) fn custom_theme(this: &AppView, cx: &mut Context<AppView>) -> Div {
    let on = this.settings.app.theme == CUSTOM_KEY;
    let hint = if on { "Change any of its 15 colours" } else { "Start from Luma's colours or a preset, and change any of them" };
    let mut right = div().flex().items_center().gap(px(12.));
    if on {
        let strip = div().flex().rounded(px(6.)).overflow_hidden().border_1().border_color(rgba(0xf4f1ec26));
        right = right.child(this.settings.app.custom_theme.iter().fold(strip, |d, c| d.child(div().w(px(10.)).h(px(18.)).bg(raw(*c)))));
    }
    div().child(setting_row("Custom Theme", hint).child(right.child(button("custom-edit", "Customize").on_click(cx.listener(|this, _, window, cx| open(this, window, cx))))))
}

/// Opens the editor: on the custom theme when that's in use, else on Luma's
/// own colours (never on the preset in use; Start from has them all).
fn open(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let app = &this.settings.app;
    let (from, colors) = if app.theme == CUSTOM_KEY { (CUSTOM_KEY, app.custom_theme) } else { (THEMES[0].key, THEMES[0].colors()) };
    this.settings_menu = None;
    let hex = cx.new(|cx| TextInput::new(cx, "#RRGGBB", ""));
    this.theme_edit = Some(ThemeEdit { from: from.to_string(), colors, role: ACCENT_ROLE, h: 0., s: 0., v: 0., hex, drag: None, shown: Shown::Clips, section: Section::Recorder, stale: false });
    select(this, ACCENT_ROLE, window, cx);
}

/// Closes the editor without keeping the changes.
pub fn cancel_theme(this: &mut AppView, cx: &mut Context<AppView>) {
    this.theme_edit = None;
    this.settings_menu = None;
    cx.notify();
}

/// Esc: closes the open list first, then the editor.
pub fn escape_theme(this: &mut AppView, cx: &mut Context<AppView>) {
    if this.settings_menu.take().is_none() {
        this.theme_edit = None;
    }
    cx.notify();
}

fn save(this: &mut AppView, cx: &mut Context<AppView>) {
    let Some(d) = this.theme_edit.take() else { return };
    this.settings_menu = None;
    this.settings.app.custom_theme = d.colors;
    this.settings.app.theme = CUSTOM_KEY.to_string();
    this.save_settings(cx);
}

/// Puts the picker on colour `k`.
fn select(this: &mut AppView, k: usize, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(d) = this.theme_edit.as_mut() else { return };
    let c = d.colors[k];
    let hex = cx.new(|cx| TextInput::new(cx, "#RRGGBB", &format!("#{c:06X}")).select_on_focus());
    // Typing a hex code: the colour changes as soon as it's a whole one.
    cx.subscribe_in(&hex, window, move |this, input, _: &Changed, _, cx| {
        // A kit's code typed as the background colour puts that kit on.
        if k == 0 {
            if let Some(kit) = theme::kit_for(input.read(cx).text()) {
                this.theme_edit = None;
                this.settings.app.theme = kit.key.to_string();
                this.save_settings(cx);
                this.notify(format!("Unlocked: {}", kit.name), true, cx);
                return;
            }
        }
        let Some(c) = parse_hex(input.read(cx).text()) else { return };
        let Some(d) = this.theme_edit.as_mut().filter(|d| d.role == k) else { return };
        let (h, s, v) = rgb_to_hsv(c);
        // Keep the hue of greys and black (they have none of their own).
        if s > 0. && v > 0. {
            d.h = h;
        }
        (d.s, d.v) = (s, v);
        d.colors[k] = c;
        cx.notify();
    })
    .detach();
    (d.h, d.s, d.v) = rgb_to_hsv(c);
    (d.role, d.hex, d.drag) = (k, hex, None);
    cx.notify();
}

/// A picker point dragged to `pos`: the colour there, everywhere at once.
fn pick_at(this: &mut AppView, pos: gpui::Point<Pixels>, cx: &mut Context<AppView>) {
    let Some(d) = this.theme_edit.as_mut() else { return };
    let Some(part) = d.drag else { return };
    let Some(b) = PICK_BOUNDS.with(|r| r.borrow()[part as usize]) else { return };
    let fx = (f32::from(pos.x - b.origin.x) / f32::from(b.size.width).max(1.)).clamp(0., 1.);
    let fy = (f32::from(pos.y - b.origin.y) / f32::from(b.size.height).max(1.)).clamp(0., 1.);
    match part {
        PickPart::Square => (d.s, d.v) = (fx, 1. - fy),
        PickPart::Hue => d.h = fx.min(0.9999),
    }
    let c = hsv_to_rgb(d.h, d.s, d.v);
    d.colors[d.role] = c;
    let hex = d.hex.clone();
    hex.update(cx, |i, cx| i.set_text(&format!("#{c:06X}"), cx));
    cx.notify();
}

/// The colour picker: the square (saturation across, brightness up), the hue
/// bar, and under them the colour, its hex code and Luma's own colour.
fn picker(d: &ThemeEdit, square_h: f32, cx: &mut Context<AppView>) -> Div {
    let (h, s, v, k) = (d.h, d.s, d.v, d.role);
    let color = d.colors[k];
    let hex = d.hex.clone();
    let dragging = d.drag.is_some();
    let measure = |part: PickPart| {
        canvas(move |b, _, _| PICK_BOUNDS.with(|r| r.borrow_mut()[part as usize] = Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    };
    let start = |part: PickPart| {
        cx.listener(move |this: &mut AppView, e: &MouseDownEvent, _, cx| {
            if let Some(d) = this.theme_edit.as_mut() {
                d.drag = Some(part);
            }
            pick_at(this, e.position, cx);
        })
    };
    let knob = |c: u32| div().absolute().size(px(14.)).rounded(px(99.)).border_2().border_color(raw(0xffffff)).bg(raw(c)).shadow_md();
    let shade = |angle: f32, from: u32, to: u32| {
        div().absolute().top_0().left_0().size_full().rounded(px(8.)).bg(gpui::linear_gradient(angle, gpui::linear_color_stop(gpui::rgba(from), 0.), gpui::linear_color_stop(gpui::rgba(to), 1.)))
    };
    let square = div()
        .id("pick-square")
        .relative()
        .w_full()
        .h(px(square_h))
        .rounded(px(8.))
        .bg(raw(hsv_to_rgb(h, 1., 1.)))
        .cursor_pointer()
        .child(shade(90., 0xffffffff, 0xffffff00))
        .child(shade(180., 0x00000000, 0x000000ff))
        .child(knob(color).left(relative(s)).ml(px(-7.)).top(relative(1. - v)).mt(px(-7.)))
        .child(measure(PickPart::Square))
        .on_mouse_down(MouseButton::Left, start(PickPart::Square));
    // The hue bar: six gradients (red, yellow, green, cyan, blue, magenta, red).
    let mut bar = div().id("pick-hue").relative().flex().w_full().h(px(14.)).cursor_pointer();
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
        .child(knob(hsv_to_rgb(h, 1., 1.)).top(px(0.)).left(relative(h)).ml(px(-7.)))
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
                    } else if let Some(d) = this.theme_edit.as_mut() {
                        d.drag = None;
                        cx.notify();
                    }
                });
            });
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                    e.update(cx, |this, cx| {
                        if this.theme_edit.as_mut().is_some_and(|d| d.drag.take().is_some()) {
                            cx.notify();
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .size_full();
    let typed = hex.clone();
    let hex_box = field(hex).flex_1().min_w(px(0.)).cursor_text().on_mouse_down(MouseButton::Left, move |_, window, cx| {
        // A click on the box's padding puts the cursor in it too. Stopping
        // the click here keeps the window from taking the focus back.
        let focus = typed.read(cx).focus_handle(cx);
        if !focus.is_focused(window) {
            focus.focus(window);
            typed.update(cx, |i, cx| i.select_everything(cx));
        }
        window.prevent_default();
    });
    div().relative().flex().flex_col().gap(px(12.)).child(watcher).child(square).child(bar).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(38.)).flex_none().rounded(px(radius::MD)).bg(raw(color)).border_1().border_color(rgba(0xf4f1ec26)))
            .child(hex_box)
            .child(button("pick-luma", "Luma's colour").h(px(38.)).flex_none().on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = this.theme_edit.as_mut() {
                    d.colors[k] = ROLES[k].2;
                    d.stale = true;
                }
                cx.notify();
            }))),
    )
}

/// The editor, over the page, while it's open.
pub fn theme_editor(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    let d = this.theme_edit.as_mut()?;
    if std::mem::take(&mut d.stale) {
        let c = d.colors[d.role];
        (d.h, d.s, d.v) = rgb_to_hsv(c);
        d.hex.clone().update(cx, |i, cx| i.set_text(&format!("#{c:06X}"), cx));
    }
    let view = window.viewport_size();
    let (w, h) = ((f32::from(view.width) - 64.).min(1180.), (f32::from(view.height) - 88.).min(760.));

    // The presets, and the custom theme made before, if there is one.
    let now = d.from.clone();
    let mut from: Vec<(String, String)> = THEMES.iter().map(|t| (t.name.to_string(), t.key.to_string())).collect();
    if this.settings.app.theme == CUSTOM_KEY || this.settings.app.custom_theme != crate::settings::default_custom_theme() {
        from.push(("Your custom theme".into(), CUSTOM_KEY.into()));
    }
    let from = dropdown(this, "custom-from", &now, from, cx, |t, key| {
        let colors = if key == CUSTOM_KEY { Some(t.settings.app.custom_theme) } else { theme::find(&key).map(|th| th.colors()) };
        if let (Some(d), Some(colors)) = (t.theme_edit.as_mut(), colors) {
            d.colors = colors;
            d.from = key;
            d.stale = true;
        }
    });

    let d = this.theme_edit.as_ref()?;
    let (label, hint, _) = ROLES[d.role];
    // Two columns, so all of them are in view (they scroll in a small window).
    let mut list = div().flex().flex_wrap().gap(px(2.));
    for (k, (name, _, _)) in ROLES.iter().enumerate() {
        let c = d.colors[k];
        let on = k == d.role;
        list = list.child(
            div()
                .id(("theme-role", k))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .w(px(179.))
                .h(px(32.))
                .px(px(6.))
                .rounded(px(radius::MD))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if on { TEXT } else { SOFT }))
                .when(on, |d| d.bg(rgb(PANEL_2)))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL_2)).text_color(rgb(TEXT)))
                .child(div().size(px(20.)).flex_none().rounded(px(radius::SM)).bg(raw(c)).border_1().border_color(rgba(0xf4f1ec26)))
                .child(*name)
                .on_click(cx.listener(move |this, _, window, cx| select(this, k, window, cx))),
        );
    }
    let options = div()
        .w(px(360.))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(div().flex().flex_col().gap(px(2.)).child(section(label)).child(muted(hint)))
        .child(picker(d, if h < 640. { 110. } else { 180. }, cx))
        .child(div().id("theme-roles").flex_1().min_h(px(0.)).overflow_y_scroll().child(list));

    let preview = preview(&theme::shown_custom(d.colors), (d.shown, d.section), h >= 640., window, cx);
    let card = div()
        .w(px(w))
        .h(px(h))
        .flex()
        .flex_col()
        .gap(px(18.))
        .p(px(24.))
        .rounded(px(radius::XL))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(2.)).child(div().text_size(px(20.)).font_weight(FontWeight::EXTRA_BOLD).child("Custom Theme")).child(muted("Luma changes when you save")))
                .child(muted("Start from"))
                .child(div().mr(px(12.)).child(from))
                .child(button("theme-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| cancel_theme(this, cx))))
                .child(primary("theme-save", "Save").on_click(cx.listener(|this, _, _, cx| save(this, cx)))),
        )
        .child(div().flex_1().min_h(px(0.)).flex().gap(px(24.)).child(preview).child(options));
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
            .child(drop_in(card, "theme-editor"))
            .into_any_element(),
    )
}

/// The preview's pages, by their tab.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Clips,
    Medal,
    Settings,
}

/// The mark's size in the preview (its own, see `mark_in`).
const PREVIEW_MARK: f32 = 20.;

/// A small Luma in colours `c`, on page `shown`; its tabs can be clicked.
/// `tall`: there's room for more of a page.
fn preview(c: &[u32; 15], (shown, section): (Shown, Section), tall: bool, window: &mut Window, cx: &mut Context<AppView>) -> Div {
    let [bg, surface, _, panel_2, line, border, _, text, _, muted, accent, ..] = c.map(raw);
    let icon = crate::ui::icons::icon;
    let tab = |mark: &'static str, name: &'static str, page: Shown| {
        let on = shown == page;
        div()
            .id(name)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .h(px(26.))
            .px(px(8.))
            .rounded(px(7.))
            .when(on, |d| d.bg(panel_2))
            .text_color(if on { text } else { muted })
            .cursor_pointer()
            .hover(move |s| s.text_color(text))
            .child(icon(mark, 11., if on { accent } else { muted }))
            .child(name)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = this.theme_edit.as_mut() {
                    d.shown = page;
                }
                cx.notify();
            }))
    };
    let logo = crate::ui::mark_in(window, PREVIEW_MARK, crate::ui::mark::Colors::new(c[0], c[ACCENT_ROLE]));
    let top = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(44.))
        .px(px(14.))
        .border_b_1()
        .border_color(line)
        .child(div().size(px(PREVIEW_MARK)).flex_none().children(logo.map(|p| gpui::img(p).size_full())))
        .child(div().ml(px(2.)).mr(px(8.)).text_size(px(14.)).font_weight(FontWeight::EXTRA_BOLD).child("luma"))
        .child(tab("film", "Clips", Shown::Clips))
        .child(tab("users", "Medal", Shown::Medal))
        .child(tab("sliders", "Settings", Shown::Settings))
        .child(div().flex_1())
        .child(div().w(px(110.)).min_w(px(0.)).overflow_hidden().flex().items_center().gap(px(6.)).h(px(26.)).px(px(9.)).rounded(px(8.)).bg(surface).border_1().border_color(border).text_color(muted).child(icon("search", 11., muted)).child("Search"));
    let page = match shown {
        Shown::Clips => clips_preview(c),
        Shown::Medal => medal_preview(c, tall),
        Shown::Settings => settings_preview(c, section, cx),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .rounded(px(radius::LG))
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(rgb(BORDER_2))
        .text_color(text)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(top)
        .child(page.flex_1().min_h(px(0.)))
}

/// The preview's Clips page.
fn clips_preview(c: &[u32; 15]) -> Div {
    let [_, surface, panel, panel_2, line, border, border_2, text, soft, muted, accent, accent_hover, red, gold, blue] = c.map(raw);
    let on_accent = raw(theme::on_color(c[ACCENT_ROLE]));
    let icon = crate::ui::icons::icon;
    let pic = |t: f32| gpui::linear_gradient(135., gpui::linear_color_stop(raw(theme::blend(c[3], c[ACCENT_ROLE], t)), 0.), gpui::linear_color_stop(panel_2, 1.));
    let pill = |name: &'static str, on: bool| {
        let d = div().flex().flex_none().items_center().h(px(26.)).px(px(11.)).rounded(px(radius::PILL)).border_1();
        if on { d.bg(text).border_color(text).text_color(raw(theme::on_color(c[7]))).child(name) } else { d.border_color(border_2).text_color(soft).child(name) }
    };
    let small = |name: &'static str| div().flex().flex_none().items_center().h(px(28.)).px(px(11.)).rounded(px(8.)).child(name);

    let hero = div()
        .flex_1()
        // Never so short that its buttons are cut off.
        .min_h(px(172.))
        .flex()
        .gap(px(12.))
        .child(div().flex_1().rounded(px(10.)).bg(pic(0.55)).flex().items_center().justify_center().child(icon("play", 26., text)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(14.))
                .rounded(px(10.))
                .bg(panel)
                .border_1()
                .border_color(line)
                .child(div().text_color(accent_hover).child("Newest clip"))
                .child(div().text_size(px(17.)).font_weight(FontWeight::EXTRA_BOLD).child("Clutch round"))
                .child(div().text_color(soft).child("VALORANT · 2 min ago"))
                .child(div().text_color(blue).child("medal.tv/clips"))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(small("Share").id("preview-share").bg(accent).text_color(on_accent).hover(move |s| s.bg(accent_hover)))
                        .child(small("Edit").bg(surface).border_1().border_color(border))
                        .child(small("Delete").text_color(red)),
                ),
        );

    let clip = |name: &'static str, when: &'static str, t: f32, star: bool| {
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(panel)
            .border_1()
            .border_color(border)
            .child(div().relative().flex_1().bg(pic(t)).when(star, |d| d.child(div().absolute().top(px(7.)).right(px(7.)).child(icon("star", 13., gold)))))
            .child(div().p(px(9.)).flex().flex_col().gap(px(2.)).child(div().truncate().child(name)).child(div().text_color(muted).truncate().child(when)))
    };
    let row = |name: &'static str| div().flex().items_center().h(px(26.)).px(px(8.)).rounded(px(7.)).child(name);
    let menu = div()
        .w(px(116.))
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(px(10.))
        .bg(panel_2)
        .border_1()
        .border_color(border_2)
        .shadow_md()
        .child(row("Copy link").bg(border))
        .child(row("Rename").text_color(soft))
        .child(row("Delete").text_color(red));

    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(14.))
        .child(hero)
        .child(div().flex().flex_none().gap(px(6.)).child(pill("All games", true)).child(pill("Favourites", false)).child(pill("This week", false)))
        .child(div().flex_1().min_h(px(0.)).flex().gap(px(10.)).child(clip("Ace on Ascent", "Yesterday", 0.35, true)).child(clip("Last second save", "Dec 21", 0.2, false)).child(div().flex_none().child(menu)))
}

/// The preview's Medal page: the profile card and the tiles, and with room
/// for them, the newest clips under those.
fn medal_preview(c: &[u32; 15], tall: bool) -> Div {
    let [bg, _, panel, panel_2, _, border, border_2, text, soft, muted, accent, accent_hover, _, gold, blue] = c.map(raw);
    let icon = crate::ui::icons::icon;
    let stat = |n: &'static str, label: &'static str| div().flex().items_baseline().gap(px(4.)).child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(text).child(n)).child(label);
    let profile = div()
        .w(px(180.))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(14.))
        .bg(panel)
        .border_1()
        .border_color(border)
        .child(div().size(px(72.)).flex_none().rounded_full().bg(panel_2).border_2().border_color(accent).flex().items_center().justify_center().child(icon("users", 26., accent)))
        .child(div().flex().flex_col().items_center().child(div().text_size(px(16.)).font_weight(FontWeight::EXTRA_BOLD).child("Your name")).child(div().text_color(muted).child("@you")))
        .child(div().flex().gap(px(12.)).text_size(px(11.)).text_color(muted).child(stat("128", "followers")).child(stat("64", "following")))
        .child(div().flex().items_center().h(px(28.)).px(px(12.)).rounded(px(radius::PILL)).bg(panel_2).border_1().border_color(border_2).child("Open on medal.tv"));
    // (Two of the tiles' icons sit on their own colour in every theme.)
    let tile = |mark: &'static str, back: gpui::Rgba, front: gpui::Rgba, name: &'static str, n: &'static str| {
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(panel)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().size(px(28.)).flex_none().rounded(px(8.)).bg(back).flex().items_center().justify_center().child(icon(mark, 14., front)))
                    .child(div().text_size(px(17.)).font_weight(FontWeight::EXTRA_BOLD).child(n)),
            )
            .child(div().truncate().child(name))
    };
    let row = || div().flex_1().min_h(px(0.)).flex().gap(px(10.));
    let clip = |name: &'static str, who: &'static str, t: f32| {
        let pic = gpui::linear_gradient(135., gpui::linear_color_stop(raw(theme::blend(c[3], c[ACCENT_ROLE], t)), 0.), gpui::linear_color_stop(panel_2, 1.));
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(panel)
            .border_1()
            .border_color(border)
            .child(div().flex_1().bg(pic))
            .child(div().p(px(9.)).flex().flex_col().gap(px(2.)).child(div().truncate().child(name)).child(div().text_color(muted).truncate().child(who)))
    };
    let clips = tall.then(|| {
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().flex().flex_none().items_baseline().child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::EXTRA_BOLD).child("Clips you're in")).child(div().text_color(accent_hover).child("See all")))
            .child(div().flex_1().min_h(px(0.)).flex().gap(px(10.)).child(clip("Team ace", "From a friend", 0.45)).child(clip("No way", "From a friend", 0.3)).child(clip("Overtime", "From a friend", 0.18)))
    });
    let home = div().when(tall, |d| d.h(px(330.)).flex_none()).when(!tall, |d| d.flex_1().min_h(px(0.))).flex().gap(px(12.)).child(profile).child(
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row().child(tile("tag", accent, bg, "Clips you're in", "12")).child(tile("globe", raw(0x1d2a36), blue, "Public clips", "48")))
            .child(row().child(tile("link-2", border_2, soft, "Link only", "9")).child(tile("film-strip", border_2, soft, "Feed", "")))
            .child(row().child(tile("users", border_2, soft, "Friends", "31")).child(tile("bell-2", raw(0x352c12), gold, "Notifications", "3"))),
    );
    div().flex().flex_col().gap(px(16.)).p(px(14.)).child(home).children(clips)
}

/// What's on the right of a line on the preview's Settings page.
enum Side {
    Switch(bool),
    /// A list to pick from, on this.
    Pick(&'static str),
    /// A quiet button, or a hotkey's keys.
    Button(&'static str),
    /// The accent button.
    Main(&'static str),
    /// A button in the danger colour.
    Danger(&'static str),
    /// A slider, this far along.
    Slider(f32),
    /// The clip length choices, under the line.
    Lengths,
}

/// A few of a section's settings (label, hint, control), to show in the preview.
fn sample(sec: Section) -> &'static [(&'static str, &'static str, Side)] {
    use Side::*;
    match sec {
        Section::Recorder => &[
            ("Recording enabled", "", Switch(true)),
            ("Clip length", "", Lengths),
            ("Codec", "", Pick("HEVC")),
            ("Variable frame rate", "Smaller files", Switch(true)),
            ("Show cursor", "", Switch(false)),
        ],
        Section::Audio => &[
            ("Record game & system sound", "", Switch(true)),
            ("Output device", "Which speakers/headphones to record", Pick("Windows default")),
            ("Volume", "", Slider(0.8)),
            ("Record microphone", "", Switch(true)),
            ("Mic volume", "", Slider(0.55)),
            ("Noise suppression", "Removes background noise like fans and keyboards", Switch(false)),
        ],
        Section::Hotkeys => &[
            ("Clip", "", Button("F8")),
            ("Bookmark", "", Button("F9")),
            ("Screenshot", "", Button("F10")),
            ("Start / stop full recording", "A recording with no time limit", Button("Ctrl + F9")),
            ("Keyboard shortcuts", "Or press ? anywhere in Luma", Button("Show")),
        ],
        Section::AutoClip => &[
            ("Auto-clipping", "", Switch(true)),
            ("Kills", "", Switch(true)),
            ("Only multi-kills", "Skip single kills", Switch(false)),
            ("Objectives", "Dragons, Barons, turrets, inhibitors", Switch(true)),
            ("Seconds before", "", Pick("10 s")),
            ("Voice clipping", "Say the phrase out loud to save a clip", Switch(false)),
        ],
        Section::Games => &[
            ("VALORANT", "Clip length: 30 s", Switch(true)),
            ("League of Legends", "Clip length: 1 min", Switch(true)),
            ("Counter-Strike 2", "Clip length: 30 s", Switch(true)),
            ("Fortnite", "Not recorded", Switch(false)),
        ],
        Section::Storage => &[
            ("Clip folder", "Videos, Luma", Button("Browse")),
            ("Space for clips", "", Slider(0.4)),
            ("Free up space automatically", "Favorites are never removed", Switch(true)),
            ("Only remove full-length recordings", "", Switch(false)),
        ],
        Section::ClipsPage => &[
            ("Show the big clip and recent clips", "", Switch(true)),
            ("Play the big clip by itself", "Muted, while Luma is in front", Switch(true)),
            ("Play clips on hover", "Muted, while the mouse rests on it", Switch(true)),
        ],
        Section::Alerts => &[
            ("Show overlay", "Notices in your game", Switch(true)),
            ("Show when recording starts", "", Switch(false)),
            ("Position", "", Pick("Top right")),
            ("Sound alerts", "", Switch(true)),
            ("Volume", "", Slider(0.6)),
        ],
        Section::Medal => &[
            ("Your name", "@you", Button("Manage on medal.tv")),
            ("New links are", "", Pick("Link only")),
            ("Copy the share link when it's ready", "", Switch(true)),
            ("Show Medal's clips in Luma", "", Switch(true)),
            ("Remove Luma's clips from Medal", "", Danger("Remove")),
        ],
        Section::App => &[
            ("Launch automatically", "Start Luma when Windows starts", Switch(true)),
            ("Start minimized", "Start in the tray instead of opening the window", Switch(false)),
            ("Discord Rich Presence", "", Switch(true)),
            ("Custom Theme", "Change any of its 15 colours", Button("Customize")),
            ("Theme", "", Pick("Custom")),
        ],
        Section::Reports => &[("Report a bug", "What were you doing, what happened, and roughly when?", Main("Send report")), ("Logs", "", Button("Send logs")), ("Save to a file", "", Button("Save"))],
    }
}

/// The preview's Settings page: Settings' own sections, which can be clicked,
/// and a few settings of the one picked.
fn settings_preview(c: &[u32; 15], section: Section, cx: &mut Context<AppView>) -> Div {
    let [bg, surface, _, panel_2, line, border, border_2, text, soft, muted, accent, accent_hover, red, ..] = c.map(raw);
    let on_accent = raw(theme::on_color(c[ACCENT_ROLE]));
    let icon = crate::ui::icons::icon;
    // Both sides scroll when there isn't room.
    let mut side = div()
        .id("preview-sections")
        .w(px(168.))
        .h_full()
        .flex_none()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(10.))
        .border_r_1()
        .border_color(line)
        .child(div().flex().flex_none().items_center().gap(px(6.)).h(px(26.)).px(px(8.)).rounded(px(8.)).bg(surface).border_1().border_color(border).text_color(muted).child(icon("search", 11., muted)).child("Search settings"));
    for (i, (sec, name, group)) in SECTIONS.iter().enumerate() {
        let (sec, on) = (*sec, *sec == section);
        if !group.is_empty() {
            side = side.child(div().flex_none().mt(px(8.)).mb(px(2.)).px(px(8.)).text_size(px(9.)).text_color(muted).child(group.to_uppercase()));
        }
        side = side.child(
            div()
                .id(("preview-section", i))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(27.))
                .px(px(8.))
                .rounded(px(7.))
                .when(on, |d| d.bg(panel_2))
                .text_color(if on { text } else { soft })
                .cursor_pointer()
                .hover(move |s| s.bg(panel_2).text_color(text))
                .child(icon(section_icon(sec), 12., if on { accent } else { muted }))
                .child(*name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(d) = this.theme_edit.as_mut() {
                        d.section = sec;
                    }
                    cx.notify();
                })),
        );
    }

    let box_of = |name: &'static str| div().flex().flex_none().items_center().gap(px(6.)).h(px(28.)).px(px(10.)).rounded(px(8.)).bg(surface).border_1().border_color(border).child(name);
    let length = |name: &'static str, on: bool| div().flex().flex_1().items_center().justify_center().h(px(26.)).rounded(px(7.)).when(on, |d| d.bg(text)).text_color(if on { raw(theme::on_color(c[7])) } else { soft }).child(name);
    let title = SECTIONS.iter().find(|(s, _, _)| *s == section).map_or("", |(_, name, _)| *name);
    let mut list = div()
        // (Its own for each section, so each starts at the top.)
        .id(("preview-settings", section as usize))
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p(px(16.))
        .child(div().flex_none().pb(px(12.)).text_size(px(18.)).font_weight(FontWeight::EXTRA_BOLD).child(title));
    for (i, (name, hint, control)) in sample(section).iter().enumerate() {
        let control = match *control {
            Side::Switch(on) => div().relative().w(px(30.)).h(px(18.)).flex_none().rounded_full().bg(if on { accent } else { border_2 }).child(div().absolute().top(px(3.)).left(px(if on { 15. } else { 3. })).size(px(12.)).rounded_full().bg(if on { bg } else { muted })),
            Side::Pick(now) => box_of(now).child(icon("chevron-down", 11., muted)),
            Side::Button(name) => box_of(name),
            Side::Danger(name) => box_of(name).text_color(red),
            Side::Main(name) => div().child(div().id(("preview-main", i)).flex().flex_none().items_center().h(px(28.)).px(px(11.)).rounded(px(8.)).bg(accent).text_color(on_accent).hover(move |s| s.bg(accent_hover)).child(name)),
            Side::Slider(at) => div().relative().w(px(110.)).h(px(12.)).flex_none().flex().items_center().child(div().w_full().h(px(4.)).rounded_full().bg(border_2).child(div().h_full().w(relative(at)).rounded_full().bg(accent))).child(div().absolute().top_0().left(relative(at)).ml(px(-6.)).size(px(12.)).rounded_full().bg(text)),
            Side::Lengths => div(),
        };
        list = list.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .min_h(px(50.))
                .py(px(9.))
                .border_t_1()
                .border_color(line)
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(1.)).child(div().truncate().child(*name)).when(!hint.is_empty(), |d| d.child(div().text_size(px(11.)).font_weight(FontWeight::NORMAL).text_color(muted).truncate().child(*hint))))
                .child(control),
        );
        if matches!(sample(section)[i].2, Side::Lengths) {
            list = list.child(div().flex().flex_none().p(px(3.)).mb(px(12.)).rounded(px(9.)).bg(surface).border_1().border_color(border).child(length("30 s", true)).child(length("1 min", false)).child(length("2 min", false)).child(length("5 min", false)));
        }
    }
    div().flex().child(side).child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_codes() {
        assert_eq!(["#1a2b3c", " 1A2B3C ", "#abc", "#12", "zzzzzz"].map(parse_hex), [Some(0x1a2b3c), Some(0x1a2b3c), Some(0xaabbcc), None, None]);
    }

    #[test]
    fn colours_survive_the_picker() {
        for t in &THEMES {
            for c in t.colors() {
                let (h, s, v) = rgb_to_hsv(c);
                assert_eq!(hsv_to_rgb(h, s, v), c, "{} {c:06x}", t.name);
            }
        }
    }
}
