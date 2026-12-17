//! Dragging: a box to pick clips, and clips carried onto a group or out
//! of Luma.

use super::*;

/// Clips carried by their picture, to drop on a group chip.
pub(super) struct Carry {
    /// Where the press was, in window coordinates.
    pub(super) from: (f32, f32),
    /// The mouse now, in window coordinates.
    pub(super) now: (f32, f32),
    /// The pressed clip first, then the other picked ones.
    pub(super) paths: Vec<PathBuf>,
    /// The pictures' places in the grid when lifted (window coordinates).
    origins: Vec<[f32; 4]>,
    /// Moved far enough to be carried: since when (the lift plays then).
    pub(super) lifted: Option<std::time::Instant>,
}

/// Dropped clips' pictures, flying into a chip or back to their places.
pub(super) struct Landing {
    pub(super) paths: Vec<PathBuf>,
    pub(super) from: Vec<[f32; 4]>,
    pub(super) to: Vec<[f32; 4]>,
    /// Into a chip: they shrink and fade as they go. Back: they fade at the end.
    into_chip: bool,
    pub(super) at: std::time::Instant,
}

/// How far the mouse moves before a press on the grid becomes a box.
const DRAG_START: f32 = 6.;
/// Within this many px of the page's top or bottom edge, a box scrolls the page.
const DRAG_EDGE: f32 = 48.;

/// The left button went down on the grid: maybe the start of a box.
pub(super) fn drag_down(this: &mut AppView, e: &MouseDownEvent) {
    // A press on a clip's picture carries it instead.
    if this.clips_ui.carry.is_some() {
        return;
    }
    let pos = this.scroll.pos();
    let ui = &mut this.clips_ui;
    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
    ui.drag_start = Some((x, y + pos));
    ui.drag_now = (x, y);
    ui.dragging = false;
    ui.swallow_click = false;
    let adding = e.modifiers.control || e.modifiers.shift;
    ui.drag_base = if adding && this.select_mode { this.picked.clone() } else { Default::default() };
}

/// The mouse moved with the box being drawn: pick every tile it touches.
fn drag_move(this: &mut AppView, at: Point<Pixels>, cx: &mut Context<AppView>) {
    let Some((sx, sy)) = this.clips_ui.drag_start else { return };
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    this.clips_ui.drag_now = (x, y);
    if !this.clips_ui.dragging {
        let pos = this.scroll.pos();
        if (x - sx).abs().max((y + pos - sy).abs()) < DRAG_START {
            return;
        }
        this.clips_ui.dragging = true;
        // A box starts picking clips, like File Explorer.
        if !this.select_mode {
            close_popout(this);
            close_menus(this);
            this.select_mode = true;
            this.picked.clear();
        }
        this.rename = None;
        if let Some(h) = this.hover_preview.take() {
            drop(h);
        }
    }
    drag_pick(this);
    cx.notify();
}

/// Picks the tiles under the box (plus the ones held with Ctrl/Shift).
fn drag_pick(this: &mut AppView) {
    let ui = &this.clips_ui;
    let Some((sx, sy)) = ui.drag_start else { return };
    if !ui.dragging {
        return;
    }
    let pos = this.scroll.pos();
    let (nx, ny) = (ui.drag_now.0, ui.drag_now.1 + pos);
    let (l, r, t, b) = (sx.min(nx), sx.max(nx), sy.min(ny), sy.max(ny));
    let mut picked = ui.drag_base.clone();
    for (p, [x, y, w, h]) in &ui.cells {
        if x + w >= l && *x <= r && y + h >= t && *y <= b {
            picked.insert(p.clone());
        }
    }
    this.picked = picked;
}

/// The button came up: the box (if any) is done.
fn drag_up(this: &mut AppView, cx: &mut Context<AppView>) {
    if this.clips_ui.drag_start.take().is_none() {
        return;
    }
    let on_item = std::mem::take(&mut this.clips_ui.press_on_item);
    if std::mem::take(&mut this.clips_ui.dragging) {
        this.clips_ui.swallow_click = true;
        this.clips_ui.cells.clear();
        cx.notify();
    } else if !on_item && this.select_mode {
        // A click on empty space between the clips: unpick them all, like
        // File Explorer.
        end_select(this);
        cx.notify();
    }
}

/// A carried picture's size, and how many are stacked under the mouse.
const CARRY_W: f32 = 168.;
const CARRY_H: f32 = CARRY_W * 9. / 16.;
const CARRY_STACK: usize = 3;
const LIFT_TIME: std::time::Duration = std::time::Duration::from_millis(220);
const LAND_TIME: std::time::Duration = std::time::Duration::from_millis(280);

/// The left button went down on a clip's picture. Picked with others: they
/// all go. Ctrl or Shift: picking, not carrying.
pub(super) fn carry_down(this: &mut AppView, path: PathBuf, e: &MouseDownEvent) {
    if e.modifiers.control || e.modifiers.shift || this.rename.is_some() {
        return;
    }
    let mut paths = vec![path.clone()];
    if this.select_mode && this.picked.contains(&path) {
        let mut others: Vec<&Clip> = this.library.clips.iter().filter(|c| c.path != path && this.picked.contains(&c.path)).collect();
        others.sort_by(|a, b| b.created.cmp(&a.created));
        paths.extend(others.into_iter().map(|c| c.path.clone()));
    }
    let at = (f32::from(e.position.x), f32::from(e.position.y));
    let ui = &mut this.clips_ui;
    ui.carry = Some(Carry { from: at, now: at, paths, origins: Vec::new(), lifted: None });
    // Not a box as well (whichever press was handled first).
    ui.drag_start = None;
    ui.dragging = false;
    ui.swallow_click = false;
}

/// Where the stacked pictures are with the mouse at `at`: the top one hangs
/// just below and right of it, so the chip under the mouse stays in view.
fn stack_rects(n: usize, at: (f32, f32)) -> Vec<[f32; 4]> {
    (0..n.min(CARRY_STACK)).map(|i| [at.0 + 14. + 6. * i as f32, at.1 + 12. + 6. * i as f32, CARRY_W, CARRY_H]).collect()
}

/// The mouse moved with clips pressed: carry them, and light up the chip under it.
fn carry_move(this: &mut AppView, at: Point<Pixels>, cx: &mut Context<AppView>) {
    let pos = this.scroll.pos();
    let Some(carry) = this.clips_ui.carry.as_mut() else { return };
    carry.now = (f32::from(at.x), f32::from(at.y));
    if carry.lifted.is_none() {
        if (carry.now.0 - carry.from.0).abs().max((carry.now.1 - carry.from.1).abs()) < DRAG_START {
            return;
        }
        carry.lifted = Some(std::time::Instant::now());
        // Each picture lifts from where it is in the grid (or the press, if it's scrolled away).
        let cells = &this.clips_ui.cells;
        let (fx, fy) = carry.from;
        carry.origins = carry
            .paths
            .iter()
            .take(CARRY_STACK)
            .map(|p| match cells.iter().find(|(q, _)| q == p) {
                Some((_, [x, y, w, _])) => [*x, y - pos, *w, w * 9. / 16.],
                None => [fx - CARRY_W / 2., fy - CARRY_H / 2., CARRY_W, CARRY_H],
            })
            .collect();
        this.rename = None;
        this.hover_preview = None;
        close_menus(this);
    }
    crate::ui::groups::set_hover(this, crate::ui::groups::target_at(this, at));
    cx.notify();
}

/// The button came up: dropped on a chip, the clips join it; anywhere
/// else, they go back.
fn carry_up(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) {
    let Some(carry) = this.clips_ui.carry.take() else { return };
    this.clips_ui.cells.clear();
    if carry.lifted.is_none() {
        // A click: the tile handles it.
        return;
    }
    // The click that ends a carry doesn't also open or pick a clip.
    this.clips_ui.swallow_click = true;
    let at = gpui::point(px(carry.now.0), px(carry.now.1));
    let target = crate::ui::groups::target_at(this, at);
    crate::ui::groups::set_hover(this, None);
    let from = stack_rects(carry.paths.len(), carry.now);
    let into = target.as_ref().and_then(|t| crate::ui::groups::target_middle(this, t));
    if crate::ui::settings_page::animating() {
        let to = match into {
            Some((x, y)) => from.iter().map(|_| [x - 8., y - 4.5, 16., 9.]).collect(),
            None => carry.origins.clone(),
        };
        this.clips_ui.landing = Some(Landing { paths: carry.paths.iter().take(CARRY_STACK).cloned().collect(), from, to, into_chip: into.is_some(), at: std::time::Instant::now() });
    }
    if let Some(t) = target {
        crate::ui::groups::drop_on(this, t, carry.paths, window, cx);
    }
    cx.notify();
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rect(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t), lerp(a[3], b[3], t)]
}

/// One carried picture at `r` (window coordinates).
fn carried_pic(c: &Clip, r: [f32; 4], opacity: f32, cx: &mut Context<AppView>) -> Div {
    let radius = (r[2] / 14.).clamp(3., 10.);
    div()
        .absolute()
        .left(px(r[0]))
        .top(px(r[1]))
        .w(px(r[2]))
        .h(px(r[3]))
        .rounded(px(radius))
        .border_1()
        .border_color(rgb(BORDER_2))
        .shadow_lg()
        .opacity(opacity)
        .child(cover(c, radius, cx))
}

/// Carrying clips: the mouse is watched anywhere in the window, the page
/// scrolls near its top or bottom (up to the chips), and their pictures
/// follow the mouse. Then, once dropped, they land.
pub(super) fn carry_overlay(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    use crate::ui::settings_page::animating;
    let ease = |t: f32| 1. - (1. - t).powi(3);
    let mut layer = div();
    let mut drawn = false;
    // Landing, after a drop.
    if let Some(l) = this.clips_ui.landing.as_ref() {
        let t = l.at.elapsed().as_secs_f32() / LAND_TIME.as_secs_f32();
        if t >= 1. || !animating() {
            this.clips_ui.landing = None;
        } else {
            let e = ease(t);
            let opacity = if l.into_chip { 1. - e * e } else { (1. - (t - 0.7).max(0.) / 0.3).clamp(0., 1.) };
            let clips: Vec<Clip> = l.paths.iter().filter_map(|p| this.library.clips.iter().find(|c| &c.path == p).cloned()).collect();
            let rects: Vec<[f32; 4]> = l.from.iter().zip(&l.to).map(|(a, b)| lerp_rect(*a, *b, e)).collect();
            for (c, r) in clips.iter().zip(rects).rev() {
                layer = layer.child(carried_pic(c, r, opacity, cx));
            }
            drawn = true;
            window.request_animation_frame();
        }
    }
    let carry = this.clips_ui.carry.as_ref();
    let grabbing = carry.is_some_and(|c| c.lifted.is_some());
    let watcher = carry.map(|_| {
        let entity = cx.entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if grabbing {
                    window.set_window_cursor_style(gpui::CursorStyle::ClosedHand);
                }
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            carry_move(this, ev.position, cx);
                        } else {
                            carry_up(this, window, cx);
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                        e.update(cx, |this, cx| carry_up(this, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    });
    if let Some(Carry { now, paths, origins, lifted: Some(at), .. }) = carry {
        // Near the page's top or bottom: scroll that way, faster the closer it is.
        let view = this.scroll.handle.bounds();
        let (vt, vb) = (f32::from(view.origin.y), f32::from(view.origin.y + view.size.height));
        let y = now.1;
        let step = if y < vt + DRAG_EDGE { -(vt + DRAG_EDGE - y).min(DRAG_EDGE * 2.) * 0.4 } else if y > vb - DRAG_EDGE { (y - (vb - DRAG_EDGE)).min(DRAG_EDGE * 2.) * 0.4 } else { 0. };
        if step != 0. {
            this.scroll.set_pos(this.scroll.pos() + step);
            window.request_animation_frame();
        }
        // Lifting: each picture rises from its place in the grid to the mouse.
        let t = if animating() { (at.elapsed().as_secs_f32() / LIFT_TIME.as_secs_f32()).min(1.) } else { 1. };
        if t < 1. {
            window.request_animation_frame();
        }
        let e = ease(t);
        let stack = stack_rects(paths.len(), *now);
        let clips: Vec<Clip> = paths.iter().take(CARRY_STACK).filter_map(|p| this.library.clips.iter().find(|c| &c.path == p).cloned()).collect();
        let n = paths.len();
        // Back to front: the pressed clip is on top.
        for (i, c) in clips.iter().enumerate().rev() {
            let r = match origins.get(i) {
                Some(o) => lerp_rect(*o, stack[i], e),
                None => stack[i],
            };
            layer = layer.child(carried_pic(c, r, 1., cx));
        }
        // How many are carried.
        if n > 1 {
            let top = stack[0];
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(top[0] + top[2] - 14.))
                    .top(px(top[1] - 10.))
                    .min_w(px(24.))
                    .h(px(24.))
                    .px(px(7.))
                    .rounded(px(99.))
                    .bg(rgb(ACCENT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(0x000000))
                    .opacity(e)
                    .child(n.to_string()),
            );
        }
        drawn = true;
    }
    if watcher.is_none() && !drawn {
        return None;
    }
    let size = window.viewport_size();
    Some(
        div()
            .children(watcher)
            .when(drawn, |d| d.child(deferred(anchored().position(gpui::point(px(0.), px(0.))).child(layer.relative().w(size.width).h(size.height))).with_priority(2)))
            .into_any_element(),
    )
}

/// While a box is drawn: the box itself, mouse tracking anywhere in the
/// window (the grid's own events stop at its edges), and scrolling when the
/// mouse is near the top or bottom of the page.
pub(super) fn drag_overlay(this: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> Option<AnyElement> {
    this.clips_ui.drag_start?;
    let view = this.scroll.handle.bounds();
    let (vt, vb) = (f32::from(view.origin.y), f32::from(view.origin.y + view.size.height));
    let entity = cx.entity();
    let watcher = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase != gpui::DispatchPhase::Capture {
                    return;
                }
                e.update(cx, |this, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        drag_move(this, ev.position, cx);
                    } else {
                        drag_up(this, cx);
                    }
                });
            });
            let e = entity.clone();
            window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && ev.button == MouseButton::Left {
                    e.update(cx, |this, cx| drag_up(this, cx));
                }
            });
        },
    )
    .absolute()
    .size_full();
    let ui = &this.clips_ui;
    if !ui.dragging {
        return Some(watcher.into_any_element());
    }
    // Near an edge: scroll that way, faster the closer the mouse is to it.
    let y = ui.drag_now.1;
    let step = if y < vt + DRAG_EDGE { -(vt + DRAG_EDGE - y).min(DRAG_EDGE * 2.) * 0.4 } else if y > vb - DRAG_EDGE { (y - (vb - DRAG_EDGE)).min(DRAG_EDGE * 2.) * 0.4 } else { 0. };
    if step != 0. {
        let before = this.scroll.pos();
        this.scroll.set_pos(before + step);
        if this.scroll.pos() != before {
            drag_pick(this);
        }
        window.request_animation_frame();
    }
    let ui = &this.clips_ui;
    let (sx, sy) = ui.drag_start?;
    let pos = this.scroll.pos();
    let (nx, ny) = ui.drag_now;
    let sy = sy - pos;
    // The box, kept inside the page's visible part.
    let (l, r) = (sx.min(nx), sx.max(nx));
    let (t, b) = (sy.min(ny).max(vt), sy.max(ny).min(vb));
    let rect = div()
        .w(px(r - l))
        .h(px((b - t).max(0.)))
        .rounded(px(4.))
        .bg(rgba(0xff5a3c24))
        .border_1()
        .border_color(rgba(0xff5a3cc0));
    Some(
        div()
            .child(watcher)
            .child(deferred(anchored().position(gpui::point(px(l), px(t))).child(rect)).with_priority(2))
            .into_any_element(),
    )
}
