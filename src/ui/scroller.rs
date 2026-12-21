//! The Clips page's scroll slider (drag it, or click the track to jump) and
//! middle-mouse autoscroll (hold the wheel button and move the mouse up or
//! down: the further from where you pressed, the faster it scrolls).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{canvas, div, point, prelude::*, px, AnyElement, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle};

use super::icons::icon;
use super::theme::*;
use super::AppView;

/// Scroll state for one page.
#[derive(Default)]
pub struct Scroller {
    pub handle: ScrollHandle,
    /// Where the slider's track is on screen.
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Dragging the slider: where on the thumb it was grabbed (px from its top).
    drag: Option<f32>,
    /// Middle-mouse autoscroll: where it was pressed, and where the mouse is now.
    auto: Option<(Point<Pixels>, Point<Pixels>)>,
    /// The clip grid's top, in page coordinates (unaffected by scrolling).
    pub grid_top: Rc<Cell<Option<f32>>>,
    /// Autoscroll's previous frame (it moves by real time, so speed doesn't depend on frame rate).
    last_frame: Option<std::time::Instant>,
}

const MIN_THUMB: f32 = 48.;

impl Scroller {
    fn max(&self) -> f32 {
        f32::from(self.handle.max_offset().height).max(0.0)
    }

    pub fn pos(&self) -> f32 {
        (-f32::from(self.handle.offset().y)).clamp(0.0, self.max())
    }

    pub fn set_pos(&self, y: f32) {
        let x = self.handle.offset().x;
        self.handle.set_offset(point(x, px(-y.clamp(0.0, self.max()))));
    }

    /// Which grid rows (each `row_h` tall plus `gap`) are on screen, give or
    /// take a margin. None until the grid has been laid out once.
    pub fn visible_items(&self, heights: &[f32], gap: f32) -> Option<std::ops::Range<usize>> {
        let top = self.grid_top.get()?;
        let view = self.handle.bounds();
        let (vt, vh) = (f32::from(view.origin.y), f32::from(view.size.height));
        if vh <= 0.0 {
            return None;
        }
        // The part of the grid on screen (plus a margin), in grid coordinates.
        let grid_y = top + f32::from(self.handle.offset().y);
        let margin = 400.0;
        let (lo, hi) = (vt - margin - grid_y, vt + vh + margin - grid_y);
        let (mut first, mut last) = (heights.len(), 0);
        let mut y = 0.0;
        for (i, h) in heights.iter().enumerate() {
            if y + h >= lo && y <= hi {
                first = first.min(i);
                last = i + 1;
            }
            y += h + gap;
        }
        Some(if first < last { first..last } else { 0..0 })
    }

    /// Thumb height and top within a track `track_h` tall.
    fn thumb(&self, track_h: f32) -> (f32, f32) {
        let view = f32::from(self.handle.bounds().size.height).max(1.0);
        let content = view + self.max();
        let h = (track_h * view / content).clamp(MIN_THUMB.min(track_h), track_h);
        let top = if self.max() > 0.0 { (track_h - h) * self.pos() / self.max() } else { 0.0 };
        (h, top)
    }

    /// Mouse at screen y → scroll position, keeping the grabbed point under the mouse.
    fn drag_to(&self, y: Pixels, grab: f32) {
        let Some(b) = self.track.get() else { return };
        let track_h = f32::from(b.size.height);
        let (h, _) = self.thumb(track_h);
        let free = (track_h - h).max(1.0);
        let top = f32::from(y - b.origin.y) - grab;
        self.set_pos(top / free * self.max());
    }
}

/// Wraps the page's scrolling body: adds the slider on the right and
/// middle-mouse autoscroll. `body` must already `track_scroll(&scroller.handle)`.
pub fn wrap(this: &mut AppView, body: impl IntoElement, window: &mut gpui::Window, cx: &mut Context<AppView>) -> AnyElement {
    // Autoscroll moves once per drawn frame, in step with the screen.
    if let Some((a, m)) = this.scroll.auto {
        let dy = f32::from(m.y - a.y);
        // A small dead zone, then faster the further the mouse is (px/s).
        let dead = 10.0;
        if window.is_window_active() && dy.abs() > dead {
            let now = std::time::Instant::now();
            let prev = this.scroll.last_frame.replace(now);
            if let Some(t) = prev {
                let dt = now.duration_since(t).as_secs_f32().min(0.05);
                let speed = (dy.abs() - dead) * 12.0;
                let s = &this.scroll;
                let before = s.pos();
                s.set_pos(before + (speed * dt).copysign(dy));
                if (s.pos() - before).abs() > 0.01 {
                    window.request_animation_frame();
                } else {
                    this.scroll.last_frame = None;
                }
            } else {
                let s = &this.scroll;
                let can_move = (dy > 0.0 && s.pos() < s.max() - 0.01) || (dy < 0.0 && s.pos() > 0.01);
                if can_move {
                    window.request_animation_frame();
                } else {
                    this.scroll.last_frame = None;
                }
            }
        } else {
            this.scroll.last_frame = None;
        }
    } else {
        this.scroll.last_frame = None;
    }
    let s = &this.scroll;
    let scrollable = s.max() > 1.0;
    let mut root = div()
        .id("scroll-wrap")
        .relative()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .child(body)
        .on_mouse_down(MouseButton::Middle, cx.listener(|this, e: &MouseDownEvent, _, cx| {
            if this.scroll.max() <= 1.0 {
                return;
            }
            // A second middle click while it's running stops it (like browsers).
            if this.scroll.auto.take().is_some() {
                cx.notify();
                return;
            }
            this.scroll.auto = Some((e.position, e.position));
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Middle, cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| {
            // Held and moved: stop on release. A plain click keeps it going until the next click.
            if let Some((a, _)) = this.scroll.auto {
                if (e.position.y - a.y).abs() > px(12.) {
                    this.scroll.auto = None;
                    cx.notify();
                }
            }
        }))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.scroll.auto.take().is_some() {
                cx.notify();
            }
        }))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            if let Some((a, _)) = this.scroll.auto {
                this.scroll.auto = Some((a, e.position));
                if (e.position.y - a.y).abs() > px(10.) {
                    cx.notify();
                }
            }
            if let Some(grab) = this.scroll.drag {
                if e.pressed_button != Some(MouseButton::Left) {
                    this.scroll.drag = None;
                } else {
                    this.scroll.drag_to(e.position.y, grab);
                }
                cx.notify();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.scroll.drag.take().is_some() {
                cx.notify();
            }
        }));

    if scrollable {
        let track = s.track.clone();
        let (h, top) = s.track.get().map(|b| s.thumb(f32::from(b.size.height))).unwrap_or((MIN_THUMB, 0.0));
        let dragging = s.drag.is_some();
        let bar = div()
            .id("scroll-track")
            .absolute()
            .top(px(8.))
            .bottom(px(8.))
            .right(px(4.))
            .w(px(12.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|st| st.bg(rgba(0xf4f1ec10)))
            .child(canvas(move |b, _, _| track.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(2.))
                    .right(px(2.))
                    .top(px(top))
                    .h(px(h))
                    .rounded(px(4.))
                    .bg(rgba(if dragging { 0xf4f1ecaa } else { 0xf4f1ec55 })),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let s = &mut this.scroll;
                let Some(b) = s.track.get() else { return };
                let (h, top) = s.thumb(f32::from(b.size.height));
                let at = f32::from(e.position.y - b.origin.y);
                // On the thumb: grab it where it was clicked. On the track: jump so the thumb centres there.
                let grab = if at >= top && at <= top + h { at - top } else { h / 2.0 };
                s.drag = Some(grab);
                s.drag_to(e.position.y, grab);
                cx.notify();
            }));
        root = root.child(bar);
    }

    // The autoscroll marker where the wheel was pressed.
    if let Some((a, _)) = s.auto {
        root = root.child(gpui::deferred(
            gpui::anchored().position(point(a.x - px(16.), a.y - px(16.))).child(
                div()
                    .size(px(32.))
                    .rounded(px(16.))
                    .bg(rgba(0x0a0a0bd0))
                    .border_1()
                    .border_color(rgb(BORDER_2))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(icon("chevron-up", 12., rgb(TEXT)))
                    .child(icon("chevron-down", 12., rgb(TEXT))),
            ),
        ));
    }
    root.into_any_element()
}
