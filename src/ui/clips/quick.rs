//! The quick clip picker in the editor's corner.

use super::*;

/// One line of the editor's quick clip picker: a month heading or a clip.
enum Quick {
    Month(String, usize),
    Clip(usize),
}

/// The quick picker's lines: the Clips page's clips (same filter and order),
/// under the same month headings. Screenshots are left out. Returns indices
/// into `this.library.clips` instead of cloning every `Clip`.
fn quick_items(this: &AppView, cx: &gpui::App) -> (Vec<usize>, Vec<Quick>) {
    let shown: Vec<usize> = shown_places(this, cx)
        .iter()
        .copied()
        .filter(|&i| this.library.clips.get(i).is_some_and(|c| !c.screenshot))
        .collect();
    let by_date = Sort::of(this).by_date();
    let mut items = Vec::new();
    let mut i = 0;
    while i < shown.len() {
        let (y, m, _) = local_date(this.library.clips[shown[i]].created);
        let mut j = i;
        while j < shown.len() && (!by_date || { let (y2, m2, _) = local_date(this.library.clips[shown[j]].created); (y2, m2) == (y, m) }) {
            j += 1;
        }
        if by_date {
            items.push(Quick::Month(month_label(y, m), j - i));
        }
        items.extend((i..j).map(Quick::Clip));
        i = j;
    }
    (shown, items)
}

const QUICK_ROW_H: f32 = 58.;
const QUICK_LIST_H: f32 = 440.;
const QUICK_MIN_THUMB: f32 = 28.;

/// The picker's scroll bar thumb (height, top) on a track `track_h` tall,
/// for a list `content_h` tall shown `view_h` at a time, scrolled `pos`.
fn quick_thumb(track_h: f32, content_h: f32, view_h: f32, pos: f32) -> (f32, f32) {
    let h = (track_h * view_h / content_h).clamp(QUICK_MIN_THUMB.min(track_h), track_h);
    let max = (content_h - view_h).max(1.0);
    (h, (track_h - h) * (pos / max).clamp(0.0, 1.0))
}

/// Scrolls the picker so the thumb's grab point is at `y`.
fn quick_drag_to(this: &AppView, y: Pixels, grab: f32, content_h: f32, view_h: f32) {
    let Some(b) = this.quick_track.get() else { return };
    let track_h = f32::from(b.size.height);
    let (h, _) = quick_thumb(track_h, content_h, view_h, 0.0);
    let f = ((f32::from(y - b.origin.y) - grab) / (track_h - h).max(1.0)).clamp(0.0, 1.0);
    let pos = f * (content_h - view_h).max(0.0);
    this.quick_scroll.0.borrow().base_handle.set_offset(gpui::point(px(0.), px(-pos)));
}

/// The editor's quick clip picker: a "Clips" button beside Close that drops
/// down the Clips page's list, grouped by month, to jump straight to a clip.
pub fn quick_picker(this: &mut AppView, current: &std::path::Path, cx: &mut Context<AppView>) -> AnyElement {
    let open = this.quick_open;
    let current_path = current.to_path_buf();
    let btn = button("quick-clips", "")
        .child(div().flex().items_center().gap(px(6.)).child("Clips").child(icon(if open { "chevron-up" } else { "chevron-down" }, 14., rgb(SOFT))))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.quick_open && this.just_closed_menu("quick") {
                return;
            }
            this.quick_open = !this.quick_open;
            if this.quick_open {
                // Open with the clip being edited in view.
                let (shown, items) = quick_items(this, cx);
                if let Some(ix) = items.iter().position(|it| matches!(it, Quick::Clip(k) if this.library.clips[shown[*k]].path == current_path)) {
                    this.quick_scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
                }
            }
            cx.notify();
        }));
    let mut holder = div().relative().child(btn);
    if open {
        let (shown, items) = quick_items(this, cx);
        let shown_len = shown.len();
        let items_len = items.len();
        let data = std::rc::Rc::new((shown, items));
        let mut on: Vec<String> = Vec::new();
        if !this.filter_games.is_empty() || !(this.favorites_only || this.external_only) {
            on.push(games_label(&this.filter_games));
        }
        on.extend([(this.favorites_only, "Favourites"), (this.external_only, "External")].iter().filter(|(on, _)| *on).map(|(_, n)| n.to_string()));
        let filter = on.join(" · ");
        let current = current.to_path_buf();
        let list_data = data.clone();
        let list = gpui::uniform_list(
            "quick-list",
            items_len,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (shown, items) = (&list_data.0, &list_data.1);
                range
                    .filter_map(|ix| items.get(ix).map(|it| (ix, it)))
                    .map(|(ix, it)| match it {
                        Quick::Month(label, n) => div()
                            .id(ix)
                            .h(px(QUICK_ROW_H))
                            .px(px(6.))
                            .pb(px(6.))
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::BOLD).child(label.clone()))
                            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(format!("{n} clip{}", if *n == 1 { "" } else { "s" })))
                            .into_any_element(),
                        Quick::Clip(k) => {
                            let c = this.library.clips[shown[*k]].clone();
                            let on = c.path == current;
                            let path = c.path.clone();
                            div()
                                .id(ix)
                                .w_full()
                                .h(px(QUICK_ROW_H))
                                .px(px(6.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .cursor_pointer()
                                .when(on, |d| d.bg(rgba(0xff5a3c1f)))
                                .when(!on, |d| d.hover(|s| s.bg(rgb(PANEL_2))))
                                .child(div().w(px(80.)).h(px(45.)).flex_none().relative().child(cover(&c, 6., cx)).when(on, |d| {
                                    d.child(div().absolute().top_0().left_0().right_0().bottom_0().rounded(px(6.)).border_2().border_color(rgb(ACCENT)))
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(c.display_title()))
                                        .child(div().text_size(px(12.)).text_color(rgb(MUTED)).truncate().child(format!(
                                            "{}{} · {}",
                                            if c.game.is_empty() { String::new() } else { format!("{} · ", c.game) },
                                            short_date(c.created),
                                            duration(c.play_length())
                                        ))),
                                )
                                .when(c.favorite, |d| d.child(icon("star-filled", 14., rgb(ACCENT))))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // The picker stays open (to try several clips) until clicked out of.
                                    crate::ui::editor::switch_clip(this, path.clone(), window, cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(this.quick_scroll.clone())
        .size_full();
        // The list and, when it doesn't all fit, a scroll bar like the Clips page's.
        let content_h = items_len as f32 * QUICK_ROW_H;
        let view_h = content_h.min(QUICK_LIST_H);
        let mut list_box = div().relative().w_full().h(px(view_h)).child(list);
        if content_h > view_h + 1.0 {
            let pos = -f32::from(this.quick_scroll.0.borrow().base_handle.offset().y);
            let track = this.quick_track.clone();
            let (h, top) = this.quick_track.get().map(|b| quick_thumb(f32::from(b.size.height), content_h, view_h, pos)).unwrap_or((QUICK_MIN_THUMB, 0.0));
            let dragging = this.quick_drag.is_some();
            list_box = list_box.pr(px(14.)).child(
                div()
                    .id("quick-track")
                    .absolute()
                    .top(px(2.))
                    .bottom(px(2.))
                    .right(px(0.))
                    .w(px(10.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .bg(rgba(0xf4f1ec0a))
                    .hover(|st| st.bg(rgba(0xf4f1ec14)))
                    .child(canvas(move |b, _, _| track.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                    .child(div().absolute().left(px(2.)).right(px(2.)).top(px(top)).h(px(h)).rounded(px(3.)).bg(rgba(if dragging { 0xf4f1ecaa } else { 0xf4f1ec55 })))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let Some(b) = this.quick_track.get() else { return };
                        let pos = -f32::from(this.quick_scroll.0.borrow().base_handle.offset().y);
                        let (h, top) = quick_thumb(f32::from(b.size.height), content_h, view_h, pos);
                        let at = f32::from(e.position.y - b.origin.y);
                        // On the thumb: grab it where it was clicked. On the track: jump so the thumb centres there.
                        let grab = if at >= top && at <= top + h { at - top } else { h / 2.0 };
                        this.quick_drag = Some(grab);
                        quick_drag_to(this, e.position.y, grab, content_h, view_h);
                        cx.notify();
                    })),
            );
        }
        let panel = div()
            .id("quick-panel")
            .w(px(400.))
            .p(px(10.))
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER_2))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().px(px(6.)).text_size(px(12.)).text_color(rgb(MUTED)).child(format!("{filter} · {} clip{}", shown_len, if shown_len == 1 { "" } else { "s" })))
            .child(if items_len == 0 { muted("No clips here.").into_any_element() } else { list_box.into_any_element() })
            .occlude()
            // Dragging the scroll bar keeps working when the mouse slides off it.
            .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                let Some(grab) = this.quick_drag else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.quick_drag = None;
                } else {
                    quick_drag_to(this, e.position.y, grab, content_h, view_h);
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.quick_drag.take().is_some() {
                    cx.notify();
                }
            }))
            // Redraw the scroll bar as the wheel scrolls the list.
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.quick_open = false;
                this.closed_menu("quick");
                cx.notify();
            }));
        holder = holder.child(div().absolute().right_0().top(px(44.)).child(deferred(panel).with_priority(1)));
    }
    holder.into_any_element()
}
